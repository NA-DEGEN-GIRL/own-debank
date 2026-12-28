//! Turns snapshots and prices into the view model.
use crate::{queue::Key, view::{ChainView, GroupView, RowView, SectionView}};
use odb_core::{Address, Holding, Position, Price, Role, Snapshot, TokenRef, chains::chain_name};
use std::{cmp::Ordering, collections::{BTreeSet, HashMap, HashSet}};

pub const WALLET: &str = "wallet";
const PRICE_OLD: u64 = 3600;
/// Reads inside one refresh differ by some seconds; more than this together with a warning is a carry-over.
const CARRIED: u64 = 120;

/// The last snapshot of one source for one account.
pub struct Part<'a> {
    pub key: Key,
    pub label: &'a str,
    pub snapshot: &'a Snapshot,
    pub failed: bool,
}

#[derive(Default)]
pub struct Valued {
    pub total: f64,
    pub oldest: u64,
    pub newest: u64,
    pub chains: Vec<ChainView>,
    pub groups: Vec<GroupView>,
    pub unpriced: usize,
}

pub struct Valuer<'a> {
    pub prices: &'a HashMap<TokenRef, Price>,
    pub disabled_chains: &'a [u64],
    /// Sub-accounts that are accounts of their own, with a snapshot of the same source.
    pub tracked: &'a BTreeSet<Key>,
    pub now: u64,
}
impl Valuer<'_> {
    pub fn value(&self, parts: &[Part], chain: Option<u64>) -> Valued {
        let claimed: HashSet<(Address, TokenRef)> =
            parts.iter().flat_map(|p| p.snapshot.claimed.iter().map(|t| (p.key.0, *t))).collect();
        let mut out = Valued::default();
        let mut by_chain: HashMap<u64, f64> = HashMap::new();
        let mut groups: HashMap<&str, GroupView> = HashMap::new();
        let mut times = Vec::new();
        for part in parts {
            if part.snapshot.positions.is_empty() && chain.is_none() {
                times.push(part.snapshot.as_of);
            }
            for pos in &part.snapshot.positions {
                // A master's snapshot repeats its sub-accounts: a tracked one counts under its own name only,
                // whatever is selected, so that the totals of the accounts always add up.
                if sub_account(pos, part.key.0).is_some_and(|a| self.tracked.contains(&(a, part.key.1))) {
                    continue;
                }
                if pos.chain.is_some_and(|c| self.disabled_chains.contains(&c)) {
                    continue;
                }
                let hidden = |h: &Holding| {
                    pos.protocol == WALLET && h.token.is_some_and(|t| claimed.contains(&(part.key.0, t)))
                };
                let section = self.section(part, pos, hidden);
                if let Some(c) = pos.chain {
                    *by_chain.entry(c).or_default() += section.usd;
                }
                if chain.is_some() && pos.chain != chain {
                    continue;
                }
                times.push(pos.as_of);
                if section.rows.is_empty() && section.perps.is_empty() {
                    continue;
                }
                out.total += section.usd;
                out.unpriced += section.rows.iter().filter(|r| r.excluded && r.role != Role::Info && r.amount != 0.0).count();
                let g = groups.entry(&pos.protocol).or_insert_with(|| GroupView {
                    id: pos.protocol.clone(),
                    name: pos.protocol_name.clone(),
                    usd: 0.0,
                    chains: Vec::new(),
                    as_of: pos.as_of,
                    stale: false,
                    url: String::new(),
                    sections: Vec::new(),
                });
                g.usd += section.usd;
                g.as_of = g.as_of.min(pos.as_of);
                let carried = !part.snapshot.warnings.is_empty() && pos.as_of + CARRIED < part.snapshot.as_of;
                g.stale |= part.failed || carried;
                if g.url.is_empty() {
                    g.url.clone_from(&pos.url);
                }
                g.sections.push(section);
            }
        }
        out.oldest = times.iter().copied().min().unwrap_or(0);
        out.newest = times.iter().copied().max().unwrap_or(0);
        out.chains = ranked(by_chain)
            .filter(|(_, usd)| *usd != 0.0)
            .map(|(chain, usd)| ChainView { chain, name: chain_name(chain).into(), usd })
            .collect();
        out.groups = groups.into_values().collect();
        for g in &mut out.groups {
            let mut sums: HashMap<u64, f64> = HashMap::new();
            for s in &g.sections {
                if let Some(c) = s.chain {
                    *sums.entry(c).or_default() += s.usd;
                }
            }
            g.chains = ranked(sums).map(|x| x.0).collect();
            g.sections.sort_by(|a, b| b.usd.total_cmp(&a.usd));
        }
        out.groups.sort_by(|a, b| {
            (b.id == WALLET).cmp(&(a.id == WALLET)).then(b.usd.total_cmp(&a.usd)).then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    fn section(&self, part: &Part, pos: &Position, hidden: impl Fn(&Holding) -> bool) -> SectionView {
        let mut rows: Vec<_> = pos.holdings.iter().filter(|h| !hidden(h)).map(|h| self.row(pos, h)).collect();
        // Untrusted prices can be absurdly high, so those rows go last.
        rows.sort_by(|a, b| a.excluded.cmp(&b.excluded).then_with(|| desc(a.usd, b.usd)).then_with(|| a.symbol.cmp(&b.symbol)));
        // A loan is backed by its collateral only. With an untrusted leg the net value is unknown, but it is no loss.
        let thin = |r: &RowView| r.token.and_then(|t| self.prices.get(&t)).is_some_and(|p| p.illiquid);
        let untrusted = rows.iter().any(|r| r.role != Role::Info && r.amount != 0.0 && (r.excluded || thin(r)));
        // An empty sum is -0.0.
        let net = rows.iter().map(signed).sum::<f64>() + 0.0;
        let mut perps = pos.perps.clone();
        perps.sort_by(|a, b| b.notional.total_cmp(&a.notional));
        SectionView {
            account: part.key.0,
            account_label: part.label.to_owned(),
            chain: pos.chain,
            kind: pos.kind,
            title: pos.title.clone(),
            note: pos.note.clone(),
            health_factor: pos.health_factor,
            usd: if untrusted { net.max(0.0) } else { net },
            rows,
            perps,
            as_of: pos.as_of,
        }
    }

    fn row(&self, pos: &Position, h: &Holding) -> RowView {
        let old = |at: u64| self.now.saturating_sub(at) > PRICE_OLD;
        let shared = h.token.and_then(|t| self.prices.get(&t));
        let price = shared.map(|p| p.usd).or(h.price_usd).filter(|p| p.is_finite() && *p >= 0.0);
        let usd = price.map(|p| (p * h.amount).abs()).filter(|v| v.is_finite());
        // `usd` is unsigned, so a negative balance (a venue's margin loan) has to show as the opposite role.
        let role = match h.role {
            Role::Asset | Role::Reward if h.amount < 0.0 => Role::Debt,
            Role::Debt if h.amount < 0.0 => Role::Asset,
            r => r,
        };
        RowView {
            symbol: h.symbol.clone(),
            role,
            chain: h.token.map(|t| t.chain).or(pos.chain),
            token: h.token,
            amount: if role == h.role { h.amount } else { h.amount.abs() },
            price,
            change_24h: shared.and_then(|p| p.change_24h),
            price_stale: price.is_some() && old(shared.map_or(pos.as_of, |p| p.at)),
            usd,
            // A debt is owed however thin the market; leaving it out would inflate the total.
            excluded: usd.is_none() || (role != Role::Debt && shared.is_some_and(|p| p.illiquid)),
            note: h.note.clone(),
        }
    }
}

/// Address of the sub-account a position belongs to, if it is not the account's own.
pub fn sub_account(pos: &Position, account: Address) -> Option<Address> {
    pos.id.split(':').next()?.parse().ok().filter(|a| *a != account)
}

/// Contribution of a row to every sum.
fn signed(r: &RowView) -> f64 {
    match (r.role, r.usd) {
        (Role::Info, _) | (_, None) => 0.0,
        _ if r.excluded => 0.0,
        (Role::Debt, Some(v)) => -v,
        (Role::Asset | Role::Reward, Some(v)) => v,
    }
}
fn desc(a: Option<f64>, b: Option<f64>) -> Ordering {
    b.unwrap_or(-1.0).total_cmp(&a.unwrap_or(-1.0))
}
fn ranked(m: HashMap<u64, f64>) -> impl Iterator<Item = (u64, f64)> {
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    v.into_iter()
}
