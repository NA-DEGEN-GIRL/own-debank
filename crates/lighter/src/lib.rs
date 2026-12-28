//! Lighter, a perp and spot exchange with two separate deployments: Core and Robinhood Chain.
//! Accounts, asset ids and balances of one mean nothing on the other.
mod api;
mod build;
#[cfg(test)]
mod tests;

use api::{Account, Api, Asset, Mark, Pool, Withdrawal};
use odb_core::{Address, Ctx, Error, Result, Snapshot, Source, cache::Cache, now};
use serde::{Serialize, de::DeserializeOwned};
use std::{cmp::Reverse, collections::{BTreeMap, BTreeSet}, sync::Arc};

/// Prices and pool data younger than this (seconds) are shared by the accounts of one refresh.
const SHARED_AGE: u64 = 30;
/// Withdrawals reach L1 within hours; an account idle for longer has none in flight.
const WITHDRAWAL_WINDOW: u64 = 3 * 86400;
/// Each check costs one of 60 requests per minute.
const MAX_WITHDRAWAL_CHECKS: usize = 8;

const APP_URL: &str = "https://app.lighter.xyz";

struct Deployment {
    id: &'static str,
    name: &'static str,
    base_url: &'static str,
    /// Collateral token, asset id 3 on both.
    base_symbol: &'static str,
    /// Pool index and asset id of LIT staking.
    staking: Option<(u64, u64)>,
    /// `withdraw/history` works without a login.
    public_withdrawals: bool,
}

const CORE: Deployment = Deployment {
    id: "lighter",
    name: "Lighter",
    base_url: "https://mainnet.zklighter.elliot.ai",
    base_symbol: "USDC",
    staking: Some((281474976624800, 2)),
    public_withdrawals: true,
};
const ROBINHOOD: Deployment = Deployment {
    id: "lighter-rh",
    name: "Lighter (Robinhood)",
    base_url: "https://api.rh.lighter.xyz",
    base_symbol: "USDG",
    staking: None,
    public_withdrawals: false,
};

/// Every source this crate provides.
pub fn sources() -> Vec<Arc<dyn Source>> {
    vec![Arc::new(CORE), Arc::new(ROBINHOOD)]
}

/// A value and when it was read.
struct Timed<T> {
    v: T,
    at: u64,
}

/// Everything read for one address, ready to be turned into positions.
struct Read {
    at: u64,
    accounts: BTreeMap<u64, Account>,
    /// Some accounts of the address are missing.
    incomplete: bool,
    /// None when never read.
    assets: Option<Timed<Vec<Asset>>>,
    /// Pools that were never read are absent.
    pools: BTreeMap<u64, Timed<Pool>>,
    /// Accounts whose withdrawals could not be read hold None.
    withdrawals: BTreeMap<u64, Option<Vec<Withdrawal>>>,
    /// None when they could not be read.
    marks: Option<BTreeMap<u64, Mark>>,
    warnings: Vec<String>,
}

/// Reads public data through the cache. A failed read falls back to the last known value with its real time.
fn shared<T: Serialize + DeserializeOwned>(
    cache: &Cache, key: &str, load: impl FnOnce() -> Result<T>,
) -> (Option<Timed<T>>, Option<Error>) {
    let old = cache.get(key).map(|(v, age)| Timed { v, at: now().saturating_sub(age) });
    if old.as_ref().is_some_and(|o| now().saturating_sub(o.at) <= SHARED_AGE) {
        return (old, None);
    }
    match load() {
        Ok(v) => {
            cache.put(key, &v);
            (Some(Timed { v, at: now() }), None)
        }
        Err(e) => (old, Some(e)),
    }
}

impl Deployment {
    fn read(&self, ctx: &Ctx, owner: Address, prev: Option<&Snapshot>) -> Result<Read> {
        let api = Api { http: &ctx.http, base: self.base_url };
        let (accounts, missing) = api.accounts(owner)?;
        let mut r = Read {
            at: now(),
            accounts,
            incomplete: missing.is_some(),
            assets: None,
            pools: BTreeMap::new(),
            withdrawals: BTreeMap::new(),
            marks: Some(BTreeMap::new()),
            warnings: missing.map(|e| format!("일부 하위 계정을 읽지 못했습니다: {e}")).into_iter().collect(),
        };
        if r.accounts.is_empty() {
            return Ok(r);
        }
        // Balances first: a withdrawal made in between is then counted twice for one refresh instead of vanishing.
        self.read_withdrawals(api, prev, &mut r);

        let (assets, err) = shared(&ctx.cache, &format!("{}-assets", self.id), || api.assets());
        r.assets = assets;
        r.warnings.extend(err.map(|e| format!("자산 시세를 갱신하지 못했습니다: {e}")));

        let own = || r.accounts.values().filter(|a| a.is_own());
        let held: BTreeSet<u64> =
            own().flat_map(|a| &a.shares).filter(|s| s.shares_amount > 0).map(|s| s.public_pool_index).collect();
        for index in held {
            let staking = self.staking.is_some_and(|s| s.0 == index);
            let (pool, err) = shared(&ctx.cache, &format!("{}-pool-{index}", self.id), || api.pool(index, staking));
            r.pools.extend(pool.map(|p| (index, p)));
            r.warnings.extend(err.map(|e| format!("풀 #{index} 가치를 갱신하지 못했습니다: {e}")));
        }

        let markets: BTreeSet<u64> =
            own().flat_map(|a| &a.bo_positions).filter(|p| p.size > 0.0).map(|p| p.market_id).collect();
        if !markets.is_empty() {
            match api.marks(markets.into_iter()) {
                Ok(m) => r.marks = Some(m),
                Err(e) => {
                    r.marks = None;
                    r.warnings.push(format!("바이너리 옵션 시세를 갱신하지 못했습니다: {e}"));
                }
            }
        }
        Ok(r)
    }

    /// Withdrawn amounts leave every balance field at once but take hours to arrive on L1.
    fn read_withdrawals(&self, api: Api, prev: Option<&Snapshot>, r: &mut Read) {
        if !self.public_withdrawals {
            return;
        }
        let since = r.at.saturating_sub(WITHDRAWAL_WINDOW) * 1_000_000;
        let known = |a: &Account| self.previous(prev, a.index, build::WITHDRAWALS).is_some();
        let mut due: Vec<&Account> =
            r.accounts.values().filter(|a| a.is_own() && (a.transaction_time >= since || known(a))).collect();
        due.sort_by_key(|a| Reverse((known(a), a.transaction_time)));
        let mut failed = None;
        for (i, a) in due.iter().enumerate() {
            let rows = match i {
                0..MAX_WITHDRAWAL_CHECKS => api.withdrawals(a.index),
                _ => Err(Error::other("계정이 많아 생략")),
            };
            r.withdrawals.insert(a.index, rows.map_err(|e| failed = Some(e)).ok());
        }
        r.warnings.extend(failed.map(|e| format!("일부 계정의 진행 중인 출금을 확인하지 못했습니다: {e}")));
    }
}

impl Source for Deployment {
    fn id(&self) -> &str {
        self.id
    }
    fn label(&self) -> &str {
        self.name
    }
    /// The limit is 60 requests per minute and IP for all accounts together.
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        Ok(build::build(self, &self.read(ctx, account, prev)?, prev))
    }
}
