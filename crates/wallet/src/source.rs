use crate::{scan::{CHUNK, scan}, tokens::List};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256,
    abi::{Call, Data, units},
    chains::Chain, now, rpc::Sub,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};

const DAY: u64 = 86_400;
/// A listed token that failed this often over this long is broken, not busy: stop carrying it over.
const GIVE_UP_TRIES: u32 = 20;
const GIVE_UP_AFTER: u64 = 7 * DAY;
/// ERC-20 views of the native coin; counting them would double it.
const NATIVE_MIRRORS: &[(u64, &str)] = &[
    (137, "0x0000000000000000000000000000000000001010"),
    (5000, "0xdeaddeaddeaddeaddeaddeaddeaddeaddead0000"),
];

/// Native coin and ERC-20 balances of one chain.
pub struct Wallet {
    chain: &'static Chain,
    id: String,
    label: String,
}
impl Wallet {
    pub fn new(chain: &'static Chain) -> Self {
        Self { chain, id: format!("wallet-{}", chain.id), label: format!("지갑 · {}", chain.name) }
    }
}

type Meta = HashMap<Address, (String, u8)>;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Failing {
    since: u64,
    tries: u32,
}
impl Failing {
    fn gave_up(&self) -> bool {
        self.tries >= GIVE_UP_TRIES && now().saturating_sub(self.since) >= GIVE_UP_AFTER
    }
}

/// What one refresh read. Token balances: `None` = the token itself failed.
struct Read {
    native: Option<U256>,
    tokens: Vec<(Address, Option<U256>)>,
    /// Tokens of requests that failed as a whole.
    missed: Vec<Address>,
}

struct Known<'a> {
    list: List,
    custom: HashSet<Address>,
    /// Custom tokens outside the list.
    meta: Meta,
    failing: HashMap<Address, Failing>,
    old: HashMap<Address, (&'a Holding, u64)>,
}
impl Known<'_> {
    fn info(&self, a: Address) -> Option<(&str, u8)> {
        let listed = self.list.find(a).map(|t| (t.symbol, t.decimals));
        listed.or_else(|| self.meta.get(&a).map(|m| (m.0.as_str(), m.1)))
    }
}

impl Source for Wallet {
    fn id(&self) -> &str {
        &self.id
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        ctx.chains.contains(&self.chain.id)
    }
    fn min_interval(&self) -> u64 {
        60
    }

    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let chain = self.chain.id;
        let list = List::of(chain);
        let custom = custom_tokens(ctx, chain);
        let old = previous(prev);
        let full_key = format!("wallet-full-{chain}-{account}");
        // A list that fits one request is always read whole.
        let full = list.len() <= CHUNK
            || prev.is_none()
            || ctx.manual
            || ctx.cache.get::<()>(&full_key).is_none_or(|(_, age)| age >= DAY);
        let mut tokens: Vec<_> =
            list.iter().filter(|t| full || t.hot || old.contains_key(&t.address)).map(|t| t.address).collect();
        tokens.extend(custom.iter().filter(|a| list.find(**a).is_none()));

        let mut warnings = Vec::new();
        let read = self.read(ctx, account, &tokens, &mut warnings)?;
        if full && list.len() > CHUNK && read.missed.is_empty() {
            ctx.cache.put(&full_key, &());
        }
        let known = Known {
            meta: custom_meta(ctx, chain, &list, &custom),
            failing: update_failing(ctx, chain, &tokens, &read),
            list,
            custom,
            old,
        };
        let positions = self.positions(read, &known, &mut warnings);
        Ok(Snapshot { as_of: now(), positions, claimed: Vec::new(), warnings })
    }
}

impl Wallet {
    /// `Err` when nothing at all was read.
    fn read(&self, ctx: &Ctx, account: Address, tokens: &[Address], warnings: &mut Vec<String>) -> Result<Read> {
        let chain = self.chain.id;
        let head = [("eth_blockNumber", json!([])), ("eth_getBalance", json!([account, "latest"]))];
        let mut head = ctx.rpc.batch(chain, &head)?;
        let native = head.remove(1).and_then(|v| quantity(&v));
        let block = head.remove(0).ok().and_then(|v| Some(v.as_str()?.to_owned()));
        let block = block.as_deref().unwrap_or("latest");

        let mut read = Read { native: native.as_ref().ok().copied(), tokens: Vec::new(), missed: Vec::new() };
        let mut error = None;
        for part in tokens.chunks(CHUNK) {
            // After a connection failure or rate limit the rest would only add waiting.
            let result = match &error {
                Some(e) if matches!(e, Error::Network(_)) || e.is_rate_limit() => Err(e.clone()),
                _ => scan(&ctx.rpc, chain, account, part, block),
            };
            match result {
                Ok(f) => read.tokens.extend(f),
                Err(e) => {
                    read.missed.extend(part);
                    error = Some(e);
                }
            }
        }
        match (native, error) {
            (Err(e), _) if read.missed.len() == tokens.len() => return Err(e),
            (native, error) => {
                if let Err(e) = native {
                    warnings.push(format!("{} 잔액을 읽지 못했습니다 ({e})", self.chain.native));
                }
                if let Some(e) = error {
                    warnings.push(format!("토큰 {}개의 잔액을 읽지 못했습니다 ({e})", read.missed.len()));
                }
            }
        }
        Ok(read)
    }

    fn positions(&self, read: Read, known: &Known, warnings: &mut Vec<String>) -> Vec<Position> {
        let chain = self.chain.id;
        let mut fresh = Vec::new();
        let mut unread = read.missed;
        match read.native {
            Some(b) if b.is_zero() => {}
            Some(b) => fresh.push(Holding::token(self.chain.native, Role::Asset, units(b, 18), TokenRef::native(chain))),
            None => unread.push(Address::ZERO),
        }
        let mut same = HashSet::new();
        let mut broken = Vec::new();
        for (a, balance) in read.tokens {
            let info = known.info(a);
            let (Some(raw), Some((symbol, decimals))) = (balance, info) else {
                if known.custom.contains(&a) || !known.failing.get(&a).is_some_and(Failing::gave_up) {
                    broken.push(info.map_or_else(|| a.short(), |i| i.0.to_owned()));
                    unread.push(a);
                }
                continue;
            };
            let mut h = Holding::token(symbol, Role::Asset, units(raw, decimals), TokenRef::new(chain, a));
            // One balance shown by two contracts, e.g. after a token migration.
            if !is_round(raw) && !same.insert((symbol.to_lowercase(), raw)) {
                h.role = Role::Info;
                h.note = "같은 잔액의 중복 토큰".into();
            }
            fresh.push(h);
        }
        if !broken.is_empty() {
            let names = broken[..broken.len().min(5)].join(", ");
            let more = if broken.len() > 5 { " 등" } else { "" };
            warnings.push(format!("토큰 {}개가 잔액 조회에 응답하지 않습니다: {names}{more}", broken.len()));
        }
        // Unread tokens keep their old amount and age.
        let mut kept = BTreeMap::<u64, Vec<Holding>>::new();
        for (h, as_of) in unread.iter().filter_map(|a| known.old.get(a)) {
            kept.entry(*as_of).or_default().push((*h).clone());
        }
        let mut out = Vec::new();
        if !fresh.is_empty() {
            out.push(self.position(format!("wallet:{chain}"), fresh, now()));
        }
        out.extend(kept.into_iter().map(|(at, h)| self.position(format!("wallet:{chain}:{at}"), h, at)));
        out
    }

    fn position(&self, id: String, holdings: Vec<Holding>, as_of: u64) -> Position {
        Position {
            id,
            protocol: "wallet".into(),
            protocol_name: "지갑".into(),
            chain: Some(self.chain.id),
            kind: Kind::Wallet,
            title: String::new(),
            holdings,
            perps: Vec::new(),
            health_factor: None,
            note: String::new(),
            url: String::new(),
            as_of,
        }
    }
}

fn quantity(v: &serde_json::Value) -> Result<U256> {
    let digits = v.as_str().and_then(|s| s.strip_prefix("0x")).ok_or_else(|| Error::decode("eth_getBalance"))?;
    U256::from_str_radix(digits, 16).map_err(|_| Error::decode("eth_getBalance"))
}

/// At most five significant digits: equal amounts may be a coincidence (airdrops, deposits).
fn is_round(raw: U256) -> bool {
    raw.to_string().trim_end_matches('0').len() <= 5
}

fn previous(prev: Option<&Snapshot>) -> HashMap<Address, (&Holding, u64)> {
    let positions = prev.into_iter().flat_map(|s| &s.positions);
    positions.flat_map(|p| p.holdings.iter().filter_map(|h| Some((h.token?.address, (h, p.as_of))))).collect()
}

fn custom_tokens(ctx: &Ctx, chain: u64) -> HashSet<Address> {
    let native = |a: &Address| a.is_zero() || NATIVE_MIRRORS.iter().any(|(c, m)| *c == chain && odb_core::addr(m) == *a);
    ctx.custom_tokens.iter().filter(|t| t.chain == chain).map(|t| t.address).filter(|a| !native(a)).collect()
}

/// Symbol and decimals of custom tokens outside the list, read once and cached. Absent when unknown.
fn custom_meta(ctx: &Ctx, chain: u64, list: &List, custom: &HashSet<Address>) -> Meta {
    let key = format!("wallet-custom-{chain}");
    let mut meta: Meta = ctx.cache.get(&key).map_or_else(Meta::new, |c| c.0);
    let new: Vec<_> = custom.iter().filter(|a| list.find(**a).is_none() && !meta.contains_key(a)).collect();
    if new.is_empty() {
        return meta;
    }
    let subs: Vec<_> =
        new.iter().flat_map(|a| ["decimals()", "symbol()"].map(|s| Sub::new(**a, Call::new(s)))).collect();
    let Ok(results) = ctx.rpc.multicall(chain, &subs, "latest") else { return meta };
    for (a, [decimals, symbol]) in new.into_iter().zip(results.as_chunks::<2>().0) {
        let decimals = decimals.as_ref().and_then(|d| u8::try_from(Data(d).u64(0).ok()?).ok());
        let symbol = symbol.as_ref().and_then(|s| Data(s).string(0).ok()).map(|s| clean(&s)).filter(|s| !s.is_empty());
        if let Some(d) = decimals {
            meta.insert(*a, (symbol.unwrap_or_else(|| a.short()), d));
        }
    }
    ctx.cache.put(&key, &meta);
    meta
}

/// On-chain names are untrusted: no control, zero-width or direction-changing characters, 32 characters at most.
fn clean(s: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
    };
    s.chars().filter(|c| !hidden(*c)).take(32).collect::<String>().trim().to_owned()
}

/// Failure history of tokens that answered with an error, shared by all accounts.
fn update_failing(ctx: &Ctx, chain: u64, asked: &[Address], read: &Read) -> HashMap<Address, Failing> {
    let key = format!("wallet-failing-{chain}");
    let mut map: HashMap<Address, Failing> = ctx.cache.get(&key).map_or_else(HashMap::new, |c| c.0);
    let failed: HashSet<_> = read.tokens.iter().filter(|t| t.1.is_none()).map(|t| t.0).collect();
    let before = map.len();
    map.retain(|a, _| failed.contains(a) || !asked.contains(a) || read.missed.contains(a));
    for a in &failed {
        map.entry(*a).or_insert(Failing { since: now(), tries: 0 }).tries += 1;
    }
    if !failed.is_empty() || map.len() != before {
        ctx.cache.put(&key, &map);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ctx;
    use odb_core::{addr, chains};
    use std::sync::Arc;

    const VITALIK: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
    const USDC: &str = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48";
    const WETH: &str = "0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2";
    const CUSTOM: &str = "0x1111111111111111111111111111111111111111";

    fn wallet(chain: u64) -> Wallet {
        Wallet::new(chains::chain(chain).unwrap())
    }
    fn known<'a>(old: &'a Snapshot, custom: &[&str], failing: &[(&str, Failing)]) -> Known<'a> {
        Known {
            list: List::of(1),
            custom: custom.iter().map(|a| addr(a)).collect(),
            meta: custom.iter().map(|a| (addr(a), ("usdc".into(), 6))).collect(),
            failing: failing.iter().map(|(a, f)| (addr(a), *f)).collect(),
            old: previous(Some(old)),
        }
    }
    fn snapshot(at: u64) -> Snapshot {
        let h = |s, a: &str, n| Holding::token(s, Role::Asset, n, TokenRef::new(1, addr(a)));
        let zero = Address::ZERO.to_string();
        let p = wallet(1).position("wallet:1".into(), vec![h("ETH", &zero, 3.0), h("USDC", USDC, 7.0), h("WETH", WETH, 2.0)], at);
        Snapshot { as_of: at, positions: vec![p], ..Default::default() }
    }

    #[test]
    fn unread_values_keep_their_age() {
        let prev = snapshot(1000);
        let read = Read { native: None, tokens: vec![(addr(USDC), Some(U256::from(1_500_000)))], missed: vec![addr(WETH)] };
        let p = wallet(1).positions(read, &known(&prev, &[], &[]), &mut Vec::new());
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].holdings[0].amount, p[0].holdings.len()), (1.5, 1));
        assert_eq!((p[1].as_of, p[1].holdings.len()), (1000, 2));
        // Carried over again next time, with the same age.
        let next = Snapshot { positions: p, ..Default::default() };
        let read = Read { native: Some(U256::ZERO), tokens: vec![], missed: vec![addr(WETH)] };
        let p = wallet(1).positions(read, &known(&next, &[], &[]), &mut Vec::new());
        assert_eq!((p.len(), p[0].as_of, p[0].holdings[0].symbol.as_str()), (1, 1000, "WETH"));
    }

    #[test]
    fn broken_tokens_expire() {
        let prev = snapshot(1000);
        let run = |tries, since| {
            let read = Read { native: Some(U256::ZERO), tokens: vec![(addr(USDC), None)], missed: vec![] };
            let mut w = Vec::new();
            let p = wallet(1).positions(read, &known(&prev, &[], &[(USDC, Failing { since, tries })]), &mut w);
            (p.len(), w.len())
        };
        assert_eq!(run(GIVE_UP_TRIES, now()), (1, 1));
        assert_eq!(run(2, 0), (1, 1));
        assert_eq!(run(GIVE_UP_TRIES, 0), (0, 0));
    }

    #[test]
    fn duplicate_balances_count_once() {
        let prev = Snapshot::default();
        let run = |raw: u64| {
            let raw = Some(U256::from(raw));
            let read = Read { native: Some(U256::ZERO), tokens: vec![(addr(USDC), raw), (addr(CUSTOM), raw)], missed: vec![] };
            wallet(1).positions(read, &known(&prev, &[CUSTOM], &[]), &mut Vec::new()).remove(0).holdings
        };
        assert_eq!(run(123_456_789).iter().map(|h| h.role).collect::<Vec<_>>(), [Role::Asset, Role::Info]);
        assert_eq!(run(5_000_000).iter().map(|h| h.role).collect::<Vec<_>>(), [Role::Asset, Role::Asset]);
    }

    #[test]
    fn failure_history_ends_with_a_good_read() {
        let ctx = test_ctx("failing");
        let (a, b) = (addr(USDC), addr(WETH));
        let read = |tokens, missed| Read { native: None, tokens, missed };
        update_failing(&ctx, 1, &[a, b], &read(vec![(a, None), (b, None)], vec![]));
        let f = update_failing(&ctx, 1, &[a, b], &read(vec![(a, None)], vec![b]));
        assert_eq!((f[&a].tries, f[&b].tries), (2, 1));
        // Zero balance: absent from the result, but read.
        let f = update_failing(&ctx, 1, &[a], &read(vec![], vec![]));
        assert_eq!(f.keys().collect::<Vec<_>>(), [&b]);
    }

    #[test]
    fn symbols_are_cleaned() {
        assert_eq!(clean(" US\u{200b}D\u{202e}C\n"), "USDC");
        assert_eq!(clean(&"x".repeat(90)).len(), 32);
    }

    #[test]
    #[ignore = "live"]
    fn live_all_chains() {
        let mut ctx = test_ctx("wallet");
        // Lido stETH is listed, the Uniswap v2 USDC/WETH pair is not, the third has no code.
        ctx.custom_tokens = Arc::new(
            ["0xae7ab96520DE3A18E5e111B5EaAb095312D7fE84", "0xB4e16d0168e52d35CaCD2c6185b44281Ec28C9Dc", CUSTOM]
                .map(|a| TokenRef::new(1, addr(a)))
                .into(),
        );
        let mut failed = Vec::new();
        for c in chains::CHAINS {
            let t = std::time::Instant::now();
            let s = match wallet(c.id).fetch(&ctx, addr(VITALIK), None) {
                Ok(s) => s,
                Err(e) => {
                    failed.push(format!("{}: {e}", c.name));
                    continue;
                }
            };
            let first = t.elapsed();
            let t = std::time::Instant::now();
            let again = wallet(c.id).fetch(&ctx, addr(VITALIK), Some(&s)).unwrap();
            let count = |s: &Snapshot| s.positions.iter().map(|p| p.holdings.len()).sum::<usize>();
            println!("{}: {} holdings {first:?}, then {} {:?} {:?}", c.name, count(&s), count(&again), t.elapsed(), s.warnings);
            let native = quantity(&ctx.rpc.call(c.id, "eth_getBalance", json!([VITALIK, "latest"])).unwrap()).unwrap();
            let shown = s.positions.iter().flat_map(|p| &p.holdings).find(|h| h.token == Some(TokenRef::native(c.id)));
            assert_eq!(shown.map_or(0.0, |h| h.amount), units(native, 18), "{}", c.name);
            assert_eq!(count(&s), count(&again), "{}", c.name);
            if c.id == 1 {
                assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
                assert_eq!(custom_meta(&ctx, 1, &List::of(1), &custom_tokens(&ctx, 1)).len(), 1);
            } else {
                assert!(s.warnings.is_empty(), "{}: {:?}", c.name, s.warnings);
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    }

    /// An exchange wallet with hundreds of tokens on one chain, priced end to end.
    #[test]
    #[ignore = "live"]
    fn live_large_wallet() {
        use odb_core::PriceSource;
        let ctx = test_ctx("large");
        let owner = addr("0x0D0707963952f2fBA59dD06f2b425ace40b492Fe");
        let s = wallet(56).fetch(&ctx, owner, None).unwrap();
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let holdings = &s.positions[0].holdings;
        // More than the 384 records an answer without state override can hold.
        assert!(holdings.len() > 384, "{}", holdings.len());
        let tokens = holdings.iter().filter_map(|h| Some((h.token?, Some(h.amount)))).collect();
        let t = std::time::Instant::now();
        let mut prices = HashMap::new();
        crate::Prices.prices(&ctx, &tokens, &mut prices).unwrap();
        println!("{} holdings, {} priced in {:?}", holdings.len(), prices.len(), t.elapsed());
        let mut rows: Vec<_> = holdings.iter().filter_map(|h| Some((h, prices.get(&h.token?)?))).collect();
        rows.sort_by(|a, b| (b.0.amount * b.1.usd).total_cmp(&(a.0.amount * a.1.usd)));
        for (h, p) in rows.iter().take(40) {
            println!("{:>14.0} {} {} illiquid={}", h.amount * p.usd, h.symbol, p.usd, p.illiquid);
        }
        assert!(prices.len() > tokens.len() / 2);
    }
}
