//! Euler v2 through its keyless REST API, which also resolves the up to 256 sub-accounts of an owner.
use crate::common::{Outcome, Part, assemble, enabled, get, holding, parallel_on, uint};
use odb_core::{
    Address, Ctx, Error, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256,
    abi::units,
    chains::chain_name,
    now,
};
use serde::Deserialize;
use std::collections::BTreeMap;

const CHAINS: &[u64] = &[1, 42161, 8453, 143, 999, 56, 130, 9745, 43114, 59144];

#[derive(Deserialize)]
struct Response {
    data: Data,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
    portfolio: Portfolio,
    #[serde(default)]
    errors: Vec<Problem>,
    freshness: Freshness,
}
/// `info` tells about fallbacks that did work.
#[derive(Deserialize)]
struct Problem {
    #[serde(default)]
    severity: String,
    #[serde(default)]
    locations: Vec<Location>,
}
#[derive(Deserialize)]
struct Location {
    /// The field that could not be filled, e.g. `$.vault.marketPriceUsd`.
    #[serde(default)]
    path: String,
}
impl Problem {
    /// Old markets with a dead oracle report missing prices for ever; the rows themselves are complete.
    fn only_prices(&self) -> bool {
        let price = |l: &Location| l.path.rsplit('.').next().is_some_and(|f| f.to_ascii_lowercase().contains("price"));
        !self.locations.is_empty() && self.locations.iter().all(price)
    }
}
#[derive(Deserialize)]
struct Portfolio {
    positions: Vec<Row>,
    borrows: Vec<Borrow>,
    totals: Totals,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    supplied_value_usd: Option<f64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Freshness {
    latest_snapshot_timestamp: Option<u64>,
    oldest_age_seconds: Option<u64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Borrow {
    sub_account: Address,
    health_factor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    account: Address,
    vault_address: Address,
    vault: Vault,
    assets: String,
    borrowed: String,
    #[serde(default)]
    is_collateral: bool,
    market_price_usd: Option<f64>,
    snapshot: Option<RowSnapshot>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowSnapshot {
    age_seconds: Option<u64>,
}
#[derive(Deserialize)]
struct Vault {
    asset: Asset,
}
#[derive(Deserialize)]
struct Asset {
    address: Address,
    symbol: String,
    decimals: u8,
}

pub struct Euler;
impl Source for Euler {
    fn id(&self) -> &str {
        "euler"
    }
    fn label(&self) -> &str {
        "Euler"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !enabled(ctx, CHAINS).is_empty()
    }
    fn min_interval(&self) -> u64 {
        120
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        // The API answers 429 when one caller has many requests open at once.
        let outcomes = parallel_on(3, &enabled(ctx, CHAINS), |&chain| {
            // maxAge: rows are otherwise served from a cache that can be hours old; 300 s is the API's minimum.
            let url = format!("https://v3.euler.finance/v3/accounts/{account}/portfolio?chainId={chain}&maxAge=300");
            let response = match get::<Response>(ctx, &url) {
                // The HTTP client waits out the block before this second try.
                Err(e) if e.is_rate_limit() => get(ctx, &url),
                r => r,
            };
            Outcome {
                id: format!("euler:{chain}"),
                label: chain_name(chain).into(),
                result: response.and_then(|r| portfolio(chain, account, r.data, prev, now())),
            }
        });
        assemble(ctx, prev, outcomes)
    }
}

fn portfolio(chain: u64, owner: Address, d: Data, prev: Option<&Snapshot>, now: u64) -> Result<Part> {
    let mut part = Part::default();
    // The API leaves out rows it could not read, together with the totals.
    let incomplete = (d.freshness.latest_snapshot_timestamp.is_some() && d.portfolio.totals.supplied_value_usd.is_none())
        || d.errors.iter().any(|e| e.severity != "info" && !e.only_prices());
    if incomplete {
        part.unread(format!("euler:{chain}"), chain_name(chain), &Error::other("일부 포지션이 응답에서 빠졌습니다"));
    }
    let mut accounts: BTreeMap<Address, Vec<Row>> = BTreeMap::new();
    for row in d.portfolio.positions {
        accounts.entry(row.account).or_default().push(row);
    }
    for (account, rows) in accounts {
        let mut holdings = Vec::new();
        let mut age = 0;
        for r in rows {
            let asset = &r.vault.asset;
            if asset.decimals > 77 {
                return Err(Error::decode("decimals"));
            }
            let row = |role, raw: U256| {
                let token = TokenRef::new(chain, asset.address);
                holding(&asset.symbol, role, units(raw, asset.decimals), token, r.market_price_usd)
            };
            let (assets, borrowed) = (uint(&r.assets)?, uint(&r.borrowed)?);
            if !assets.is_zero() {
                holdings.push(row(Role::Asset, assets).note(if r.is_collateral { "담보" } else { "공급" }));
            }
            if !borrowed.is_zero() {
                holdings.push(row(Role::Debt, borrowed));
            }
            part.claimed.push(TokenRef::new(chain, r.vault_address));
            age = age.max(r.snapshot.and_then(|s| s.age_seconds).or(d.freshness.oldest_age_seconds).unwrap_or(0));
        }
        if holdings.is_empty() {
            continue;
        }
        let health = d.portfolio.borrows.iter().find(|b| b.sub_account == account).and_then(|b| b.health_factor.as_deref());
        // Sub-accounts share the owner's first 19 bytes.
        let index = account.0[19] ^ owner.0[19];
        let id = format!("euler:{chain}:{index}");
        // Collateral without its debt would be worse than the whole old position, which is carried over instead.
        let lost_row = |old: &Position| {
            old.holdings.iter().any(|o| !holdings.iter().any(|h| (h.token, h.role) == (o.token, o.role)))
        };
        if incomplete && prev.into_iter().flat_map(|s| &s.positions).any(|p| p.id == id && lost_row(p)) {
            continue;
        }
        part.positions.push(Position {
            id,
            protocol: "euler".into(),
            protocol_name: "Euler".into(),
            chain: Some(chain),
            kind: Kind::Lending,
            title: if index == 0 { String::new() } else { format!("서브계정 {index}") },
            holdings,
            perps: Vec::new(),
            health_factor: health.and_then(|h| Some(units(uint(h).ok()?, 18))),
            note: String::new(),
            url: "https://app.euler.finance/".into(),
            as_of: now.saturating_sub(age),
        });
    }
    Ok(part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{amount, near, net, show};

    const FIXTURE: &[u8] = include_bytes!("../fixtures/euler_portfolio.json");
    const OWNER: &str = "0x2775e695be91352af6c066e308d52a84b694f0ed";

    #[test]
    fn sub_account_position() {
        let r: Response = serde_json::from_slice(FIXTURE).unwrap();
        let part = portfolio(1, OWNER.parse().unwrap(), r.data, None, 100_000).unwrap();
        let [p] = part.positions.as_slice() else { panic!() };
        assert_eq!((p.id.as_str(), p.title.as_str()), ("euler:1:1", "서브계정 1"));
        near(amount(p, Role::Debt, "WETH"), 0.185221349422493, 1e-12);
        near(amount(p, Role::Asset, "weETH"), 0.222178956237043, 1e-12);
        near(net(p), 98.75923831187077, 1e-6);
        near(p.health_factor.unwrap(), 1.2533362971449178, 1e-12);
        assert_eq!(p.as_of, 100_000 - 11_960);
        assert_eq!(part.claimed.len(), 2);
        assert!(part.unread.is_empty());
    }
    #[test]
    fn missing_totals_mean_missing_rows() {
        let text = r#"{"data":{"portfolio":{"positions":[],"borrows":[],"totals":{}},
            "errors":[{"severity":"info"}],"freshness":{"latestSnapshotTimestamp":LATEST,"oldestAgeSeconds":null}}}"#;
        let read = |latest: &str| {
            let r: Response = serde_json::from_str(&text.replace("LATEST", latest)).unwrap();
            portfolio(1, OWNER.parse().unwrap(), r.data, None, 1).unwrap()
        };
        assert!(read("null").unread.is_empty());
        assert_eq!(read("1798385920").unread.len(), 1);
    }
    /// As answered for a holder of vaults with dead oracles: such an account must not count as half read for ever.
    #[test]
    fn missing_prices_do_not_mean_missing_rows() {
        let read = |paths: &str| {
            let mut v: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
            v["data"]["errors"] = serde_json::from_str(&format!(
                r#"[{{"code":"SOURCE_UNAVAILABLE","severity":"error","locations":{paths}}}]"#
            )).unwrap();
            let r: Response = serde_json::from_value(v).unwrap();
            portfolio(1, OWNER.parse().unwrap(), r.data, None, 1).unwrap().unread.len()
        };
        assert_eq!(read(r#"[{"path":"$.oraclePriceRaw"},{"path":"$.vault.marketPriceUsd"}]"#), 0);
        assert_eq!(read(r#"[{"path":"$.vault.marketPriceUsd"},{"path":"$.assets"}]"#), 1);
        assert_eq!(read("[]"), 1);
    }
    #[test]
    fn collateral_is_not_shown_without_its_lost_debt() {
        let data = || serde_json::from_slice::<Response>(FIXTURE).unwrap().data;
        let owner = OWNER.parse().unwrap();
        let prev = Snapshot { positions: portfolio(1, owner, data(), None, 9).unwrap().positions, ..Snapshot::default() };
        let mut d = data();
        d.portfolio.positions.retain(|r| r.borrowed == "0");
        d.portfolio.totals.supplied_value_usd = None;
        let part = portfolio(1, owner, d, Some(&prev), 20).unwrap();
        assert!(part.positions.is_empty() && part.unread[0].id == "euler:1");
    }

    #[test]
    #[ignore = "live"]
    fn live() {
        let s = show(&Euler, CHAINS, "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(s.warnings, Vec::<String>::new());
        assert_eq!(show(&Euler, &[1], OWNER).positions.len(), 1);
        assert!(show(&Euler, &[1], "0xe8abb066f12c68e5cb00a56d08b20148a0139005").positions.len() >= 2);
    }
}
