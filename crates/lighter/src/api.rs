//! Typed subset of the public REST API, the same on both deployments.
use odb_core::{Address, Error, Result, http::Http};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

/// The API returns up to 1000 accounts per page.
const MAX_ACCOUNT_PAGES: usize = 5;
const NO_ACCOUNT: i64 = 21100;

#[derive(Deserialize)]
pub struct AccountPage {
    #[serde(deserialize_with = "list")]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct Account {
    pub index: u64,
    /// 0 master, 1 sub-account; anything else is a pool this address operates.
    pub account_type: u8,
    #[serde(default)]
    pub name: String,
    /// Microseconds of the last transaction.
    pub transaction_time: u64,
    /// Base collateral outside isolated positions. Negative when borrowing.
    #[serde(deserialize_with = "num")]
    pub collateral: f64,
    /// Collateral + isolated margin + unrealized PnL + binary options at cost.
    #[serde(deserialize_with = "num")]
    pub total_asset_value: f64,
    #[serde(deserialize_with = "list")]
    pub positions: Vec<PerpPosition>,
    #[serde(deserialize_with = "list")]
    pub bo_positions: Vec<OptionPosition>,
    #[serde(deserialize_with = "list")]
    pub assets: Vec<Balance>,
    #[serde(deserialize_with = "list")]
    pub shares: Vec<Share>,
    #[serde(deserialize_with = "list")]
    pub pending_unlocks: Vec<Unlock>,
    pub pool_info: Option<PoolInfo>,
}
impl Account {
    pub fn is_own(&self) -> bool {
        self.account_type <= 1
    }
}

#[derive(Deserialize)]
pub struct PerpPosition {
    pub symbol: String,
    #[serde(deserialize_with = "num")]
    pub initial_margin_fraction: f64,
    pub sign: i8,
    #[serde(deserialize_with = "num")]
    pub position: f64,
    #[serde(deserialize_with = "num")]
    pub avg_entry_price: f64,
    #[serde(deserialize_with = "num")]
    pub position_value: f64,
    #[serde(deserialize_with = "num")]
    pub unrealized_pnl: f64,
    #[serde(deserialize_with = "num")]
    pub liquidation_price: f64,
    /// Despite the name: positive = received. Left out before the first funding payment.
    #[serde(default, deserialize_with = "some_num")]
    pub total_funding_paid_out: Option<f64>,
    pub margin_mode: u8,
}

#[derive(Deserialize)]
pub struct OptionPosition {
    pub market_id: u64,
    pub sign: i8,
    #[serde(deserialize_with = "num")]
    pub size: f64,
    #[serde(deserialize_with = "num")]
    pub entry_quote: f64,
}

#[derive(Serialize, Deserialize)]
pub struct Balance {
    pub symbol: String,
    pub asset_id: u64,
    #[serde(deserialize_with = "num")]
    pub balance: f64,
    #[serde(deserialize_with = "num")]
    pub margin_balance: f64,
}

#[derive(Deserialize)]
pub struct Share {
    pub public_pool_index: u64,
    pub shares_amount: u64,
    #[serde(deserialize_with = "num")]
    pub entry_usdc: f64,
    /// USD for liquidity pools, LIT for the staking pool.
    #[serde(deserialize_with = "num")]
    pub principal_amount: f64,
}

#[derive(Deserialize)]
pub struct Unlock {
    /// Milliseconds.
    pub unlock_timestamp: u64,
    pub asset_index: u64,
    #[serde(deserialize_with = "num")]
    pub amount: f64,
}

#[derive(Deserialize)]
pub struct PoolInfo {
    pub operator_shares: u64,
    pub total_shares: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Asset {
    pub asset_id: u64,
    pub symbol: String,
    /// USD per token, `multiplier` already applied.
    #[serde(deserialize_with = "num")]
    pub index_price: f64,
}

#[derive(Serialize, Deserialize)]
pub struct Pool {
    pub account_index: u64,
    /// 2 user pool, 3 LLP, 4 LIT staking.
    pub account_type: u8,
    #[serde(default)]
    pub name: String,
    /// Percent of profit.
    #[serde(deserialize_with = "num")]
    pub operator_fee: f64,
    #[serde(deserialize_with = "num")]
    pub total_spot_value: f64,
    #[serde(deserialize_with = "num")]
    pub total_perps_value: f64,
    pub total_shares: u64,
    #[serde(deserialize_with = "list")]
    pub assets: Vec<Balance>,
}

#[derive(Deserialize)]
pub struct Withdrawal {
    pub asset_id: u64,
    #[serde(deserialize_with = "num")]
    pub amount: f64,
    pub status: String,
}

/// Up-side price of a binary-option market.
pub struct Mark {
    pub title: String,
    /// None when there is no two-sided book or trading has ended.
    pub up: Option<f64>,
}

/// Numbers arrive as decimal strings; our own cache writes them as plain numbers.
fn num<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Num {
        Number(f64),
        Text(String),
    }
    let v = match Num::deserialize(d)? {
        Num::Number(v) => v,
        Num::Text(s) => s.parse().map_err(serde::de::Error::custom)?,
    };
    if v.is_finite() { Ok(v) } else { Err(serde::de::Error::custom("not finite")) }
}

fn some_num<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    num(d).map(Some)
}

/// Go writes an empty slice as null.
fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> std::result::Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

fn is_no_account(e: &Error) -> bool {
    #[derive(Deserialize)]
    struct Body {
        code: i64,
    }
    matches!(e, Error::Http { status: 400, body, .. }
        if serde_json::from_str::<Body>(body).is_ok_and(|b| b.code == NO_ACCOUNT))
}

#[derive(Clone, Copy)]
pub struct Api<'a> {
    pub http: &'a Http,
    pub base: &'a str,
}

impl Api<'_> {
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Ok(serde_json::from_slice(&self.http.get(&format!("{}/api/v1/{path}", self.base), &[])?)?)
    }

    pub fn account_page(&self, owner: Address, cursor: Option<&str>) -> Result<AccountPage> {
        let mut path = format!("account?by=l1_address&value={owner}&active_only=true");
        if let Some(c) = cursor {
            path += "&cursor=";
            path += &c.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D");
        }
        self.get(&path)
    }

    /// Master, sub-accounts and operated pools by index; empty when the address has no account.
    /// The error is set when a later page is missing.
    pub fn accounts(&self, owner: Address) -> Result<(BTreeMap<u64, Account>, Option<Error>)> {
        let mut all = BTreeMap::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_ACCOUNT_PAGES {
            let page = match self.account_page(owner, cursor.as_deref()) {
                Ok(p) => p,
                // Also the answer for a page after the last account.
                Err(e) if is_no_account(&e) => return Ok((all, None)),
                Err(e) if all.is_empty() => return Err(e),
                Err(e) => return Ok((all, Some(e))),
            };
            all.extend(page.accounts.into_iter().map(|a| (a.index, a)));
            cursor = page.next_cursor.filter(|c| !c.is_empty());
            if cursor.is_none() {
                return Ok((all, None));
            }
        }
        Ok((all, Some(Error::other("하위 계정이 너무 많습니다"))))
    }

    pub fn assets(&self) -> Result<Vec<Asset>> {
        #[derive(Deserialize)]
        struct Body {
            asset_details: Vec<Asset>,
        }
        Ok(self.get::<Body>("assetDetails")?.asset_details)
    }

    pub fn pool(&self, index: u64, staking: bool) -> Result<Pool> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(deserialize_with = "list")]
            public_pools: Vec<Pool>,
        }
        let filter = if staking { "stake" } else { "all" };
        // `index` is an exclusive upper cursor. A pool the filter does not cover yields the next one below.
        self.get::<Body>(&format!("publicPoolsMetadata?filter={filter}&index={}&limit=1", index.saturating_add(1)))?
            .public_pools
            .into_iter()
            .find(|p| p.account_index == index && p.total_shares > 0)
            .ok_or_else(|| Error::decode("요청한 풀이 응답에 없습니다"))
    }

    /// Newest page only.
    pub fn withdrawals(&self, account: u64) -> Result<Vec<Withdrawal>> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(deserialize_with = "list")]
            withdraws: Vec<Withdrawal>,
        }
        Ok(self.get::<Body>(&format!("withdraw/history?account_index={account}"))?.withdraws)
    }

    pub fn marks(&self, markets: impl Iterator<Item = u64>) -> Result<BTreeMap<u64, Mark>> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(deserialize_with = "list")]
            events: Vec<Event>,
        }
        #[derive(Deserialize)]
        struct Event {
            title: String,
            #[serde(deserialize_with = "list")]
            order_books: Vec<Book>,
        }
        #[derive(Deserialize)]
        struct Book {
            market_id: u64,
            status: String,
            stats: Stats,
        }
        #[derive(Deserialize)]
        struct Stats {
            mid_price: String,
        }
        let ids: Vec<String> = markets.map(|m| m.to_string()).collect();
        let body: Body = self.get(&format!("events?market_ids={}", ids.join(",")))?;
        let mut out = BTreeMap::new();
        for e in body.events {
            for b in e.order_books {
                // Empty or "0" without a two-sided book.
                let up = b.stats.mid_price.parse().ok().filter(|p| b.status == "active" && *p > 0.0 && *p < 1.0);
                out.insert(b.market_id, Mark { title: e.title.clone(), up });
            }
        }
        Ok(out)
    }
}
