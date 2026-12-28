//! The engine with the sources of all crates. The Android app includes this file too.
use odb_engine::{Deps, Engine};
use odb_ui::{Backend, OnChange};
use std::{path::PathBuf, sync::Arc};

pub fn start(data_dir: PathBuf, on_change: OnChange) -> Arc<dyn Backend> {
    let sources = [
        odb_hyperliquid::sources(),
        odb_lighter::sources(),
        odb_arcus::sources(),
        odb_wallet::sources(),
        odb_lending::sources(),
        odb_liquidity::sources(),
        odb_yield::sources(),
    ];
    let deps = Deps {
        sources: sources.into_iter().flatten().collect(),
        prices: Arc::new(odb_wallet::Prices),
        resolver: Arc::new(odb_wallet::resolve_name),
        url_deriver: odb_wallet::quicknode_urls,
        on_change,
    };
    Arc::new(Engine::with_deps(data_dir, deps))
}
