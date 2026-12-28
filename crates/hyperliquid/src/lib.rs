//! Hyperliquid core (not HyperEVM) over the public REST `info` endpoint.
mod account;
mod api;
mod market;
#[cfg(test)]
mod tests;

use account::{Account, Part, owner};
use api::{HEAVY, LIGHT, Referral, SubAccount, user_info};
use market::{Marks, USDC, dexes};
use odb_core::{Address, Ctx, Kind, Position, Result, Role, Snapshot, Source, now};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![Arc::new(Hyperliquid::default())]
}

/// Accounts refreshed together share one read of the marks.
const MARKS_AGE: u64 = 15;
/// A master without sub-accounts or without rewards is asked again after this long.
const SLOW_AGE: u64 = 600;
/// An empty sub-account is looked at again after this long, or as soon as the list shows funds in it.
const EMPTY_AGE: u64 = 3600;
/// Request weight one refresh may spend on sub-accounts; the rest waits for the next refresh.
const SUB_BUDGET: f64 = 500.0;

#[derive(Default)]
struct Hyperliquid {
    marks: Mutex<Option<(u64, Arc<Marks>)>>,
    memos: Mutex<HashMap<Address, Memo>>,
}

/// What need not be read again on every refresh.
#[derive(Clone, Default)]
struct Memo {
    /// The last list and when it was read.
    subs: Option<(u64, Vec<SubAccount>)>,
    /// When the account was found to have no rewards. Existing ones are read every time: once claimed they
    /// are part of the spot balance.
    no_rewards: Option<u64>,
    /// Sub-accounts found empty.
    empty: HashMap<Address, u64>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Source for Hyperliquid {
    fn id(&self) -> &str {
        "hyperliquid"
    }
    fn label(&self) -> &str {
        "Hyperliquid"
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, address: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let marks = self.marks(ctx)?;
        let dexes = dexes(ctx)?;
        let prev = prev.map_or(&[][..], |s| &s.positions);
        let master = Account { address, name: "", marks: &marks, dexes: &dexes, prev, at: now() };
        let mut part = match master.read(ctx) {
            // Without the mode the parts cannot be added up; the exchange's own total can still be shown.
            Err(e) if !prev.iter().any(|p| owner(p) == Some(address)) => {
                let mut part = master.read_total(ctx).map_err(|_| e.clone())?;
                part.warnings.push(format!("세부 내역: {e}"));
                part
            }
            read => read?,
        };
        // A complete total beats incomplete details.
        let summary: Vec<&Position> = prev.iter().filter(|p| owner(p) == Some(address) && is_total(p)).collect();
        if part.incomplete && !summary.is_empty() && !part.positions.iter().any(is_total) {
            part.positions = summary.into_iter().cloned().collect();
        }
        let mut memo = lock(&self.memos).get(&address).cloned().unwrap_or_default();
        rewards(ctx, &master, &mut memo, &mut part);
        sub_accounts(ctx, &master, &mut memo, &mut part);
        lock(&self.memos).insert(address, memo);
        Ok(Snapshot { as_of: master.at, positions: part.positions, claimed: Vec::new(), warnings: part.warnings })
    }
}

impl Hyperliquid {
    /// Holds the lock while loading so that parallel accounts wait for one answer.
    fn marks(&self, ctx: &Ctx) -> Result<Arc<Marks>> {
        let mut cached = lock(&self.marks);
        if let Some((at, marks)) = &*cached
            && now().saturating_sub(*at) < MARKS_AGE
        {
            return Ok(marks.clone());
        }
        let marks = Arc::new(Marks::load(ctx)?);
        *cached = Some((now(), marks.clone()));
        Ok(marks)
    }
}

fn rewards(ctx: &Ctx, master: &Account, memo: &mut Memo, part: &mut Part) {
    if !ctx.manual && memo.no_rewards.is_some_and(|at| now().saturating_sub(at) < SLOW_AGE) {
        return;
    }
    let read = user_info(&ctx.http, "referral", master.address).map(|r| reward_position(master, r));
    if let Ok(position) = &read {
        memo.no_rewards = position.is_none().then_some(master.at);
    }
    master.add(part, "rewards", "미수령 보상", read);
}

fn reward_position(master: &Account, r: Referral) -> Option<Position> {
    let mut amounts: Vec<(u32, f64)> = r.token_to_state.iter().map(|(t, s)| (*t, s.unclaimed_rewards.0)).collect();
    if amounts.iter().all(|a| a.0 != USDC) {
        amounts.push((USDC, r.unclaimed_rewards.0));
    }
    let rows = amounts.into_iter().filter_map(|(token, amount)| {
        let mut h = master.token_row(token, amount)?.note("추천 보상");
        h.role = Role::Reward;
        Some(h)
    });
    master.position("rewards", Kind::Rewards, "미수령 보상", rows.collect())
}

/// Every sub-account is an account of its own with its own mode. Large sets are filled in over several refreshes:
/// first a cheap total for each unseen one, then details, oldest first.
fn sub_accounts(ctx: &Ctx, master: &Account, memo: &mut Memo, part: &mut Part) {
    let is_sub = |p: &&Position| owner(p) != Some(master.address);
    let mut listed = false;
    let none_lately = memo.subs.as_ref().is_some_and(|(at, s)| s.is_empty() && now().saturating_sub(*at) < SLOW_AGE);
    if ctx.manual || !none_lately {
        match user_info::<Option<Vec<SubAccount>>>(&ctx.http, "subAccounts", master.address) {
            Ok(subs) => {
                memo.subs = Some((now(), subs.unwrap_or_default()));
                listed = true;
            }
            Err(e) => {
                part.warnings.push(format!("하위 계정 목록: {e}"));
                if memo.subs.is_none() {
                    part.positions.extend(master.prev.iter().filter(is_sub).cloned());
                    return;
                }
            }
        }
    }
    let subs = memo.subs.as_ref().map_or(&[][..], |(_, s)| s);
    let mut budget = SUB_BUDGET;
    let mut known: HashMap<Address, Vec<Position>> = HashMap::new();
    for p in master.prev.iter().filter(is_sub) {
        if let Some(sub) = owner(p) {
            known.entry(sub).or_default().push(p.clone());
        }
    }
    let account = |sub: &'_ SubAccount| (sub.sub_account_user, format!("하위 계정 {}", sub.name));
    let mut current = HashSet::new();

    // Totals of unseen ones and of those that were empty a while ago.
    for sub in subs {
        let (address, name) = account(sub);
        let still_empty = memo.empty.get(&address).is_some_and(|at| now().saturating_sub(*at) < EMPTY_AGE)
            && !(listed && sub.shows_funds(master.marks));
        if known.contains_key(&address) || still_empty {
            continue;
        }
        if budget < HEAVY {
            break;
        }
        budget -= HEAVY;
        let sub = Account { address, name: &name, at: now(), ..*master };
        match sub.read_total(ctx) {
            Ok(total) if total.positions.is_empty() => {
                memo.empty.insert(address, sub.at);
            }
            Ok(total) => {
                memo.empty.remove(&address);
                known.insert(address, total.positions);
            }
            Err(e) => part.warnings.push(format!("{name}: {e}")),
        }
    }

    let mut filled: Vec<&SubAccount> = subs.iter().filter(|s| known.contains_key(&s.sub_account_user)).collect();
    filled.sort_by_key(|s| {
        let positions = &known[&s.sub_account_user];
        (!positions.iter().any(is_total), positions.iter().map(|p| p.as_of).min())
    });
    let cost = 4.0 * HEAVY + LIGHT * (1 + master.dexes.len()) as f64;
    for sub in filled {
        if budget < cost {
            break;
        }
        budget -= cost;
        let (address, name) = account(sub);
        let sub = Account { address, name: &name, at: now(), ..*master };
        match sub.read(ctx) {
            // A complete total beats incomplete details.
            Ok(read) if read.incomplete && !read.positions.iter().any(is_total) && known[&address].iter().any(is_total) => {
                part.warnings.extend(read.warnings);
            }
            Ok(read) => {
                if read.positions.is_empty() && read.warnings.is_empty() {
                    memo.empty.insert(address, sub.at);
                }
                current.insert(address);
                part.warnings.extend(read.warnings);
                known.insert(address, read.positions);
            }
            Err(e) => part.warnings.push(format!("{name}: {e}")),
        }
    }

    // Older details carry their own time; only missing ones are worth a warning.
    let waiting = subs
        .iter()
        .map(|s| s.sub_account_user)
        .filter(|a| !current.contains(a) && !memo.empty.contains_key(a) && known.get(a).is_none_or(|p| p.iter().any(is_total)))
        .count();
    if waiting > 0 {
        part.warnings.push(format!("하위 계정 {}개 중 {waiting}개의 세부 내역은 다음 갱신에서 읽습니다", subs.len()));
    }
    part.positions.extend(subs.iter().filter_map(|s| known.remove(&s.sub_account_user)).flatten());
}

/// Only the exchange's total is known, no details yet.
fn is_total(p: &Position) -> bool {
    p.id.ends_with(":summary")
}
