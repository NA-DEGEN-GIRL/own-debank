//! Per-chain reading, token metadata and the carry-over rule every source here follows.
use odb_core::{
    Address, Ctx, Holding, Position, Result, Role, Snapshot, TokenRef, U256,
    abi::{Call, Data},
    chains, now,
    rpc::Sub,
};
use serde::{Deserialize, Deserializer, Serialize, de::{SeqAccess, Visitor}};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    marker::PhantomData,
    sync::{Mutex, atomic::{AtomicUsize, Ordering}},
};

/// Uncollected swap fees; always read together with the position itself.
pub const FEE_NOTE: &str = "미수령 수수료";
const CHAIN_THREADS: usize = 6;
const CALL_THREADS: usize = 4;
const CALLS_PER_REQUEST: usize = 250;

/// Run `f` over `items` on at most `threads` threads; results keep the order of `items`.
pub fn parallel<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..threads.min(items.len()) {
            s.spawn(|| {
                while let Some((i, item)) = { let i = next.fetch_add(1, Ordering::Relaxed); items.get(i).map(|t| (i, t)) } {
                    let r = f(item);
                    done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_unstable_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub symbol: String,
    pub decimals: u8,
}

/// Reads one chain at one block.
pub struct Reader<'a> {
    pub ctx: &'a Ctx,
    pub chain: u64,
    /// When reading started.
    pub as_of: u64,
    pub block: String,
}
pub type Answer = Option<Vec<u8>>;

impl<'a> Reader<'a> {
    /// Pinned a few blocks back: nodes behind one public URL are not all at the same height.
    pub fn pinned(ctx: &'a Ctx, chain: u64) -> Result<Self> {
        let block = ctx.rpc.block_number(chain)?.saturating_sub(3);
        Ok(Self { ctx, chain, as_of: now(), block: format!("0x{block:x}") })
    }
    /// For slow scans that would outlive the state window of a pinned block.
    pub fn latest(ctx: &'a Ctx, chain: u64) -> Self {
        Self { ctx, chain, as_of: now(), block: "latest".into() }
    }
    /// `None` = the sub-call failed: unknown, never zero.
    pub fn read(&self, calls: &[Sub]) -> Result<Vec<Answer>> {
        let parts: Vec<&[Sub]> = calls.chunks(CALLS_PER_REQUEST).collect();
        let answers = parallel(&parts, CALL_THREADS, |p| self.ctx.rpc.multicall(self.chain, p, &self.block));
        let mut out = Vec::with_capacity(calls.len());
        for a in answers {
            out.extend(a?);
        }
        Ok(out)
    }
    /// Symbol and decimals; a token that does not answer is absent. The zero address is the native coin.
    pub fn tokens(&self, tokens: impl IntoIterator<Item = Address>) -> Result<HashMap<Address, Meta>> {
        let key = format!("liquidity-tokens-{}", self.chain);
        let mut known: HashMap<Address, Meta> = self.ctx.cache.get(&key).map_or_else(HashMap::new, |c| c.0);
        let wanted: HashSet<Address> = tokens.into_iter().collect();
        let missing: Vec<Address> = wanted.iter().filter(|t| !t.is_zero() && !known.contains_key(t)).copied().collect();
        if !missing.is_empty() {
            let calls: Vec<Sub> = missing
                .iter()
                .flat_map(|t| [Sub::new(*t, Call::new("symbol()")), Sub::new(*t, Call::new("decimals()"))])
                .collect();
            for (token, a) in missing.iter().zip(self.read(&calls)?.as_chunks::<2>().0) {
                let Some(decimals) = uint(&a[1]).and_then(|d| u8::try_from(d).ok()).filter(|d| *d <= 77) else { continue };
                let symbol = a[0].as_ref().and_then(|b| Data(b).string(0).ok()).map(|s| clean(&s)).filter(|s| !s.is_empty());
                known.insert(*token, Meta { symbol: symbol.unwrap_or_else(|| token.short()), decimals });
            }
            self.ctx.cache.put(&key, &known);
        }
        known.retain(|t, _| wanted.contains(t));
        let native = chains::chain(self.chain).map_or("?", |c| c.native);
        known.insert(Address::ZERO, Meta { symbol: native.into(), decimals: 18 });
        Ok(known)
    }
}

/// Permissionless tokens put anything in their symbol.
pub fn clean(symbol: &str) -> String {
    symbol.chars().filter(|c| !c.is_control()).take(32).collect::<String>().trim().to_owned()
}
/// First word as a number.
pub fn uint(a: &Answer) -> Option<U256> {
    Data(a.as_ref()?).uint(0).ok()
}
pub fn address(a: &Answer) -> Option<Address> {
    Data(a.as_ref()?).address(0).ok()
}
/// `uint256[]` (or any array of single words) whose offset is in word `at`.
pub fn array(data: &[u8], at: usize) -> Option<Vec<U256>> {
    let items = Data(data).tail(Data(data).usize(at).ok()?).ok()?;
    let n = items.usize(0).ok().filter(|n| *n < items.words())?;
    (1..=n).map(|i| items.uint(i).ok()).collect()
}

/// A JSON list whose items are cut down to what `keep` returns while parsing: the raw lists run to megabytes.
pub fn filtered<'de, D: Deserializer<'de>, T: Deserialize<'de>, U>(
    d: D, keep: impl Fn(T) -> Option<U>,
) -> std::result::Result<Vec<U>, D::Error> {
    struct Keep<T, U, F>(F, PhantomData<(T, U)>);
    impl<'de, T: Deserialize<'de>, U, F: Fn(T) -> Option<U>> Visitor<'de> for Keep<T, U, F> {
        type Value = Vec<U>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a list")
        }
        fn visit_seq<S: SeqAccess<'de>>(self, mut items: S) -> std::result::Result<Vec<U>, S::Error> {
            let mut out = Vec::new();
            while let Some(item) = items.next_element()? {
                out.extend((self.0)(item));
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Keep(keep, PhantomData))
}

/// What was read on one chain.
#[derive(Default)]
pub struct Part {
    pub positions: Vec<Position>,
    /// Read without one of its rewards: that reward is taken from the older version, if there is one.
    pub incomplete: Vec<Position>,
    pub claimed: Vec<TokenRef>,
    /// Position ids, or whole groups of them (`uniswap-v3:1`), that could not be read.
    pub lost: Vec<String>,
    pub warnings: Vec<String>,
}
impl Part {
    pub fn lose(&mut self, id: impl Into<String>, warning: impl Into<String>) {
        self.lost.push(id.into());
        self.warnings.push(warning.into());
    }
}

/// Read the enabled `chains` in parallel and merge them. A failed chain or part keeps its own old positions only.
pub fn by_chain(
    ctx: &Ctx, prev: Option<&Snapshot>, chains: &[u64], read: impl Fn(u64) -> Result<Part> + Sync,
) -> Result<Snapshot> {
    let chains: Vec<u64> = chains.iter().filter(|c| ctx.chains.contains(c)).copied().collect();
    let started = now();
    let parts = parallel(&chains, CHAIN_THREADS, |c| read(*c));
    merge(started, prev, chains.into_iter().zip(parts).collect())
}

fn merge(as_of: u64, prev: Option<&Snapshot>, parts: Vec<(u64, Result<Part>)>) -> Result<Snapshot> {
    if let Some((_, Err(e))) = parts.first()
        && parts.iter().all(|p| p.1.is_err())
    {
        return Err(e.clone());
    }
    let mut out = Snapshot { as_of, ..Default::default() };
    for (chain, part) in parts {
        let name = chains::chain_name(chain);
        let old = || prev.into_iter().flat_map(|p| &p.positions).filter(move |p| p.chain == Some(chain));
        let (mut part, all) = match part {
            Ok(p) => (p, false),
            Err(e) => (Part { warnings: vec![e.to_string()], ..Default::default() }, true),
        };
        for p in std::mem::take(&mut part.incomplete) {
            part.positions.push(match old().find(|o| o.id == p.id) {
                Some(o) => with_old_rewards(p, o),
                None => p,
            });
        }
        let lost = |id: &str| {
            part.lost.iter().any(|l| id.strip_prefix(l.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(':')))
        };
        let fresh: HashSet<&str> = part.positions.iter().map(|p| p.id.as_str()).collect();
        let carried: Vec<Position> =
            old().filter(|p| (all || lost(&p.id)) && !fresh.contains(p.id.as_str())).cloned().collect();
        if !part.warnings.is_empty()
            && let Some(prev) = prev
        {
            out.claimed.extend(prev.claimed.iter().filter(|t| t.chain == chain));
        }
        out.positions.append(&mut part.positions);
        out.positions.extend(carried);
        out.claimed.append(&mut part.claimed);
        out.warnings.extend(part.warnings.into_iter().map(|w| format!("{name}: {w}")));
    }
    out.claimed.sort_unstable();
    out.claimed.dedup();
    Ok(out)
}

/// The balance just read plus the rewards that could not be. The old balance must not stay: what was withdrawn since
/// is already counted in the wallet.
fn with_old_rewards(mut p: Position, old: &Position) -> Position {
    let missing = |h: &&Holding| {
        h.role == Role::Reward && h.note != FEE_NOTE && !p.holdings.iter().any(|n| (n.role, n.token, &n.note) == (h.role, h.token, &h.note))
    };
    let missing: Vec<Holding> = old.holdings.iter().filter(missing).cloned().collect();
    if !missing.is_empty() {
        p.as_of = old.as_of;
        p.holdings.extend(missing);
    }
    p
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use odb_core::{cache::Cache, http::Http, rpc::RpcPool};
    use std::sync::Arc;

    pub const VITALIK: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

    pub fn ctx(chains: &[u64]) -> Ctx {
        let http = Arc::new(Http::new());
        Ctx {
            rpc: Arc::new(RpcPool::new(http.clone(), &HashMap::new())),
            http,
            cache: Cache::new(std::env::temp_dir().join("odb-liquidity-test")),
            chains: Arc::new(chains.to_vec()),
            zerion_key: "".into(),
            manual: false,
            custom_tokens: Arc::default(),
        }
    }
    pub fn print(s: &Snapshot) {
        for w in &s.warnings {
            println!("! {w}");
        }
        for p in &s.positions {
            println!("{} | {} | {} | {}", p.id, p.protocol_name, p.title, p.note);
            for h in &p.holdings {
                println!("    {:?} {} {} {:?} {}", h.role, h.amount, h.symbol, h.price_usd, h.note);
            }
        }
        println!("claimed {:?}", s.claimed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use odb_core::{Error, Kind};

    fn position(id: &str, chain: u64, as_of: u64) -> Position {
        Position {
            id: id.into(),
            protocol: "p".into(),
            protocol_name: "P".into(),
            chain: Some(chain),
            kind: Kind::Liquidity,
            title: String::new(),
            holdings: vec![Holding::priced("X", Role::Asset, as_of as f64, 1.0)],
            perps: vec![],
            health_factor: None,
            note: String::new(),
            url: String::new(),
            as_of,
        }
    }

    #[test]
    fn failed_parts_keep_only_their_own_positions() {
        let token = |c| TokenRef::new(c, Address([c as u8; 20]));
        let prev = Snapshot {
            as_of: 1,
            positions: vec![
                position("p:1:12", 1, 1),
                position("p:1:123", 1, 1),
                position("p:1:9", 1, 1),
                position("q:10:1", 10, 1),
                position("q:56:1", 56, 1),
                position("q:137:1", 137, 1),
            ],
            claimed: vec![token(1), token(10), token(56)],
            warnings: vec![],
        };
        let mut one = Part { positions: vec![position("p:1:5", 1, 2)], incomplete: vec![position("p:1:9", 1, 2), position("p:1:8", 1, 2)], ..Default::default() };
        one.lose("p:1:12", "읽기 실패");
        let parts = vec![(1, Ok(one)), (10, Err(Error::other("끊김"))), (56, Ok(Part::default()))];
        let s = merge(2, Some(&prev), parts).unwrap();
        let ids: Vec<(&str, u64)> = s.positions.iter().map(|p| (p.id.as_str(), p.as_of)).collect();
        assert_eq!(ids, [("p:1:5", 2), ("p:1:9", 2), ("p:1:8", 2), ("p:1:12", 1), ("q:10:1", 1)]);
        assert_eq!(s.claimed, [token(1), token(10)]);
        assert_eq!(s.warnings, ["Ethereum: 읽기 실패", "Optimism: 끊김"]);

        assert!(merge(2, Some(&prev), vec![(1, Err(Error::other("x")))]).is_err());
        assert!(merge(2, None, vec![]).unwrap().positions.is_empty());
    }

    /// Half of a stake was withdrawn and only its reward call failed: the old balance must not come back.
    #[test]
    fn unread_reward_keeps_the_new_balance() {
        let reward = |s: &str, x| Holding::priced(s, Role::Reward, x, 1.0);
        let token = |c| Some(TokenRef::new(1, Address([c; 20])));
        let mut old = position("p:1:1", 1, 100);
        old.holdings.extend([reward("CRV", 3.0), reward("X", 4.0), reward("X", 5.0).note(FEE_NOTE)]);
        (old.holdings[1].token, old.holdings[2].token) = (token(1), token(2));
        let mut new = position("p:1:1", 1, 150);
        new.holdings.push(reward("CRV", 3.5));
        new.holdings[1].token = token(1);
        new.holdings[0].amount = 50.0;
        let prev = Snapshot { as_of: 100, positions: vec![old], ..Default::default() };
        let part = Part { incomplete: vec![new], ..Default::default() };
        let s = merge(150, Some(&prev), vec![(1, Ok(part))]).unwrap();
        let rows: Vec<_> = s.positions[0].holdings.iter().map(|h| (h.symbol.as_str(), h.amount)).collect();
        assert_eq!(rows, [("X", 50.0), ("CRV", 3.5), ("X", 4.0)]);
        assert_eq!(s.positions[0].as_of, 100);
    }

    #[test]
    fn parallel_keeps_order() {
        let items: Vec<usize> = (0..50).collect();
        assert_eq!(parallel(&items, 6, |i| i * 2), items.iter().map(|i| i * 2).collect::<Vec<_>>());
        assert!(parallel(&[0u8; 0], 6, |i| *i).is_empty());
    }
}
