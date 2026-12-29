use crate::{Error, Result};
use serde_json::Value;
use std::{collections::HashMap, sync::Mutex, thread::sleep, time::{Duration, Instant}};

const TIMEOUT: Duration = Duration::from_secs(25);
/// Shorter: another endpoint can take over.
const RPC_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: u64 = 24 * 1024 * 1024;
/// Per connection and direction, kept while it is idle.
const BUFFER: usize = 32 * 1024;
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
    // An account costs 12 of its 200.
    ("api.fluid.instadapp.io", 180.0),
    ("coins.llama.fi", 240.0),
];
/// All chains of a QuickNode account share its limit, which is per second (125 on the Accelerate plan). Part of it is
/// left to the user's other programs. Smaller plans answer 429, which halves the rate.
const QUICKNODE: &str = "quiknode.pro";
const QUICKNODE_LIMIT: Limit = Limit { per_sec: 80.0, burst: 20.0 };
const QUICKNODE_LEAST: f64 = 5.0;
/// Regained per second, so that a short collision with another program does not slow a whole day.
const QUICKNODE_REGAIN: f64 = 0.2;

#[derive(Clone, Copy)]
struct Limit {
    per_sec: f64,
    burst: f64,
}
/// Name and limit of the budget a host belongs to.
fn budget(host: &str) -> (&str, Limit) {
    if host.strip_suffix(QUICKNODE).is_some_and(|h| h.ends_with('.')) {
        return (QUICKNODE, QUICKNODE_LIMIT);
    }
    let per_min = LIMITS.iter().find(|l| l.0 == host).map_or(1200.0, |l| l.1);
    (host, Limit { per_sec: per_min / 60.0, burst: per_min })
}

struct Bucket {
    limit: Limit,
    /// Below zero: requests that wait for their turn.
    tokens: f64,
    per_sec: f64,
    at: Instant,
    blocked_until: Option<Instant>,
    slowed: Option<Instant>,
}
impl Bucket {
    fn new(limit: Limit, now: Instant) -> Self {
        Self { limit, tokens: limit.burst, per_sec: limit.per_sec, at: now, blocked_until: None, slowed: None }
    }
    /// Takes the weight and returns how long to wait before sending; `None` when that is longer than `most`.
    fn take(&mut self, weight: f64, now: Instant, most: Duration) -> Option<Duration> {
        let passed = now.duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + passed * self.per_sec).min(self.limit.burst);
        self.per_sec = (self.per_sec + passed * QUICKNODE_REGAIN).min(self.limit.per_sec);
        let left = self.tokens - weight.min(self.limit.burst);
        let turn = Duration::from_secs_f64((-left / self.per_sec).max(0.0));
        let wait = turn.max(self.blocked(now));
        (wait <= most).then(|| {
            self.tokens = left;
            wait
        })
    }
    fn blocked(&self, now: Instant) -> Duration {
        self.blocked_until.map_or(Duration::ZERO, |t| t.saturating_duration_since(now))
    }
    /// Half the rate. Answers to requests sent before the last time do not count again.
    fn slow_down(&mut self, now: Instant) {
        if self.slowed.is_none_or(|t| now.duration_since(t) > Duration::from_secs(2)) {
            self.per_sec = (self.per_sec / 2.0).max(QUICKNODE_LEAST);
            self.slowed = Some(now);
        }
    }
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
            // One refresh talks to about 30 hosts at once; a new connection costs two more round trips.
            .max_idle_connections(64)
            .max_idle_connections_per_host(8)
            .input_buffer_size(BUFFER)
            .output_buffer_size(BUFFER)
            .build()
            .into();
        Self { agent, buckets: Mutex::default() }
    }

    /// Wait for the host's budget, first come first served; fails instead of waiting longer than about a minute.
    fn acquire(&self, host: &str, weight: f64) -> Result<()> {
        const MOST: Duration = Duration::from_secs(65);
        let (name, limit) = budget(host);
        let start = Instant::now();
        let mut wait = {
            let mut map = self.lock();
            let b = map.entry(name.to_owned()).or_insert_with(|| Bucket::new(limit, start));
            b.take(weight, Instant::now(), MOST)
        };
        // The host may block us while we wait.
        while let Some(w) = wait.filter(|w| start.elapsed() + *w <= MOST) {
            if w.is_zero() {
                return Ok(());
            }
            sleep(w);
            wait = self.lock().get(name).map(|b| b.blocked(Instant::now()));
        }
        Err(Error::Http { status: 429, host: host.into(), body: "local budget".into() })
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
            let (name, now) = (budget(host).0, Instant::now());
            if let Some(b) = map.get_mut(name) {
                let pause = if lighter { 60 } else if name == QUICKNODE { 1 } else { 10 };
                b.blocked_until = Some(now + Duration::from_secs(retry.unwrap_or(pause).min(120)));
                if name == QUICKNODE {
                    b.slow_down(now);
                }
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
    pub fn post_once(&self, url: &str, body: &[u8], weight: f64) -> Result<Vec<u8>> {
        let host = host_of(url);
        if self.lock().get(budget(host).0).is_some_and(|b| !b.blocked(Instant::now()).is_zero()) {
            return Err(Error::Http { status: 429, host: host.into(), body: "blocked".into() });
        }
        self.send(url, &[], Some(body), weight, RPC_TIMEOUT)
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

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: Duration = Duration::from_secs(65);
    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn quicknode_chains_share_one_budget() {
        for h in ["name.quiknode.pro", "name.base-mainnet.quiknode.pro"] {
            assert_eq!(budget(h).0, QUICKNODE);
        }
        assert_eq!(budget("evilquiknode.pro").0, "evilquiknode.pro");
        assert_eq!(budget("api.rh.lighter.xyz").1.burst, 50.0);
    }

    #[test]
    fn requests_take_turns_at_the_rate() {
        let t = Instant::now();
        let mut b = Bucket::new(QUICKNODE_LIMIT, t);
        // One second's worth at once: the burst goes out now, the rest one by one.
        let waits: Vec<f64> = (0..100).map(|_| b.take(1.0, t, MOST).unwrap().as_secs_f64()).collect();
        assert!(waits[..20].iter().all(|w| *w == 0.0) && waits.is_sorted());
        assert!((waits[99] - 1.0).abs() < 1e-6, "{}", waits[99]);
        // Too long a queue is refused and takes nothing.
        assert!(b.take(1.0, t, secs(0.5)).is_none());
        assert!(b.take(1.0, t + secs(1.1), MOST).unwrap().is_zero());
        // More than the bucket holds still gets through.
        let mut small = Bucket::new(Limit { per_sec: 1.0, burst: 5.0 }, t);
        assert!(small.take(20.0, t, MOST).unwrap().is_zero());
    }

    #[test]
    fn a_smaller_plan_slows_down_and_recovers() {
        let t = Instant::now();
        let mut b = Bucket::new(QUICKNODE_LIMIT, t);
        // Answers to one burst count once.
        (0..10).for_each(|_| b.slow_down(t));
        assert_eq!(b.per_sec, 40.0);
        (1..20).for_each(|n| b.slow_down(t + secs(3.0 * n as f64)));
        assert_eq!(b.per_sec, QUICKNODE_LEAST);
        b.take(1.0, t + secs(3600.0), MOST);
        assert_eq!(b.per_sec, QUICKNODE_LIMIT.per_sec);
        b.blocked_until = Some(t + secs(3602.0));
        assert_eq!(b.take(1.0, t + secs(3601.0), MOST), Some(secs(1.0)));
    }
}
