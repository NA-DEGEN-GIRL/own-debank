use crate::tokens::List;
use odb_core::{Address, Ctx, Error, Price, PriceSource, Result, TokenRef, chains, now};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;

/// Ids per DefiLlama request; its URL limit is 9,000 characters.
const LLAMA_BATCH: usize = 100;
/// Documented maximum of DexScreener's `tokens/v1`.
const DEX_BATCH: usize = 30;
/// Holdings above this need a pool that could absorb them, unless the coin is a major one.
const CHECK_ABOVE_USD: f64 = 1000.0;
const MIN_LIQUIDITY_USD: f64 = 10_000.0;
const LIQUIDITY_AGE: u64 = 86_400;
/// One request each; the rest follows at the next refresh.
const MAX_CHECKS: usize = 60;
const CHECK_THREADS: usize = 4;
const COINGECKO_AGE: u64 = 600;

const DEX_CHAINS: &[(u64, &str)] = &[
    (1, "ethereum"), (42161, "arbitrum"), (8453, "base"), (10, "optimism"), (56, "bsc"), (137, "polygon"),
    (43114, "avalanche"), (999, "hyperevm"), (100, "gnosischain"), (59144, "linea"), (534352, "scroll"), (146, "sonic"),
    (130, "unichain"), (5000, "mantle"), (80094, "berachain"), (4663, "robinhood"), (57073, "ink"), (143, "monad"),
    (9745, "plasma"), (4326, "megaeth"), (747474, "katana"),
];
/// Native symbol to CoinGecko id.
const COINGECKO_IDS: &[(&str, &str)] = &[
    ("ETH", "ethereum"), ("BNB", "binancecoin"), ("POL", "polygon-ecosystem-token"), ("AVAX", "avalanche-2"),
    ("HYPE", "hyperliquid"), ("xDAI", "xdai"), ("S", "sonic-3"), ("MNT", "mantle"), ("BERA", "berachain-bera"),
    ("MON", "monad"), ("XPL", "plasma"),
];

/// DefiLlama first, DexScreener for the gaps, CoinGecko for native coins and KRW.
#[derive(Clone, Copy, Default)]
pub struct Prices;

type Map = HashMap<TokenRef, Price>;

impl PriceSource for Prices {
    fn prices(&self, ctx: &Ctx, tokens: &HashMap<TokenRef, Option<f64>>, out: &mut Map) -> Result<()> {
        let mut wanted: Vec<_> = tokens.keys().copied().filter(|t| chains::chain(t.chain).is_some()).collect();
        wanted.sort_unstable();
        let mut unsure = Vec::new();
        let mut result = llama(ctx, &wanted, out, &mut unsure);

        let missing = |out: &Map| -> Vec<TokenRef> { wanted.iter().copied().filter(|t| !out.contains_key(t)).collect() };
        let (natives, gaps): (Vec<_>, Vec<_>) = missing(out).into_iter().partition(|t| t.address.is_zero());
        if !natives.is_empty() {
            match coingecko(ctx) {
                Ok(c) => out.extend(natives.iter().filter_map(|t| Some((*t, native_price(&c, t.chain)?)))),
                Err(e) => result = result.and(Err(e)),
            }
        }
        result = result.and(dexscreener(ctx, &gaps, out));
        result.and(check_liquidity(ctx, tokens, out, &unsure))
    }

    fn usd_krw(&self, ctx: &Ctx) -> Result<f64> {
        let c = coingecko(ctx)?;
        let eth = c.get("ethereum").ok_or_else(|| Error::decode("CoinGecko 환율"))?;
        positive(eth.krw.zip(eth.usd).map(|(k, u)| k / u)).ok_or_else(|| Error::decode("CoinGecko 환율"))
    }
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v > 0.0)
}
fn fetch<T: DeserializeOwned>(ctx: &Ctx, url: &str) -> Result<T> {
    Ok(serde_json::from_slice(&ctx.http.get(url, &[])?)?)
}

#[derive(Deserialize)]
struct Coins<T> {
    coins: HashMap<String, T>,
}
#[derive(Deserialize)]
struct LlamaPrice {
    price: Option<f64>,
    timestamp: Option<f64>,
    confidence: Option<f64>,
}

/// Fills `out`, and `unsure` with tokens DefiLlama itself has little confidence in. Reads as many batches as possible.
fn llama(ctx: &Ctx, tokens: &[TokenRef], out: &mut Map, unsure: &mut Vec<TokenRef>) -> Result<()> {
    let mut result = Ok(());
    for part in tokens.chunks(LLAMA_BATCH) {
        let ids: HashMap<String, TokenRef> = part.iter().map(|t| (llama_id(t), *t)).collect();
        let list = |keys: Vec<&str>| keys.join(",");
        let url = format!("https://coins.llama.fi/prices/current/{}", list(ids.keys().map(String::as_str).collect()));
        let found: Coins<LlamaPrice> = match fetch(ctx, &url) {
            Ok(f) => f,
            // The other batches would only add timeouts.
            Err(e @ Error::Network(_)) => return Err(e),
            Err(e) => {
                result = Err(e);
                continue;
            }
        };
        let mut priced = Vec::new();
        for (id, p) in &found.coins {
            let (Some(t), Some(usd)) = (ids.get(&id.to_ascii_lowercase()), positive(p.price)) else { continue };
            if p.confidence.is_some_and(|c| c < 0.9) {
                unsure.push(*t);
            }
            out.insert(*t, Price { usd, change_24h: None, at: p.timestamp.map_or_else(now, |t| t as u64), illiquid: false });
            priced.push(id.as_str());
        }
        if priced.is_empty() {
            continue;
        }
        // The change is extra: without it the price still counts.
        let url = format!("https://coins.llama.fi/percentage/{}?period=24h", list(priced));
        if let Ok(changes) = fetch::<Coins<Option<f64>>>(ctx, &url) {
            for (id, c) in changes.coins {
                if let Some(p) = ids.get(&id.to_ascii_lowercase()).and_then(|t| out.get_mut(t)) {
                    p.change_24h = c.filter(|c| c.is_finite());
                }
            }
        }
    }
    result
}
fn llama_id(t: &TokenRef) -> String {
    format!("{}:{}", chains::chain(t.chain).map_or("", |c| c.llama), t.address)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pair {
    base_token: DexToken,
    price_usd: Option<String>,
    liquidity: Option<Liquidity>,
    price_change: Option<PriceChange>,
}
#[derive(Deserialize)]
struct DexToken {
    address: String,
}
#[derive(Deserialize)]
struct Liquidity {
    usd: Option<f64>,
}
#[derive(Deserialize)]
struct PriceChange {
    h24: Option<f64>,
}
impl Pair {
    /// The API also returns pairs in which the token is only the quote; their price is the other token's.
    fn base(&self) -> Option<Address> {
        self.base_token.address.parse().ok()
    }
    fn liquidity(&self) -> f64 {
        self.liquidity.as_ref().and_then(|l| l.usd).unwrap_or(0.0)
    }
}
fn dex_chain(chain: u64) -> Option<&'static str> {
    DEX_CHAINS.iter().find(|c| c.0 == chain).map(|c| c.1)
}

fn dexscreener(ctx: &Ctx, gaps: &[TokenRef], out: &mut Map) -> Result<()> {
    let mut result = Ok(());
    // `gaps` is sorted, so each chain is one run.
    for same in gaps.chunk_by(|a, b| a.chain == b.chain) {
        let Some(slug) = dex_chain(same[0].chain) else { continue };
        for part in same.chunks(DEX_BATCH) {
            let list: Vec<_> = part.iter().map(|t| t.address.to_string()).collect();
            match fetch::<Vec<Pair>>(ctx, &format!("https://api.dexscreener.com/tokens/v1/{slug}/{}", list.join(","))) {
                Ok(pairs) => out.extend(pair_prices(same[0].chain, part, &pairs)),
                Err(e @ Error::Network(_)) => return Err(e),
                Err(e) => result = Err(e),
            }
        }
    }
    result
}
fn pair_prices(chain: u64, asked: &[TokenRef], pairs: &[Pair]) -> Map {
    // Of several pairs the deepest wins: the map keeps the last one.
    let mut pairs: Vec<_> = pairs.iter().collect();
    pairs.sort_by(|a, b| a.liquidity().total_cmp(&b.liquidity()));
    let price = |p: &Pair| {
        let t = TokenRef::new(chain, p.base()?);
        let usd = positive(p.price_usd.as_ref()?.parse().ok())?;
        let change_24h = p.price_change.as_ref().and_then(|c| c.h24);
        asked.contains(&t).then_some((t, Price { usd, change_24h, at: now(), illiquid: p.liquidity() < MIN_LIQUIDITY_USD }))
    };
    pairs.into_iter().filter_map(price).collect()
}

/// Deepest pool of a token; `usd` is None when DexScreener knows no pool with it as base, which proves nothing.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Depth {
    usd: Option<f64>,
    at: u64,
    /// The last verdict.
    #[serde(default)]
    thin: bool,
}

/// Marks prices whose holding could not be sold: DefiLlama reports high confidence even for dead pools.
/// `Err` when a pool could not be read; an older reading still counts.
fn check_liquidity(ctx: &Ctx, amounts: &HashMap<TokenRef, Option<f64>>, prices: &mut Map, unsure: &[TokenRef]) -> Result<()> {
    const KEY: &str = "liquidity";
    let mut depths: HashMap<TokenRef, Depth> = ctx.cache.get(KEY).map_or_else(HashMap::new, |c| c.0);
    let mut stale = Vec::new();
    let mut checked = Vec::new();
    let mut result = Ok(());
    for (t, p) in prices.iter() {
        let listed = List::of(t.chain).find(t.address);
        if t.address.is_zero() || listed.is_some_and(|l| l.major) {
            continue;
        }
        let value = amounts.get(t).copied().flatten().map(|a| a * p.usd);
        let needed = match value {
            Some(v) => v > CHECK_ABOVE_USD || (unsure.contains(t) && v > 1.0),
            // Not seen by the wallet: only tokens outside the list are suspicious as such.
            None => listed.is_none(),
        };
        if !needed && (value.is_some() || !depths.contains_key(t)) {
            continue;
        }
        checked.push((*t, value));
        if needed && depths.get(t).is_none_or(|d| now().abs_diff(d.at) > LIQUIDITY_AGE) {
            stale.push((*t, value.unwrap_or(0.0)));
        }
    }
    stale.sort_by(|a, b| b.1.total_cmp(&a.1));
    stale.truncate(MAX_CHECKS);
    let mut changed = false;
    if !stale.is_empty() {
        let found = std::thread::scope(|s| {
            let part = stale.len().div_ceil(CHECK_THREADS);
            let threads: Vec<_> = stale.chunks(part).map(|c| s.spawn(|| read_depths(ctx, c))).collect();
            threads.into_iter().flat_map(|t| t.join().unwrap_or_else(|_| vec![Err(Error::other("유동성 조회 중단"))])).collect::<Vec<_>>()
        });
        for r in found {
            match r {
                Ok((t, usd)) => {
                    let d = depths.entry(t).or_insert(Depth { usd, at: 0, thin: false });
                    (d.usd, d.at, changed) = (usd, now(), true);
                }
                Err(e) => result = Err(e),
            }
        }
    }
    for (t, value) in checked {
        if let (Some(p), Some(d)) = (prices.get_mut(&t), depths.get_mut(&t))
            && let Some(usd) = d.usd
        {
            p.illiquid = too_thin(usd, value, d.thin);
            changed |= p.illiquid != d.thin;
            d.thin = p.illiquid;
        }
    }
    if changed {
        ctx.cache.put(KEY, &depths);
    }
    result
}
/// Stops at the first error; what is missing is asked again at the next refresh.
fn read_depths(ctx: &Ctx, tokens: &[(TokenRef, f64)]) -> Vec<Result<(TokenRef, Option<f64>)>> {
    let mut out = Vec::new();
    for (t, _) in tokens {
        let Some(slug) = dex_chain(t.chain) else { continue };
        let pairs = fetch::<Vec<Pair>>(ctx, &format!("https://api.dexscreener.com/token-pairs/v1/{slug}/{}", t.address));
        let failed = pairs.is_err();
        out.push(pairs.map(|p| (*t, deepest(t.address, &p))));
        if failed {
            break;
        }
    }
    out
}
fn deepest(token: Address, pairs: &[Pair]) -> Option<f64> {
    pairs.iter().filter(|p| p.base() == Some(token)).map(Pair::liquidity).reduce(f64::max)
}
/// `depth` counts both sides of the pool; a sale can only take out the other half. A pool found
/// thin before must become clearly deeper, or a holding near the limit would jump in and out of the total.
fn too_thin(depth: f64, value: Option<f64>, before: bool) -> bool {
    let margin = if before { 1.5 } else { 1.0 };
    depth < MIN_LIQUIDITY_USD * margin || value.is_some_and(|v| v * margin > depth / 2.0)
}

#[derive(Serialize, Deserialize)]
struct Gecko {
    usd: Option<f64>,
    krw: Option<f64>,
    usd_24h_change: Option<f64>,
    last_updated_at: Option<u64>,
}
/// All native coins in USD and KRW; an old answer when CoinGecko fails.
fn coingecko(ctx: &Ctx) -> Result<HashMap<String, Gecko>> {
    ctx.cache.get_or("coingecko-natives", COINGECKO_AGE, || {
        let ids: Vec<_> = COINGECKO_IDS.iter().map(|c| c.1).collect();
        fetch(ctx, &format!(
            "https://api.coingecko.com/api/v3/simple/price?ids={}&vs_currencies=usd,krw&include_24hr_change=true&include_last_updated_at=true",
            ids.join(",")
        ))
    })
}
fn native_price(c: &HashMap<String, Gecko>, chain: u64) -> Option<Price> {
    let native = chains::chain(chain)?.native;
    let g = c.get(COINGECKO_IDS.iter().find(|i| i.0 == native)?.1)?;
    Some(Price { usd: positive(g.usd)?, change_24h: g.usd_24h_change, at: g.last_updated_at?, illiquid: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ctx;
    use odb_core::{addr, chains::CHAINS};

    // Shapes and values captured from DexScreener (docs/research/tokens-prices.md).
    const PAIRS: &str = r#"[
        {"chainId":"hyperevm","baseToken":{"address":"0x1111111111111111111111111111111111111111","symbol":"EGG"},"priceUsd":"0.00007823","liquidity":{"usd":26879.72,"base":1,"quote":2}},
        {"chainId":"hyperevm","baseToken":{"address":"0xAbCdefabcdefabcdefabcdefabcdefabcdefabcd","symbol":"X"},"priceUsd":"2.5","priceChange":{"h24":-3.1},"liquidity":{"usd":9098}},
        {"chainId":"hyperevm","baseToken":{"address":"0xabcdefabcdefabcdefabcdefabcdefabcdefabcd","symbol":"X"},"priceUsd":"2.6","liquidity":{"usd":428425}}]"#;

    #[test]
    fn only_base_token_pairs_count() {
        let pairs: Vec<Pair> = serde_json::from_str(PAIRS).unwrap();
        let x = TokenRef::new(999, addr("0xabcdefabcdefabcdefabcdefabcdefabcdefabcd"));
        let whype = TokenRef::new(999, addr("0x5555555555555555555555555555555555555555"));
        let p = pair_prices(999, &[x, whype], &pairs[..2]);
        assert_eq!(p.len(), 1);
        assert_eq!((p[&x].usd, p[&x].change_24h, p[&x].illiquid), (2.5, Some(-3.1), true));
        let mut reversed: Vec<Pair> = serde_json::from_str(PAIRS).unwrap();
        reversed.reverse();
        assert_eq!(pair_prices(999, &[x], &reversed)[&x].usd, 2.6);
        assert_eq!(deepest(x.address, &pairs), Some(428425.0));
        assert_eq!(deepest(whype.address, &pairs), None);
    }

    #[test]
    fn thin_pools() {
        assert!(too_thin(1965.0, Some(303_699.0), false));
        assert!(too_thin(57_194.0, Some(59_817.0), false));
        assert!(too_thin(167_736.0, Some(143_013.0), false));
        assert!(!too_thin(167_736.0, Some(60_000.0), false));
        assert!(!too_thin(20_000.0, None, false));
    }

    #[test]
    fn verdict_does_not_flip_near_the_limit() {
        let ctx = test_ctx("flip");
        let t = TokenRef::new(1, addr("0x1111111111111111111111111111111111111111"));
        ctx.cache.put("liquidity", &HashMap::from([(t, Depth { usd: Some(20_000.0), at: now(), thin: false })]));
        let excluded = |usd: f64| {
            let mut m = Map::from([(t, Price { usd, change_24h: None, at: now(), illiquid: false })]);
            check_liquidity(&ctx, &HashMap::from([(t, Some(1.0))]), &mut m, &[]).unwrap();
            m[&t].illiquid
        };
        assert_eq!([9_900.0, 10_100.0, 9_900.0, 7_000.0, 6_600.0, 9_900.0].map(excluded), [false, true, true, true, false, false]);
    }

    #[test]
    fn every_chain_is_mapped() {
        for c in CHAINS {
            assert!(dex_chain(c.id).is_some(), "{}", c.name);
            assert!(COINGECKO_IDS.iter().any(|i| i.0 == c.native), "{}", c.name);
        }
    }

    #[test]
    #[ignore = "live"]
    fn live_prices() {
        let ctx = test_ctx("prices");
        let natives: Vec<_> = CHAINS.iter().map(|c| TokenRef::native(c.id)).collect();
        let usdc = TokenRef::new(1, addr("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"));
        let knc = TokenRef::new(1, addr("0xdd974D5C2e2928deA5F71b9825b8b646686BD200"));
        let bogus = TokenRef::new(1, addr("0x1111111111111111111111111111111111111111"));
        let mut asked: HashMap<_, _> = natives.iter().map(|t| (*t, None)).collect();
        asked.extend([(usdc, None), (knc, Some(1e6)), (bogus, None)]);
        let mut p = Map::new();
        Prices.prices(&ctx, &asked, &mut p).unwrap();
        println!("KNC legacy: {:?}", p.get(&knc));
        let gecko = coingecko(&ctx).unwrap();
        for t in &natives {
            let (a, b) = (&p[t], native_price(&gecko, t.chain).unwrap());
            println!("{} {} {:?} / {}", t.chain, a.usd, a.change_24h, b.usd);
            assert!((a.usd / b.usd - 1.0).abs() < 0.03);
        }
        assert!((p[&usdc].usd - 1.0).abs() < 0.02 && !p[&usdc].illiquid);
        assert!(p[&knc].illiquid);
        assert!(!p.contains_key(&bogus));
        let krw = Prices.usd_krw(&ctx).unwrap();
        println!("KRW {krw}");
        assert!((800.0..3000.0).contains(&krw));
    }
}
