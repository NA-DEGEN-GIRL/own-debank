use crate::{Error, Result};
use serde_json::Value;
use std::{collections::HashMap, sync::Mutex, thread::sleep, time::{Duration, Instant}};

const TIMEOUT: Duration = Duration::from_secs(25);
/// Shorter: another endpoint can take over.
const RPC_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: u64 = 24 * 1024 * 1024;
/// Budgets per minute (request weight), kept a little under the documented limits. Shared by all accounts.
const LIMITS: &[(&str, f64)] = &[
    ("api.hyperliquid.xyz", 1100.0),
    ("mainnet.zklighter.elliot.ai", 50.0),
    ("api.rh.lighter.xyz", 50.0),
    // An account costs 2 of its 1500.
    ("api.arcus.xyz", 700.0),
    ("api.dexscreener.com", 240.0),
    ("api.coingecko.com", 5.0),
    ("api.morpho.org", 120.0),
    ("coins.llama.fi", 240.0),
];

struct Bucket {
    tokens: f64,
    at: Instant,
    blocked_until: Option<Instant>,
}

/// Pooled HTTPS client with per-host budgets.
pub struct Http {
    agent: ureq::Agent,
    buckets: Mutex<HashMap<String, Bucket>>,
}
impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}
pub fn host_of(url: &str) -> &str {
    let r = url.split_once("://").map_or(url, |x| x.1);
    let r = r.split(['/', '?', '#']).next().unwrap_or(r);
    r.rsplit_once('@').map_or(r, |x| x.1)
}

impl Http {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .user_agent("own-debank/0.1")
            .build()
            .into();
        Self { agent, buckets: Mutex::default() }
    }

    /// Wait for budget; fails instead of waiting longer than about a minute.
    fn acquire(&self, host: &str, weight: f64) -> Result<()> {
        let per_min = LIMITS.iter().find(|l| l.0 == host).map_or(1200.0, |l| l.1);
        let deadline = Instant::now() + Duration::from_secs(65);
        loop {
            let wait = {
                let mut map = self.lock();
                let now = Instant::now();
                let b = map.entry(host.to_owned()).or_insert(Bucket { tokens: per_min, at: now, blocked_until: None });
                b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * per_min / 60.0).min(per_min);
                b.at = now;
                let need = weight.min(per_min);
                match b.blocked_until.filter(|t| *t > now) {
                    Some(t) => t - now,
                    None if b.tokens >= need => {
                        b.tokens -= need;
                        return Ok(());
                    }
                    None => Duration::from_secs_f64((need - b.tokens) * 60.0 / per_min),
                }
            };
            if Instant::now() + wait > deadline {
                return Err(Error::Http { status: 429, host: host.into(), body: "local budget".into() });
            }
            sleep(wait.max(Duration::from_millis(5)));
        }
    }

    fn send(&self, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, weight: f64, timeout: Duration) -> Result<Vec<u8>> {
        let host = host_of(url);
        self.acquire(host, weight)?;
        // ureq error texts may include the URL, which can hold a key: replace them.
        let net = |e: ureq::Error| {
            let kind = match e {
                ureq::Error::Timeout(_) => "시간 초과",
                ureq::Error::HostNotFound => "서버를 찾을 수 없음",
                ureq::Error::ConnectionFailed | ureq::Error::Io(_) => "연결 실패",
                ureq::Error::BodyExceedsLimit(_) => "응답이 너무 큼",
                ureq::Error::BadUri(_) => "잘못된 URL",
                _ => "요청 실패",
            };
            Error::Network(format!("{host} {kind}"))
        };
        let mut res = match body {
            Some(b) => {
                let mut r = self.agent.post(url).config().timeout_global(Some(timeout)).build().header("Content-Type", "application/json");
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.send(b)
            }
            None => {
                let mut r = self.agent.get(url).header("Accept", "application/json");
                for (k, v) in headers {
                    r = r.header(*k, *v);
                }
                r.call()
            }
        }
        .map_err(net)?;
        // Lighter also signals its limit with 405 and then blocks for a minute.
        let lighter = host.contains("lighter");
        let status = match res.status().as_u16() {
            405 if lighter => 429,
            s => s,
        };
        let retry = res.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let data = res.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(net)?;
        if (200..300).contains(&status) {
            return Ok(data);
        }
        if status == 429 {
            let mut map = self.lock();
            if let Some(b) = map.get_mut(host) {
                b.blocked_until = Some(Instant::now() + Duration::from_secs(retry.unwrap_or(if lighter { 60 } else { 10 }).min(120)));
            }
        }
        let body = String::from_utf8_lossy(&data[..data.len().min(600)]).into_owned();
        Err(Error::Http { status, host: host.into(), body })
    }

    /// GET, one retry on network errors and 5xx. Returns raw bytes for typed parsing.
    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
        self.retry(|| self.send(url, headers, None, 1.0, TIMEOUT))
    }
    /// POST JSON (idempotent queries only). `weight` counts against the host budget.
    pub fn post(&self, url: &str, body: &Value, weight: f64) -> Result<Vec<u8>> {
        let b = serde_json::to_vec(body)?;
        self.retry(|| self.send(url, &[], Some(&b), weight, TIMEOUT))
    }
    /// Single attempt; the RPC pool does its own rotation.
    /// Fails at once when the host is blocked, so that the next endpoint gets its turn.
    pub fn post_once(&self, url: &str, body: &[u8]) -> Result<Vec<u8>> {
        let host = host_of(url);
        let blocked = self.lock().get(host).and_then(|b| b.blocked_until).is_some_and(|t| t > Instant::now());
        if blocked {
            return Err(Error::Http { status: 429, host: host.into(), body: "blocked".into() });
        }
        self.send(url, &[], Some(body), 1.0, RPC_TIMEOUT)
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Bucket>> {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn retry(&self, f: impl Fn() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
        match f() {
            Err(Error::Network(_) | Error::Http { status: 500..=599, .. }) => {
                sleep(Duration::from_millis(400));
                f()
            }
            r => r,
        }
    }
}
