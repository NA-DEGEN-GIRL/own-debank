//! Plain data the UI draws. Built by the engine from cached snapshots and prices; formatting is the UI's job.
use odb_core::{Address, Kind, Perp, Role, TokenRef};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortfolioView {
    /// Sum over the selected accounts, USD.
    pub total_usd: f64,
    /// Against the history point about 24 h ago; None when there is none.
    pub change_24h_usd: Option<f64>,
    /// USD to KRW; None until known.
    pub usd_krw: Option<f64>,
    /// Oldest / newest successful read among the parts of the total (unix seconds; 0 = never).
    pub oldest: u64,
    pub newest: u64,
    pub refreshing: bool,
    /// Finished and total sources of the running refresh.
    pub progress: (u32, u32),
    /// Chains with value, descending, for the filter row.
    pub chains: Vec<ChainView>,
    /// Wallet first, then protocols by net value descending.
    pub groups: Vec<GroupView>,
    pub sources: Vec<SourceStatus>,
    /// (unix seconds, total USD), oldest first, at most about 200 points.
    pub history: Vec<(u64, f64)>,
    /// Holdings without a trusted price, left out of the total.
    pub unpriced: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChainView {
    pub chain: u64,
    pub name: String,
    pub usd: f64,
}
/// One card: the wallet or one protocol.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupView {
    /// `wallet`, `hyperliquid`, `aave-v3`...
    pub id: String,
    pub name: String,
    pub usd: f64,
    /// Chain ids involved, by value.
    pub chains: Vec<u64>,
    /// Oldest read inside the group.
    pub as_of: u64,
    /// Its source failed or was carried over the last time.
    pub stale: bool,
    pub url: String,
    pub sections: Vec<SectionView>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SectionView {
    pub account: Address,
    pub account_label: String,
    pub chain: Option<u64>,
    pub kind: Kind,
    pub title: String,
    pub note: String,
    pub health_factor: Option<f64>,
    /// Net value.
    pub usd: f64,
    /// By absolute value, descending.
    pub rows: Vec<RowView>,
    pub perps: Vec<Perp>,
    pub as_of: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct RowView {
    pub symbol: String,
    pub role: Role,
    pub chain: Option<u64>,
    pub token: Option<TokenRef>,
    pub amount: f64,
    pub price: Option<f64>,
    pub change_24h: Option<f64>,
    /// Price is old (over 1 hour).
    pub price_stale: bool,
    /// Unsigned; None when unpriced. `Role::Debt` rows count negative in sums.
    pub usd: Option<f64>,
    /// Shown but left out of the total: no trusted price.
    pub excluded: bool,
    pub note: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SourceStatus {
    pub id: String,
    pub label: String,
    pub account: Address,
    pub refreshing: bool,
    /// Last success (0 = never) and last try.
    pub as_of: u64,
    pub tried: u64,
    /// Korean, URL-free. Empty when fine.
    pub error: String,
    pub warnings: Vec<String>,
}
