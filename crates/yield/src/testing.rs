use odb_core::{Address, Ctx, Holding, Position, Role, Snapshot, Source, cache::Cache, chains::CHAINS, http::Http, rpc::RpcPool};
use std::{collections::HashMap, sync::Arc};

pub const VITALIK: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

pub fn ctx(chains: &[u64]) -> Ctx {
    let http = Arc::new(Http::new());
    Ctx {
        rpc: Arc::new(RpcPool::new(http.clone(), &HashMap::new())),
        http,
        cache: Cache::new(std::env::temp_dir().join("odb-yield-test")),
        chains: Arc::new(chains.to_vec()),
        zerion_key: "".into(),
        manual: false,
        custom_tokens: Arc::default(),
    }
}
pub fn all_chains() -> Ctx {
    ctx(&CHAINS.iter().map(|c| c.id).collect::<Vec<_>>())
}
/// Fetches, prints and returns the snapshot of a public address.
pub fn show(source: &dyn Source, ctx: &Ctx, account: &str) -> Snapshot {
    let account: Address = account.parse().unwrap();
    let t = std::time::Instant::now();
    let s = source.fetch(ctx, account, None).unwrap();
    println!("== {} {account} {:?} warnings={:?} claimed={:?}", source.id(), t.elapsed(), s.warnings, s.claimed);
    for p in &s.positions {
        println!("{} | {} | {} | {:?} | {}", p.id, p.protocol_name, p.title, p.kind, p.note);
        for h in &p.holdings {
            println!("    {:?} {} {} @{:?} {} {:?}", h.role, h.amount, h.symbol, h.price_usd, h.note, h.token);
        }
    }
    s
}
pub fn find<'a>(s: &'a Snapshot, id: &str) -> &'a Position {
    s.positions.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no {id}"))
}
pub fn first(p: &Position, role: Role) -> &Holding {
    p.holdings.iter().find(|h| h.role == role).unwrap()
}
pub fn near(a: f64, b: f64, relative: f64) {
    assert!((a - b).abs() <= relative * b.abs(), "{a} vs {b}");
}
