//! Typed subset of `POST /info`.
use crate::market::Marks;
use odb_core::{Address, Result, http::Http};
use serde::{Deserialize, Deserializer, de::DeserializeOwned, de::Error as _};
use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};

const URL: &str = "https://api.hyperliquid.xyz/info";
const WORKERS: usize = 4;

/// Request weights (documented limit: 1200 per minute and IP).
pub const LIGHT: f64 = 2.0;
pub const HEAVY: f64 = 20.0;

fn post(http: &Http, body: &Value, weight: f64) -> Result<Vec<u8>> {
    #[cfg(test)]
    if let Some(url) = crate::tests::mock_url(http) {
        return http.post(&url, body, weight);
    }
    http.post(URL, body, weight)
}

pub fn info<T: DeserializeOwned>(http: &Http, body: &Value, weight: f64) -> Result<T> {
    parse(post(http, body, weight))
}

pub fn user_info<T: DeserializeOwned>(http: &Http, kind: &str, user: Address) -> Result<T> {
    info(http, &json!({"type": kind, "user": user}), HEAVY)
}

pub fn parse<T: DeserializeOwned>(raw: Result<Vec<u8>>) -> Result<T> {
    Ok(serde_json::from_slice(&raw?)?)
}

/// Runs the requests a few at a time; the answers are in request order.
pub fn info_all(http: &Http, requests: &[(Value, f64)]) -> Vec<Result<Vec<u8>>> {
    let queue = Mutex::new(requests.iter().enumerate());
    let next = || queue.lock().unwrap_or_else(PoisonError::into_inner).next();
    let work = || {
        let mut done = Vec::new();
        while let Some((i, (body, weight))) = next() {
            done.push((i, post(http, body, *weight)));
        }
        done
    };
    let mut all: Vec<_> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..WORKERS.min(requests.len())).map(|_| s.spawn(work)).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

/// Decimal string.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Num(pub f64);
impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().ok().filter(|v: &f64| v.is_finite()).map(Num).ok_or_else(|| D::Error::custom("숫자가 아닙니다"))
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotState {
    pub balances: Vec<Balance>,
    pub portfolio_margin_ratio: Option<Num>,
}
#[derive(Clone, Deserialize)]
pub struct Balance {
    pub coin: String,
    /// Absent for outcome shares.
    pub token: Option<u32>,
    pub total: Num,
    /// `supplied` and `borrowed` exist only under portfolio margin and are already inside `total`.
    #[serde(default)]
    pub supplied: Num,
    #[serde(default)]
    pub borrowed: Num,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpState {
    pub margin_summary: MarginSummary,
    pub asset_positions: Vec<AssetPosition>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarginSummary {
    pub account_value: Num,
}
#[derive(Clone, Deserialize)]
pub struct AssetPosition {
    pub position: PerpPosition,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpPosition {
    pub coin: String,
    pub szi: Num,
    pub leverage: Leverage,
    pub entry_px: Option<Num>,
    pub position_value: Num,
    pub unrealized_pnl: Num,
    pub liquidation_px: Option<Num>,
    pub cum_funding: Option<CumFunding>,
}
#[derive(Clone, Deserialize)]
pub struct Leverage {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: f64,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CumFunding {
    /// Positive = paid by the user.
    pub since_open: Num,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEquity {
    pub vault_address: Address,
    pub equity: Num,
    /// Milliseconds.
    pub locked_until_timestamp: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Staking {
    pub delegated: Num,
    pub undelegated: Num,
    pub total_pending_withdrawal: Num,
    pub n_pending_withdrawals: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lending {
    pub token_to_state: Vec<(u32, LendingToken)>,
    pub health_factor: Option<Num>,
}
#[derive(Deserialize)]
pub struct LendingToken {
    pub borrow: LendingSide,
    pub supply: LendingSide,
}
#[derive(Deserialize)]
pub struct LendingSide {
    /// Token units including interest.
    pub value: Num,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Referral {
    /// USDC only.
    pub unclaimed_rewards: Num,
    /// Every token, USDC included.
    pub token_to_state: Vec<(u32, ReferralToken)>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferralToken {
    pub unclaimed_rewards: Num,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubAccount {
    pub name: String,
    pub sub_account_user: Address,
    clearinghouse_state: Option<PerpState>,
    spot_state: Option<SpotState>,
}
impl SubAccount {
    /// The states in the list are incomplete (main dex only, no portfolio margin): funds in them are real,
    /// but nothing in them does not mean empty.
    pub fn shows_funds(&self, marks: &Marks) -> bool {
        let perps = self.clearinghouse_state.as_ref().map_or(0.0, |s| s.margin_summary.account_value.0);
        let balances = self.spot_state.iter().flat_map(|s| &s.balances);
        let worth = |b: &Balance| b.total.0 * b.token.and_then(|t| marks.price(t)).unwrap_or(0.0);
        balances.map(worth).chain([perps]).any(|usd| usd.abs() >= 0.01)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct History {
    account_value_history: Vec<(u64, Num)>,
}
/// Total account value in USD as the exchange computes it: no sub-accounts, HyperEVM or unclaimed rewards.
pub fn portfolio_total(http: &Http, user: Address) -> Result<f64> {
    let periods: Vec<(String, History)> = user_info(http, "portfolio", user)?;
    periods
        .iter()
        .find(|p| p.0 == "day")
        .and_then(|p| p.1.account_value_history.last())
        .map(|v| v.1.0)
        .ok_or_else(|| odb_core::Error::decode("portfolio"))
}
