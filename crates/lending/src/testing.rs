use odb_core::{Address, Ctx, Holding, Kind, Position, Role, Snapshot, Source, cache::Cache, http::Http, rpc::RpcPool};
use std::{collections::HashMap, sync::Arc};

pub fn ctx(chains: &[u64]) -> Ctx {
    let http = Arc::new(Http::new());
    Ctx {
        rpc: Arc::new(RpcPool::new(http.clone(), &HashMap::new())),
        http,
        cache: Cache::new(std::env::temp_dir().join("odb-lending-test")),
        chains: Arc::new(chains.to_vec()),
        zerion_key: "".into(),
        manual: false,
        custom_tokens: Arc::default(),
    }
}
pub fn position(id: &str, chain: u64) -> Position {
    Position {
        id: id.into(), protocol: "x".into(), protocol_name: "X".into(), chain: Some(chain), kind: Kind::Lending,
        title: String::new(), holdings: vec![], perps: vec![], health_factor: None, note: String::new(),
        url: String::new(), as_of: 5,
    }
}
/// Fetches, prints and returns the snapshot of a public address.
pub fn show(source: &dyn Source, chains: &[u64], account: &str) -> Snapshot {
    let account: Address = account.parse().unwrap();
    let t = std::time::Instant::now();
    let s = source.fetch(&ctx(chains), account, None).unwrap();
    println!("== {} {account} {:?} warnings={:?} claimed={:?}", source.id(), t.elapsed(), s.warnings, s.claimed);
    for p in &s.positions {
        println!("{} | {} | {:?} | hf={:?} | {} | {}", p.id, p.title, p.kind, p.health_factor, p.note, p.as_of);
        for h in &p.holdings {
            println!("    {:?} {} {} @{:?} {} {:?}", h.role, h.amount, h.symbol, h.price_usd, h.note, h.token);
        }
    }
    s
}
pub fn find<'a>(s: &'a Snapshot, id: &str) -> &'a Position {
    s.positions.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no {id}"))
}
pub fn amount(p: &Position, role: Role, symbol: &str) -> f64 {
    let h: &Holding = p.holdings.iter().find(|h| h.role == role && h.symbol == symbol).unwrap();
    h.amount
}
/// Value by the source's own prices: assets and rewards minus debts.
pub fn net(p: &Position) -> f64 {
    p.holdings
        .iter()
        .map(|h| h.amount * h.price_usd.unwrap_or(0.0) * if h.role == Role::Debt { -1.0 } else { 1.0 })
        .sum()
}
pub fn near(a: f64, b: f64, relative: f64) {
    assert!((a - b).abs() <= relative * b.abs(), "{a} vs {b}");
}
