//! Prints a portfolio through the real engine, for testing.
use odb_core::{Address, Ctx, Result, Role, Snapshot, Source, chains::chain_name, now};
use odb_engine::{Deps, Engine, Filter, PortfolioView, RowView};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

const USAGE: &str = "사용법: own-debank-cli [--data-dir 폴더] [0x주소 | ENS 이름]\n\
    주소를 생략하면 데이터 폴더에 저장된 모든 계정을 보여 줍니다.";

type Times = Arc<Mutex<HashMap<(String, Address), Duration>>>;

/// Measures the wrapped source.
struct Timed {
    inner: Arc<dyn Source>,
    times: Times,
}
impl Source for Timed {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn label(&self) -> &str {
        self.inner.label()
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        self.inner.enabled(ctx)
    }
    fn min_interval(&self) -> u64 {
        self.inner.min_interval()
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let start = Instant::now();
        let r = self.inner.fetch(ctx, account, prev);
        self.times.lock().unwrap_or_else(|e| e.into_inner()).insert((self.id().into(), account), start.elapsed());
        r
    }
}

fn main() -> ExitCode {
    let mut dir = None;
    let mut account = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--data-dir" => match args.next() {
                Some(d) => dir = Some(PathBuf::from(d)),
                None => return usage(),
            },
            _ if a.starts_with('-') || account.is_some() => return usage(),
            _ => account = Some(a),
        }
    }
    if dir.is_none() && account.is_none() {
        return usage();
    }
    match run(dir, account) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn run(dir: Option<PathBuf>, account: Option<String>) -> Result<()> {
    let times = Times::default();
    let sources = [
        odb_hyperliquid::sources(),
        odb_lighter::sources(),
        odb_arcus::sources(),
        odb_wallet::sources(),
        odb_lending::sources(),
        odb_liquidity::sources(),
        odb_yield::sources(),
    ]
    .into_iter()
    .flatten()
    .map(|inner| Arc::new(Timed { inner, times: times.clone() }) as Arc<dyn Source>)
    .collect();
    let (changed, changes) = mpsc::channel();
    let own_dir = dir.is_none();
    let engine = Engine::with_deps(dir.unwrap_or_else(|| std::env::temp_dir().join("own-debank-cli")), Deps {
        sources,
        prices: Arc::new(odb_wallet::Prices),
        resolver: Arc::new(odb_wallet::resolve_name),
        url_deriver: odb_wallet::quicknode_urls,
        on_change: Arc::new(move || _ = changed.send(())),
    });

    let start = Instant::now();
    let mut filter = Filter::default();
    if let Some(a) = account {
        let address = engine.add_account(&a, "")?;
        filter.account = Some(address);
        if own_dir {
            // The default folder is only a cache for the latest address.
            engine.edit_settings(|s| s.accounts.retain(|x| x.address == address))?;
        }
    }
    engine.refresh(true);
    loop {
        let view = engine.view(&filter);
        eprint!("\r{}/{} ({:.0}초) ", view.progress.0, view.progress.1, start.elapsed().as_secs_f64());
        if !view.refreshing {
            eprintln!();
            print(&view, &times.lock().unwrap_or_else(|e| e.into_inner()));
            println!("\n전체 {:.1}초", start.elapsed().as_secs_f64());
            engine.shutdown();
            return Ok(());
        }
        let _ = changes.recv_timeout(Duration::from_secs(1));
    }
}

fn print(v: &PortfolioView, times: &HashMap<(String, Address), Duration>) {
    let change = v.change_24h_usd.map_or(String::new(), |c| format!("  24시간 {c:+.2}"));
    let krw = v.usd_krw.map_or(String::new(), |r| format!("  ₩{:.0}", v.total_usd * r));
    println!("합계 ${:.2}{krw}{change}  가격 없음 {}개", v.total_usd, v.unpriced);
    for c in &v.chains {
        println!("  {:<16} ${:.2}", c.name, c.usd);
    }
    for g in &v.groups {
        println!("\n== {} [{}] ${:.2}{}", g.name, g.id, g.usd, if g.stale { "  (오래된 값)" } else { "" });
        for s in &g.sections {
            let health = s.health_factor.map_or(String::new(), |h| format!("  건강도 {h:.2}"));
            println!(
                "  -- {} | {:?} {} {} | ${:.2}{health} | {}초 전",
                s.chain.map_or("-", chain_name), s.kind, s.title, s.note, s.usd, now().saturating_sub(s.as_of)
            );
            s.rows.iter().for_each(print_row);
            for p in &s.perps {
                println!(
                    "     {:<14} {:>16.6}  진입 {} 현재 {}  명목 ${:.2}  손익 {:+.2}",
                    p.market, p.size, p.entry, p.mark, p.notional, p.unrealized_pnl
                );
            }
        }
    }
    println!("\n== 소스");
    for s in &v.sources {
        let time = times.get(&(s.id.clone(), s.account)).map_or("-".into(), |d| format!("{:.2}초", d.as_secs_f64()));
        println!("  {:<18} {time:>8}  {}", s.id, if s.error.is_empty() { "정상" } else { &s.error });
        s.warnings.iter().for_each(|w| println!("      ! {w}"));
    }
}

fn print_row(r: &RowView) {
    let role = match r.role {
        Role::Asset => "",
        Role::Debt => "부채",
        Role::Reward => "보상",
        Role::Info => "참고",
    };
    let price = r.price.map_or("-".into(), |p| format!("{p:.6}"));
    let usd = r.usd.map_or("-".into(), |u| format!("{u:.2}"));
    let marks = [(r.excluded, "합계 제외"), (r.price_stale, "오래된 가격")].into_iter().filter(|m| m.0).map(|m| m.1);
    let extra: Vec<&str> = [role, &r.note].into_iter().filter(|t| !t.is_empty()).chain(marks).collect();
    println!("     {:<14} {:>20.6} x {price:>14} = {usd:>14}  {}", r.symbol, r.amount, extra.join(", "));
}
