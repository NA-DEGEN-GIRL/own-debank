//! Curve pools (LP tokens in the wallet or in a gauge) and Convex stakes. The pool list comes from Curve's API once
//! a day; every amount is read from the chain.
use crate::{
    clmm,
    reader::{Answer, Meta, Part, Reader, address, by_chain, clean, filtered, uint},
};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256, U512,
    abi::{Call, Data, units},
    addr,
    rpc::Sub,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

const DAY: u64 = 86_400;
/// Below this pool size Curve's own coin prices are too easy to move to be used even as a fallback.
const MIN_POOL_USD: f64 = 10_000.0;
const MAX_REWARDS: usize = 8;
const ETH_MARKER: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";
const CONVEX_BOOSTER: &str = "0xF403C135812408BFbE8713b5A23a04b3D48AAE31";

/// Gauges on every chain pay (bridged) CRV. Several bridged versions have no price, so rows refer to the original.
const CRV: &str = "0xD533a949740bb3306d119CC777fa900bA034cd52";

/// Chain id and name in Curve's API.
static CHAINS: [(u64, &str); 10] = [
    (1, "ethereum"),
    (42161, "arbitrum"),
    (8453, "base"),
    (10, "optimism"),
    (137, "polygon"),
    (999, "hyperliquid"),
    (146, "sonic"),
    (43114, "avalanche"),
    (56, "bsc"),
    (100, "xdai"),
];

#[derive(Serialize, Deserialize)]
struct Pool {
    address: Address,
    lp: Address,
    gauge: Option<Address>,
    name: String,
    coins: Vec<Coin>,
}
#[derive(Serialize, Deserialize)]
struct Coin {
    /// Zero for the native coin.
    token: Address,
    meta: Meta,
    /// Fallback price, USD.
    price: Option<f64>,
}

mod api {
    use super::*;

    #[derive(Deserialize)]
    pub struct Reply {
        pub data: List,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct List {
        #[serde(deserialize_with = "pools")]
        pub pool_data: Vec<super::Pool>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Pool {
        pub address: Address,
        pub lp_token_address: Option<Address>,
        pub gauge_address: Option<Address>,
        #[serde(default)]
        pub name: Option<String>,
        #[serde(deserialize_with = "text")]
        pub total_supply: String,
        pub usd_total: Option<f64>,
        #[serde(default)]
        pub is_broken: bool,
        pub coins: Vec<Coin>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Coin {
        pub address: Address,
        pub usd_price: Option<f64>,
        #[serde(deserialize_with = "text")]
        pub decimals: String,
        pub symbol: Option<String>,
    }
    fn pools<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<super::Pool>, D::Error> {
        filtered(d, keep)
    }
    /// Numbers come as strings or as plain numbers.
    fn text<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Text(String),
            Number(u64),
        }
        Ok(match Either::deserialize(d)? {
            Either::Text(t) => t,
            Either::Number(n) => n.to_string(),
        })
    }
}

fn parse_pools(json: &[u8]) -> Result<Vec<Pool>> {
    Ok(serde_json::from_slice::<api::Reply>(json)?.data.pool_data)
}
fn keep(p: api::Pool) -> Option<Pool> {
    if p.total_supply == "0" {
        return None;
    }
    let trusted = !p.is_broken && p.usd_total.is_some_and(|u| u >= MIN_POOL_USD);
    let coins = p.coins.into_iter().map(|c| {
        Some(Coin {
            token: if c.address == addr(ETH_MARKER) { Address::ZERO } else { c.address },
            meta: Meta { symbol: clean(&c.symbol.unwrap_or_default()), decimals: c.decimals.parse().ok()? },
            price: c.usd_price.filter(|p| trusted && *p > 0.0),
        })
    });
    Some(Pool {
        address: p.address,
        lp: p.lp_token_address.unwrap_or(p.address),
        gauge: p.gauge_address.filter(|g| !g.is_zero()),
        coins: coins.collect::<Option<_>>()?,
        name: short_name(&p.name.unwrap_or_default()),
    })
}

/// "Curve.fi Factory USD Metapool: Frax" -> "Frax"
fn short_name(name: &str) -> String {
    clean(name.split_once(": ").map_or(name, |n| n.1).trim_start_matches("Curve.fi "))
}

fn pool_list(ctx: &Ctx, slug: &str) -> Result<Vec<Pool>> {
    // One raw list in memory at a time: Ethereum's alone is 5 MB.
    static LOADING: Mutex<()> = Mutex::new(());
    let mut pools = ctx.cache.get_or(&format!("curve-pools-{slug}"), DAY, || {
        let _one = LOADING.lock().unwrap_or_else(|e| e.into_inner());
        let url = format!("https://api.curve.finance/v1/getPools/all/{slug}");
        parse_pools(&ctx.http.get(&url, &[])?)
    })?;
    unique(&mut pools);
    Ok(pools)
}

/// The API lists some pools twice (once per registry); each would be counted twice.
fn unique(pools: &mut Vec<Pool>) {
    let mut seen = HashSet::new();
    pools.retain(|p| seen.insert(p.lp));
}

#[derive(Serialize, Deserialize)]
struct ConvexPool {
    pid: u64,
    lp: Address,
    rewards: Address,
}

/// All pools, shut down ones included: some still hold stakes.
fn convex_list(ctx: &Ctx) -> Result<Vec<ConvexPool>> {
    ctx.cache.get_or("convex-pools", DAY, || {
        let r = Reader::latest(ctx, 1);
        let booster = addr(CONVEX_BOOSTER);
        let count = r.read(&[Sub::new(booster, Call::new("poolLength()"))])?;
        let count = uint(&count[0]).and_then(|n| u64::try_from(n).ok()).filter(|n| *n < 10_000);
        let count = count.ok_or_else(|| Error::decode("Convex 풀 개수"))?;
        let calls: Vec<Sub> = (0..count).map(|i| Sub::new(booster, Call::new("poolInfo(uint256)").uint(U256::from(i)))).collect();
        (0..count)
            .zip(r.read(&calls)?)
            .map(|(pid, a)| {
                let a = a.ok_or_else(|| Error::decode("Convex 풀 목록"))?;
                Ok(ConvexPool { pid, lp: Data(&a).address(0)?, rewards: Data(&a).address(3)? })
            })
            .collect()
    })
}

pub struct Curve;
impl Source for Curve {
    fn id(&self) -> &str {
        "curve"
    }
    fn label(&self) -> &str {
        "Curve · Convex"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        CHAINS.iter().any(|c| ctx.chains.contains(&c.0))
    }
    /// One refresh asks about 2,000 pools and gauges on Ethereum alone.
    fn min_interval(&self) -> u64 {
        300
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let chains: Vec<u64> = CHAINS.iter().map(|c| c.0).collect();
        by_chain(ctx, prev, &chains, |chain| {
            let Some((_, slug)) = CHAINS.iter().find(|c| c.0 == chain) else { return Ok(Part::default()) };
            read_chain(ctx, chain, slug, account)
        })
    }
}

fn read_chain(ctx: &Ctx, chain: u64, slug: &str, user: Address) -> Result<Part> {
    let mut part = Part::default();
    let pools = pool_list(ctx, slug)?;
    let convex = if chain == 1 {
        convex_list(ctx).unwrap_or_else(|e| {
            part.lose("convex:1", format!("Convex 풀 목록을 읽지 못했습니다 ({e})"));
            Vec::new()
        })
    } else {
        Vec::new()
    };
    let r = Reader::pinned(ctx, chain)?;
    let balance = |token: Address| Sub::new(token, Call::new("balanceOf(address)").address(user));
    let gauges: Vec<Address> = pools.iter().filter_map(|p| p.gauge).collect();
    let mut calls: Vec<Sub> = pools.iter().map(|p| balance(p.lp)).collect();
    calls.extend(gauges.iter().map(|g| balance(*g)));
    calls.extend(convex.iter().map(|c| balance(c.rewards)));
    let answers: Vec<Option<U256>> = r.read(&calls)?.iter().map(uint).collect();
    let (wallet, rest) = answers.split_at(pools.len());
    let (staked, boosted) = rest.split_at(gauges.len());
    let staked: HashMap<Address, Option<U256>> = gauges.into_iter().zip(staked.iter().copied()).collect();

    let mut held = Vec::new();
    for (pool, wallet) in pools.iter().zip(wallet) {
        let staked = pool.gauge.map_or(Some(U256::ZERO), |g| staked[&g]);
        match (wallet, staked) {
            (Some(w), Some(s)) if w.is_zero() && s.is_zero() => {}
            (Some(w), Some(s)) => held.push(Stake {
                id: format!("curve:{chain}:{}", pool.address),
                lp: pool.lp,
                amount: w.saturating_add(s),
                farm: pool.gauge.filter(|_| !s.is_zero()).map(Farm::Gauge),
            }),
            _ => part.lose(format!("curve:{chain}:{}", pool.address), format!("{} 풀 잔액 읽기 실패", pool.name)),
        }
    }
    for (c, amount) in convex.iter().zip(boosted) {
        let id = format!("convex:{chain}:{}", c.pid);
        match amount {
            Some(a) if a.is_zero() => {}
            Some(a) => held.push(Stake { id, lp: c.lp, amount: *a, farm: Some(Farm::Convex(c.rewards)) }),
            None => part.lose(id, format!("Convex #{} 잔액 읽기 실패", c.pid)),
        }
    }
    if !held.is_empty() {
        value(&r, &pools, held, user, &mut part)?;
    }
    Ok(part)
}

#[derive(Clone, Copy)]
enum Farm {
    Gauge(Address),
    /// Convex `BaseRewardPool`.
    Convex(Address),
}
struct Stake {
    id: String,
    lp: Address,
    amount: U256,
    farm: Option<Farm>,
}

fn share(balance: U256, amount: U256, supply: U256) -> Option<U256> {
    if supply.is_zero() || amount > supply {
        return None;
    }
    let part: U512 = U512::from(balance) * U512::from(amount) / U512::from(supply);
    Some(part.wrapping_to())
}

fn value(r: &Reader, pools: &[Pool], held: Vec<Stake>, user: Address, part: &mut Part) -> Result<()> {
    let listed: HashMap<Address, &Pool> = pools.iter().map(|p| (p.lp, p)).collect();
    // What one LP token stands for. LP tokens missing from the list are mostly Curve Lend vaults (ERC-4626).
    let mut calls = Vec::new();
    let mut starts = Vec::with_capacity(held.len());
    for s in &held {
        starts.push(calls.len());
        match listed.get(&s.lp) {
            Some(pool) => {
                calls.push(Sub::new(s.lp, Call::new("totalSupply()")));
                for i in 0..pool.coins.len() {
                    // Old pools take int128; small non-negative numbers encode the same.
                    calls.push(Sub::new(pool.address, Call::new("balances(uint256)").uint(U256::from(i))));
                    calls.push(Sub::new(pool.address, Call::new("balances(int128)").uint(U256::from(i))));
                }
            }
            None => {
                calls.push(Sub::new(s.lp, Call::new("asset()")));
                calls.push(Sub::new(s.lp, Call::new("convertToAssets(uint256)").uint(s.amount)));
            }
        }
    }
    let answers = r.read(&calls)?;
    let assets = held.iter().zip(&starts).filter(|(s, _)| !listed.contains_key(&s.lp));
    let metas = r.tokens(assets.flat_map(|(s, i)| [Some(s.lp), address(&answers[*i])]).flatten())?;
    let mut rewards = rewards(r, &held, user)?;

    for ((i, s), start) in held.iter().enumerate().zip(starts) {
        let a = &answers[start..];
        let row = |symbol: &str, role, raw, decimals, token| {
            Holding::token(symbol, role, units(raw, decimals), TokenRef::new(r.chain, token))
        };
        let build = || -> Option<(String, Vec<Holding>)> {
            let Some(pool) = listed.get(&s.lp) else {
                return match (address(&a[0]), uint(&a[1])) {
                    (Some(asset), Some(amount)) => {
                        let m = metas.get(&asset)?;
                        Some((format!("{} 대출 볼트", m.symbol), vec![row(&m.symbol, Role::Asset, amount, m.decimals, asset)]))
                    }
                    _ => {
                        let m = metas.get(&s.lp)?;
                        Some((m.symbol.clone(), vec![row(&m.symbol, Role::Asset, s.amount, m.decimals, s.lp)]))
                    }
                };
            };
            let supply = uint(&a[0])?;
            let coin = |(k, c): (usize, &Coin)| {
                let balance = uint(&a[1 + 2 * k]).or_else(|| uint(&a[2 + 2 * k]))?;
                let mut h = row(&c.meta.symbol, Role::Asset, share(balance, s.amount, supply)?, c.meta.decimals, c.token);
                h.price_usd = c.price;
                Some(h)
            };
            let rows: Vec<Holding> = pool.coins.iter().enumerate().map(coin).collect::<Option<_>>()?;
            Some((pool.name.clone(), rows))
        };
        let Some((title, mut holdings)) = build() else {
            part.lose(&s.id, format!("{} 읽기 실패", s.id));
            continue;
        };
        holdings.retain(|h| h.amount > 0.0);
        // A Convex stake says nothing about LP tokens in the wallet: the Curve row, if read, accounts for those.
        if !matches!(s.farm, Some(Farm::Convex(_))) {
            part.claimed.push(TokenRef::new(r.chain, s.lp));
        }
        let (is_convex, note) = match s.farm {
            Some(Farm::Gauge(g)) => {
                part.claimed.push(TokenRef::new(r.chain, g));
                (false, "게이지 예치")
            }
            Some(Farm::Convex(pool)) => {
                part.claimed.push(TokenRef::new(r.chain, pool));
                (true, "Convex 예치")
            }
            None => (false, ""),
        };
        let earned = std::mem::take(&mut rewards[i]);
        holdings.extend(earned.rows);
        if clmm::is_dust(&holdings) {
            continue;
        }
        let (protocol, protocol_name, url) = if is_convex {
            ("convex", "Convex", "https://curve.convexfinance.com/stake")
        } else {
            ("curve", "Curve", "https://www.curve.finance")
        };
        let p = Position {
            id: s.id.clone(),
            protocol: protocol.into(),
            protocol_name: protocol_name.into(),
            chain: Some(r.chain),
            kind: Kind::Liquidity,
            title,
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: note.into(),
            url: url.into(),
            as_of: r.as_of,
        };
        if earned.missing {
            part.warnings.push(format!("{} 보상을 읽지 못했습니다", p.title));
            part.incomplete.push(p);
        } else {
            part.positions.push(p);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Earned {
    rows: Vec<Holding>,
    /// Some reward exists but could not be read.
    missing: bool,
}

/// Claimable rewards per stake. The claim getters write state, which `eth_call` allows and forgets.
fn rewards(r: &Reader, held: &[Stake], user: Address) -> Result<Vec<Earned>> {
    let mut out: Vec<Earned> = held.iter().map(|_| Earned::default()).collect();
    let crv_row = |a: U256| Holding::token("CRV", Role::Reward, units(a, 18), TokenRef::new(1, addr(CRV)));
    // CRV and the list of extra rewards. Gauges and pools without extras simply do not answer there.
    const FIRST: usize = 1 + MAX_REWARDS;
    let farms: Vec<(usize, Farm)> = held.iter().enumerate().filter_map(|(i, s)| Some((i, s.farm?))).collect();
    let mut calls = Vec::new();
    for (_, farm) in &farms {
        let (pool, main, extra) = match farm {
            Farm::Gauge(g) => (*g, "claimable_tokens(address)", "reward_tokens(uint256)"),
            Farm::Convex(p) => (*p, "earned(address)", "extraRewards(uint256)"),
        };
        calls.push(Sub::new(pool, Call::new(main).address(user)));
        calls.extend((0..MAX_REWARDS).map(|i| Sub::new(pool, Call::new(extra).uint(U256::from(i)))));
    }
    // Amount calls (first answer wins) and, for Convex, the paid token behind each extra pool.
    let mut extras: Vec<(usize, Address, bool)> = Vec::new();
    for ((i, farm), a) in farms.iter().zip(r.read(&calls)?.as_chunks::<FIRST>().0) {
        match uint(&a[0]) {
            Some(x) if x.is_zero() => {}
            Some(x) => out[*i].rows.push(crv_row(x)),
            None => out[*i].missing = true,
        }
        let listed = a[1..].iter().map_while(address).take_while(|t| !t.is_zero());
        extras.extend(listed.map(|t| (*i, t, matches!(farm, Farm::Convex(_)))));
    }
    let mut calls = Vec::new();
    for (i, t, is_convex) in &extras {
        if *is_convex {
            calls.push(Sub::new(*t, Call::new("earned(address)").address(user)));
            calls.push(Sub::new(*t, Call::new("rewardToken()")));
        } else if let Some(Farm::Gauge(g)) = held[*i].farm {
            // The view of older gauges leaves out what accrued since the last checkpoint.
            calls.push(Sub::new(g, Call::new("claimable_reward_write(address,address)").address(user).address(*t)));
            calls.push(Sub::new(g, Call::new("claimable_reward(address,address)").address(user).address(*t)));
        }
    }
    let answers = r.read(&calls)?;
    let mut found: Vec<(usize, Address, U256)> = Vec::new();
    let mut wrapped: Vec<Address> = Vec::new();
    for ((i, t, is_convex), a) in extras.into_iter().zip(answers.as_chunks::<2>().0) {
        let (amount, token) = if is_convex { (uint(&a[0]), address(&a[1])) } else { (uint(&a[0]).or(uint(&a[1])), Some(t)) };
        match (amount, token) {
            (Some(x), _) if x.is_zero() => {}
            (Some(x), Some(token)) => {
                if is_convex {
                    wrapped.push(token);
                }
                found.push((i, token, x));
            }
            _ => out[i].missing = true,
        }
    }
    // Newer Convex extras pay a wrapper whose `token()` is what the user receives.
    let inner: Vec<Answer> = r.read(&wrapped.iter().map(|t| Sub::new(*t, Call::new("token()"))).collect::<Vec<_>>())?;
    let inner: HashMap<Address, Address> =
        wrapped.iter().zip(&inner).filter_map(|(w, a)| Some((*w, address(a).filter(|t| !t.is_zero())?))).collect();
    let paid = |t: &Address| *inner.get(t).unwrap_or(t);
    let metas = r.tokens(found.iter().map(|f| paid(&f.1)))?;
    for (i, token, amount) in found {
        let token = paid(&token);
        match metas.get(&token) {
            Some(m) => out[i].rows.push(Holding::token(
                &m.symbol,
                Role::Reward,
                units(amount, m.decimals),
                TokenRef::new(r.chain, token),
            )),
            None => out[i].missing = true,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::testing;
    use odb_core::abi::{hex, unhex};
    use serde_json::json;

    #[test]
    fn pool_list_parsing() {
        // Trimmed from the live answer: decimals as text and as a number, native marker, no gauge.
        let json = r#"{"success":true,"data":{"poolData":[
          {"address":"0xA96A65c051bF88B4095Ee1f2451C2A9d43F53Ae2","totalSupply":"50418533495339471490",
           "name":"Curve.fi Factory USD Metapool: ETH/aETH","lpTokenAddress":"0xaA17A236F2bAdc98DDc0Cf999AbB47D47Fc0A6Cf",
           "coins":[{"address":"0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE","usdPrice":1605.5,"poolBalance":"1","decimals":18,"symbol":"ETH"},
                    {"address":"0xE95A203B1a91a908F9B9CE46459d101078c2c3cb","usdPrice":null,"poolBalance":"2","decimals":"18","symbol":"ankrETH"}],
           "usdTotal":91450.2,"isBroken":false},
          {"address":"0x0000000000000000000000000000000000000001","totalSupply":"0","name":null,"lpTokenAddress":null,
           "coins":[],"usdTotal":0}]}}"#;
        let pools = parse_pools(json.as_bytes()).unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!((pools[0].name.as_str(), pools[0].gauge), ("ETH/aETH", None));
        assert!(pools[0].coins[0].token.is_zero());
        assert_eq!((pools[0].coins[0].price, pools[0].coins[1].price), (Some(1605.5), None));
        assert!(parse_pools(b"{}").is_err());

        // The live list repeats some pools, e.g. FRAX/3CRV on Ethereum.
        let mut twice = parse_pools(json.as_bytes()).unwrap();
        twice.extend(pools);
        unique(&mut twice);
        assert_eq!(twice.len(), 1);
    }

    #[test]
    fn shares() {
        let n = |v: u64| U256::from(v);
        assert_eq!(share(n(1000), n(1), n(3)), Some(n(333)));
        assert_eq!(share(U256::MAX, n(7), n(7)), Some(U256::MAX));
        assert_eq!(share(n(1), n(0), n(0)), None);
        assert_eq!(share(n(1), n(2), n(1)), None);
    }

    /// pyUSD/crvUSD gauge holder: the shown amounts equal a simulated `remove_liquidity` by the gauge.
    #[test]
    #[ignore = "live"]
    fn live_simulated_exit() {
        let ctx = testing::ctx(&[1]);
        let user = addr("0xb4d82c9994943ef7d096de999270c90809b67bd4");
        let s = Curve.fetch(&ctx, user, None).unwrap();
        testing::print(&s);
        let (pool, gauge) = ("0x625e92624bc2d88619accc1788365a69767f6200", addr("0xf69fb60b79e463384b40dbfdfb633ab5a863c9a2"));
        let p = s.positions.iter().find(|p| p.id == format!("curve:1:{pool}")).unwrap();
        let staked = Reader::latest(&ctx, 1).read(&[Sub::new(gauge, Call::new("balanceOf(address)").address(user))]).unwrap();
        let n = |v: u64| U256::from(v);
        let call = Call::new("remove_liquidity(uint256,uint256[])").uint(uint(&staked[0]).unwrap());
        let data = hex(&call.uint(n(0x40)).uint(n(2)).uint(n(0)).uint(n(0)).0);
        let out = ctx.rpc.call(1, "eth_call", json!([{ "from": gauge, "to": pool, "data": data }, "latest"])).unwrap();
        let paid = crate::reader::array(&unhex(out.as_str().unwrap()).unwrap(), 0).unwrap();
        for (h, (raw, decimals)) in p.holdings.iter().zip(paid.into_iter().zip([6, 18])) {
            println!("{} {} / {}", h.symbol, h.amount, units(raw, decimals));
            // Swaps between the two reads move the mix a little.
            assert!((h.amount / units(raw, decimals) - 1.0).abs() < 0.02);
        }
        assert!(p.holdings.iter().any(|h| h.role == Role::Reward && h.symbol == "CRV"));
        assert!(s.claimed.contains(&TokenRef::new(1, gauge)));
    }

    #[test]
    #[ignore = "live"]
    fn live_convex() {
        for user in ["0xeccef525b3063705da5075a1ce5de1892d24c25a", "0x0bcde2b0e3795daa6b3b5fa6d3e52550bbfe101e", "0xc48556c138600d597b9cbb70d1bd46a24154663a"] {
            let s = Curve.fetch(&testing::ctx(&[1]), addr(user), None).unwrap();
            testing::print(&s);
            assert!(s.positions.iter().any(|p| p.protocol == "convex"));
            // LP tokens in the wallet are only claimed by a Curve row that counts them.
            let lp = TokenRef::new(1, addr("0x2b5a321c3cb1f33e1abecd047c2649d0b4c47eba"));
            assert!(!s.claimed.contains(&lp) || s.positions.iter().any(|p| p.protocol == "curve"));
        }
    }

    /// Convex's own vault holds most gauges, among them those of pools that the API lists twice.
    #[test]
    #[ignore = "live"]
    fn live_no_pool_twice() {
        let s = Curve.fetch(&testing::ctx(&[1]), addr("0x989AEb4d175e16225E39E87d0D97A3360524AD80"), None).unwrap();
        let ids: HashSet<&str> = s.positions.iter().map(|p| p.id.as_str()).collect();
        println!("{} positions, {} pools, {:?}", s.positions.len(), ids.len(), s.warnings);
        assert!(ids.len() > 50 && ids.len() == s.positions.len());
    }

    #[test]
    #[ignore = "live"]
    fn live_all_chains() {
        let chains: Vec<u64> = CHAINS.iter().map(|c| c.0).collect();
        let t = std::time::Instant::now();
        let s = Curve.fetch(&testing::ctx(&chains), addr(testing::VITALIK), None).unwrap();
        testing::print(&s);
        println!("{:?}", t.elapsed());
        assert_eq!(s.warnings, Vec::<String>::new());
    }
}
