use crate::{Account, Deps, Engine, Filter, Settings};
use odb_core::*;
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst}},
    thread::sleep,
    time::{Duration, Instant},
};

const A: Address = Address([0xaa; 20]);
const B: Address = Address([0xbb; 20]);
const USDC: TokenRef = TokenRef { chain: 1, address: Address([1; 20]) };
const RECEIPT: TokenRef = TokenRef { chain: 1, address: Address([2; 20]) };
const FAKE: TokenRef = TokenRef { chain: 1, address: Address([3; 20]) };
const ON_BASE: TokenRef = TokenRef { chain: 8453, address: Address([4; 20]) };

type FetchFn = dyn Fn(&Ctx, Address, Option<&Snapshot>) -> Result<Snapshot> + Send + Sync;
struct Mock {
    id: &'static str,
    min_interval: u64,
    calls: AtomicUsize,
    now_running: AtomicUsize,
    max_running: AtomicUsize,
    fetch: Box<FetchFn>,
}
impl Mock {
    fn new(id: &'static str, fetch: impl Fn(&Ctx, Address, Option<&Snapshot>) -> Result<Snapshot> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            id,
            min_interval: 30,
            calls: AtomicUsize::new(0),
            now_running: AtomicUsize::new(0),
            max_running: AtomicUsize::new(0),
            fetch: Box::new(fetch),
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(SeqCst)
    }
}
impl Source for Mock {
    fn id(&self) -> &str {
        self.id
    }
    fn label(&self) -> &str {
        self.id
    }
    fn min_interval(&self) -> u64 {
        self.min_interval
    }
    fn fetch(&self, ctx: &Ctx, a: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        self.calls.fetch_add(1, SeqCst);
        self.max_running.fetch_max(self.now_running.fetch_add(1, SeqCst) + 1, SeqCst);
        let r = (self.fetch)(ctx, a, prev);
        self.now_running.fetch_sub(1, SeqCst);
        r
    }
}

#[derive(Default)]
struct MockPrices {
    fail: AtomicBool,
    /// Answers, but reports that a part failed.
    partial: AtomicBool,
    missing: Mutex<Vec<TokenRef>>,
    asked: Mutex<Vec<usize>>,
    usdc_held: Mutex<Vec<Option<f64>>>,
}
impl PriceSource for MockPrices {
    fn prices(&self, _: &Ctx, tokens: &HashMap<TokenRef, Option<f64>>, out: &mut HashMap<TokenRef, Price>) -> Result<()> {
        self.asked.lock().unwrap().push(tokens.len());
        self.usdc_held.lock().unwrap().extend(tokens.get(&USDC));
        if self.fail.load(SeqCst) {
            return Err(Error::Network("price.host 연결 실패".into()));
        }
        let missing = self.missing.lock().unwrap();
        out.extend(
            tokens
                .keys()
                .filter(|t| !missing.contains(t))
                .map(|t| (*t, Price { usd: 1.0, change_24h: Some(0.5), at: now(), illiquid: *t == FAKE })),
        );
        if self.partial.load(SeqCst) { Err(Error::Network("price.host 연결 실패".into())) } else { Ok(()) }
    }
    fn usd_krw(&self, _: &Ctx) -> Result<f64> {
        Ok(1400.0)
    }
}

fn position(protocol: &str, chain: Option<u64>, holdings: Vec<Holding>) -> Position {
    Position {
        id: format!("{protocol}:{chain:?}"),
        protocol: protocol.into(),
        protocol_name: protocol.to_uppercase(),
        chain,
        kind: Kind::Other,
        title: String::new(),
        holdings,
        perps: Vec::new(),
        health_factor: None,
        note: String::new(),
        url: String::new(),
        as_of: now(),
    }
}
fn snap(positions: Vec<Position>) -> Snapshot {
    Snapshot { as_of: now(), positions, ..Default::default() }
}
fn asset(t: TokenRef, amount: f64) -> Holding {
    Holding::token("T", Role::Asset, amount, t)
}
fn wallet(amount: f64) -> Snapshot {
    snap(vec![position("wallet", Some(1), vec![asset(USDC, amount)])])
}

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("odb-engine-{}-{}", std::process::id(), N.fetch_add(1, SeqCst)));
        let _ = fs::remove_dir_all(&d);
        Self(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn engine_with(dir: &Dir, sources: &[&Arc<Mock>], prices: Arc<MockPrices>, on_change: Arc<dyn Fn() + Send + Sync>) -> Arc<Engine> {
    Engine::with_deps(dir.0.clone(), Deps {
        sources: sources.iter().map(|s| (*s).clone() as Arc<dyn Source>).collect(),
        prices,
        resolver: Arc::new(|_, name| if name == "b.eth" { Ok(B) } else { Err(Error::other("없는 이름")) }),
        url_deriver: |u| if u.contains("quiknode") { [(1, vec![u.to_owned()])].into() } else { HashMap::new() },
        on_change,
    })
}
fn engine(dir: &Dir, sources: &[&Arc<Mock>]) -> Arc<Engine> {
    engine_with(dir, sources, Arc::default(), Arc::new(|| ()))
}
fn wait(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "timeout: {what}");
        sleep(Duration::from_millis(5));
    }
}
fn settle(e: &Engine) {
    wait("refresh end", || !e.view(&Filter::default()).refreshing);
}
fn total(e: &Engine) -> f64 {
    e.view(&Filter::default()).total_usd
}

#[test]
fn failure_keeps_old_data_and_restart_uses_cache() {
    let dir = Dir::new();
    let fail = Arc::new(AtomicBool::new(false));
    let f = fail.clone();
    let src = Mock::new("wallet-1", move |_, _, _| {
        if f.load(SeqCst) { Err(Error::Network("host https://x.quiknode.pro/SECRET 실패".into())) } else { Ok(wallet(100.0)) }
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "나").unwrap();
    settle(&e);
    assert_eq!(total(&e), 100.0);
    let as_of = e.view(&Filter::default()).oldest;

    fail.store(true, SeqCst);
    e.refresh(true);
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!((v.total_usd, v.oldest), (100.0, as_of));
    assert!(v.groups[0].stale);
    assert!(v.sources[0].error.contains("host") && !v.sources[0].error.contains("SECRET"));
    wait("saved error", || fs::read_to_string(dir.0.join(format!("accounts/{A}/wallet-1.json"))).is_ok_and(|s| s.contains("(URL)")));
    e.shutdown();

    let calls = src.calls();
    let e = engine(&dir, &[&src]);
    let v = e.view(&Filter::default());
    assert_eq!((v.total_usd, v.usd_krw, v.refreshing), (100.0, Some(1400.0), false));
    assert_eq!(v.groups[0].sections[0].account_label, "나");
    assert_eq!(v.sources[0].as_of, as_of);
    assert_eq!(src.calls(), calls, "no network at start");
}

#[test]
fn partial_failure_marks_only_the_carried_group() {
    let dir = Dir::new();
    let src = Mock::new("lending", |_, _, prev| {
        let mut old = position("aave", Some(1), vec![asset(USDC, 5.0)]);
        old.as_of = now() - 1000;
        let mut s = snap(vec![position("morpho", Some(1), vec![asset(USDC, 7.0)]), old]);
        if prev.is_none() {
            s.warnings.push("Aave 읽기 실패".into());
        }
        Ok(s)
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!(v.total_usd, 12.0);
    assert_eq!(v.groups.iter().map(|g| (g.id.as_str(), g.stale)).collect::<Vec<_>>(), [("morpho", false), ("aave", true)]);
    assert_eq!(v.oldest, v.groups[1].as_of);
    assert_eq!(v.sources[0].warnings, ["Aave 읽기 실패"]);
    // The first read was incomplete, so it is no base for a gain.
    assert!(v.history.is_empty());
    e.refresh(true);
    wait("history", || e.view(&Filter::default()).history.len() == 1);
}

#[test]
fn claimed_tokens_are_hidden_per_account() {
    let dir = Dir::new();
    let w = Mock::new("wallet-1", |_, _, _| Ok(snap(vec![position("wallet", Some(1), vec![asset(USDC, 10.0), asset(RECEIPT, 50.0)])])));
    let l = Mock::new("lending", |_, a, _| {
        if a == B {
            return Ok(snap(vec![]));
        }
        let mut s = snap(vec![position("aave", Some(1), vec![asset(USDC, 50.0), Holding::token("D", Role::Debt, 20.0, USDC)])]);
        s.claimed = vec![RECEIPT];
        Ok(s)
    });
    let e = engine(&dir, &[&w, &l]);
    e.add_account(&A.to_string(), "").unwrap();
    assert_eq!(e.add_account(" b.eth ", "").unwrap(), B);
    settle(&e);
    let of = |a| e.view(&Filter { account: Some(a), chain: None }).total_usd;
    assert_eq!((of(A), of(B), total(&e)), (10.0 + 30.0, 60.0, 100.0));
    let v = e.view(&Filter::default());
    assert_eq!((v.groups[0].id.as_str(), v.groups[0].usd, v.groups[1].usd), ("wallet", 70.0, 30.0));
    assert_eq!(e.settings().accounts[1].label, "b.eth");
}

#[test]
fn valuation_rules() {
    let dir = Dir::new();
    let src = Mock::new("x", |_, _, _| {
        Ok(snap(vec![
            position("wallet", Some(1), vec![asset(USDC, 3.0), asset(FAKE, 1e9), Holding::token("I", Role::Info, 9.0, USDC)]),
            position("wallet", Some(8453), vec![asset(ON_BASE, 4.0)]),
            position("hl", None, vec![
                Holding::priced("USDC", Role::Asset, -2.0, 1.0),
                Holding::priced("HYPE", Role::Reward, 2.0, 5.0),
                Holding { price_usd: None, ..Holding::priced("?", Role::Asset, 1.0, 0.0) },
            ]),
        ]))
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!((v.total_usd, v.unpriced), (3.0 + 4.0 - 2.0 + 10.0, 2));
    assert_eq!(v.chains.iter().map(|c| (c.chain, c.usd)).collect::<Vec<_>>(), [(8453, 4.0), (1, 3.0)]);
    let hl = &v.groups[1].sections[0];
    assert_eq!((hl.rows[1].role, hl.rows[1].amount, hl.rows[1].usd), (Role::Debt, 2.0, Some(2.0)));
    let fake = v.groups[0].sections.iter().flat_map(|s| &s.rows).find(|r| r.token == Some(FAKE)).unwrap();
    assert!(fake.excluded && fake.usd == Some(1e9));

    let base = e.view(&Filter { account: None, chain: Some(8453) });
    assert_eq!((base.total_usd, base.groups.len(), base.chains.len()), (4.0, 1, 2));
    assert!(base.history.is_empty() && base.change_24h_usd.is_none());

    e.edit_settings(|s| s.disabled_chains = vec![8453]).unwrap();
    assert_eq!(total(&e), 11.0);
}

#[test]
fn old_prices_survive_misses_and_failures() {
    let dir = Dir::new();
    let src = Mock::new("wallet-1", |_, _, _| Ok(wallet(100.0)));
    let prices = Arc::new(MockPrices::default());
    let e = engine_with(&dir, &[&src], prices.clone(), Arc::new(|| ()));
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    prices.missing.lock().unwrap().push(USDC);
    e.refresh(true);
    settle(&e);
    assert_eq!(total(&e), 100.0);
    prices.fail.store(true, SeqCst);
    e.refresh(true);
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!(v.total_usd, 100.0);
    let p = v.sources.last().unwrap();
    assert!(p.id == "prices" && !p.error.is_empty());
}

#[test]
fn concurrency_dedup_and_coalescing() {
    let dir = Dir::new();
    let slow = |_: &Ctx, _: Address, _: Option<&Snapshot>| {
        sleep(Duration::from_millis(40));
        Ok(wallet(1.0))
    };
    let ids = ["wallet-1", "wallet-2", "wallet-3", "wallet-4", "wallet-5"];
    let sources: Vec<_> = ids.iter().map(|id| Mock::new(id, slow)).collect();
    let refs: Vec<_> = sources.iter().collect();
    let events = Arc::new(AtomicUsize::new(0));
    let ev = events.clone();
    let prices = Arc::new(MockPrices::default());
    let e = engine_with(&dir, &refs, prices.clone(), Arc::new(move || _ = ev.fetch_add(1, SeqCst)));
    let accounts = (1..=6).map(|i| Account { address: Address([i; 20]), label: String::new(), enabled: true }).collect();
    e.edit_settings(|s| s.accounts = accounts).unwrap();
    let t = Instant::now();
    for _ in 0..10 {
        e.refresh(true);
    }
    assert!(t.elapsed() < Duration::from_millis(100), "refresh must not block");
    assert_eq!(e.view(&Filter::default()).progress.1, 30);
    settle(&e);
    assert_eq!(total(&e), 30.0);
    for s in &sources {
        assert_eq!(s.calls(), 6, "in-flight work is shared");
        assert!(s.max_running.load(SeqCst) <= 2);
    }
    assert!(prices.asked.lock().unwrap().len() <= 3, "price lookups are coalesced");
    wait("last event", || events.load(SeqCst) > 0);
    assert!(events.load(SeqCst) < 30);
    e.refresh(false);
    settle(&e);
    assert!(sources.iter().all(|s| s.calls() == 6), "min_interval holds for automatic refresh");
    wait("workers exit", || Arc::strong_count(&e) == 1);
}

#[test]
fn a_paid_rpc_reads_more_at_once_but_other_services_do_not() {
    let dir = Dir::new();
    let slow = |_: &Ctx, _: Address, _: Option<&Snapshot>| {
        sleep(Duration::from_millis(60));
        Ok(wallet(1.0))
    };
    let (chain, venue, api) = (Mock::new("wallet-1", slow), Mock::new("lighter", slow), Mock::new("fluid", slow));
    let e = engine(&dir, &[&chain, &venue, &api]);
    e.edit_settings(|s| {
        s.quicknode_url = "https://a.quiknode.pro/KEY/".into();
        s.accounts = (1..=9).map(|i| Account { address: Address([i; 20]), label: String::new(), enabled: true }).collect();
    })
    .unwrap();
    settle(&e);
    assert_eq!([&chain, &venue, &api].map(|s| s.calls()), [9; 3]);
    assert_eq!([&chain, &venue, &api].map(|s| s.max_running.load(SeqCst)), [3, 2, 2]);
}

#[test]
fn rate_limit_is_retried() {
    let dir = Dir::new();
    let n = AtomicUsize::new(0);
    let src = Mock::new("lighter", move |_, _, _| match n.fetch_add(1, SeqCst) {
        0 | 1 => Err(Error::Http { status: 429, host: "h".into(), body: String::new() }),
        _ => Ok(wallet(1.0)),
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!((src.calls(), v.total_usd, v.sources[0].error.as_str()), (3, 1.0, ""));
}

#[test]
fn late_results_are_dropped_or_read_again() {
    let dir = Dir::new();
    let gate = Arc::new(AtomicBool::new(false));
    let g = gate.clone();
    let src = Mock::new("wallet-1", move |ctx, _, _| {
        let seen = ctx.custom_tokens.len();
        wait("gate", || g.load(SeqCst));
        Ok(wallet(1.0 + seen as f64))
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    e.add_account(&B.to_string(), "").unwrap();
    wait("both running", || src.calls() == 2);
    let cached = dir.0.join(format!("cache/scan-1-{B}.json"));
    fs::create_dir_all(dir.0.join("cache")).unwrap();
    fs::write(&cached, "{}").unwrap();
    e.remove_account(B).unwrap();
    e.edit_settings(|s| s.custom_tokens = vec![ON_BASE]).unwrap();
    gate.store(true, SeqCst);
    settle(&e);
    assert_eq!((total(&e), src.calls()), (2.0, 3));
    wait("workers exit", || Arc::strong_count(&e) == 1);
    assert!(!dir.0.join(format!("accounts/{B}")).exists() && !cached.exists());
}

#[test]
fn corrupt_files_are_tolerated() {
    let dir = Dir::new();
    let src = Mock::new("wallet-1", |_, _, _| Ok(wallet(1.0)));
    let acc = dir.0.join(format!("accounts/{A}"));
    fs::create_dir_all(&acc).unwrap();
    fs::write(dir.0.join("settings.json"), format!(r#"{{"accounts":[{{"address":"{A}"}}],"later":1}}"#)).unwrap();
    fs::write(acc.join("wallet-1.json"), "{\"tried\":1,").unwrap();
    fs::write(dir.0.join("prices.json"), "[]").unwrap();
    fs::write(dir.0.join("history.json"), "x").unwrap();
    let e = engine(&dir, &[&src]);
    let s = e.settings();
    assert!(s.accounts[0].enabled && s.auto_refresh_secs == 300 && s.hide_small_usd == 1.0);
    assert_eq!(e.view(&Filter::default()).oldest, 0);
    e.tick();
    settle(&e);
    assert_eq!(total(&e), 1.0);

    fs::write(dir.0.join("settings.json"), "garbage").unwrap();
    assert!(engine(&dir, &[&src]).settings().accounts.is_empty());
    assert!(dir.0.join("settings.corrupt.json").exists());
}

#[test]
fn settings_are_validated() {
    let dir = Dir::new();
    let e = engine(&dir, &[]);
    let bad = |s: Settings| {
        let m = e.edit_settings(|x| *x = s).unwrap_err().to_string();
        assert!(!m.contains("://"), "{m}");
    };
    bad(Settings { quicknode_url: "https://other.host/KEY".into(), ..Default::default() });
    bad(Settings { quicknode_url: "quiknode".into(), ..Default::default() });
    bad(Settings { rpc_overrides: [(1, "ftp://x".into())].into(), ..Default::default() });
    bad(Settings { hide_small_usd: f64::NAN, ..Default::default() });
    let twice = Account { address: A, label: String::new(), enabled: true };
    bad(Settings { accounts: vec![twice.clone(), twice], ..Default::default() });
    assert!(e.add_account("hello", "").is_err());
    e.edit_settings(|s| s.quicknode_url = " https://a.quiknode.pro/KEY/ ".into()).unwrap();
    assert_eq!(engine(&dir, &[]).settings().quicknode_url, "https://a.quiknode.pro/KEY/");
}

#[test]
fn change_against_yesterday() {
    let dir = Dir::new();
    let src = Mock::new("wallet-1", |_, _, _| Ok(wallet(100.0)));
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    wait("history", || e.view(&Filter::default()).history.len() == 1);
    wait("workers exit", || Arc::strong_count(&e) == 1);
    let path = dir.0.join("history.json");
    let mut points: Vec<crate::history::Point> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    points[0].t -= 24 * 3600;
    points[0].usd.insert(A, 80.0);
    fs::write(&path, serde_json::to_vec(&points).unwrap()).unwrap();
    let e = engine(&dir, &[&src]);
    assert_eq!(e.view(&Filter::default()).change_24h_usd, Some(20.0));
    e.add_account(&B.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!((v.total_usd, v.change_24h_usd), (200.0, None));
    assert_eq!(e.view(&Filter { account: Some(A), chain: None }).change_24h_usd, Some(20.0));
}

/// A worker that waits out a long delay must not make the others drop a job that is due sooner.
#[test]
fn prices_do_not_wait_for_a_backoff() {
    let dir = Dir::new();
    let limited = Mock::new("lighter", |_, _, _| Err(Error::Http { status: 429, host: "h".into(), body: String::new() }));
    let slow = Mock::new("wallet-1", |_, _, _| {
        sleep(Duration::from_millis(600));
        Ok(wallet(5.0))
    });
    let e = engine(&dir, &[&limited, &slow]);
    let t = Instant::now();
    e.add_account(&A.to_string(), "").unwrap();
    wait("price", || total(&e) == 5.0);
    assert!(t.elapsed() < Duration::from_millis(1600), "{:?}", t.elapsed());
}

#[test]
fn manual_refresh_repeats_a_running_automatic_read() {
    let dir = Dir::new();
    let gate = Arc::new(AtomicBool::new(true));
    let g = gate.clone();
    // Like the wallet: a new token shows up in a full scan only.
    let mut src = Mock::new("wallet-1", move |ctx, _, prev| {
        wait("gate", || g.load(SeqCst));
        Ok(wallet(if prev.is_some() && ctx.manual { 2.0 } else { 1.0 }))
    });
    Arc::get_mut(&mut src).unwrap().min_interval = 0;
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    gate.store(false, SeqCst);
    e.refresh(false);
    wait("automatic read", || src.calls() == 2);
    e.refresh(true);
    gate.store(true, SeqCst);
    settle(&e);
    assert_eq!((total(&e), src.calls()), (2.0, 3));
}

#[test]
fn sub_accounts_count_once_and_never_vanish() {
    let dir = Dir::new();
    let equity = |of: Address, usd| Position { id: format!("{of}:perps"), ..position("hl", None, vec![Holding::priced("USDC", Role::Asset, usd, 1.0)]) };
    let fail = Arc::new(AtomicBool::new(true));
    let f = fail.clone();
    let hl = Mock::new("hyperliquid", move |_, a, _| match a {
        A => Ok(snap(vec![equity(A, 10.0), equity(B, 100.0)])),
        _ if f.load(SeqCst) => Err(Error::Network("h 연결 실패".into())),
        _ => Ok(snap(vec![equity(B, 100.0)])),
    });
    let w = Mock::new("wallet-1", |_, _, _| Ok(snap(vec![])));
    let e = engine(&dir, &[&hl, &w]);
    e.add_account(&A.to_string(), "").unwrap();
    e.add_account(&B.to_string(), "").unwrap();
    settle(&e);
    // Its own read failed: the master's copy is all there is.
    assert_eq!(total(&e), 110.0);
    fail.store(false, SeqCst);
    e.refresh(true);
    settle(&e);
    let of = |a| e.view(&Filter { account: Some(a), chain: None }).total_usd;
    assert_eq!((total(&e), of(A), of(B)), (110.0, 10.0, 100.0));
    wait("history", || e.view(&Filter::default()).history.last().is_some_and(|p| p.1 == 110.0));
}

#[test]
fn untrusted_loans() {
    let dir = Dir::new();
    let debt = |t, n| Holding::token("D", Role::Debt, n, t);
    let src = Mock::new("lending", move |_, _, _| {
        Ok(snap(vec![
            // Untrusted collateral: the net value is unknown, not minus 90.
            position("one", Some(1), vec![asset(FAKE, 100.0), debt(USDC, 90.0)]),
            // The debt is real although its market is thin.
            position("two", Some(1), vec![asset(USDC, 100.0), debt(FAKE, 40.0)]),
            // No price at all.
            position("three", Some(1), vec![asset(USDC, 5.0), debt(RECEIPT, 3.0)]),
            position("bad", Some(1), vec![asset(USDC, 1.0), debt(USDC, 2.0)]),
        ]))
    });
    let prices = Arc::new(MockPrices { missing: Mutex::new(vec![RECEIPT]), ..Default::default() });
    let e = engine_with(&dir, &[&src], prices, Arc::new(|| ()));
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert_eq!((v.total_usd, v.unpriced), (0.0 + 60.0 + 5.0 - 1.0, 2));
    assert!(v.sources.last().unwrap().warnings[0].contains("부채(D)"));
}

#[test]
fn partly_failed_prices_are_used_and_reported() {
    let dir = Dir::new();
    let src = Mock::new("wallet-1", |_, _, _| Ok(wallet(100.0)));
    let prices = Arc::new(MockPrices { partial: true.into(), ..Default::default() });
    let e = engine_with(&dir, &[&src], prices.clone(), Arc::new(|| ()));
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    let v = e.view(&Filter::default());
    assert!(v.total_usd == 100.0 && !v.sources.last().unwrap().error.is_empty());
    prices.partial.store(false, SeqCst);
    // The gap could later look like a gain.
    assert!(v.history.is_empty());
    e.refresh(true);
    settle(&e);
    wait("history", || e.view(&Filter::default()).history.len() == 1);
    assert!(e.view(&Filter::default()).sources.last().unwrap().error.is_empty());
}

#[test]
fn warnings_hold_no_url() {
    let dir = Dir::new();
    let src = Mock::new("wallet-1", |_, _, _| Ok(Snapshot { warnings: vec!["실패 (https://x.quiknode.pro/SECRET) 1".into()], ..wallet(1.0) }));
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    assert_eq!(e.view(&Filter::default()).sources[0].warnings, ["실패 (URL) 1"]);
}

/// Without the amount an illiquid fortune would enter the total after every start.
#[test]
fn prices_know_the_wallet_amount() {
    let dir = Dir::new();
    let amount = Arc::new(Mutex::new(100.0));
    let a = amount.clone();
    let src = Mock::new("wallet-1", move |_, _, _| Ok(wallet(*a.lock().unwrap())));
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    wait("saved", || dir.0.join(format!("accounts/{A}/wallet-1.json")).exists());
    e.shutdown();

    let prices = Arc::new(MockPrices::default());
    let slow = Mock::new("wallet-1", move |_, _, _| {
        sleep(Duration::from_millis(500));
        Ok(wallet(*amount.lock().unwrap() * 50.0))
    });
    let e = engine_with(&dir, &[&slow], prices.clone(), Arc::new(|| ()));
    e.refresh(true);
    settle(&e);
    // From the cache first, then again because the holding grew.
    assert_eq!(*prices.usdc_held.lock().unwrap(), [Some(100.0), Some(5000.0)]);
}

#[test]
fn a_part_never_read_does_not_wait_for_its_interval() {
    let dir = Dir::new();
    let offline = Arc::new(AtomicBool::new(true));
    let o = offline.clone();
    let mut src = Mock::new("curve", move |_, _, _| {
        if o.load(SeqCst) { Err(Error::Network("host 연결 실패".into())) } else { Ok(wallet(3.0)) }
    });
    Arc::get_mut(&mut src).unwrap().min_interval = 3600;
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    settle(&e);
    offline.store(false, SeqCst);
    e.refresh(false);
    settle(&e);
    assert_eq!((total(&e), src.calls()), (3.0, 2));
    e.refresh(false);
    settle(&e);
    assert_eq!(src.calls(), 2);
}

#[test]
fn a_removed_account_is_not_waited_for() {
    let dir = Dir::new();
    let gate = Arc::new(AtomicBool::new(false));
    let g = gate.clone();
    let src = Mock::new("wallet-1", move |_, a, _| {
        wait("gate", || a == A || g.load(SeqCst));
        Ok(wallet(1.0))
    });
    let e = engine(&dir, &[&src]);
    e.add_account(&A.to_string(), "").unwrap();
    e.add_account(&B.to_string(), "").unwrap();
    wait("both read", || src.calls() == 2);
    e.remove_account(B).unwrap();
    settle(&e);
    gate.store(true, SeqCst);
    wait("workers exit", || Arc::strong_count(&e) == 1);
    assert_eq!(total(&e), 1.0);
}
