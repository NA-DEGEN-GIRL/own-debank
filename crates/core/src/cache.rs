use crate::{Error, Result, now};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fs, io::Write, path::{Path, PathBuf}};

/// Write to a temp file, then rename, so a crash never leaves half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let r = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Small JSON cache for slow-moving public data (pool lists, metadata). Not for account data.
#[derive(Clone)]
pub struct Cache(PathBuf);
#[derive(Serialize, Deserialize)]
struct Entry<T> {
    at: u64,
    v: T,
}
impl Cache {
    pub fn new(dir: PathBuf) -> Self {
        Self(dir)
    }
    fn path(&self, key: &str) -> PathBuf {
        let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        self.0.join(safe + ".json")
    }
    /// Value and its age in seconds. An entry from the future (the clock was wrong) counts as old, not as fresh.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<(T, u64)> {
        let e: Entry<T> = serde_json::from_slice(&fs::read(self.path(key)).ok()?).ok()?;
        Some((e.v, now().abs_diff(e.at)))
    }
    pub fn put<T: Serialize>(&self, key: &str, v: &T) {
        if let Ok(b) = serde_json::to_vec(&Entry { at: now(), v }) {
            let _ = write_atomic(&self.path(key), &b);
        }
    }
    /// Fresh cached value, else load; if loading fails, a stale value is better than none.
    pub fn get_or<T: Serialize + DeserializeOwned>(
        &self, key: &str, max_age: u64, load: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let old = self.get::<T>(key);
        if let Some((v, age)) = old {
            if age <= max_age {
                return Ok(v);
            }
            return Ok(match load() {
                Ok(n) => { self.put(key, &n); n }
                Err(_) => v,
            });
        }
        let v = load().map_err(|e: Error| e)?;
        self.put(key, &v);
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_from_the_future_are_old() {
        let dir = std::env::temp_dir().join(format!("odb-cache-{}", std::process::id()));
        let c = Cache::new(dir.clone());
        fs::create_dir_all(&dir).unwrap();
        fs::write(c.path("k"), format!(r#"{{"at":{},"v":1}}"#, now() + 1_000_000)).unwrap();
        assert_eq!(c.get_or("k", 60, || Ok(2)).unwrap(), 2);
        assert_eq!(c.get_or("k", 60, || Ok(3)).unwrap(), 2);
        let _ = fs::remove_dir_all(dir);
    }
}
