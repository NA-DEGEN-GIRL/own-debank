//! Morpho through its keyless REST v0 API: Blue markets, vaults V1 and V2, and fixed-rate Midnight positions.
//! Oracle prices and token metadata come from the chain.
use crate::common::{Outcome, Part, Reader, Token, assemble, get, holding, need, parallel, uint};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256,
    abi::{Call, units},
    chains::chain_name,
    now,
    rpc::Sub,
};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write,
};

const API: &str = "https://api.morpho.org/v0";
/// The API takes up to 100 selectors per request.
const SELECTORS: usize = 100;
/// Far more than anyone opens. Burn addresses hold thousands of positions and would be read for minutes.
const MAX_PAGES: usize = 5;
/// Each borrow or supply position needs a request of its own.
const MAX_BLUE: usize = 200;

#[derive(Deserialize)]
struct Page<T> {
    data: Vec<T>,
    cursor: Option<String>,
}
#[derive(Deserialize)]
struct One<T> {
    data: T,
}

#[derive(Deserialize)]
struct BlueRow {
    chain_id: u64,
    market_id: String,
    supply_shares: String,
    borrow_shares: String,
    collateral_assets: String,
}
#[derive(Deserialize)]
struct BlueAssets {
    supply_assets: String,
    borrow_assets: String,
    collateral_assets: String,
}
#[derive(Deserialize)]
struct Market {
    chain_id: u64,
    market_id: String,
    loan_token: Address,
    /// Null for idle markets on some rows.
    collateral_token: Option<Address>,
    oracle_address: Option<Address>,
    lltv_wad: String,
}
#[derive(Deserialize)]
struct PriceRow {
    price: Option<f64>,
}
#[derive(Deserialize)]
struct VaultRow {
    chain_id: u64,
    vault_address: Address,
    assets: String,
}
#[derive(Deserialize)]
struct MidnightRow {
    chain_id: u64,
    market_id: String,
    loan_token: Address,
    maturity: u64,
    credit: String,
    debt: String,
    collaterals: Vec<MidnightCollateral>,
}
#[derive(Deserialize)]
struct MidnightCollateral {
    token: Address,
    amount: String,
}

pub struct Morpho;
impl Source for Morpho {
    fn id(&self) -> &str {
        "morpho"
    }
    fn label(&self) -> &str {
        "Morpho"
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        type Read = fn(&Ctx, Address) -> Result<Part>;
        let jobs: [(&str, &str, Read); 4] = [
            ("blue", "Morpho 마켓", read_blue),
            ("v1", "Morpho 볼트 V1", |c, a| read_vaults(c, a, "v1")),
            ("v2", "Morpho 볼트 V2", |c, a| read_vaults(c, a, "v2")),
            ("midnight", "Morpho 고정금리", read_midnight),
        ];
        let outcomes = parallel(&jobs, |(key, label, read)| Outcome {
            id: format!("morpho:{key}"),
            label: (*label).into(),
            result: read(ctx, account),
        });
        assemble(ctx, prev, outcomes)
    }
}

/// All rows of a paged list. Too many pages is an error, not a short list.
fn pages<T: DeserializeOwned>(ctx: &Ctx, path: &str) -> Result<Vec<T>> {
    let mut out = Vec::new();
    let mut url = format!("{API}{path}");
    for _ in 0..MAX_PAGES {
        let page: Page<T> = get(ctx, &url)?;
        out.extend(page.data);
        let Some(cursor) = page.cursor else { return Ok(out) };
        url = format!("{API}{path}&cursor={}", percent_encode(&cursor));
    }
    Err(Error::other("api.morpho.org 목록이 너무 깁니다"))
}
fn percent_encode(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

fn position(id: String, chain: u64, kind: Kind, title: String, holdings: Vec<Holding>) -> Position {
    Position {
        id,
        protocol: "morpho".into(),
        protocol_name: "Morpho".into(),
        chain: Some(chain),
        kind,
        title,
        holdings,
        perps: Vec::new(),
        health_factor: None,
        note: String::new(),
        url: "https://app.morpho.org/".into(),
        as_of: now(),
    }
}

fn group<T>(rows: Vec<T>, chain: impl Fn(&T) -> u64) -> Vec<(u64, Vec<T>)> {
    let mut map: BTreeMap<u64, Vec<T>> = BTreeMap::new();
    for r in rows {
        map.entry(chain(&r)).or_default().push(r);
    }
    map.into_iter().collect()
}
/// Runs `read` per chain; a failing chain leaves only `morpho:{key}:{chain}` unread.
fn per_chain<T: Sync>(
    ctx: &Ctx, key: &str, chains: &[(u64, Vec<T>)], read: impl Fn(&Reader, &[T], &mut Part) -> Result<()> + Sync,
) -> Part {
    let parts = parallel(chains, |(chain, rows)| {
        let mut part = Part::default();
        match Reader::latest(ctx, *chain).and_then(|r| read(&r, rows, &mut part)) {
            Ok(()) => part,
            Err(e) => {
                let mut failed = Part::default();
                failed.unread(format!("morpho:{key}:{chain}"), &format!("Morpho {}", chain_name(*chain)), &e);
                failed
            }
        }
    });
    let mut all = Part::default();
    for p in parts {
        all.positions.extend(p.positions);
        all.claimed.extend(p.claimed);
        all.unread.extend(p.unread);
    }
    all
}
fn known(tokens: &HashMap<Address, Token>, a: Address) -> Result<&Token> {
    tokens.get(&a).ok_or_else(|| Error::other(format!("토큰 {} 정보를 읽지 못했습니다", a.short())))
}

// ---- Blue markets ----

struct Blue {
    selector: String,
    market: Option<Market>,
    /// In Morpho's registry. Only then is its oracle good enough for a fallback price; None if unknown.
    listed: Option<bool>,
    assets: Result<BlueAssets>,
}

fn read_blue(ctx: &Ctx, user: Address) -> Result<Part> {
    let mut rows: Vec<BlueRow> = pages(ctx, &format!("/blue/users/{user}/positions?active_only=true&limit=100"))?;
    rows.retain(|r| ctx.chains.contains(&r.chain_id));
    if rows.is_empty() {
        return Ok(Part::default());
    }
    if rows.len() > MAX_BLUE {
        return Err(Error::other("포지션이 너무 많아 읽지 않습니다"));
    }
    let selectors: Vec<String> = rows.iter().map(|r| format!("{}:{}", r.chain_id, r.market_id)).collect();
    let markets = |filter: &str| -> Result<Vec<Market>> {
        let lists = selectors.chunks(SELECTORS).map(|s| {
            pages(ctx, &format!("/blue/markets?limit=100{filter}&market_selectors={}", s.join(",")))
        });
        Ok(lists.collect::<Result<Vec<_>>>()?.into_iter().flatten().collect())
    };
    let selector = |m: &Market| format!("{}:{}", m.chain_id, m.market_id);
    let mut by_id: HashMap<String, Market> = markets("")?.into_iter().map(|m| (selector(&m), m)).collect();
    let listed: Option<HashSet<String>> = markets("&listed=true").ok().map(|l| l.iter().map(selector).collect());
    let assets = parallel(&rows, |r| blue_assets(ctx, r, user));
    let rows: Vec<(u64, Blue)> = rows
        .iter()
        .zip(selectors)
        .zip(assets)
        .map(|((r, selector), assets)| {
            let blue = Blue {
                market: by_id.remove(&selector),
                listed: listed.as_ref().map(|l| l.contains(&selector)),
                selector,
                assets,
            };
            (r.chain_id, blue)
        })
        .collect();
    Ok(per_chain(ctx, "blue", &group(rows, |r| r.0), |r, rows, part| blue_chain(ctx, r, rows, part)))
}

/// The list has shares only; the position route adds interest up to now.
fn blue_assets(ctx: &Ctx, r: &BlueRow, user: Address) -> Result<BlueAssets> {
    if uint(&r.supply_shares)?.is_zero() && uint(&r.borrow_shares)?.is_zero() {
        let zero = || String::from("0");
        return Ok(BlueAssets {
            supply_assets: zero(), borrow_assets: zero(), collateral_assets: r.collateral_assets.clone(),
        });
    }
    let url = format!("{API}/blue/markets/{}:{}/users/{user}/position", r.chain_id, r.market_id);
    Ok(get::<One<BlueAssets>>(ctx, &url)?.data)
}

fn blue_chain(ctx: &Ctx, r: &Reader, rows: &[(u64, Blue)], part: &mut Part) -> Result<()> {
    let markets: Vec<&Market> = rows.iter().filter_map(|(_, b)| b.market.as_ref()).collect();
    let tokens = r.tokens(markets.iter().flat_map(|m| [Some(m.loan_token), m.collateral_token]).flatten())?;
    let oracles: Vec<Address> = markets.iter().filter_map(|m| m.oracle_address).filter(|a| !a.is_zero()).collect();
    let calls: Vec<Sub> = oracles.iter().map(|a| Sub::new(*a, Call::new("price()"))).collect();
    let prices: HashMap<Address, f64> = oracles
        .iter()
        .zip(r.read(&calls)?)
        .filter_map(|(a, d)| Some((*a, units(need(&d).ok()?.uint(0).ok()?, 36))))
        .collect();
    let mut loans: Vec<Address> =
        rows.iter().filter(|(_, b)| b.listed == Some(true)).filter_map(|(_, b)| Some(b.market.as_ref()?.loan_token)).collect();
    loans.sort_unstable();
    loans.dedup();
    let loan_usd: HashMap<Address, f64> = parallel(&loans, |a| {
        let row = get::<One<PriceRow>>(ctx, &format!("{API}/tokens/{}:{a}/price", r.chain)).ok()?;
        Some((*a, row.data.price?))
    })
    .into_iter()
    .flatten()
    .collect();
    for (_, b) in rows {
        let id = format!("morpho:blue:{}", b.selector);
        let read = || {
            let m = b.market.as_ref().ok_or_else(|| Error::other("마켓 정보를 찾지 못했습니다"))?;
            let oracle = m.oracle_address.and_then(|a| prices.get(&a)).copied();
            let usd = loan_usd.get(&m.loan_token).copied().filter(|_| b.listed == Some(true));
            blue_position(id.clone(), m, b.assets.as_ref().map_err(Error::clone)?, &tokens, oracle, usd)
        };
        match read() {
            Ok(mut p) => {
                if b.listed == Some(false) {
                    p.note = "미등록 마켓".into();
                }
                part.positions.push(p);
            }
            Err(e) => part.unread(id, &format!("Morpho {}", chain_name(r.chain)), &e),
        }
    }
    Ok(())
}

/// `oracle`: raw loan units per raw collateral unit. `loan_usd`: only for listed markets.
fn blue_position(
    id: String, m: &Market, a: &BlueAssets, tokens: &HashMap<Address, Token>, oracle: Option<f64>, loan_usd: Option<f64>,
) -> Result<Position> {
    let chain = m.chain_id;
    let loan = known(tokens, m.loan_token)?;
    let (supplied, borrowed, pledged) =
        (uint(&a.supply_assets)?, uint(&a.borrow_assets)?, uint(&a.collateral_assets)?);
    let mut holdings = Vec::new();
    if !supplied.is_zero() {
        holdings.push(loan.holding(chain, Role::Asset, supplied, loan_usd).note("공급"));
    }
    let mut title = loan.symbol.clone();
    if let Some(address) = m.collateral_token.filter(|c| !c.is_zero()) {
        // Without a pledge an unreadable collateral token does not matter.
        match known(tokens, address) {
            Ok(c) => {
                title = format!("{} / {}", c.symbol, loan.symbol);
                if !pledged.is_zero() {
                    let usd = oracle.zip(loan_usd);
                    let price = usd.map(|(o, u)| o * u * 10f64.powi(c.decimals as i32 - loan.decimals as i32));
                    holdings.push(c.holding(chain, Role::Asset, pledged, price).note("담보"));
                }
            }
            Err(e) if !pledged.is_zero() => return Err(e),
            Err(_) => {}
        }
    }
    let mut health = None;
    if !borrowed.is_zero() {
        holdings.push(loan.holding(chain, Role::Debt, borrowed, loan_usd));
        let lltv = units(uint(&m.lltv_wad)?, 18);
        health = oracle.map(|o| f64::from(pledged) * o * lltv / f64::from(borrowed));
    }
    Ok(Position { health_factor: health, ..position(id, chain, Kind::Lending, title, holdings) })
}

// ---- Vaults ----

fn read_vaults(ctx: &Ctx, user: Address, version: &str) -> Result<Part> {
    let mut rows: Vec<VaultRow> =
        pages(ctx, &format!("/vaults-{version}/users/{user}/positions?active_only=true&limit=100"))?;
    rows.retain(|r| ctx.chains.contains(&r.chain_id));
    Ok(per_chain(ctx, version, &group(rows, |r| r.chain_id), |r, rows, part| {
        // From the chain: the API's vault list leaves out some vaults that its position list has.
        let calls: Vec<Sub> =
            rows.iter().flat_map(|v| ["asset()", "name()"].map(|f| Sub::new(v.vault_address, Call::new(f)))).collect();
        let info = r.read(&calls)?;
        let asset = |d: &[Option<Vec<u8>>]| need(&d[0])?.address(0);
        let tokens = r.tokens(info.as_chunks::<2>().0.iter().filter_map(|d| asset(d).ok()))?;
        for (row, d) in rows.iter().zip(info.as_chunks::<2>().0.iter()) {
            let id = format!("morpho:{version}:{}:{}", r.chain, row.vault_address);
            let read = || {
                let name = need(&d[1]).and_then(|d| d.string(0)).unwrap_or_else(|_| row.vault_address.short());
                let title = name.chars().filter(|c| !c.is_control()).take(60).collect();
                let asset = known(&tokens, asset(d)?)?;
                let holdings = vec![asset.holding(r.chain, Role::Asset, uint(&row.assets)?, None)];
                Ok::<_, Error>(position(id.clone(), r.chain, Kind::Vault, title, holdings))
            };
            match read() {
                Ok(p) => {
                    part.positions.push(p);
                    part.claimed.push(r.token_ref(row.vault_address));
                }
                Err(e) => part.unread(id, &format!("Morpho {}", chain_name(r.chain)), &e),
            }
        }
        Ok(())
    }))
}

// ---- Midnight (fixed rate) ----

fn read_midnight(ctx: &Ctx, user: Address) -> Result<Part> {
    let mut rows: Vec<MidnightRow> = pages(ctx, &format!("/midnight/users/{user}/positions?limit=100"))?;
    rows.retain(|r| ctx.chains.contains(&r.chain_id));
    Ok(per_chain(ctx, "midnight", &group(rows, |r| r.chain_id), |r, rows, part| {
        let tokens = r.tokens(
            rows.iter().flat_map(|m| m.collaterals.iter().map(|c| c.token).chain([m.loan_token])),
        )?;
        for m in rows {
            let id = format!("morpho:midnight:{}:{}", r.chain, m.market_id);
            match midnight_position(id.clone(), m, &tokens) {
                Ok(p) => part.positions.push(p),
                Err(e) => part.unread(id, &format!("Morpho {}", chain_name(r.chain)), &e),
            }
        }
        Ok(())
    }))
}
/// Credit and debt are face values: what is paid at maturity.
fn midnight_position(id: String, m: &MidnightRow, tokens: &HashMap<Address, Token>) -> Result<Position> {
    let loan = known(tokens, m.loan_token)?;
    let mut holdings = Vec::new();
    let mut push = |t: &Token, role, raw: U256, note: &str| {
        if !raw.is_zero() {
            let row = holding(&t.symbol, role, units(raw, t.decimals), TokenRef::new(m.chain_id, t.address), None);
            holdings.push(row.note(note));
        }
    };
    push(loan, Role::Asset, uint(&m.credit)?, "만기 수령액");
    for c in &m.collaterals {
        push(known(tokens, c.token)?, Role::Asset, uint(&c.amount)?, "담보");
    }
    push(loan, Role::Debt, uint(&m.debt)?, "만기 상환액");
    let title = format!("{} 고정금리", loan.symbol);
    Ok(Position { note: format!("만기 {}", date(m.maturity)), ..position(id, m.chain_id, Kind::Lending, title, holdings) })
}
/// Unix seconds to `YYYY-MM-DD` (UTC), by Howard Hinnant's civil-from-days.
fn date(t: u64) -> String {
    let z = t / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year}-{month:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{amount, near, net, show};
    use odb_core::{addr, chains::CHAINS};

    fn tokens(list: &[(&str, &str, u8)]) -> HashMap<Address, Token> {
        list.iter()
            .map(|(a, s, d)| (addr(a), Token { address: addr(a), symbol: (*s).into(), decimals: *d }))
            .collect()
    }
    const PST: &str = "0x22aE3D9a738471f405169Af055d31c687087d4c7";
    const USDC: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";

    /// Real answers for 0x9F0DCa77... in the PST/USDC market; the oracle value is from the report.
    #[test]
    fn blue_fixture() {
        let m: Page<Market> = serde_json::from_str(r#"{"data":[{"chain_id":1,"market_id":"0x002278ea242ec722813b4fe3c8eeaa07dbc331c731cc0b4248a1bf0771f933ea","loan_token":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","collateral_token":"0x22aE3D9a738471f405169Af055d31c687087d4c7","oracle_address":"0xa5657B406Fc4282039861C6fcA64452aeFEC8ac0","irm_address":"0x870aC11D48B15DB9a138Cf899d20F13F79Ba00BC","lltv_wad":"860000000000000000","creation_block_number":"25201768","creation_timestamp":1780066679}],"cursor":null}"#).unwrap();
        let a: One<BlueAssets> = serde_json::from_str(r#"{"data":{"chain_id":1,"supply_shares":"0","borrow_shares":"10115665344122842534","supply_assets":"0","borrow_assets":"10503398652821","collateral_assets":"11216189482832"}}"#).unwrap();
        let oracle = 12_978_095.82 / 11_216_189.482832;
        let t = tokens(&[(PST, "PST", 6), (USDC, "USDC", 6)]);
        let p = blue_position("x".into(), &m.data[0], &a.data, &t, Some(oracle), Some(1.0)).unwrap();
        near(p.health_factor.unwrap(), 1.0626, 1e-3);
        near(net(&p), 12_978_095.82 - 10_503_398.652821, 1e-9);
        assert_eq!(p.title, "PST / USDC");
        let p = blue_position("x".into(), &m.data[0], &a.data, &t, None, None).unwrap();
        assert!(p.health_factor.is_none() && p.holdings.iter().all(|h| h.price_usd.is_none()));
        assert!(blue_position("x".into(), &m.data[0], &a.data, &tokens(&[(USDC, "USDC", 6)]), None, None).is_err());
    }
    #[test]
    fn midnight_fixture() {
        let m: MidnightRow = serde_json::from_str(r#"{"chain_id":1,"market_id":"0xbd","loan_token":"0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2","maturity":1798210800,"type":"lend","credit":"201285377522002519901","pending_fee":"0","debt":"0","collaterals":[]}"#).unwrap();
        let p = midnight_position("x".into(), &m, &tokens(&[("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2", "WETH", 18)])).unwrap();
        near(amount(&p, Role::Asset, "WETH"), 201.2853775220025, 1e-12);
        assert_eq!((p.holdings.len(), p.note.as_str()), (1, "만기 2026-12-25"));
    }
    #[test]
    fn dates_and_cursors() {
        assert_eq!([0, 951_782_400, 1_735_603_200].map(date), ["1970-01-01", "2000-02-29", "2024-12-31"]);
        assert_eq!(percent_encode("aZ9-_+/="), "aZ9-_%2B%2F%3D");
    }

    #[test]
    #[ignore = "live"]
    fn live() {
        let all: Vec<u64> = CHAINS.iter().map(|c| c.id).collect();
        for user in [
            "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045",
            "0x9F0DCa77E93A980750A6d1102C54D4713d7Df952",
            "0x334F5d28a71432f8fc21C7B2B6F5dBbcD8B32A7b",
            "0x2Bf5d9a2326Ad3C5Ef8208F91Af79C3ca1F0F67c",
            "0x93f96d0775E3d915228Bab5e91f5EF09262847AA",
        ] {
            let s = show(&Morpho, &all, user);
            assert_eq!(s.warnings, Vec::<String>::new());
            assert!(!s.positions.is_empty());
        }
    }
}
