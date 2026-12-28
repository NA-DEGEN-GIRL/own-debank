//! Files under the data directory. Anything unreadable counts as missing.
use crate::{Settings, history::Point};
use odb_core::{Address, Error, Price, Result, Snapshot, TokenRef, cache::write_atomic};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf}, sync::Arc};

/// State of one source for one account.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub tried: u64,
    /// Last failure; empty after a success.
    pub error: String,
    /// Counts up to `SETTLED`; see `Entry::settled`.
    pub good: u8,
    pub snapshot: Option<Arc<Snapshot>>,
}
const SETTLED: u8 = 3;
impl Entry {
    pub fn succeed(&mut self, snapshot: Snapshot) {
        self.good = if snapshot.warnings.is_empty() { SETTLED } else { self.good.saturating_add(1).min(SETTLED) };
        self.error.clear();
        self.snapshot = Some(Arc::new(snapshot));
    }
    /// A first read with warnings may lack parts that later appear as a false gain, so history waits
    /// for one clean read, or for several when the warning seems permanent.
    pub fn settled(&self) -> bool {
        self.good >= SETTLED
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PriceBook {
    /// Last successful fetch.
    pub at: u64,
    pub usd_krw: Option<f64>,
    pub krw_at: u64,
    pub map: HashMap<TokenRef, Price>,
}

pub struct Store {
    dir: PathBuf,
}
impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.dir.join("cache")
    }
    fn account_dir(&self, a: Address) -> PathBuf {
        self.dir.join("accounts").join(a.to_string())
    }

    pub fn load_settings(&self) -> Settings {
        let path = self.dir.join("settings.json");
        let Ok(bytes) = fs::read(&path) else { return Settings::default() };
        let mut s: Settings = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            // The next save would otherwise destroy the user's address list.
            let _ = fs::copy(&path, self.dir.join("settings.corrupt.json"));
            Settings::default()
        });
        // A file edited by hand must not count an account twice.
        let mut seen = HashSet::new();
        s.accounts.retain(|a| seen.insert(a.address));
        s
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        write_atomic(&self.dir.join("settings.json"), &serde_json::to_vec_pretty(s)?)
            .map_err(|_| Error::other("설정을 저장하지 못했습니다"))
    }

    pub fn load_entry(&self, a: Address, source: &str) -> Option<Entry> {
        read(&self.account_dir(a).join(format!("{source}.json")))
    }
    pub fn save_entry(&self, a: Address, source: &str, e: &Entry) {
        write(&self.account_dir(a).join(format!("{source}.json")), e);
    }
    pub fn remove_account(&self, a: Address) {
        let _ = fs::remove_dir_all(self.account_dir(a));
        // Some sources keep per-address scan results in the shared cache.
        let name = a.to_string();
        for f in fs::read_dir(self.cache_dir()).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().contains(&name) {
                let _ = fs::remove_file(f.path());
            }
        }
    }

    pub fn load_prices(&self) -> PriceBook {
        read(&self.dir.join("prices.json")).unwrap_or_default()
    }
    pub fn save_prices(&self, p: &PriceBook) {
        write(&self.dir.join("prices.json"), p);
    }
    pub fn load_history(&self) -> Vec<Point> {
        read(&self.dir.join("history.json")).unwrap_or_default()
    }
    pub fn save_history(&self, h: &[Point]) {
        write(&self.dir.join("history.json"), h);
    }
}
fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
/// Best effort: these files only speed up the next start, and memory stays correct.
fn write<T: Serialize + ?Sized>(path: &Path, v: &T) {
    if let Ok(b) = serde_json::to_vec(v) {
        let _ = write_atomic(path, &b);
    }
}
