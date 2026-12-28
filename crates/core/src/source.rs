use crate::{Address, Price, Result, Snapshot, TokenRef, cache::Cache, http::Http, rpc::RpcPool};
use std::{collections::HashMap, sync::Arc};

/// Everything a source may use. Cheap to clone.
#[derive(Clone)]
pub struct Ctx {
    pub http: Arc<Http>,
    pub rpc: Arc<RpcPool>,
    pub cache: Cache,
    /// Chains the user left switched on.
    pub chains: Arc<Vec<u64>>,
    /// Optional Zerion key; empty when unset.
    pub zerion_key: Arc<str>,
    /// The user asked for this refresh: skip shortcuts such as partial token scans.
    pub manual: bool,
    /// Tokens the user added by hand.
    pub custom_tokens: Arc<Vec<TokenRef>>,
}

/// One independently refreshed, cached and timestamped data source.
/// `fetch` blocks; the engine runs it on its own worker thread.
pub trait Source: Send + Sync {
    /// Stable, file-name safe: `hyperliquid`, `wallet-1`, `aave-v3`.
    fn id(&self) -> &str;
    /// For the status list, Korean or a product name.
    fn label(&self) -> &str;
    /// False when switched off by settings (chain off, no key).
    fn enabled(&self, _ctx: &Ctx) -> bool {
        true
    }
    /// Do not refetch automatically more often than this (seconds). Manual refresh ignores it.
    fn min_interval(&self) -> u64 {
        30
    }
    /// Contract:
    /// - `Err` only when nothing useful was read. The engine then keeps `prev` untouched.
    /// - When a part failed, carry over that part of `prev` (keeping its old `as_of`) and add a warning.
    /// - Never report an unread or failed value as zero or as absent.
    /// - No account / no position is `Ok` with empty positions.
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot>;
}

pub trait PriceSource: Send + Sync {
    /// Adds what it can to `out`; a token without a price is simply absent. `tokens` maps to the amount held in a
    /// wallet, None when only a protocol holds it. `Err` when a part could not be asked: absent then means unknown,
    /// and `out` is still good.
    fn prices(&self, ctx: &Ctx, tokens: &HashMap<TokenRef, Option<f64>>, out: &mut HashMap<TokenRef, Price>) -> Result<()>;
    /// KRW per USD.
    fn usd_krw(&self, ctx: &Ctx) -> Result<f64>;
}
