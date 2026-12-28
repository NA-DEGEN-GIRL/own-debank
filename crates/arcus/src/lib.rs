//! Arcus, a perp exchange with accounts of its own on Robinhood Chain. Its reads are public and need only the address.
//! Tokens in the wallet, such as pTokens, belong to the wallet source.
use odb_core::{Address, Ctx, Error, Holding, Kind, Perp, Position, Result, Role, Snapshot, Source, now};
use serde::{Deserialize, Deserializer, de::Error as _};
use std::{collections::{BTreeMap, HashMap}, sync::Arc, thread};

const API: &str = "https://api.arcus.xyz";
const APP_URL: &str = "https://app.arcus.xyz";
const ID: &str = "arcus";
const NAME: &str = "Arcus";
/// Accounts per address. The website uses only the first.
const INDEXES: std::ops::Range<u8> = 0..10;
/// Margin fractions are part of a market's risk settings and change rarely.
const MARKETS_AGE: u64 = 3600;
const MARGINS_KEY: &str = "arcus-margins";
const BASE_SYMBOL: &str = "USDG";
/// One raw unit of USDG; differences below it are float noise.
const BASE_UNIT: f64 = 1e-6;

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![Arc::new(Arcus { api: API.into() })]
}

struct Arcus {
    api: String,
}

fn num<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<f64, D::Error> {
    let s = String::deserialize(d)?;
    s.parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| D::Error::custom("not a number"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    /// Cash + positions at mark + tokens - unsettled interest. A loan is only cash below zero.
    #[serde(deserialize_with = "num")]
    equity: f64,
    #[serde(deserialize_with = "num")]
    pending_deposits: f64,
    #[serde(deserialize_with = "num")]
    pending_withdrawals: f64,
    positions: BTreeMap<String, PerpPosition>,
    /// Tokens posted as collateral. Left out without any.
    #[serde(default)]
    spot_positions: BTreeMap<String, SpotPosition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PerpPosition {
    market_id: u32,
    market_display_name: String,
    /// Negative when short.
    #[serde(deserialize_with = "num")]
    size: f64,
    #[serde(deserialize_with = "num")]
    average_entry_price: f64,
    #[serde(deserialize_with = "num")]
    leverage: f64,
    margin_mode: String,
    /// Collateral of an isolated position without its profit or loss.
    #[serde(deserialize_with = "num")]
    margin_used: f64,
    /// Signed like the size. At the entry price while there is no mark.
    #[serde(deserialize_with = "num")]
    position_value_notional: f64,
    #[serde(deserialize_with = "num")]
    unrealized_pnl: f64,
    cumulative_funding: Option<Funding>,
}

/// Positive = received.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Funding {
    #[serde(deserialize_with = "num")]
    since_open: f64,
    /// Not in the equity yet, but counted by the margin checks.
    #[serde(deserialize_with = "num")]
    since_change: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpotPosition {
    spot_asset_display_name: String,
    #[serde(deserialize_with = "num")]
    size: f64,
    /// "0" while the token has no price.
    #[serde(deserialize_with = "num")]
    value: f64,
}

#[derive(Deserialize)]
struct Markets {
    markets: Vec<Market>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Market {
    market_id: u32,
    #[serde(deserialize_with = "num")]
    maintenance_margin_fraction: f64,
}

impl PerpPosition {
    fn isolated(&self) -> bool {
        self.margin_mode == "ISOLATED"
    }
    fn mark(&self) -> f64 {
        self.position_value_notional / self.size
    }
    fn unsettled(&self) -> f64 {
        self.cumulative_funding.as_ref().map_or(0.0, |f| f.since_change)
    }
    /// What an isolated position keeps apart from the rest of the account.
    fn own_equity(&self) -> f64 {
        self.margin_used + self.unrealized_pnl
    }
}

/// Maintenance margin fraction per market.
type Fractions = HashMap<u32, f64>;

impl Account {
    /// Where the margin checks fail if only this market moves; the website computes the same.
    fn liquidation(&self, p: &PerpPosition, fractions: &Fractions) -> Option<f64> {
        let margin = |p: &PerpPosition| Some(p.position_value_notional.abs() * fractions.get(&p.market_id)?);
        let (equity, needed) = if p.isolated() {
            (p.own_equity() + p.unsettled(), margin(p)?)
        } else {
            // With token collateral the limit is a loan-to-value one that moves with those tokens.
            if !self.spot_positions.is_empty() {
                return None;
            }
            let (isolated, cross): (Vec<_>, Vec<_>) = self.positions.values().partition(|p| p.isolated());
            let equity = self.equity - isolated.iter().map(|p| p.own_equity()).sum::<f64>();
            (equity + cross.iter().map(|p| p.unsettled()).sum::<f64>(), cross.into_iter().map(margin).sum::<Option<f64>>()?)
        };
        let per_unit = p.size - p.size.abs() * fractions.get(&p.market_id)?;
        let (mark, price) = (p.mark(), p.mark() - (equity - needed) / per_unit);
        let ahead = if p.size > 0.0 { price < mark } else { price > mark };
        // Prices too far away to matter say nothing.
        (ahead && price > mark / 5.0 && price < mark * 5.0).then_some(price)
    }

    fn perps(&self, fractions: &Fractions) -> Vec<Perp> {
        let mut open: Vec<_> = self.positions.values().filter(|p| p.size != 0.0).collect();
        open.sort_by(|a, b| b.position_value_notional.abs().total_cmp(&a.position_value_notional.abs()));
        open.into_iter()
            .map(|p| Perp {
                market: p.market_display_name.trim_end_matches("-USD").into(),
                size: p.size,
                entry: p.average_entry_price,
                mark: p.mark(),
                notional: p.position_value_notional.abs(),
                unrealized_pnl: p.unrealized_pnl,
                funding: p.cumulative_funding.as_ref().map(|f| f.since_open),
                leverage: Some(p.leverage).filter(|l| *l > 0.0),
                liquidation: self.liquidation(p, fractions),
                isolated: p.isolated(),
            })
            .collect()
    }

    /// One section per account: the USDG side including open profit, then the tokens. Their sum is the equity.
    fn position(&self, index: u8, fractions: &Fractions, as_of: u64) -> Option<Position> {
        let tokens: f64 = self.spot_positions.values().map(|s| s.value).sum();
        let cash = self.equity - tokens;
        let base = |role, amount: f64, note: &str| Holding::priced(BASE_SYMBOL, role, amount, 1.0).note(note);
        let mut holdings = Vec::new();
        if cash.abs() >= BASE_UNIT {
            let role = if cash < 0.0 { Role::Debt } else { Role::Asset };
            holdings.push(base(role, cash.abs(), if self.positions.is_empty() { "" } else { "증거금 + 미실현 손익" }));
        }
        holdings.extend(self.spot_positions.values().filter(|s| s.size != 0.0).map(|s| Holding {
            symbol: s.spot_asset_display_name.trim_end_matches("-SPOT").trim_end_matches("-USD").into(),
            role: Role::Asset,
            amount: s.size,
            token: None,
            price_usd: Some(s.value / s.size).filter(|p| *p > 0.0),
            note: "담보".into(),
        }));
        // Whether the equity holds these already is not documented, so they are shown but not added.
        for (amount, note) in [(self.pending_deposits, "입금 처리 중"), (self.pending_withdrawals, "출금 처리 중")] {
            if amount != 0.0 {
                holdings.push(base(Role::Info, amount.abs(), note));
            }
        }
        let perps = self.perps(fractions);
        (!holdings.is_empty() || !perps.is_empty()).then(|| Position {
            id: format!("{ID}:{index}"),
            protocol: ID.into(),
            protocol_name: NAME.into(),
            chain: None,
            kind: Kind::Perps,
            title: if index == 0 { String::new() } else { format!("하위 계정 #{index}") },
            holdings,
            perps,
            health_factor: None,
            note: String::new(),
            url: APP_URL.into(),
            as_of,
        })
    }
}

impl Arcus {
    /// None: the exchange does not know this account.
    fn account(&self, ctx: &Ctx, owner: Address, index: u8) -> Result<Option<Account>> {
        let url = format!("{}/v1/account?address={owner}&accountIndex={index}", self.api);
        match ctx.http.get(&url, &[]) {
            Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
            Err(Error::Http { status: 404, body, .. }) if body.contains("no activity yet") => Ok(None),
            // Addresses that were never let in cannot have an account.
            Err(Error::Http { status: 403, body, .. }) if body.contains("not on access whitelist") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Covers the markets in `needed` unless they cannot be read; then only liquidation prices are missing.
    fn fractions(&self, ctx: &Ctx, needed: &[u32]) -> Fractions {
        let old = ctx.cache.get::<Fractions>(MARGINS_KEY);
        // A market may be younger than the saved list.
        if let Some((f, 0..=MARKETS_AGE)) = &old && needed.iter().all(|m| f.contains_key(m)) {
            return f.clone();
        }
        let load = || -> Result<Fractions> {
            let all: Markets = serde_json::from_slice(&ctx.http.get(&format!("{}/v1/markets", self.api), &[])?)?;
            Ok(all.markets.into_iter().map(|m| (m.market_id, m.maintenance_margin_fraction)).collect())
        };
        match load() {
            Ok(new) => {
                ctx.cache.put(MARGINS_KEY, &new);
                new
            }
            Err(_) => old.map(|o| o.0).unwrap_or_default(),
        }
    }
}

impl Source for Arcus {
    fn id(&self) -> &str {
        ID
    }
    fn label(&self) -> &str {
        NAME
    }
    fn fetch(&self, ctx: &Ctx, owner: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let read: Vec<(u8, Result<Option<Account>>)> = thread::scope(|s| {
            let jobs: Vec<_> = INDEXES.map(|i| (i, s.spawn(move || self.account(ctx, owner, i)))).collect();
            jobs.into_iter().map(|(i, j)| (i, j.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))).collect()
        });
        let old = |i: u8| {
            let id = format!("{ID}:{i}");
            prev.iter().flat_map(|s| &s.positions).find(|p| p.id == id)
        };
        // An emptied account still answers, so one that held something and is now unknown was not really read.
        let read = read.into_iter().map(|(i, r)| match r {
            Ok(None) if old(i).is_some() => (i, Err(Error::other("전에 있던 계정을 Arcus가 찾지 못했습니다"))),
            r => (i, r),
        });
        let read: Vec<_> = read.collect();
        let mut out = Snapshot { as_of: now(), ..Default::default() };
        let mut warn = |e: &Error| {
            if out.warnings.is_empty() {
                out.warnings.push(format!("일부 계정을 읽지 못했습니다: {e}"));
            }
        };
        if let Some(e) = read.iter().all(|(_, r)| r.is_err()).then(|| read[0].1.as_ref().err()).flatten() {
            return Err(e.clone());
        }
        let open = read.iter().filter_map(|(_, r)| r.as_ref().ok()?.as_ref()).flat_map(|a| a.positions.values());
        let markets: Vec<u32> = open.map(|p| p.market_id).collect();
        let fractions = if markets.is_empty() { Fractions::default() } else { self.fractions(ctx, &markets) };
        for (i, r) in &read {
            match r {
                Ok(a) => out.positions.extend(a.as_ref().and_then(|a| a.position(*i, &fractions, out.as_of))),
                Err(e) => {
                    warn(e);
                    out.positions.extend(old(*i).cloned());
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
