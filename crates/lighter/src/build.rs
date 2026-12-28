//! Turns the raw answers into positions.
//!
//! equity = total_asset_value + other margin assets + spot + pool shares + staking + unlocks + withdrawals,
//! per master or sub-account, plus the operator's share of every pool the address runs.
use crate::{APP_URL, Deployment, Read, Timed, api::{Account, Asset, OptionPosition, PerpPosition, Share}};
use odb_core::{Holding, Kind, Perp, Position, Role, Snapshot};
use std::collections::BTreeMap;

const PERPS: &str = "perps";
const OPTIONS: &str = "options";
pub const WITHDRAWALS: &str = "withdrawals";
const BASE_ASSET: u64 = 3;
/// One raw unit of the collateral token; differences below it are float noise.
const BASE_UNIT: f64 = 1e-6;
const LLP: u8 = 3;
const STAKING_POOL: u8 = 4;

impl Deployment {
    fn position_id(&self, account: u64, part: &str) -> String {
        format!("{}:{account}:{part}", self.id)
    }

    pub fn previous<'a>(&self, prev: Option<&'a Snapshot>, account: u64, part: &str) -> Option<&'a Position> {
        let id = self.position_id(account, part);
        prev?.positions.iter().find(|p| p.id == id)
    }
}

pub fn build(dep: &Deployment, read: &Read, prev: Option<&Snapshot>) -> Snapshot {
    let b = Builder {
        dep,
        read,
        prev,
        assets: read.assets.iter().flat_map(|t| &t.v).map(|a| (a.asset_id, a)).collect(),
    };
    let mut out = Snapshot { as_of: read.at, warnings: read.warnings.clone(), ..Default::default() };
    for a in read.accounts.values() {
        if a.is_own() {
            b.own_account(a, &mut out.positions);
        } else {
            b.operated_pool(a, &mut out);
        }
    }
    if read.incomplete {
        let unread = |p: &&Position| {
            let account = p.id.split(':').nth(1).and_then(|i| i.parse().ok());
            account.is_some_and(|i: u64| !read.accounts.contains_key(&i))
        };
        out.positions.extend(prev.iter().flat_map(|s| &s.positions).filter(unread).cloned());
    }
    out
}

struct Builder<'a> {
    dep: &'a Deployment,
    read: &'a Read,
    prev: Option<&'a Snapshot>,
    assets: BTreeMap<u64, &'a Asset>,
}

impl Builder<'_> {
    /// `amount` of an exchange asset; a negative one is debt. Unknown prices stay None.
    fn asset(&self, id: u64, symbol: Option<&str>, amount: f64, note: impl Into<String>) -> Holding {
        let known = self.assets.get(&id);
        let symbol = match symbol.or(known.map(|a| a.symbol.as_str())) {
            Some(s) => s.into(),
            None if id == BASE_ASSET => self.dep.base_symbol.into(),
            None => format!("자산 #{id}"),
        };
        Holding {
            symbol,
            role: if amount < 0.0 { Role::Debt } else { Role::Asset },
            amount: amount.abs(),
            token: None,
            price_usd: known.map(|a| a.index_price).filter(|p| *p > 0.0).or((id == BASE_ASSET).then_some(1.0)),
            note: note.into(),
        }
    }

    /// The collateral token counts as exactly 1 USD, as in the exchange's own account value.
    fn base(&self, role: Role, amount: f64, note: impl Into<String>) -> Holding {
        Holding::priced(self.dep.base_symbol, role, amount, 1.0).note(note)
    }

    fn position(&self, a: &Account, part: &str, kind: Kind, title: String, holdings: Vec<Holding>) -> Position {
        Position {
            id: self.dep.position_id(a.index, part),
            protocol: self.dep.id.into(),
            protocol_name: self.dep.name.into(),
            chain: None,
            kind,
            title,
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: String::new(),
            url: APP_URL.into(),
            as_of: self.read.at,
        }
    }

    fn previous(&self, a: &Account, part: &str) -> Option<Position> {
        self.dep.previous(self.prev, a.index, part).cloned()
    }

    /// Makes a section as old as the asset prices it needs. Without any price list the whole previous
    /// section, if there is one, beats unpriced rows.
    fn dated(&self, a: &Account, part: &str, mut p: Position) -> Position {
        if p.holdings.iter().all(|h| h.symbol == self.dep.base_symbol) {
            return p;
        }
        match &self.read.assets {
            Some(t) => p.as_of = p.as_of.min(t.at),
            None => return self.previous(a, part).unwrap_or(p),
        }
        p
    }

    fn own_account(&self, a: &Account, out: &mut Vec<Position>) {
        let label = if a.account_type == 0 || !a.name.is_empty() { a.name.clone() } else { format!("하위 계정 #{}", a.index) };
        let mut push = |part: &str, kind, title: String, holdings: Vec<Holding>, perps: Vec<Perp>| {
            if !holdings.is_empty() || !perps.is_empty() {
                out.push(self.dated(a, part, Position { perps, ..self.position(a, part, kind, title, holdings) }));
            }
        };

        let perps = a.positions.iter().filter(|p| p.position > 0.0).map(perp).collect();
        push(PERPS, Kind::Perps, label.clone(), self.margin(a), perps);

        let spot = a.assets.iter().filter(|b| b.balance != 0.0);
        let spot = spot.map(|b| self.asset(b.asset_id, Some(&b.symbol), b.balance, "")).collect();
        push("spot", Kind::Spot, label.clone(), spot, Vec::new());

        let unlocks = a.pending_unlocks.iter().filter(|u| u.amount > 0.0);
        let unlocks = unlocks.map(|u| self.asset(u.asset_index, None, u.amount, unlock_note(u.unlock_timestamp / 1000, self.read.at)));
        push("unlocks", Kind::Pending, titled("언스테이킹", &label), unlocks.collect(), Vec::new());

        if let Some(Some(rows)) = self.read.withdrawals.get(&a.index) {
            // Other states are paid out or refunded; "claimable" stays forever after the payout.
            let rows = rows.iter().filter(|w| w.status == "pending" && w.amount > 0.0);
            let rows = rows.map(|w| self.asset(w.asset_id, None, w.amount, "출금 처리 중")).collect();
            push(WITHDRAWALS, Kind::Pending, titled("출금", &label), rows, Vec::new());
        }

        if let Some(None) = self.read.withdrawals.get(&a.index) {
            out.extend(self.previous(a, WITHDRAWALS));
        }
        let options: Vec<Holding> = open_options(a).map(|p| self.option(p)).collect();
        if !options.is_empty() {
            // Without marks the last known value of the same options beats their cost.
            let same = |p: &Position| p.holdings.iter().map(|h| h.amount).eq(options.iter().map(|h| h.amount));
            let old = self.previous(a, OPTIONS).filter(|p| self.read.marks.is_none() && same(p));
            out.push(old.unwrap_or_else(|| {
                self.position(a, OPTIONS, Kind::Other, titled("바이너리 옵션", &label), options)
            }));
        }
        out.extend(a.shares.iter().filter(|s| s.shares_amount > 0).map(|s| self.pool_share(a, s, &label)));
    }

    /// Perp equity without binary options, plus the other assets used as margin.
    fn margin(&self, a: &Account) -> Vec<Holding> {
        let mut out = Vec::new();
        let mut equity = a.total_asset_value - open_options(a).map(|p| p.entry_quote).sum::<f64>();
        if a.collateral < 0.0 {
            out.push(self.base(Role::Debt, -a.collateral, "빌린 금액"));
            equity -= a.collateral;
        }
        if equity.abs() >= BASE_UNIT {
            out.push(self.base(Role::Asset, equity, if a.positions.is_empty() { "" } else { "증거금 + 미실현 손익" }));
        }
        // The margin balance of the base asset is the collateral again.
        let others = a.assets.iter().filter(|b| b.asset_id != BASE_ASSET && b.margin_balance != 0.0);
        out.extend(others.map(|b| self.asset(b.asset_id, Some(&b.symbol), b.margin_balance, "담보")));
        out
    }

    fn option(&self, p: &OptionPosition) -> Holding {
        let mark = self.read.marks.as_ref().and_then(|m| m.get(&p.market_id));
        let title = mark.map_or_else(|| format!("옵션 #{}", p.market_id), |m| m.title.clone());
        let side = if p.sign < 0 { "Down" } else { "Up" };
        let (price, note) = match mark.and_then(|m| m.up) {
            Some(up) => (if p.sign < 0 { 1.0 - up } else { up }, ""),
            None => (p.entry_quote / p.size, "매입가 기준"),
        };
        Holding::priced(format!("{title} ({side})"), Role::Asset, p.size, price).note(note)
    }

    fn pool_share(&self, a: &Account, s: &Share, label: &str) -> Position {
        let part = format!("pool-{}", s.public_pool_index);
        let Some(Timed { v: pool, at }) = self.read.pools.get(&s.public_pool_index) else {
            return self.previous(a, &part).unwrap_or_else(|| self.unread_pool_share(a, s, &part, label));
        };
        let ratio = s.shares_amount as f64 / pool.total_shares as f64;
        let as_of = self.read.at.min(*at);
        if pool.account_type == STAKING_POOL {
            let held = pool.assets.iter().filter(|b| b.balance != 0.0);
            let held: Vec<_> = held.map(|b| self.asset(b.asset_id, Some(&b.symbol), ratio * b.balance, "")).collect();
            let note = match &held[..] {
                [h] => format!("원금 {:.2} · 보상 {:.2} {}", s.principal_amount, h.amount - s.principal_amount, h.symbol),
                _ => String::new(),
            };
            let p = self.position(a, &part, Kind::Staked, titled("스테이킹", label), held);
            return self.dated(a, &part, Position { note, as_of, ..p });
        }
        let title = match pool.account_type {
            LLP => "LLP".into(),
            _ if pool.name.is_empty() => format!("풀 #{}", pool.account_index),
            _ => pool.name.clone(),
        };
        let cost = (s.entry_usdc > 0.0).then(|| format!("원금 {:.2} {}", s.entry_usdc, self.dep.base_symbol));
        let fee = (pool.operator_fee > 0.0).then(|| format!("수익의 {}% 수수료 차감 전", pool.operator_fee));
        // `total_asset_value` would leave out the pool's spot inventory.
        let value = ratio * (pool.total_perps_value + pool.total_spot_value);
        let holdings = vec![self.base(Role::Asset, value, "지분 가치")];
        Position {
            note: cost.into_iter().chain(fee).collect::<Vec<_>>().join(" · "),
            as_of,
            ..self.position(a, &part, Kind::Vault, titled(&title, label), holdings)
        }
    }

    /// The cost as an estimate, or bare shares without a price.
    fn unread_pool_share(&self, a: &Account, s: &Share, part: &str, label: &str) -> Position {
        const NOTE: &str = "원금 기준 추정";
        let (kind, holding) = match self.dep.staking {
            Some((pool, lit)) if pool == s.public_pool_index => {
                (Kind::Staked, self.asset(lit, None, s.principal_amount, NOTE))
            }
            _ if s.entry_usdc > 0.0 => (Kind::Vault, self.base(Role::Asset, s.entry_usdc, NOTE)),
            _ => {
                let shares = self.base(Role::Asset, s.shares_amount as f64, "가치 미확인");
                (Kind::Vault, Holding { symbol: "지분".into(), price_usd: None, ..shares })
            }
        };
        self.position(a, part, kind, titled(&format!("풀 #{}", s.public_pool_index), label), vec![holding])
    }

    /// The assets of an operated pool belong to all depositors: only the operator's own share counts.
    fn operated_pool(&self, a: &Account, out: &mut Snapshot) {
        const PART: &str = "operated";
        const NOTE: &str = "운영자 지분";
        let title = if a.name.is_empty() { format!("풀 #{}", a.index) } else { a.name.clone() };
        let ratio = match &a.pool_info {
            Some(i) if i.operator_shares == 0 => return,
            Some(i) if i.total_shares > 0 => i.operator_shares as f64 / i.total_shares as f64,
            _ => {
                out.warnings.push(format!("{title}: 운영자 지분을 읽지 못했습니다"));
                out.positions.extend(self.previous(a, PART));
                return;
            }
        };
        let mut holdings = Vec::new();
        if a.total_asset_value != 0.0 {
            holdings.push(self.base(Role::Asset, ratio * a.total_asset_value, NOTE));
        }
        let others = a.assets.iter().filter(|b| b.asset_id != BASE_ASSET && b.balance + b.margin_balance != 0.0);
        holdings.extend(others.map(|b| self.asset(b.asset_id, Some(&b.symbol), ratio * (b.balance + b.margin_balance), NOTE)));
        if !holdings.is_empty() {
            out.positions.push(self.dated(a, PART, self.position(a, PART, Kind::Vault, title, holdings)));
        }
    }
}

fn open_options(a: &Account) -> impl Iterator<Item = &OptionPosition> {
    a.bo_positions.iter().filter(|p| p.size > 0.0)
}

fn titled(what: &str, account: &str) -> String {
    if account.is_empty() { what.into() } else { format!("{what} · {account}") }
}

fn unlock_note(at: u64, now: u64) -> String {
    match at.saturating_sub(now) {
        0 => "출금 가능".into(),
        s if s < 86400 => format!("{}시간 뒤 출금 가능", s.div_ceil(3600)),
        s => format!("{}일 뒤 출금 가능", s.div_ceil(86400)),
    }
}

fn perp(p: &PerpPosition) -> Perp {
    let mark = p.position_value / p.position;
    Perp {
        market: p.symbol.clone(),
        size: p.position * f64::from(p.sign),
        entry: p.avg_entry_price,
        mark,
        notional: p.position_value,
        unrealized_pnl: p.unrealized_pnl,
        funding: p.total_funding_paid_out,
        // The fraction is a rounded percentage: 33.33 means 3x.
        leverage: (p.initial_margin_fraction > 0.0).then(|| (1000.0 / p.initial_margin_fraction).round() / 10.0),
        // 0 means none; with little leverage the API also gives prices too far away to matter.
        liquidation: Some(p.liquidation_price).filter(|l| *l > mark / 5.0 && *l < mark * 5.0),
        isolated: p.margin_mode == 1,
    }
}
