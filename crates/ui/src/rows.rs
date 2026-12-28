//! Flattens the portfolio into the rows of the one virtual list.
use crate::{PerpCells, Row, RowKind, Tone, format::{self, Money}};
use odb_core::{Kind, Perp, Role, TokenRef, chains::chain_name};
use odb_engine::{GroupView, PortfolioView, RowView, SectionView};
use slint::{Color, SharedString};
use std::collections::{HashMap, HashSet};

const WALLET: &str = "wallet";
/// Wallet rows on the overview before "show all".
const OVERVIEW_TOKENS: usize = 8;
/// Reads inside one refresh differ by some seconds; more than this is a carried-over part.
const CARRIED: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tab {
    All,
    Wallet,
    Defi,
    Exchange,
}
impl From<i32> for Tab {
    fn from(i: i32) -> Self {
        match i {
            1 => Self::Wallet,
            2 => Self::Defi,
            3 => Self::Exchange,
            _ => Self::All,
        }
    }
}

/// What the user did to the list.
#[derive(Default)]
pub struct Folds {
    /// Cards switched away from their default state on a tab.
    flipped: HashSet<(Tab, String)>,
    show_small: bool,
}

pub enum Action {
    Changed,
    ShowWallet,
    AddAccount,
    Open(String),
}
impl Folds {
    pub fn tap(&mut self, tab: Tab, id: &str) -> Action {
        match id.split_once(':') {
            Some(("card", g)) => {
                let key = (tab, g.to_owned());
                if !self.flipped.remove(&key) {
                    self.flipped.insert(key);
                }
                Action::Changed
            }
            Some(("url", g)) => Action::Open(g.to_owned()),
            Some(("all", _)) => Action::ShowWallet,
            Some(("add", _)) => Action::AddAccount,
            _ => {
                self.show_small = !self.show_small;
                Action::Changed
            }
        }
    }
    fn open(&self, tab: Tab, group: &str) -> bool {
        let default = tab != Tab::All || group == WALLET;
        default != self.flipped.contains(&(tab, group.to_owned()))
    }
}

pub struct Context<'a> {
    pub view: &'a PortfolioView,
    pub folds: &'a Folds,
    pub tab: Tab,
    pub money: Money,
    pub hide_small: f64,
    /// More than one account is in the sum, so parts name theirs.
    pub many_accounts: bool,
    pub has_accounts: bool,
    pub now: u64,
}

pub fn build(c: &Context) -> Vec<Row> {
    let mut out = vec![
        Row { kind: RowKind::Hero, id: "hero".into(), ..Default::default() },
        Row { kind: RowKind::Chips, id: "chips".into(), ..Default::default() },
    ];
    let mut hidden = 0;
    let mut shown = 0;
    for g in &c.view.groups {
        let fits = match c.tab {
            Tab::All => true,
            Tab::Wallet => g.id == WALLET,
            Tab::Defi => g.id != WALLET && !is_exchange(g),
            Tab::Exchange => is_exchange(g),
        };
        if !fits {
            continue;
        }
        shown += 1;
        if g.id == WALLET {
            c.wallet(g, &mut out);
        } else if !c.folds.show_small && c.is_small(g) {
            hidden += 1;
        } else {
            c.protocol(g, &mut out);
        }
    }
    if hidden > 0 || (c.folds.show_small && c.tab != Tab::Wallet && c.view.groups.iter().any(|g| g.id != WALLET && c.is_small(g))) {
        let title = if hidden > 0 { format!("소액 프로토콜 {hidden}개 보기") } else { "소액 프로토콜 접기".into() };
        out.push(Row { kind: RowKind::More, id: "small:protocols".into(), title: title.into(), last: true, ..Default::default() });
    }
    if shown == 0 {
        out.push(c.empty());
    }
    let unpriced = match c.view.unpriced {
        0 => SharedString::new(),
        n => format!("가격을 확인할 수 없는 {n}개 항목은 합계에서 뺐습니다").into(),
    };
    out.push(Row { kind: RowKind::Footer, id: "footer".into(), title: unpriced, ..Default::default() });
    unique(&mut out);
    out
}

/// Two parts of a source may look the same; the list needs different ids.
fn unique(rows: &mut [Row]) {
    let mut seen: HashMap<SharedString, usize> = HashMap::new();
    for r in rows {
        let n = seen.entry(r.id.clone()).or_default();
        *n += 1;
        if *n > 1 {
            r.id = format!("{}#{n}", r.id).into();
        }
    }
}

fn is_exchange(g: &GroupView) -> bool {
    g.id != WALLET && g.sections.iter().any(|s| matches!(s.kind, Kind::Perps | Kind::Spot))
}

impl Context<'_> {
    fn empty(&self) -> Row {
        if !self.has_accounts {
            return Row {
                kind: RowKind::Empty,
                id: "add:account".into(),
                title: "지갑 주소를 추가하세요".into(),
                sub: "0x 주소나 ENS 이름만 있으면 자산을 모아 보여 줍니다.".into(),
                tag: "주소 추가".into(),
                ..Default::default()
            };
        }
        let (title, sub) = if self.view.newest == 0 {
            if self.view.refreshing { ("불러오는 중", "처음 조회는 조금 걸립니다.") } else { ("아직 데이터가 없습니다", "새로고침을 눌러 주세요.") }
        } else {
            match self.tab {
                Tab::Exchange => ("거래소 포지션이 없습니다", "Hyperliquid, Lighter 등의 포지션이 여기에 나옵니다."),
                Tab::Defi => ("DeFi 포지션이 없습니다", "예치, 대출, 유동성 포지션이 여기에 나옵니다."),
                _ => ("표시할 자산이 없습니다", ""),
            }
        };
        Row { kind: RowKind::Empty, id: "empty".into(), title: title.into(), sub: sub.into(), ..Default::default() }
    }

    /// Everything inside is priced and worth next to nothing. Unknown values are never small.
    fn is_small(&self, g: &GroupView) -> bool {
        let rows = || g.sections.iter().flat_map(|s| &s.rows);
        g.sections.iter().all(|s| s.perps.is_empty())
            && rows().all(|r| r.usd.is_some() && !r.excluded)
            && rows().filter_map(|r| r.usd).sum::<f64>() < self.hide_small
    }

    /// Value of a card or section. Without a single trusted price the sum is unknown, not zero.
    fn sum<'a>(&self, usd: f64, rows: impl Iterator<Item = &'a RowView>) -> (SharedString, Tone) {
        let mut counted = rows.filter(|r| r.role != Role::Info && r.amount != 0.0).peekable();
        if usd == 0.0 && counted.peek().is_some() && counted.all(|r| r.excluded) {
            return ("가격 없음".into(), Tone::Dim);
        }
        (self.money.value(usd).into(), if usd < 0.0 { Tone::Down } else { Tone::Normal })
    }

    fn card(&self, g: &GroupView, open: bool) -> Row {
        let mut names: Vec<_> = g.chains.iter().take(3).map(|c| chain_name(*c)).collect();
        let more = g.chains.len().saturating_sub(3);
        let extra = format!("외 {more}");
        if more > 0 {
            names.push(&extra);
        }
        let (note, note_tone) = summary(g);
        let sep = if names.is_empty() || note.is_empty() { "" } else { "· " };
        let (value, tone) = self.sum(g.usd, g.sections.iter().flat_map(|s| &s.rows));
        Row {
            kind: RowKind::Card,
            id: format!("card:{}", g.id).into(),
            title: g.name.as_str().into(),
            sub: names.join(", ").into(),
            value,
            note: format!("{sep}{note}").into(),
            note_tone,
            tag: if g.stale { format::age(self.now, g.as_of).into() } else { Default::default() },
            badge: initial(&g.name),
            color: color_of(&g.id),
            tone,
            expanded: open,
            last: !open,
            ..Default::default()
        }
    }

    fn stale_note(&self, g: &GroupView) -> Option<Row> {
        g.stale.then(|| Row {
            kind: RowKind::Note,
            id: format!("stale:{}", g.id).into(),
            title: format!("일부를 새로 읽지 못해 {} 값을 보여 줍니다", format::age(self.now, g.as_of)).into(),
            ..Default::default()
        })
    }

    fn wallet(&self, g: &GroupView, out: &mut Vec<Row>) {
        let open = self.folds.open(self.tab, &g.id);
        out.push(self.card(g, open));
        if !open {
            return;
        }
        out.extend(self.stale_note(g));
        out.push(Row { kind: RowKind::Columns, id: "columns".into(), ..Default::default() });
        let (main, rest): (Vec<_>, Vec<_>) =
            merge_tokens(&g.sections).into_iter().partition(|(r, _)| !r.excluded && r.usd.is_some_and(|u| u >= self.hide_small));
        let limit = if self.tab == Tab::All { OVERVIEW_TOKENS } else { usize::MAX };
        out.extend(main.iter().take(limit).map(|(r, account)| self.token(&g.id, r, account)));
        let link = |id: &str, title: String| Row { kind: RowKind::Link, id: id.into(), title: title.into(), ..Default::default() };
        if main.len() > limit {
            out.push(link("all:wallet", format!("지갑 토큰 {}개 모두 보기", main.len() + rest.len())));
        } else if !rest.is_empty() {
            let unknown = rest.iter().filter(|(r, _)| r.excluded).count();
            let small = rest.len() - unknown;
            let mut parts = Vec::new();
            if small > 0 {
                let sum = rest.iter().filter(|(r, _)| !r.excluded).filter_map(|(r, _)| r.usd).sum();
                parts.push(format!("소액 {small}개 ({})", self.money.value(sum)));
            }
            if unknown > 0 {
                parts.push(format!("가격 미확인 {unknown}개"));
            }
            let verb = if self.folds.show_small { "접기" } else { "보기" };
            out.push(link("small:tokens", format!("{} {verb}", parts.join(", "))));
            if self.folds.show_small {
                out.extend(rest.iter().map(|(r, account)| self.token(&g.id, r, account)));
            }
        }
        if let Some(r) = out.last_mut() {
            r.last = true;
        }
    }

    fn protocol(&self, g: &GroupView, out: &mut Vec<Row>) {
        let open = self.folds.open(self.tab, &g.id);
        out.push(self.card(g, open));
        if !open {
            return;
        }
        out.extend(self.stale_note(g));
        for s in &g.sections {
            let id = format!("{}/{}/{}/{:?}/{}", g.id, s.account, s.chain.unwrap_or(0), s.kind, s.title);
            out.push(self.section(g, s, &id));
            out.extend(s.perps.iter().map(|p| self.perp(p, &id)));
            let mut rows: Vec<_> = s.rows.iter().collect();
            rows.sort_by_key(|r| match r.role {
                Role::Asset => 0,
                Role::Debt => 1,
                Role::Reward => 2,
                Role::Info => 3,
            });
            for r in rows {
                let mut row = self.token(&id, r, "");
                (row.tag, row.tag_tone) = role_tag(s.kind, r);
                // The section already names the chain.
                row.sub = r.note.as_str().into();
                out.push(row);
            }
        }
        if g.url.starts_with("https://") {
            out.push(Row { kind: RowKind::Link, id: format!("url:{}", g.id).into(), title: format!("{} 사이트 열기", g.name).into(), ..Default::default() });
        }
        if let Some(r) = out.last_mut() {
            r.last = true;
        }
    }

    fn section(&self, g: &GroupView, s: &SectionView, id: &str) -> Row {
        let chain = s.chain.map_or("", chain_name);
        let title = match (s.title.as_str(), chain) {
            ("", "") => g.name.clone(),
            ("", c) => c.into(),
            (t, c) if c.is_empty() || t.contains(c) => t.into(),
            (t, c) => format!("{t} · {c}"),
        };
        let mut sub = Vec::new();
        if self.many_accounts {
            sub.push(s.account_label.clone());
        }
        if !s.note.is_empty() {
            sub.push(s.note.clone());
        }
        let (mut note, mut note_tone) = s.health_factor.map_or_else(Default::default, health);
        if g.stale && s.as_of + CARRIED < self.view.newest {
            let age = format::age(self.now, s.as_of);
            note = if note.is_empty() { age } else { format!("{note} · {age}") };
            if note_tone != Tone::Down {
                note_tone = Tone::Warn;
            }
        }
        let (value, tone) = self.sum(s.usd, s.rows.iter());
        Row {
            kind: RowKind::Section,
            id: id.into(),
            title: title.into(),
            sub: sub.join(" · ").into(),
            value,
            tone,
            note: note.into(),
            note_tone,
            tag: kind_name(s.kind).into(),
            ..Default::default()
        }
    }

    fn token(&self, owner: &str, r: &RowView, account: &str) -> Row {
        let mut sub = vec![r.chain.map_or("", chain_name), account, &r.note];
        sub.retain(|s| !s.is_empty());
        let token = r.token.map_or_else(|| r.symbol.clone(), |t| t.to_string());
        let debt = r.role == Role::Debt;
        let (value, tone) = match r.usd {
            None => ("가격 없음".into(), Tone::Dim),
            Some(v) if r.excluded => (format!("({})", self.money.value(v)), Tone::Dim),
            Some(v) if debt => (self.money.value(-v), Tone::Down),
            Some(v) => (self.money.value(v), if r.role == Role::Info { Tone::Dim } else { Tone::Normal }),
        };
        // The change of an old price says nothing about today.
        let (change, change_tone) = match r.change_24h {
            _ if r.price_stale => ("지난 가격".into(), Tone::Warn),
            Some(c) => (format::percent(c).into(), gain((c * 100.0).round())),
            None => Default::default(),
        };
        Row {
            kind: RowKind::Token,
            id: format!("{owner}|{:?}|{account}|{token}|{}", r.role, r.note).into(),
            title: r.symbol.as_str().into(),
            sub: sub.join(" · ").into(),
            value: value.into(),
            tone,
            amount: format::amount(r.amount).into(),
            price: r.price.map_or("-".into(), |p| self.money.price(p).into()),
            change,
            change_tone,
            badge: initial(&r.symbol),
            color: color_of(&r.symbol),
            ..Default::default()
        }
    }

    fn perp(&self, p: &Perp, owner: &str) -> Row {
        let long = p.size >= 0.0;
        let mode = if p.isolated { "격리" } else { "교차" };
        // Return on margin, as exchanges show it.
        let roe = p.leverage.filter(|_| p.entry > 0.0 && p.size != 0.0).map(|l| p.unrealized_pnl / (p.size.abs() * p.entry) * l * 100.0);
        Row {
            kind: RowKind::Perp,
            id: format!("{owner}|perp|{}|{long}|{mode}", p.market).into(),
            title: p.market.as_str().into(),
            sub: p.leverage.map_or_else(|| mode.into(), |l| format!("{mode} {}배", format::amount((l * 10.0).round() / 10.0))).into(),
            tag: if long { "롱" } else { "숏" }.into(),
            tag_tone: if long { Tone::Up } else { Tone::Down },
            value: self.money.signed(p.unrealized_pnl).into(),
            change: roe.map(format::percent).unwrap_or_default().into(),
            tone: gain(p.unrealized_pnl),
            perp: PerpCells {
                size: format::amount(p.size.abs()).into(),
                notional: self.money.value(p.notional).into(),
                entry: self.money.price(p.entry).into(),
                mark: self.money.price(p.mark).into(),
                liquidation: p.liquidation.map_or("-".into(), |v| self.money.price(v).into()),
                funding: p.funding.map_or("-".into(), |v| self.money.signed(v).into()),
            },
            ..Default::default()
        }
    }
}

/// The same token in several accounts is one line; otherwise the line names its account.
fn merge_tokens(sections: &[SectionView]) -> Vec<(RowView, String)> {
    let several = sections.iter().any(|s| s.account != sections[0].account);
    let mut out: Vec<(RowView, String)> = Vec::new();
    let mut at: HashMap<TokenRef, usize> = HashMap::new();
    for s in sections {
        for r in &s.rows {
            if let Some(i) = r.token.and_then(|t| at.get(&t)) {
                let (sum, account) = &mut out[*i];
                sum.amount += r.amount;
                sum.usd = sum.usd.zip(r.usd).map(|(a, b)| a + b);
                "여러 계정".clone_into(account);
                continue;
            }
            if let Some(t) = r.token {
                at.insert(t, out.len());
            }
            out.push((r.clone(), if several { s.account_label.clone() } else { String::new() }));
        }
    }
    out.sort_by(|(a, _), (b, _)| a.excluded.cmp(&b.excluded).then(b.usd.unwrap_or(0.0).total_cmp(&a.usd.unwrap_or(0.0))));
    out
}

/// What matters about a folded card: the lowest health factor, else the number of open perps.
fn summary(g: &GroupView) -> (String, Tone) {
    if let Some(h) = g.sections.iter().filter_map(|s| s.health_factor).filter(|h| h.is_finite()).min_by(f64::total_cmp) {
        return health(h);
    }
    let perps: Vec<_> = g.sections.iter().flat_map(|s| &s.perps).collect();
    if perps.is_empty() {
        return Default::default();
    }
    (format!("포지션 {}개", perps.len()), Tone::Dim)
}

fn health(h: f64) -> (String, Tone) {
    let tone = match h {
        h if h < 1.1 => Tone::Down,
        h if h < 1.5 => Tone::Warn,
        _ => Tone::Up,
    };
    if h.is_finite() && h < 1000.0 { (format!("건강도 {h:.2}"), tone) } else { ("건강도 안전".into(), Tone::Up) }
}

pub fn gain(v: f64) -> Tone {
    match v {
        v if v > 0.0 => Tone::Up,
        v if v < 0.0 => Tone::Down,
        _ => Tone::Dim,
    }
}

fn role_tag(kind: Kind, r: &RowView) -> (SharedString, Tone) {
    match (r.role, kind) {
        (Role::Debt, _) => ("대출".into(), Tone::Down),
        (Role::Reward, Kind::Liquidity) => ("수수료·보상".into(), Tone::Up),
        (Role::Reward, _) => ("보상".into(), Tone::Up),
        (Role::Info, _) => ("참고".into(), Tone::Dim),
        (Role::Asset, Kind::Lending) => ("공급".into(), Tone::Dim),
        (Role::Asset, _) => Default::default(),
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Wallet => "지갑",
        Kind::Spot => "현물",
        Kind::Perps => "선물",
        Kind::Lending => "렌딩",
        Kind::Liquidity => "유동성",
        Kind::Vault => "볼트",
        Kind::Staked => "스테이킹",
        Kind::Locked => "잠금",
        Kind::Rewards => "보상",
        Kind::Pending => "출금 대기",
        Kind::Other => "기타",
    }
}

pub fn initial(name: &str) -> SharedString {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default().into()
}

/// Steady colour per name; all are dark enough for a white letter.
pub fn color_of(name: &str) -> Color {
    const COLORS: [u32; 12] = [
        0x3b6fd8, 0x7a55d6, 0xb0479b, 0xc44a5c, 0xb8622a, 0x8f7420, 0x4c8a35, 0x1f8a68, 0x1d8594, 0x3a78a8, 0x6470a0, 0x8a6a5a,
    ];
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b.to_ascii_lowercase())).wrapping_mul(0x0100_0193));
    Color::from_argb_encoded(0xff00_0000 | COLORS[(hash >> 8) as usize % COLORS.len()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use odb_core::Address;

    const NOW: u64 = 1_800_000_000;

    fn row(symbol: &str, role: Role, usd: Option<f64>) -> RowView {
        RowView {
            symbol: symbol.into(), role, chain: Some(1), token: None, amount: 2.0, price: usd.map(|u| u / 2.0),
            change_24h: None, price_stale: false, usd, excluded: usd.is_none(), note: String::new(),
        }
    }
    fn section(kind: Kind, rows: Vec<RowView>) -> SectionView {
        SectionView {
            account: Address::ZERO, account_label: "주 지갑".into(), chain: Some(1), kind, title: String::new(), note: String::new(),
            health_factor: None, usd: 0.0, rows, perps: vec![], as_of: NOW,
        }
    }
    fn group(id: &str, sections: Vec<SectionView>) -> GroupView {
        GroupView { id: id.into(), name: id.into(), usd: 0.0, chains: vec![1], as_of: NOW, stale: false, url: String::new(), sections }
    }
    fn rows(groups: Vec<GroupView>, folds: &Folds, tab: Tab) -> Vec<Row> {
        let view = PortfolioView { groups, newest: NOW, ..Default::default() };
        build(&Context { view: &view, folds, tab, money: Money { krw: None }, hide_small: 1.0, many_accounts: false, has_accounts: true, now: NOW })
    }
    fn find<'a>(rows: &'a [Row], title: &str) -> &'a Row {
        rows.iter().find(|r| r.title == title).unwrap()
    }

    #[test]
    fn unknown_price_is_neither_zero_nor_small() {
        let g = || vec![
            group(WALLET, vec![section(Kind::Wallet, vec![row("ETH", Role::Asset, Some(10.0)), row("DUST", Role::Asset, Some(0.1)), row("NEW", Role::Asset, None)])]),
            group("odd", vec![section(Kind::Vault, vec![row("NEW", Role::Asset, None)])]),
            group("tiny", vec![section(Kind::Vault, vec![row("ETH", Role::Asset, Some(0.2))])]),
        ];
        let mut folds = Folds::default();
        let r = rows(g(), &folds, Tab::All);
        find(&r, "소액 1개 ($0.10), 가격 미확인 1개 보기");
        find(&r, "소액 프로토콜 1개 보기");
        assert_eq!(find(&r, "odd").value, "가격 없음");
        assert!(r.iter().all(|r| r.title != "tiny" && r.title != "DUST"));
        folds.tap(Tab::All, "small:tokens");
        let r = rows(g(), &folds, Tab::All);
        assert_eq!(find(&r, "NEW").value, "가격 없음");
        find(&r, "tiny");
    }

    #[test]
    fn debt_is_negative_and_after_supply() {
        let mut s = section(Kind::Lending, vec![row("USDC", Role::Debt, Some(50.0)), row("ETH", Role::Asset, Some(40.0))]);
        s.health_factor = Some(1.05);
        let r = rows(vec![group("aave", vec![s])], &Folds::default(), Tab::Defi);
        let (eth, usdc) = (r.iter().position(|r| r.title == "ETH").unwrap(), r.iter().position(|r| r.title == "USDC").unwrap());
        assert!(eth < usdc);
        assert_eq!((r[usdc].value.as_str(), r[usdc].tone, r[usdc].tag.as_str()), ("-$50.00", Tone::Down, "대출"));
        let card = find(&r, "aave");
        assert_eq!((card.note.as_str(), card.note_tone), ("· 건강도 1.05", Tone::Down));
    }

    #[test]
    fn perp_row() {
        let mut s = section(Kind::Perps, vec![]);
        s.perps.push(Perp {
            market: "BTC".into(), size: -0.5, entry: 100_000.0, mark: 90_000.0, notional: 45_000.0, unrealized_pnl: 5_000.0,
            leverage: Some(10.0), liquidation: Some(108_000.0), ..Default::default()
        });
        let r = rows(vec![group("hl", vec![s])], &Folds::default(), Tab::Exchange);
        let p = find(&r, "BTC");
        assert_eq!((p.tag.as_str(), p.value.as_str(), p.change.as_str(), p.tone), ("숏", "+$5,000.00", "+100.00%", Tone::Up));
        assert_eq!((p.perp.size.as_str(), p.perp.liquidation.as_str(), p.perp.funding.as_str()), ("0.5", "$108,000.00", "-"));
    }

    #[test]
    fn folding_is_per_tab_and_ids_are_unique() {
        let g = || vec![group("a", vec![section(Kind::Vault, vec![row("ETH", Role::Asset, Some(9.0)), row("ETH", Role::Asset, Some(8.0))])])];
        let mut folds = Folds::default();
        assert!(!find(&rows(g(), &folds, Tab::All), "a").expanded);
        folds.tap(Tab::All, "card:a");
        let r = rows(g(), &folds, Tab::All);
        assert!(find(&r, "a").expanded);
        assert_eq!(r.iter().map(|r| &r.id).collect::<HashSet<_>>().len(), r.len());
        assert!(find(&rows(g(), &folds, Tab::Defi), "a").expanded);
    }

    #[test]
    fn same_token_of_two_accounts_is_one_line() {
        let token = Some(TokenRef::native(1));
        let one = |n: u8| {
            let mut s = section(Kind::Wallet, vec![RowView { token, ..row("ETH", Role::Asset, Some(10.0)) }]);
            s.account = Address([n; 20]);
            s
        };
        let m = merge_tokens(&[one(1), one(2)]);
        assert_eq!((m.len(), m[0].0.amount, m[0].0.usd, m[0].1.as_str()), (1, 4.0, Some(20.0), "여러 계정"));
    }
}
