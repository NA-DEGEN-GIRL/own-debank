//! Shared by the on-chain sources: chains in parallel, carry-over of unread parts, pinned reads, token metadata.
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, TokenRef, U256, addr,
    abi::{Call, Data, units},
    chains::{chain, chain_name},
    now,
    rpc::Sub,
};
use std::{collections::HashMap, thread};

pub struct Protocol {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
}
impl Protocol {
    pub fn position(&self, id: String, chain: u64, kind: Kind, title: &str, holdings: Vec<Holding>) -> Position {
        Position {
            id,
            protocol: self.id.into(),
            protocol_name: self.name.into(),
            chain: Some(chain),
            kind,
            title: title.into(),
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: String::new(),
            url: self.url.into(),
            as_of: now(),
        }
    }
}

/// A token known at build time. An empty address is ether (or HYPE, BNB... on the chain that has it as its coin).
pub struct Asset {
    pub symbol: &'static str,
    pub chain: u64,
    pub address: &'static str,
    pub decimals: u8,
}
impl Asset {
    pub fn token(&self) -> TokenRef {
        let address = if self.address.is_empty() { Address::ZERO } else { addr(self.address) };
        TokenRef::new(self.chain, address)
    }
    /// `seen_on`: chain of the position. Ether staked on an L2 is priced as that chain's own ether.
    pub fn holding(&self, seen_on: u64, role: Role, amount: f64) -> Holding {
        let mut token = self.token();
        if token == TokenRef::native(1) && chain(seen_on).is_some_and(|c| c.native == "ETH") {
            token.chain = seen_on;
        }
        Holding::token(self.symbol, role, amount, token)
    }
    pub fn raw(&self, seen_on: u64, role: Role, raw: U256) -> Holding {
        self.holding(seen_on, role, units(raw, self.decimals))
    }
}
pub static ETH: Asset = Asset { symbol: "ETH", chain: 1, address: "", decimals: 18 };
pub static HYPE: Asset = Asset { symbol: "HYPE", chain: 999, address: "", decimals: 18 };
pub static AVAX: Asset = Asset { symbol: "AVAX", chain: 43114, address: "", decimals: 18 };
pub static STETH: Asset =
    Asset { symbol: "stETH", chain: 1, address: "0xae7ab96520DE3A18E5e111B5EaAb095312D7fE84", decimals: 18 };

/// What one chain returned.
#[derive(Default)]
pub struct Part {
    pub positions: Vec<Position>,
    pub claimed: Vec<TokenRef>,
    unread: Vec<(String, String)>,
}
impl Part {
    /// The position `id` and all ids below it (`{id}:...`) could not be read and keep their old values.
    pub fn unread(&mut self, id: impl Into<String>, label: &str, e: &Error) {
        self.unread.push((id.into(), format!("{label}: {e}")));
    }
    /// Runs one adapter; its failure does not touch the others.
    pub fn add(&mut self, id: String, label: &str, read: impl FnOnce(&mut Part, &str) -> Result<()>) {
        let mut own = Part::default();
        match read(&mut own, &id) {
            Ok(()) => {
                self.positions.append(&mut own.positions);
                self.claimed.append(&mut own.claimed);
                self.unread.append(&mut own.unread);
            }
            Err(e) => self.unread(id, label, &e),
        }
    }
}

fn covers(unread: &str, id: &str) -> bool {
    id.strip_prefix(unread).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// Reads every enabled chain on its own. Position ids must start with `{source}:{chain}`.
/// What could not be read is carried over from `prev`; `Err` when no chain answered.
pub fn by_chain(
    ctx: &Ctx, prev: Option<&Snapshot>, source: &str, chains: &[u64], read: impl Fn(&Reader) -> Result<Part> + Sync,
) -> Result<Snapshot> {
    let chains: Vec<u64> = chains.iter().copied().filter(|c| ctx.chains.contains(c)).collect();
    let one = |chain: u64| read(&Reader::latest(ctx, chain)?);
    let results: Vec<Result<Part>> = thread::scope(|s| {
        let threads: Vec<_> = chains.iter().map(|c| s.spawn(|| one(*c))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    });
    assemble(ctx, prev, chains.iter().map(|c| (format!("{source}:{c}"), chain_name(*c))).zip(results).collect())
}

pub fn assemble(ctx: &Ctx, prev: Option<&Snapshot>, parts: Vec<((String, &str), Result<Part>)>) -> Result<Snapshot> {
    let mut all = Part::default();
    let mut answered = parts.is_empty();
    let mut first_error = None;
    for ((id, label), result) in parts {
        match result {
            Ok(mut p) => {
                answered = true;
                all.positions.append(&mut p.positions);
                all.claimed.append(&mut p.claimed);
                all.unread.append(&mut p.unread);
            }
            Err(e) => {
                all.unread(id, label, &e);
                first_error.get_or_insert(e);
            }
        }
    }
    if let (false, Some(e)) = (answered, first_error) {
        return Err(e);
    }
    if let (false, Some(prev)) = (all.unread.is_empty(), prev) {
        let old: Vec<Position> = prev
            .positions
            .iter()
            .filter(|p| p.chain.is_some_and(|c| ctx.chains.contains(&c)))
            .filter(|p| all.unread.iter().any(|u| covers(&u.0, &p.id)) && !all.positions.iter().any(|n| n.id == p.id))
            .cloned()
            .collect();
        // Only claims of positions that are carried over: a token without one must stay visible in the wallet.
        let kept = |t: &TokenRef| old.iter().any(|p| p.chain == Some(t.chain));
        all.claimed.extend(prev.claimed.iter().filter(|t| kept(t)));
        all.positions.extend(old);
    }
    all.claimed.sort_unstable();
    all.claimed.dedup();
    let mut warnings: Vec<String> = all.unread.into_iter().map(|u| u.1).collect();
    warnings.dedup();
    Ok(Snapshot { as_of: now(), positions: all.positions, claimed: all.claimed, warnings })
}

/// Calls on one chain, all at the same block.
pub struct Reader<'a> {
    pub ctx: &'a Ctx,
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
        match self.ctx.rpc.multicall(self.chain, calls, &self.block) {
            // A lagging node behind the same URL may not know the pinned block yet.
            Err(e @ Error::Rpc { .. }) if !e.is_rate_limit() => self.ctx.rpc.multicall(self.chain, calls, "latest"),
            r => r,
        }
    }
    /// Reads `n` items that take the item index as the last argument.
    pub fn indexed(&self, n: usize, call: impl Fn(usize) -> Sub) -> Result<Vec<Option<Vec<u8>>>> {
        self.read(&(0..n).map(call).collect::<Vec<_>>())
    }
    /// Symbols and decimals. Tokens that did not answer are absent.
    pub fn tokens(&self, mut list: Vec<Address>) -> Result<HashMap<Address, Token>> {
        list.sort_unstable();
        list.dedup();
        let calls: Vec<Sub> = list.iter().flat_map(|a| [sub(*a, "symbol()"), sub(*a, "decimals()")]).collect();
        let r = self.read(&calls)?;
        Ok(list.into_iter().zip(r.as_chunks::<2>().0.iter()).filter_map(|(a, r)| Some((a, Token::decode(a, r).ok()?))).collect())
    }
}

pub fn sub(to: Address, signature: &str) -> Sub {
    Sub::new(to, Call::new(signature))
}
pub fn sub_user(to: &str, signature: &str, user: Address) -> Sub {
    Sub::new(addr(to), Call::new(signature).address(user))
}

/// A sub-call result; a failed sub-call is an error, never zero.
pub fn need(r: &Option<Vec<u8>>) -> Result<Data<'_>> {
    r.as_deref().map(Data).ok_or_else(|| Error::other("일부 컨트랙트 값을 읽지 못했습니다"))
}

pub struct Token {
    address: Address,
    symbol: String,
    decimals: u8,
}
impl Token {
    fn decode(address: Address, r: &[Option<Vec<u8>>]) -> Result<Self> {
        let decimals = need(&r[1])?.uint(0)?;
        Ok(Self {
            address,
            symbol: clean(&need(&r[0])?.string(0)?).unwrap_or_else(|| address.short()),
            decimals: decimals.try_into().ok().filter(|d| *d <= 77).ok_or_else(|| Error::decode("decimals"))?,
        })
    }
    pub fn holding(&self, chain: u64, role: Role, raw: U256) -> Holding {
        Holding::token(&self.symbol, role, units(raw, self.decimals), TokenRef::new(chain, self.address))
    }
}
pub fn known(tokens: &HashMap<Address, Token>, a: Address) -> Result<&Token> {
    tokens.get(&a).ok_or_else(|| Error::other("토큰 정보를 읽지 못했습니다"))
}
/// Names come from anyone who deploys a token: keep them short and printable.
pub fn clean(name: &str) -> Option<String> {
    let s: String = name.chars().filter(|c| !c.is_control()).take(32).collect();
    (!s.trim().is_empty()).then_some(s)
}

/// Address array at word `i` of a returned tuple.
pub fn addresses(d: Data, i: usize) -> Result<Vec<Address>> {
    list(d, i, |t, k| t.address(k))
}
pub fn uints(d: Data, i: usize) -> Result<Vec<U256>> {
    list(d, i, |t, k| t.uint(k))
}
fn list<T>(d: Data, i: usize, get: impl Fn(Data, usize) -> Result<T>) -> Result<Vec<T>> {
    let t = d.tail(d.usize(i)?)?;
    let n = t.usize(0)?;
    if n >= t.words() {
        return Err(Error::decode("배열 길이"));
    }
    (1..=n).map(|k| get(t, k)).collect()
}

/// UTC calendar date of a unix time, `2032-07-21`.
pub fn date(unix: u64) -> String {
    // Days to civil date, after Howard Hinnant's chrono algorithms.
    let z = unix / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{}-{month:02}-{day:02}", yoe + era * 400 + u64::from(month <= 2))
}
/// Note for something that opens at `unix`. An absolute date stays right in a cached snapshot.
pub fn opens(unix: u64, open: &str, later: &str) -> String {
    if unix <= now() { open.into() } else { format!("{} {later}", date(unix)) }
}
pub fn withdrawable(unix: u64) -> String {
    opens(unix, "출금 가능", "이후 출금 가능")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::ctx;

    static X: Protocol = Protocol { id: "x", name: "X", url: "" };
    fn old(id: &str, chain: u64) -> Position {
        Position { as_of: 5, ..X.position(id.into(), chain, Kind::Staked, "", vec![]) }
    }
    fn failed() -> Result<Part> {
        Err(Error::other("끊김"))
    }

    #[test]
    fn unread_parts_are_carried_over() {
        let ctx = ctx(&[1, 10, 8453]);
        let token = TokenRef::new(10, Address([1; 20]));
        let prev = Snapshot {
            as_of: 5,
            positions: vec![old("x:1:a", 1), old("x:1:b", 1), old("x:10:a", 10), old("x:56:a", 56)],
            claimed: vec![token, TokenRef::new(8453, token.address)],
            warnings: vec![],
        };
        let mut one = Part::default();
        one.add("x:1:a".into(), "A", |_, _| Err(Error::other("실패")));
        let parts = vec![
            (("x:1".into(), "one"), Ok(one)), (("x:10".into(), "ten"), failed()), (("x:8453".into(), "base"), failed()),
        ];
        let s = assemble(&ctx, Some(&prev), parts).unwrap();
        assert_eq!(s.positions.iter().map(|p| (p.id.as_str(), p.as_of)).collect::<Vec<_>>(), [("x:1:a", 5), ("x:10:a", 5)]);
        assert_eq!(s.claimed, [token]);
        assert_eq!(s.warnings, ["A: 실패", "ten: 끊김", "base: 끊김"]);
    }

    #[test]
    fn nothing_read_is_an_error() {
        assert!(assemble(&ctx(&[1]), Some(&Snapshot::default()), vec![(("x:1".into(), "one"), failed())]).is_err());
        assert!(assemble(&ctx(&[]), None, vec![]).unwrap().positions.is_empty());
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_923_868_800), "2030-12-19");
    }

    #[test]
    fn hostile_array_length() {
        let mut d = Call(vec![]).uint(U256::from(32)).uint(U256::from(u64::MAX)).0;
        assert!(uints(Data(&d), 0).is_err());
        d = Call(vec![]).uint(U256::from(32)).uint(U256::from(1)).uint(U256::from(7)).0;
        assert_eq!(uints(Data(&d), 0).unwrap(), [U256::from(7)]);
    }
}
