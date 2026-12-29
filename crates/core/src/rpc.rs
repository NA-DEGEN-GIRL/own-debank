use crate::{Address, Error, Result, U256, abi::{Call, Data, hex, unhex}, chains, http::Http, now};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant},
};

pub const MULTICALL3: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";

/// Endpoint states; any other value is the time (unix seconds) of the next chain id check.
const GOOD: u64 = u64::MAX;
const WRONG_CHAIN: u64 = u64::MAX - 1;
const RECHECK: u64 = 60;
/// All sources ask for the latest block of the same chains within moments.
const BLOCK_AGE: Duration = Duration::from_secs(3);

struct Endpoint {
    url: String,
    state: AtomicU64,
}

/// JSON-RPC with fallback: user endpoints first, then the built-in public ones.
pub struct RpcPool {
    http: Arc<Http>,
    chains: HashMap<u64, Vec<Endpoint>>,
    blocks: Mutex<HashMap<u64, (Instant, u64)>>,
}

#[derive(Clone)]
pub struct Sub {
    pub to: Address,
    pub data: Vec<u8>,
}
impl Sub {
    pub fn new(to: Address, call: Call) -> Self {
        Self { to, data: call.0 }
    }
}

impl RpcPool {
    /// `user` maps a chain id to the user's own URLs (for example derived QuickNode hosts).
    pub fn new(http: Arc<Http>, user: &HashMap<u64, Vec<String>>) -> Self {
        let chains = chains::CHAINS.iter().map(|c| {
            let mine = user.get(&c.id).into_iter().flatten().map(|u| Endpoint { url: u.clone(), state: AtomicU64::new(0) });
            let public = c.rpcs.iter().map(|u| Endpoint { url: (*u).into(), state: AtomicU64::new(GOOD) });
            (c.id, mine.chain(public).collect())
        });
        Self { http, chains: chains.collect(), blocks: Mutex::default() }
    }

    fn usable(&self, chain: u64, e: &Endpoint) -> bool {
        match e.state.load(Ordering::Relaxed) {
            GOOD => true,
            WRONG_CHAIN => false,
            next if now() < next => false,
            _ => match self.post(&e.url, &[("eth_chainId", json!([]))]).and_then(|mut r| r.remove(0)) {
                Ok(v) => {
                    let ok = v.as_str() == Some(&format!("0x{chain:x}"));
                    e.state.store(if ok { GOOD } else { WRONG_CHAIN }, Ordering::Relaxed);
                    ok
                }
                Err(_) => {
                    e.state.store(now() + RECHECK, Ordering::Relaxed);
                    false
                }
            },
        }
    }

    fn post(&self, url: &str, calls: &[(&str, Value)]) -> Result<Vec<Result<Value>>> {
        let one = |i: usize| json!({"jsonrpc":"2.0","id":i,"method":calls[i].0,"params":calls[i].1});
        let body = if calls.len() == 1 { one(0) } else { Value::Array((0..calls.len()).map(one).collect()) };
        let bytes = self.http.post_once(url, &serde_json::to_vec(&body)?, calls.len() as f64)?;
        let v: Value = serde_json::from_slice(&bytes)?;
        let err = |e: &Value| Error::Rpc {
            code: e["code"].as_i64().unwrap_or(0),
            message: redact(e["message"].as_str().unwrap_or(""), url).chars().take(200).collect(),
        };
        let items = match v {
            Value::Array(a) => a,
            Value::Object(ref o) if calls.len() > 1 && o.contains_key("error") => return Err(err(&v["error"])),
            v => vec![v],
        };
        let mut out: Vec<Result<Value>> = calls.iter().map(|_| Err(Error::decode("RPC 응답 누락"))).collect();
        for mut it in items {
            // Some RPCs answer batches out of order: match by id.
            let Some(slot) = (if calls.len() == 1 { Some(0) } else { it["id"].as_u64().map(|i| i as usize) })
                .and_then(|i| out.get_mut(i)) else { continue };
            *slot = if it["error"].is_object() { Err(err(&it["error"])) }
                else if it.get("result").is_some() { Ok(it["result"].take()) }
                else { Err(Error::decode("RPC result 없음")) };
        }
        Ok(out)
    }

    /// Try endpoints in order. Errors that every node would repeat (revert, split) return at once.
    pub fn call(&self, chain: u64, method: &str, params: Value) -> Result<Value> {
        self.batch(chain, &[(method, params)])?.remove(0)
    }

    /// JSON-RPC batch on a single endpoint. Outer `Err` when no endpoint answered.
    pub fn batch(&self, chain: u64, calls: &[(&str, Value)]) -> Result<Vec<Result<Value>>> {
        if calls.is_empty() {
            return Ok(Vec::new());
        }
        let eps = self.chains.get(&chain).ok_or_else(|| Error::other(format!("지원하지 않는 체인 {chain}")))?;
        let mut last = Error::other(format!("{} RPC를 쓸 수 없습니다", chains::chain_name(chain)));
        let mut partial = None;
        for e in eps {
            if !self.usable(chain, e) {
                continue;
            }
            match self.post(&e.url, calls) {
                Ok(r) => {
                    let bad = r.iter().filter_map(|x| x.as_ref().err()).find(|x| !is_final(x)).cloned();
                    match bad {
                        None => return Ok(r),
                        // Splitting may still help, whatever the other nodes say.
                        Some(x) if !last.wants_split() => last = x,
                        Some(_) => {}
                    }
                    if r.iter().any(|x| x.is_ok()) && partial.is_none() {
                        partial = Some(r);
                    }
                }
                Err(x) if x.wants_split() => {
                    last = x;
                }
                Err(x) => {
                    if !last.wants_split() {
                        last = x;
                    }
                }
            }
        }
        partial.ok_or(last)
    }

    /// The latest block, or the one of a few seconds ago.
    pub fn block_number(&self, chain: u64) -> Result<u64> {
        if let Some((_, block)) = self.blocks().get(&chain).filter(|b| b.0.elapsed() < BLOCK_AGE) {
            return Ok(*block);
        }
        let asked = Instant::now();
        let v = self.call(chain, "eth_blockNumber", json!([]))?;
        let block = u64::from_str_radix(v.as_str().unwrap_or("").trim_start_matches("0x"), 16).map_err(Error::decode)?;
        self.blocks().insert(chain, (asked, block));
        Ok(block)
    }
    /// After a node did not know the block.
    pub fn forget_block(&self, chain: u64) {
        self.blocks().remove(&chain);
    }
    fn blocks(&self) -> MutexGuard<'_, HashMap<u64, (Instant, u64)>> {
        self.blocks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `block`: "latest" or a hex number.
    pub fn eth_call(&self, chain: u64, to: Address, data: &[u8], block: &str) -> Result<Vec<u8>> {
        let v = self.call(chain, "eth_call", json!([{"to": to, "data": hex(data)}, block]))?;
        unhex(v.as_str().ok_or_else(|| Error::decode("eth_call"))?)
    }

    /// Multicall3 aggregate3 with allowFailure. A `None` entry means the sub-call FAILED or returned nothing:
    /// treat as unknown, never as zero. Splits itself on size/gas errors. All parts use `block`.
    pub fn multicall(&self, chain: u64, calls: &[Sub], block: &str) -> Result<Vec<Option<Vec<u8>>>> {
        let mut out = Vec::with_capacity(calls.len());
        for part in calls.chunks(300) {
            self.multicall_part(chain, part, block, &mut out)?;
        }
        Ok(out)
    }
    fn multicall_part(&self, chain: u64, calls: &[Sub], block: &str, out: &mut Vec<Option<Vec<u8>>>) -> Result<()> {
        match self.eth_call(chain, crate::addr(MULTICALL3), &encode_aggregate3(calls), block).and_then(|r| decode_aggregate3(&r, calls.len())) {
            Ok(r) => {
                out.extend(r);
                Ok(())
            }
            Err(e) if e.wants_split() && calls.len() > 1 => {
                let (a, b) = calls.split_at(calls.len() / 2);
                self.multicall_part(chain, a, block, out)?;
                self.multicall_part(chain, b, block, out)
            }
            Err(e) => Err(e),
        }
    }
}

/// Servers may repeat the URL or the API key in their messages.
fn redact(message: &str, url: &str) -> String {
    let host = crate::http::host_of(url);
    let mut text = message.to_owned();
    for secret in url.split(['/', '?', '&', '=', '@']).filter(|s| s.len() >= 8 && *s != host) {
        text = text.replace(secret, "(key)");
    }
    crate::error::without_urls(&text)
}

/// Errors no other node would answer differently.
fn is_final(e: &Error) -> bool {
    matches!(e, Error::Rpc { code, message } if *code == 3 || message.to_ascii_lowercase().contains("revert"))
}

fn encode_aggregate3(calls: &[Sub]) -> Vec<u8> {
    let mut c = Call::new("aggregate3((address,bool,bytes)[])").uint(U256::from(32)).uint(U256::from(calls.len()));
    let mut off = calls.len() * 32;
    for s in calls {
        c = c.uint(U256::from(off));
        off += 32 * 4 + s.data.len().div_ceil(32) * 32;
    }
    for s in calls {
        c = c.address(s.to).uint(U256::from(1)).uint(U256::from(96)).bytes_tail(&s.data);
    }
    c.0
}
fn decode_aggregate3(r: &[u8], n: usize) -> Result<Vec<Option<Vec<u8>>>> {
    let arr = Data(r).tail(Data(r).usize(0)?)?;
    if arr.usize(0)? != n {
        return Err(Error::decode("multicall 개수"));
    }
    let base = arr.tail(32)?;
    (0..n)
        .map(|i| {
            let t = base.tail(base.usize(i)?)?;
            let b = t.bytes(1)?;
            Ok((t.bool(0)? && !b.is_empty()).then(|| b.to_vec()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{abi::units, addr};

    #[test]
    fn aggregate3_layout() {
        let s = Sub::new(addr("0x00000000000000000000000000000000000000aa"), Call::new("balanceOf(address)").address(Address::ZERO));
        let d = encode_aggregate3(&[s.clone(), s]);
        assert_eq!(&d[..4], &[0x82, 0xad, 0x56, 0xcb]);
        let w = Data(&d[4..]);
        assert_eq!((w.usize(0).unwrap(), w.usize(1).unwrap(), w.usize(2).unwrap(), w.usize(3).unwrap()), (32, 2, 64, 64 + 192));
    }

    #[test]
    fn messages_hold_no_key() {
        let url = "https://cool-name.quiknode.pro/0123456789abcdef/";
        let m = redact("invalid key 0123456789abcdef for \"https://x.io/?k=1\", out of gas", url);
        assert_eq!(m, "invalid key (key) for (URL) out of gas");
        assert_eq!(redact("header not found", "https://arb1.arbitrum.io/rpc"), "header not found");
    }

    /// A local server that answers every request with the same body.
    fn node(body: &'static str) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                // Closing with unread input would reset the connection.
                let (mut got, mut buf) = (Vec::new(), [0; 4096]);
                while !got.ends_with(b"}") {
                    let n = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                }
                let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        url
    }

    #[test]
    fn split_request_survives_the_next_node() {
        let split = node(r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32000,"message":"out of gas"}}"#);
        let busy = node(r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32005,"message":"rate limit"}}"#);
        let eps = [split, busy].map(|url| Endpoint { url, state: AtomicU64::new(GOOD) });
        let p = RpcPool { http: Arc::new(Http::new()), chains: [(1, eps.into())].into(), blocks: Mutex::default() };
        assert!(p.call(1, "eth_call", json!([])).unwrap_err().wants_split());
    }

    #[test]
    fn the_latest_block_is_shared_for_a_moment() {
        let eps = vec![Endpoint { url: node(r#"{"jsonrpc":"2.0","id":0,"result":"0x10"}"#), state: AtomicU64::new(GOOD) }];
        let mut p = RpcPool { http: Arc::new(Http::new()), chains: [(1, eps)].into(), blocks: Mutex::default() };
        assert_eq!(p.block_number(1).unwrap(), 16);
        p.chains.clear();
        assert_eq!(p.block_number(1).unwrap(), 16);
        p.forget_block(1);
        assert!(p.block_number(1).is_err());
    }

    #[test]
    #[ignore = "live"]
    fn live_multicall() {
        let p = RpcPool::new(Arc::new(Http::new()), &HashMap::new());
        let usdc = addr("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
        let subs = [
            Sub::new(usdc, Call::new("decimals()")),
            Sub::new(usdc, Call::new("nope()")),
            Sub::new(usdc, Call::new("totalSupply()")),
        ];
        let r = p.multicall(1, &subs, "latest").unwrap();
        assert_eq!(Data(r[0].as_ref().unwrap()).u64(0).unwrap(), 6);
        assert!(r[1].is_none());
        assert!(units(Data(r[2].as_ref().unwrap()).uint(0).unwrap(), 6) > 1e9);
    }
}
