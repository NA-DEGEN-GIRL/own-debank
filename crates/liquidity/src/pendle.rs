//! Pendle LP, PT, YT and SY tokens. The market list comes from Pendle's API once a day. Balances and claimable
//! amounts are read from the chain, because the API's own account view is hours old.
use crate::{
    clmm,
    reader::{Answer, Part, Reader, address, array, by_chain, clean, filtered, uint},
};
use odb_core::{
    Address, Ctx, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256,
    abi::{Call, units},
    rpc::Sub,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const DAY: u64 = 86_400;
static CHAINS: [u64; 12] = [1, 42161, 8453, 999, 56, 9745, 146, 143, 4663, 80094, 5000, 10];

#[derive(Serialize, Deserialize)]
struct Market {
    chain: u64,
    address: Address,
    pt: Address,
    yt: Address,
    sy: Address,
    name: String,
    /// `2027-05-20`
    expiry: String,
}

mod api {
    use super::{Address, filtered, keep};
    use serde::{Deserialize, Deserializer};
    use std::collections::HashMap;

    #[derive(Deserialize)]
    pub struct Markets {
        #[serde(deserialize_with = "markets")]
        pub markets: Vec<super::Market>,
    }
    fn markets<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<super::Market>, D::Error> {
        filtered(d, keep)
    }
    /// `pt`, `yt` and `sy` look like `1-0xabc...`.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Market {
        pub chain_id: u64,
        pub address: Address,
        pub name: String,
        pub expiry: String,
        pub pt: String,
        pub yt: String,
        pub sy: String,
    }
    #[derive(Deserialize)]
    pub struct Prices {
        pub prices: HashMap<String, f64>,
    }
}

fn parse_markets(json: &[u8]) -> Result<Vec<Market>> {
    Ok(serde_json::from_slice::<api::Markets>(json)?.markets)
}
fn keep(m: api::Market) -> Option<Market> {
    let token = |id: &str| id.split_once('-').and_then(|t| t.1.parse().ok());
    Some(Market {
        chain: m.chain_id,
        address: m.address,
        pt: token(&m.pt)?,
        yt: token(&m.yt)?,
        sy: token(&m.sy)?,
        name: clean(&m.name),
        expiry: m.expiry.chars().take(10).collect(),
    })
}

fn market_list(ctx: &Ctx) -> Result<Vec<Market>> {
    ctx.cache.get_or("pendle-markets", DAY, || {
        parse_markets(&ctx.http.get("https://api-v2.pendle.finance/core/v1/markets/all", &[])?)
    })
}

/// Fallback prices for tokens the price service may not list. Pendle writes 0 for "unknown".
/// Also returns the tokens it could not ask about.
fn fallback_prices(ctx: &Ctx, tokens: &[TokenRef]) -> (HashMap<TokenRef, f64>, HashSet<TokenRef>) {
    let id = |t: &TokenRef| format!("{}-{}", t.chain, t.address);
    let (mut out, mut failed) = (HashMap::new(), HashSet::new());
    // The API takes at most 20 ids.
    for part in tokens.chunks(20) {
        let ids: Vec<String> = part.iter().map(id).collect();
        let url = format!("https://api-v2.pendle.finance/core/v1/prices/assets?ids={}", ids.join(","));
        let reply = ctx.http.get(&url, &[]).and_then(|b| Ok(serde_json::from_slice::<api::Prices>(&b)?));
        match reply {
            Ok(r) => out.extend(part.iter().filter_map(|t| Some((*t, r.prices.get(&id(t)).copied().filter(|p| *p > 0.0)?)))),
            Err(_) => failed.extend(part),
        }
    }
    (out, failed)
}

/// Rows whose price could not be asked for keep the last one, and with it the age of the old position.
fn keep_old_prices(p: &mut Position, old: Option<&Position>, failed: &HashSet<TokenRef>) {
    for h in p.holdings.iter_mut().filter(|h| h.price_usd.is_none() && h.token.is_some_and(|t| failed.contains(&t))) {
        let Some(old) = old else { return };
        h.price_usd = old.holdings.iter().find(|o| o.token == h.token).and_then(|o| o.price_usd);
        if h.price_usd.is_some() {
            p.as_of = p.as_of.min(old.as_of);
        }
    }
}

pub struct Pendle;
impl Source for Pendle {
    fn id(&self) -> &str {
        "pendle"
    }
    fn label(&self) -> &str {
        "Pendle"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        CHAINS.iter().any(|c| ctx.chains.contains(c))
    }
    fn min_interval(&self) -> u64 {
        120
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let markets = market_list(ctx)?;
        by_chain(ctx, prev, &CHAINS, |chain| {
            let here: Vec<&Market> = markets.iter().filter(|m| m.chain == chain).collect();
            if here.is_empty() { Ok(Part::default()) } else { read_chain(ctx, chain, &here, account, prev) }
        })
    }
}

/// Tokens the user holds of one market. PT, YT and SY shared by several markets belong to the first one.
struct Held<'a> {
    market: &'a Market,
    lp: U256,
    pt: U256,
    yt: U256,
    sy: U256,
}

fn read_chain(ctx: &Ctx, chain: u64, markets: &[&Market], user: Address, prev: Option<&Snapshot>) -> Result<Part> {
    let mut part = Part::default();
    let r = Reader::pinned(ctx, chain)?;
    let id = |m: &Market| format!("pendle:{chain}:{}", m.address);
    let mut seen = HashSet::new();
    let tokens: Vec<[Option<Address>; 4]> =
        markets.iter().map(|m| [m.address, m.pt, m.yt, m.sy].map(|t| seen.insert(t).then_some(t))).collect();
    let calls: Vec<Sub> = tokens
        .iter()
        .flatten()
        .flatten()
        .map(|t| Sub::new(*t, Call::new("balanceOf(address)").address(user)))
        .collect();
    let mut answers = r.read(&calls)?.into_iter();
    let mut held = Vec::new();
    for (market, tokens) in markets.iter().zip(&tokens) {
        // Take all four answers before looking at any of them, to stay in step.
        let b = tokens.map(|t| if t.is_some() { answers.next().as_ref().and_then(uint) } else { Some(U256::ZERO) });
        match b {
            [Some(lp), Some(pt), Some(yt), Some(sy)] => {
                if !(lp | pt | yt | sy).is_zero() {
                    held.push(Held { market, lp, pt, yt, sy });
                }
            }
            _ => part.lose(id(market), format!("{} 잔액 읽기 실패", market.name)),
        }
    }
    if held.is_empty() {
        return Ok(part);
    }

    // Claims are simulated: `eth_call` runs them and forgets the result.
    const CALLS: usize = 6;
    let calls: Vec<Sub> = held
        .iter()
        .flat_map(|h| {
            let m = h.market;
            [
                Sub::new(m.address, Call::new("redeemRewards(address)").address(user)),
                Sub::new(m.address, Call::new("getRewardTokens()")),
                Sub::new(
                    m.yt,
                    Call::new("redeemDueInterestAndRewards(address,bool,bool)")
                        .address(user)
                        .uint(U256::from(1))
                        .uint(U256::from(1)),
                ),
                Sub::new(m.yt, Call::new("getRewardTokens()")),
                Sub::new(m.sy, Call::new("yieldToken()")),
                Sub::new(m.address, Call::new("isExpired()")),
            ]
        })
        .collect();
    let answers = r.read(&calls)?;
    let claims: Vec<Option<Claim>> = held.iter().zip(answers.as_chunks::<CALLS>().0).map(|(h, a)| Claim::decode(h, a)).collect();

    // SY has no market price of its own: show the yield token it redeems for.
    let calls: Vec<Sub> = held
        .iter()
        .zip(&claims)
        .zip(answers.as_chunks::<CALLS>().0)
        .flat_map(|((h, claim), a)| {
            let out = address(&a[4]).unwrap_or_default();
            let interest = claim.as_ref().map_or(U256::ZERO, |c| c.interest);
            [h.sy, interest]
                .map(|sy| Sub::new(h.market.sy, Call::new("previewRedeem(address,uint256)").address(out).uint(sy)))
        })
        .collect();
    let redeemed = r.read(&calls)?;

    let mut wanted: HashSet<Address> = HashSet::new();
    for ((h, claim), a) in held.iter().zip(&claims).zip(answers.as_chunks::<CALLS>().0) {
        wanted.extend([h.market.address, h.market.pt, h.market.yt, h.market.sy]);
        wanted.extend(address(&a[4]));
        wanted.extend(claim.iter().flat_map(|c| &c.rewards).map(|x| x.0));
    }
    let metas = r.tokens(wanted)?;
    let own: Vec<TokenRef> = held
        .iter()
        .flat_map(|h| [(h.market.address, h.lp), (h.market.pt, h.pt), (h.market.yt, h.yt), (h.market.sy, h.sy)])
        .filter(|t| !t.1.is_zero())
        .map(|t| TokenRef::new(chain, t.0))
        .collect();
    let (prices, unpriced) = fallback_prices(ctx, &own);
    if !unpriced.is_empty() {
        part.warnings.push("Pendle 가격을 읽지 못해 이전 가격을 씁니다".into());
    }
    part.claimed.extend(own);

    for (i, (h, claim)) in held.iter().zip(claims).enumerate() {
        let a = &answers[i * CALLS..][..CALLS];
        let row = |token: Address, role, raw: U256, note: &str| {
            let m = metas.get(&token)?;
            let t = TokenRef::new(chain, token);
            let mut h = Holding::token(&m.symbol, role, units(raw, m.decimals), t).note(note);
            h.price_usd = prices.get(&t).copied();
            Some(h)
        };
        // SY as its yield token; as itself when it cannot tell.
        let sy_row = |k: usize, role, raw: U256, note: &str| match (address(&a[4]), uint(&redeemed[2 * i + k])) {
            (Some(token), Some(out)) => row(token, role, out, note),
            _ => row(h.market.sy, role, raw, note),
        };
        let expired = uint(&a[5]).is_some_and(|x| !x.is_zero());
        // An expired YT is worth nothing beyond what it already earned.
        let yt = if expired { U256::ZERO } else { h.yt };
        let mut rows = Vec::new();
        for (token, raw, note) in [(h.market.address, h.lp, "LP"), (h.market.pt, h.pt, "PT"), (h.market.yt, yt, "YT")] {
            if !raw.is_zero() {
                rows.push(row(token, Role::Asset, raw, note));
            }
        }
        if !h.sy.is_zero() {
            rows.push(sy_row(0, Role::Asset, h.sy, "SY"));
        }
        let missing = claim.is_none();
        if let Some(claim) = claim {
            if !claim.interest.is_zero() {
                rows.push(sy_row(1, Role::Reward, claim.interest, "YT 이자"));
            }
            rows.extend(claim.rewards.iter().map(|(t, x)| row(*t, Role::Reward, *x, "보상")));
        }
        let Some(holdings) = rows.into_iter().collect::<Option<Vec<_>>>() else {
            part.lose(id(h.market), format!("{} 토큰 정보 읽기 실패", h.market.name));
            continue;
        };
        if clmm::is_dust(&holdings) {
            continue;
        }
        let mut p = Position {
            id: id(h.market),
            protocol: "pendle".into(),
            protocol_name: "Pendle".into(),
            chain: Some(chain),
            kind: Kind::Liquidity,
            title: h.market.name.clone(),
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: format!("만기 {}{}", h.market.expiry, if expired { " (지남)" } else { "" }),
            url: "https://app.pendle.finance/trade/dashboard/overview/positions".into(),
            as_of: r.as_of,
        };
        let old = prev.and_then(|s| s.positions.iter().find(|o| o.id == p.id));
        keep_old_prices(&mut p, old, &unpriced);
        if missing {
            part.warnings.push(format!("{} 보상을 읽지 못했습니다", p.title));
            part.incomplete.push(p);
        } else {
            part.positions.push(p);
        }
    }
    Ok(part)
}

struct Claim {
    /// In SY.
    interest: U256,
    rewards: Vec<(Address, U256)>,
}
impl Claim {
    /// None when a claim that applies to the user could not be simulated.
    fn decode(h: &Held, a: &[Answer]) -> Option<Self> {
        let mut claim = Self { interest: U256::ZERO, rewards: Vec::new() };
        let mut add = |tokens: &Answer, amounts: Vec<U256>| {
            let tokens = array(tokens.as_ref()?, 0)?;
            if tokens.len() != amounts.len() {
                return None;
            }
            for (t, x) in tokens.into_iter().zip(amounts).filter(|r| !r.1.is_zero()) {
                let t = Address(t.to_be_bytes::<32>()[12..].try_into().ok()?);
                match claim.rewards.iter_mut().find(|r| r.0 == t) {
                    Some(r) => r.1 = r.1.saturating_add(x),
                    None => claim.rewards.push((t, x)),
                }
            }
            Some(())
        };
        if !h.lp.is_zero() {
            add(&a[1], array(a[0].as_ref()?, 0)?)?;
        }
        if !h.yt.is_zero() {
            add(&a[3], array(a[2].as_ref()?, 1)?)?;
            claim.interest = uint(&a[2])?;
        }
        Some(claim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::testing;
    use odb_core::addr;

    #[test]
    fn market_list_parsing() {
        let json = r#"{"markets":[
          {"name":"USDe","address":"0x00b0d4645233b74fd84f39ea3df52bd0202a1448","expiry":"2027-05-31T00:00:00.000Z",
           "pt":"1-0x2757eea99c54dcb9e319ae00f08fe841e4574450","yt":"1-0x0f0815baeaa76a147b957fe061d76b49e93c065c",
           "sy":"1-0xa57854210b569aabf55f8f99ad16705053e563b8","chainId":1,"isNew":false}]}"#;
        let m = parse_markets(json.as_bytes()).unwrap();
        assert_eq!((m[0].chain, m[0].name.as_str(), m[0].expiry.as_str()), (1, "USDe", "2027-05-31"));
        assert_eq!(m[0].pt, addr("0x2757eea99c54dcb9e319ae00f08fe841e4574450"));
    }

    #[test]
    fn claims() {
        let market = Market {
            chain: 1,
            address: Address::ZERO,
            pt: Address::ZERO,
            yt: Address::ZERO,
            sy: Address::ZERO,
            name: String::new(),
            expiry: String::new(),
        };
        let n = |v: u64| U256::from(v);
        let held = |lp, yt| Held { market: &market, lp: n(lp), pt: n(0), yt: n(yt), sy: n(0) };
        let words = |w: &[u64]| -> Answer { Some(w.iter().flat_map(|w| n(*w).to_be_bytes::<32>()).collect()) };
        let token = Address(n(0xaa).to_be_bytes::<32>()[12..].try_into().unwrap());
        let a = [
            words(&[0x20, 1, 5]),
            words(&[0x20, 1, 0xaa]),
            words(&[7, 0x40, 1, 6]),
            words(&[0x20, 1, 0xaa]),
        ];
        // The same token from LP and YT becomes one row.
        let c = Claim::decode(&held(1, 1), &a).unwrap();
        assert_eq!((c.interest, c.rewards), (n(7), vec![(token, n(11))]));
        // A failed claim is unknown, unless it does not concern the user.
        let failed = [None, None, a[2].clone(), a[3].clone()];
        assert!(Claim::decode(&held(1, 1), &failed).is_none());
        assert!(Claim::decode(&held(0, 1), &failed).is_some());
    }

    #[test]
    fn unread_prices_stay_with_their_age() {
        let t = |b| TokenRef::new(1, Address([b; 20]));
        let position = |as_of, prices: [Option<f64>; 2]| Position {
            id: "pendle:1:x".into(),
            protocol: "pendle".into(),
            protocol_name: "Pendle".into(),
            chain: Some(1),
            kind: Kind::Liquidity,
            title: String::new(),
            holdings: [1, 2].map(|b| Holding { price_usd: prices[b as usize - 1], ..Holding::token("T", Role::Asset, 1.0, t(b)) }).into(),
            perps: vec![],
            health_factor: None,
            note: String::new(),
            url: String::new(),
            as_of,
        };
        let old = position(10, [Some(2.0), Some(3.0)]);
        // Only the first token's request failed; the second is unknown to Pendle now.
        let mut p = position(20, [None, None]);
        keep_old_prices(&mut p, Some(&old), &HashSet::from([t(1)]));
        assert_eq!((p.holdings[0].price_usd, p.holdings[1].price_usd, p.as_of), (Some(2.0), None, 10));
        let mut p = position(20, [None, None]);
        keep_old_prices(&mut p, Some(&old), &HashSet::new());
        assert_eq!((p.holdings[0].price_usd, p.as_of), (None, 20));
    }

    /// Balances against Pendle's own account view, which is a few hours old.
    #[test]
    #[ignore = "live"]
    fn live_matches_dashboard() {
        let ctx = testing::ctx(&CHAINS);
        let user = "0xd555b8e06c36c32001f1b7a7de871469c214cf0b";
        let t = std::time::Instant::now();
        let s = Pendle.fetch(&ctx, addr(user), None).unwrap();
        testing::print(&s);
        println!("{:?}", t.elapsed());
        let url = format!("https://api-v2.pendle.finance/core/v1/dashboard/positions/database/{user}");
        let v: serde_json::Value = serde_json::from_slice(&ctx.http.get(&url, &[]).unwrap()).unwrap();
        for p in v["positions"][0]["openPositions"].as_array().unwrap() {
            let id = format!("pendle:{}", p["marketId"].as_str().unwrap().replace('-', ":"));
            let ours = s.positions.iter().find(|x| x.id == id).unwrap();
            for part in ["lp", "pt", "yt"] {
                let theirs: f64 = p[part]["balance"].as_str().unwrap().parse::<f64>().unwrap() / 1e18;
                let row = ours.holdings.iter().find(|h| h.note == part.to_uppercase());
                assert!((row.map_or(0.0, |h| h.amount) - theirs).abs() <= theirs * 1e-9, "{id} {part}");
                let value = row.map_or(0.0, |h| h.amount * h.price_usd.unwrap());
                println!("{id} {part} ${value} / ${}", p[part]["valuation"]);
            }
        }
    }

    /// YT interest and plain SY, both shown as the yield token.
    #[test]
    #[ignore = "live"]
    fn live_interest_and_sy() {
        for (user, note) in [("0x0a031d88732b13e855964bc11cf2f3747314ffdc", "YT 이자"), ("0x8270400d528c34e1596ef367eedec99080a1b592", "SY")] {
            let s = Pendle.fetch(&testing::ctx(&[1]), addr(user), None).unwrap();
            testing::print(&s);
            let rows: Vec<_> = s.positions.iter().flat_map(|p| &p.holdings).filter(|h| h.note == note).collect();
            assert!(rows.iter().any(|h| h.amount > 0.0 && !h.symbol.starts_with("SY")));
        }
    }

    #[test]
    #[ignore = "live"]
    fn live_empty_wallet() {
        let s = Pendle.fetch(&testing::ctx(&CHAINS), addr(testing::VITALIK), None).unwrap();
        testing::print(&s);
        assert_eq!(s.warnings, Vec::<String>::new());
    }
}
