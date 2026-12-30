//! A sample portfolio with everything the real engine can report, for work on the UI.
use crate::{Backend, OnChange};
use odb_core::{Address, Error, Kind, Perp, Result, Role, TokenRef, addr, now};
use odb_engine::{Account, ChainView, Filter, GroupView, PortfolioView, RowView, SectionView, Settings, SourceStatus};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, atomic::{AtomicBool, AtomicU32, Ordering}},
    thread::sleep,
    time::Duration,
};

const STEPS: u32 = 12;

pub struct Mock {
    me: std::sync::Weak<Mock>,
    settings: Mutex<Settings>,
    /// Finished steps of the running refresh.
    step: AtomicU32,
    refreshing: AtomicBool,
    /// Finished refreshes; moves the prices.
    round: AtomicU32,
    read: Mutex<u64>,
    on_change: OnChange,
}

impl Mock {
    pub fn start(on_change: OnChange) -> Arc<dyn Backend> {
        let account = |a, label: &str| Account { address: addr(a), label: label.into(), enabled: true };
        let settings = Settings {
            accounts: vec![
                account("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045", "주 지갑"),
                account("0x000000000000000000000000000000000000dEaD", ""),
                account("0x0000000000000000000000000000000000000001", "거의 빈 지갑"),
                account("0x0000000000000000000000000000000000000002", ""),
            ],
            quicknode_url: "https://sample.quiknode.pro/not-a-real-key".into(),
            custom_tokens: vec![TokenRef::new(8453, addr("0x4200000000000000000000000000000000000006"))],
            ..Default::default()
        };
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            settings: Mutex::new(settings),
            step: AtomicU32::new(0),
            refreshing: AtomicBool::new(false),
            round: AtomicU32::new(0),
            read: Mutex::new(now() - 420),
            on_change,
        })
    }
    fn lock(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Backend for Mock {
    fn settings(&self) -> Settings {
        self.lock().clone()
    }
    fn edit_settings(&self, edit: &mut dyn FnMut(&mut Settings)) -> Result<()> {
        let mut s = self.settings();
        edit(&mut s);
        if !s.quicknode_url.is_empty() && !s.quicknode_url.starts_with("https://") {
            return Err(Error::other("QuickNode URL 형식이 올바르지 않습니다"));
        }
        *self.lock() = s;
        Ok(())
    }
    fn add_account(&self, input: &str, label: &str) -> Result<Address> {
        sleep(Duration::from_millis(700));
        let address: Address = input.parse()?;
        let mut s = self.lock();
        if s.accounts.iter().any(|a| a.address == address) {
            return Err(Error::other("이미 추가한 주소입니다"));
        }
        s.accounts.push(Account { address, label: label.into(), enabled: true });
        Ok(address)
    }
    fn remove_account(&self, a: Address) -> Result<()> {
        self.lock().accounts.retain(|x| x.address != a);
        Ok(())
    }
    fn refresh(&self, _manual: bool) {
        let Some(me) = self.me.upgrade().filter(|m| !m.refreshing.swap(true, Ordering::AcqRel)) else { return };
        std::thread::spawn(move || {
            for i in 0..STEPS {
                me.step.store(i, Ordering::Relaxed);
                (me.on_change)();
                sleep(Duration::from_millis(250));
            }
            me.round.fetch_add(1, Ordering::Relaxed);
            *me.read.lock().unwrap_or_else(|e| e.into_inner()) = now();
            me.refreshing.store(false, Ordering::Release);
            (me.on_change)();
        });
    }
    fn tick(&self) {}
    fn shutdown(&self) {}

    fn view(&self, f: &Filter) -> PortfolioView {
        let settings = self.settings();
        let read = *self.read.lock().unwrap_or_else(|e| e.into_inner());
        let mut groups = Vec::new();
        for (i, a) in settings.accounts.iter().enumerate().filter(|(_, a)| a.enabled && f.account.is_none_or(|x| x == a.address)) {
            // The first account has everything, the others only a wallet. From the third on it is nearly empty.
            let full = i == 0;
            for mut g in sample(a, read, self.round.load(Ordering::Relaxed)) {
                if g.id != "wallet" && !full {
                    continue;
                }
                if i > 1 {
                    for s in &mut g.sections {
                        s.usd *= 1e-6;
                        for r in &mut s.rows {
                            r.amount *= 1e-6;
                            r.usd = r.usd.map(|u| u * 1e-6);
                        }
                    }
                }
                match groups.iter_mut().find(|x: &&mut GroupView| x.id == g.id) {
                    Some(x) => x.sections.extend(g.sections),
                    None => groups.push(g),
                }
            }
        }
        let mut chains: HashMap<u64, f64> = HashMap::new();
        for g in &mut groups {
            for s in &g.sections {
                if let Some(c) = s.chain {
                    *chains.entry(c).or_default() += s.usd;
                }
            }
            g.sections.retain(|s| f.chain.is_none() || s.chain == f.chain);
            g.usd = g.sections.iter().map(|s| s.usd).sum();
            g.chains = g.sections.iter().filter_map(|s| s.chain).collect();
            g.chains.sort_unstable();
            g.chains.dedup();
        }
        groups.retain(|g| !g.sections.is_empty());
        groups.sort_by(|a, b| (b.id == "wallet").cmp(&(a.id == "wallet")).then(b.usd.total_cmp(&a.usd)));
        let total: f64 = groups.iter().map(|g| g.usd).sum();
        let mut chains: Vec<_> =
            chains.into_iter().map(|(chain, usd)| ChainView { chain, name: odb_core::chains::chain_name(chain).into(), usd }).collect();
        chains.sort_by(|a, b| b.usd.total_cmp(&a.usd));
        let source = |id: &str, label: &str, error: &str, warnings: &[&str], age: u64| SourceStatus {
            id: id.into(),
            label: label.into(),
            account: settings.accounts.first().map_or(Address::ZERO, |a| a.address),
            refreshing: false,
            as_of: read - age,
            tried: read,
            error: error.into(),
            warnings: warnings.iter().map(|w| (*w).into()).collect(),
        };
        PortfolioView {
            total_usd: total,
            change_24h_usd: Some(total * 0.0213),
            usd_krw: Some(1432.5),
            oldest: read - 7300,
            newest: read,
            refreshing: self.refreshing.load(Ordering::Acquire),
            progress: (self.step.load(Ordering::Relaxed), STEPS),
            chains,
            unpriced: 2,
            history: (0..120_u32)
                .map(|i| {
                    let x = f64::from(i);
                    (read - u64::from(119 - i) * 5040, total * (0.93 + 0.07 * x / 119.0 + 0.012 * (x / 7.0).sin() + 0.006 * (x / 2.3).cos()))
                })
                .collect(),
            sources: vec![
                source("wallet-1", "지갑 · Ethereum", "", &[], 0),
                source("wallet-8453", "지갑 · Base", "", &[], 0),
                source("aave-v3", "Aave V3", "", &["Optimism 시장을 읽지 못해 이전 값을 유지합니다"], 0),
                source("pendle", "Pendle", "api-v2.pendle.finance 응답 오류 (503)", &[], 7300),
                source("hyperliquid", "Hyperliquid", "", &[], 0),
            ],
            groups,
        }
    }
}

fn row(symbol: &str, role: Role, chain: u64, amount: f64, price: Option<f64>, change: Option<f64>) -> RowView {
    RowView {
        symbol: symbol.into(),
        role,
        chain: (chain != 0).then_some(chain),
        token: (chain != 0).then(|| {
            let mut address = Address::ZERO;
            if odb_core::chains::chain(chain).is_none_or(|c| c.native != symbol) {
                symbol.bytes().zip(&mut address.0).for_each(|(b, a)| *a = b);
            }
            TokenRef::new(chain, address)
        }),
        amount,
        price,
        change_24h: change,
        price_stale: false,
        usd: price.map(|p| p * amount),
        excluded: price.is_none(),
        note: String::new(),
    }
}

fn sample(a: &Account, read: u64, round: u32) -> Vec<GroupView> {
    use Role::{Asset, Debt, Reward};
    let eth = 3412.55 + f64::from(round) * 1.35;
    let section = |chain: u64, kind, title: &str, rows: Vec<RowView>| SectionView {
        account: a.address,
        account_label: if a.label.is_empty() { a.address.short() } else { a.label.clone() },
        chain: (chain != 0).then_some(chain),
        kind,
        title: title.into(),
        note: String::new(),
        health_factor: None,
        usd: rows
            .iter()
            .map(|r| match r.role {
                Role::Debt => -r.usd.unwrap_or(0.0),
                Role::Info => 0.0,
                _ => r.usd.unwrap_or(0.0),
            })
            .sum(),
        rows,
        perps: vec![],
        as_of: read,
    };
    let group = |id: &str, name: &str, url: &str, sections: Vec<SectionView>| GroupView {
        id: id.into(),
        name: name.into(),
        usd: 0.0,
        chains: vec![],
        as_of: read,
        stale: false,
        url: url.into(),
        sections,
    };
    let wallet: Vec<(u64, Vec<RowView>)> = vec![
        (1, vec![
            row("ETH", Asset, 1, 12.48213, Some(eth), Some(2.41)),
            row("USDC", Asset, 1, 8420.12, Some(0.9998), Some(0.01)),
            row("wstETH", Asset, 1, 3.2, Some(eth * 1.21), Some(2.38)),
            row("LINK", Asset, 1, 312.5, Some(18.42), Some(-3.12)),
            row("PEPE", Asset, 1, 154_200_000.0, Some(0.0000112), Some(-7.85)),
            row("AVERYLONGTOKENSYMBOLNAME", Asset, 1, 91_234.0, Some(0.0423), Some(120.5)),
            row("MYSTERY", Asset, 1, 1_000_000.0, None, None),
            row("DUST", Asset, 1, 12.0, Some(0.004), None),
        ]),
        (42161, vec![row("ETH", Asset, 42161, 2.1034, Some(eth), Some(2.41)), row("ARB", Asset, 42161, 4120.0, Some(0.7312), Some(-1.4)), row("USDT0", Asset, 42161, 1500.0, Some(1.0003), Some(0.0))]),
        (8453, vec![row("ETH", Asset, 8453, 0.8312, Some(eth), Some(2.41)), row("cbBTC", Asset, 8453, 0.0521, Some(97_412.0), Some(1.12)), row("AERO", Asset, 8453, 830.0, Some(1.213), Some(5.7))]),
        (999, vec![row("HYPE", Asset, 999, 42.5, Some(38.21), Some(4.9))]),
    ];
    let mut lending = section(1, Kind::Lending, "Ethereum Core", vec![
        row("wstETH", Asset, 1, 10.0, Some(eth * 1.21), Some(2.38)),
        row("USDC", Debt, 1, 21_500.0, Some(0.9998), Some(0.01)),
        row("GHO", Reward, 1, 12.4, Some(0.999), None),
    ]);
    lending.health_factor = Some(1.42);
    let mut base = section(8453, Kind::Lending, "", vec![row("cbBTC", Asset, 8453, 0.1, Some(97_412.0), Some(1.12)), row("USDC", Debt, 8453, 2000.0, Some(0.9998), None)]);
    base.health_factor = Some(3.71);
    let mut range = section(42161, Kind::Liquidity, "ETH / USDC 0.05%", vec![
        row("ETH", Asset, 42161, 1.204, Some(eth), Some(2.41)),
        row("USDC", Asset, 42161, 3920.0, Some(0.9998), None),
        row("ETH", Reward, 42161, 0.0123, Some(eth), None),
        row("USDC", Reward, 42161, 41.2, Some(0.9998), None),
    ]);
    range.note = "범위 안 · 3,020 ~ 3,980".into();
    let mut out_of_range = section(8453, Kind::Liquidity, "AERO / ETH 0.3%", vec![row("AERO", Asset, 8453, 2100.0, Some(1.213), Some(5.7))]);
    out_of_range.note = "범위 벗어남".into();
    let mut perps = section(0, Kind::Perps, "", vec![row("USDC", Asset, 0, 15_230.4, Some(1.0), None)]);
    let perp = |market: &str, size: f64, entry: f64, mark: f64, leverage, liquidation, isolated| Perp {
        market: market.into(),
        size,
        entry,
        mark,
        notional: (size * mark).abs(),
        unrealized_pnl: size * (mark - entry),
        funding: Some(-3.21),
        leverage: Some(leverage),
        liquidation,
        isolated,
    };
    perps.perps = vec![
        perp("BTC", 0.52, 94_120.0, 97_390.0, 10.0, Some(71_020.5), false),
        perp("HYPE", -350.0, 36.9, 38.21, 5.0, Some(52.18), true),
        perp("kPEPE", 1_200_000.0, 0.0117, 0.0112, 3.0, None, false),
    ];
    let mut pendle = group("pendle", "Pendle", "https://app.pendle.finance", vec![section(1, Kind::Vault, "PT-sUSDe 26MAR2027", vec![row("PT-sUSDe", Asset, 1, 5000.0, Some(0.962), Some(0.03))])]);
    pendle.stale = true;
    pendle.as_of = read - 7300;
    pendle.sections[0].as_of = read - 7300;
    let mut pending = section(1, Kind::Pending, "출금 요청 #48211", vec![row("ETH", Asset, 1, 2.0, Some(eth), None)]);
    pending.rows[0].note = "3일 뒤 출금 가능".into();
    vec![
        group("wallet", "지갑", "", wallet.into_iter().map(|(c, rows)| section(c, Kind::Wallet, "", rows)).collect()),
        group("aave-v3", "Aave V3", "https://app.aave.com", vec![lending, base]),
        group("hyperliquid", "Hyperliquid", "https://app.hyperliquid.xyz", vec![
            perps,
            section(0, Kind::Spot, "", vec![row("HYPE", Asset, 0, 120.0, Some(38.21), None), row("USDC", Asset, 0, 210.0, Some(1.0), None)]),
            section(0, Kind::Staked, "", vec![row("HYPE", Asset, 0, 500.0, Some(38.21), None)]),
        ]),
        group("uniswap-v3", "Uniswap V3", "https://app.uniswap.org", vec![range, out_of_range]),
        pendle,
        group("lido", "Lido", "https://stake.lido.fi", vec![pending]),
        group("tiny", "Compound V3", "", vec![section(10, Kind::Lending, "", vec![row("USDC", Asset, 10, 0.21, Some(1.0), None)])]),
    ]
}
