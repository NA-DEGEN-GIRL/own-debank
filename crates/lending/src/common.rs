//! Shared by all adapters: bounded parallelism, carry-over of unread parts, pinned chain reads, token metadata.
use odb_core::{
    Address, Ctx, Error, Holding, Position, Result, Role, Snapshot, TokenRef, U256,
    abi::{Call, Data, units},
    chains::chain_name,
    now,
    rpc::Sub,
};
use serde::de::DeserializeOwned;
use std::{collections::{HashMap, HashSet}, sync::atomic::{AtomicUsize, Ordering}, thread};

const WORKERS: usize = 6;

/// Runs `f` over all jobs on at most `WORKERS` threads; results keep the job order.
pub fn parallel<T: Sync, R: Send>(jobs: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    parallel_on(WORKERS, jobs, f)
}
pub fn parallel_on<T: Sync, R: Send>(workers: usize, jobs: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some((i, job)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, jobs.get(i)?))) {
            done.push((i, f(job)));
        }
        done
    };
    let mut all: Vec<(usize, R)> = thread::scope(|s| {
        let threads: Vec<_> = (0..jobs.len().min(workers)).map(|_| s.spawn(work)).collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    all.sort_unstable_by_key(|x| x.0);
    all.into_iter().map(|x| x.1).collect()
}

/// Positions that could not be read: the id itself and every id below it (`{id}:...`).
pub struct Unread {
    pub id: String,
    pub warning: String,
}
impl Unread {
    fn covers(&self, id: &str) -> bool {
        id.strip_prefix(self.id.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    }
}

/// What one independently failing part (a chain, an endpoint) returned.
#[derive(Default)]
pub struct Part {
    pub positions: Vec<Position>,
    pub claimed: Vec<TokenRef>,
    pub unread: Vec<Unread>,
}
impl Part {
    pub fn unread(&mut self, id: impl Into<String>, label: &str, e: &Error) {
        self.unread.push(Unread { id: id.into(), warning: format!("{label}: {e}") });
    }
}

/// A part with the id prefix of its positions and its name for warnings.
pub struct Outcome {
    pub id: String,
    pub label: String,
    pub result: Result<Part>,
}

/// Joins the parts, carrying over from `prev` what could not be read. `Err` when no part answered.
pub fn assemble(ctx: &Ctx, prev: Option<&Snapshot>, outcomes: Vec<Outcome>) -> Result<Snapshot> {
    let mut all = Part::default();
    let mut first_error = None;
    let mut answered = outcomes.is_empty();
    for o in outcomes {
        match o.result {
            Ok(p) => {
                answered = true;
                all.positions.extend(p.positions);
                all.claimed.extend(p.claimed);
                all.unread.extend(p.unread);
            }
            Err(e) => {
                all.unread(o.id, &o.label, &e);
                first_error.get_or_insert(e);
            }
        }
    }
    if let (false, Some(e)) = (answered, first_error) {
        return Err(e);
    }
    if let (false, Some(prev)) = (all.unread.is_empty(), prev) {
        let fresh: HashSet<&str> = all.positions.iter().map(|p| p.id.as_str()).collect();
        let old: Vec<Position> = prev
            .positions
            .iter()
            .filter(|p| p.chain.is_none_or(|c| ctx.chains.contains(&c)))
            .filter(|p| !fresh.contains(p.id.as_str()) && all.unread.iter().any(|u| u.covers(&p.id)))
            .cloned()
            .collect();
        all.positions.extend(old);
        // Claims are receipts of this protocol only, so keeping one too many hides nothing else.
        all.claimed.extend(prev.claimed.iter().filter(|t| ctx.chains.contains(&t.chain)));
    }
    all.claimed.sort_unstable();
    all.claimed.dedup();
    let mut warnings: Vec<String> = all.unread.into_iter().map(|u| u.warning).collect();
    warnings.dedup();
    Ok(Snapshot { as_of: now(), positions: all.positions, claimed: all.claimed, warnings })
}

/// Reads every enabled chain on its own, each pinned to one block. Position ids must start with `{source}:{chain}`.
pub fn by_chain(
    ctx: &Ctx, prev: Option<&Snapshot>, source: &str, chains: &[u64], read: impl Fn(&Reader) -> Result<Part> + Sync,
) -> Result<Snapshot> {
    let chains = enabled(ctx, chains);
    let outcomes = parallel(&chains, |&chain| {
        let once = || read(&Reader::latest(ctx, chain)?);
        let result = match once() {
            // A lagging node may not know the pinned block yet: once more with a new one.
            Err(e @ Error::Rpc { .. }) if !e.is_rate_limit() => {
                ctx.rpc.forget_block(chain);
                once()
            }
            r => r,
        };
        Outcome { id: format!("{source}:{chain}"), label: chain_name(chain).into(), result }
    });
    assemble(ctx, prev, outcomes)
}

/// The given chains, without repeats, that the user left on.
pub fn enabled(ctx: &Ctx, chains: &[u64]) -> Vec<u64> {
    let mut out = Vec::new();
    for c in chains {
        if ctx.chains.contains(c) && !out.contains(c) {
            out.push(*c);
        }
    }
    out
}

/// Calls on one chain, all at the same block.
pub struct Reader<'a> {
    ctx: &'a Ctx,
    pub chain: u64,
    block: String,
}
impl<'a> Reader<'a> {
    pub fn latest(ctx: &'a Ctx, chain: u64) -> Result<Self> {
        Ok(Self { ctx, chain, block: format!("0x{:x}", ctx.rpc.block_number(chain)?) })
    }
    pub fn read(&self, calls: &[Sub]) -> Result<Vec<Option<Vec<u8>>>> {
        if calls.is_empty() {
            return Ok(Vec::new());
        }
        self.ctx.rpc.multicall(self.chain, calls, &self.block)
    }
    /// Symbols and decimals. Tokens that did not answer are absent.
    pub fn tokens(&self, addresses: impl IntoIterator<Item = Address>) -> Result<HashMap<Address, Token>> {
        let mut list: Vec<Address> = addresses.into_iter().collect();
        list.sort_unstable();
        list.dedup();
        let r = self.read(&list.iter().flat_map(|a| Token::calls(*a)).collect::<Vec<_>>())?;
        Ok(list.into_iter().zip(r.as_chunks::<2>().0.iter()).filter_map(|(a, r)| Some((a, Token::decode(a, r).ok()?))).collect())
    }
    pub fn token_ref(&self, a: Address) -> TokenRef {
        TokenRef::new(self.chain, a)
    }
}

/// A sub-call result; a failed sub-call is an error, never zero.
pub fn need(r: &Option<Vec<u8>>) -> Result<Data<'_>> {
    r.as_deref().map(Data).ok_or_else(|| Error::other("일부 컨트랙트 값을 읽지 못했습니다"))
}

pub struct Token {
    pub address: Address,
    pub symbol: String,
    pub decimals: u8,
}
impl Token {
    pub fn calls(a: Address) -> [Sub; 2] {
        [Sub::new(a, Call::new("symbol()")), Sub::new(a, Call::new("decimals()"))]
    }
    pub fn decode(address: Address, r: &[Option<Vec<u8>>]) -> Result<Self> {
        let [symbol, decimals] = r else { return Err(Error::decode("토큰 정보")) };
        // Names come from anyone who deploys a token: keep them short and printable.
        let symbol: String = need(symbol)
            .and_then(|d| d.string(0))
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        Ok(Self {
            address,
            symbol: if symbol.is_empty() { address.short() } else { symbol },
            decimals: small(need(decimals)?.uint(0)?)?,
        })
    }
    pub fn holding(&self, chain: u64, role: Role, raw: U256, price: Option<f64>) -> Holding {
        holding(&self.symbol, role, units(raw, self.decimals), TokenRef::new(chain, self.address), price)
    }
}
/// `decimals` as u8; a token claiming more than 77 digits is broken.
pub fn small(v: U256) -> Result<u8> {
    v.try_into().ok().filter(|d| *d <= 77).ok_or_else(|| Error::decode("decimals"))
}

/// `price` is the protocol's own USD price, used when the price service does not know the token (PT, sUSDai...).
pub fn holding(symbol: &str, role: Role, amount: f64, token: TokenRef, price: Option<f64>) -> Holding {
    Holding { price_usd: price.filter(|p| p.is_finite() && *p > 0.0), ..Holding::token(symbol, role, amount, token) }
}

/// Oracle price with 8 decimals.
pub fn price8(r: &Option<Vec<u8>>) -> Option<f64> {
    Some(units(need(r).ok()?.uint(0).ok()?, 8))
}
/// Health factor with 18 decimals; no debt is reported as the largest integer.
pub fn health18(raw: U256) -> Option<f64> {
    (raw != U256::MAX).then(|| units(raw, 18))
}

/// Decimal integer text from a REST API.
pub fn uint(s: &str) -> Result<U256> {
    U256::from_str_radix(s, 10).map_err(|_| Error::decode("정수가 아닌 값"))
}
pub fn get<T: DeserializeOwned>(ctx: &Ctx, url: &str) -> Result<T> {
    Ok(serde_json::from_slice(&ctx.http.get(url, &[])?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctx, position};
    use odb_core::addr;

    fn outcome(id: &str, result: Result<Part>) -> Outcome {
        Outcome { id: id.into(), label: id.into(), result }
    }

    #[test]
    fn parallel_keeps_order() {
        let jobs: Vec<u32> = (0..50).collect();
        assert_eq!(parallel(&jobs, |j| j * 2), jobs.iter().map(|j| j * 2).collect::<Vec<_>>());
        assert!(parallel(&[] as &[u32], |j| *j).is_empty());
    }

    #[test]
    fn failed_parts_are_carried_over() {
        let ctx = ctx(&[1, 10]);
        let receipt = TokenRef::new(1, addr("0x00000000000000000000000000000000000000aa"));
        let off = TokenRef::new(56, receipt.address);
        let prev = Snapshot {
            as_of: 5,
            positions: vec![
                position("x:1:core", 1), position("x:1:core:rewards", 1), position("x:1:other", 1),
                position("x:10:a", 10), position("x:56:a", 56),
            ],
            claimed: vec![receipt, off],
            warnings: vec![],
        };
        let mut one = Part { positions: vec![position("x:1:new", 1)], ..Part::default() };
        one.unread("x:1:core", "Core", &Error::other("실패"));
        let s = assemble(&ctx, Some(&prev), vec![
            outcome("x:1", Ok(one)),
            outcome("x:10", Err(Error::other("끊김"))),
        ]).unwrap();
        let ids: Vec<&str> = s.positions.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["x:1:new", "x:1:core", "x:1:core:rewards", "x:10:a"]);
        assert_eq!(s.positions[1].as_of, prev.positions[0].as_of);
        assert_eq!(s.claimed, [receipt]);
        assert_eq!(s.warnings, ["Core: 실패", "x:10: 끊김"]);
    }

    #[test]
    fn all_failed_is_an_error_and_all_read_drops_closed_positions() {
        let ctx = ctx(&[1]);
        let prev = Snapshot { positions: vec![position("x:1:a", 1)], ..Snapshot::default() };
        assert!(assemble(&ctx, Some(&prev), vec![outcome("x:1", Err(Error::other("끊김")))]).is_err());
        assert!(assemble(&ctx, Some(&prev), vec![outcome("x:1", Ok(Part::default()))]).unwrap().positions.is_empty());
        assert!(assemble(&ctx, Some(&prev), vec![]).unwrap().positions.is_empty());
    }

    #[test]
    fn id_prefix_stops_at_a_separator() {
        let u = Unread { id: "x:1".into(), warning: String::new() };
        assert!(u.covers("x:1") && u.covers("x:1:a") && !u.covers("x:10:a"));
    }
}
