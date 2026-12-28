use crate::UrlDeriver;
use odb_core::{Address, Error, Result, TokenRef, chains};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// No `Debug`: the URLs and the key are secrets.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub accounts: Vec<Account>,
    pub quicknode_url: String,
    /// Chain id to RPC URL; tried before the QuickNode one.
    pub rpc_overrides: BTreeMap<u64, String>,
    pub zerion_key: String,
    pub disabled_chains: Vec<u64>,
    pub custom_tokens: Vec<TokenRef>,
    pub currency: Currency,
    pub hide_small_usd: f64,
    /// 0 = off.
    pub auto_refresh_secs: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            quicknode_url: String::new(),
            rpc_overrides: BTreeMap::new(),
            zerion_key: String::new(),
            disabled_chains: Vec::new(),
            custom_tokens: Vec::new(),
            currency: Currency::Usd,
            hide_small_usd: 1.0,
            auto_refresh_secs: 300,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub address: Address,
    #[serde(default)]
    pub label: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Currency {
    #[default]
    Usd,
    Krw,
}

const MIN_AUTO_REFRESH: u64 = 30;

impl Settings {
    /// Trims and checks user input. Error texts never repeat a URL.
    pub(crate) fn validated(mut self, derive: UrlDeriver) -> Result<Self> {
        let mut seen = HashSet::new();
        for a in &mut self.accounts {
            a.label = a.label.trim().to_owned();
            if a.address.is_zero() || !seen.insert(a.address) {
                return Err(Error::other(format!("잘못되었거나 중복된 주소입니다: {}", a.address.short())));
            }
        }
        self.quicknode_url = self.quicknode_url.trim().to_owned();
        if !self.quicknode_url.is_empty() && (!is_http(&self.quicknode_url) || derive(&self.quicknode_url).is_empty()) {
            return Err(Error::other("QuickNode URL 형식이 올바르지 않습니다"));
        }
        self.rpc_overrides.values_mut().for_each(|u| *u = u.trim().to_owned());
        self.rpc_overrides.retain(|_, u| !u.is_empty());
        if let Some((c, _)) = self.rpc_overrides.iter().find(|(c, u)| chains::chain(**c).is_none() || !is_http(u)) {
            return Err(Error::other(format!("체인 {c}의 RPC URL이 올바르지 않습니다")));
        }
        self.zerion_key = self.zerion_key.trim().to_owned();
        self.disabled_chains.sort_unstable();
        self.disabled_chains.dedup();
        self.custom_tokens.sort_unstable();
        self.custom_tokens.dedup();
        if let Some(t) = self.custom_tokens.iter().find(|t| t.address.is_zero() || chains::chain(t.chain).is_none()) {
            return Err(Error::other(format!("지원하지 않는 토큰입니다: {t}")));
        }
        if !self.hide_small_usd.is_finite() || self.hide_small_usd < 0.0 {
            return Err(Error::other("소액 숨김 기준이 올바르지 않습니다"));
        }
        if self.auto_refresh_secs != 0 {
            self.auto_refresh_secs = self.auto_refresh_secs.max(MIN_AUTO_REFRESH);
        }
        Ok(self)
    }

    pub(crate) fn enabled_chains(&self) -> Vec<u64> {
        chains::CHAINS.iter().map(|c| c.id).filter(|c| !self.disabled_chains.contains(c)).collect()
    }

    pub(crate) fn rpc_urls(&self, derive: UrlDeriver) -> HashMap<u64, Vec<String>> {
        let mut urls = if self.quicknode_url.is_empty() { HashMap::new() } else { derive(&self.quicknode_url) };
        for (c, u) in &self.rpc_overrides {
            urls.entry(*c).or_default().insert(0, u.clone());
        }
        urls
    }
}
fn is_http(u: &str) -> bool {
    u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).is_some_and(|r| !r.is_empty())
        && !u.contains(char::is_whitespace)
}
