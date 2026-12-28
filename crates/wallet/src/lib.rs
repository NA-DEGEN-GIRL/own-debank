//! Wallet balances per chain, prices, ENS names and QuickNode URL derivation.
mod ens;
mod prices;
mod quicknode;
mod scan;
mod source;
mod tokens;

pub use ens::resolve_name;
pub use prices::Prices;
pub use quicknode::quicknode_urls;

use odb_core::{Source, chains::CHAINS};
use std::sync::Arc;

/// Every source this crate provides: one per chain, `wallet-<chain id>`.
pub fn sources() -> Vec<Arc<dyn Source>> {
    CHAINS.iter().map(|c| Arc::new(source::Wallet::new(c)) as Arc<dyn Source>).collect()
}

#[cfg(test)]
fn test_ctx(name: &str) -> odb_core::Ctx {
    use odb_core::{cache::Cache, http::Http, rpc::RpcPool};
    let dir = std::env::temp_dir().join(format!("odb-wallet-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    let http = Arc::new(Http::new());
    odb_core::Ctx {
        rpc: Arc::new(RpcPool::new(http.clone(), &Default::default())),
        http,
        cache: Cache::new(dir),
        chains: Arc::new(CHAINS.iter().map(|c| c.id).collect()),
        zerion_key: "".into(),
        manual: false,
        custom_tokens: Arc::default(),
    }
}
