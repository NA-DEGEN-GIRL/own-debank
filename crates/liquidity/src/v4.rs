//! Uniswap v4. Its position NFTs have no owner index, so ids are found by asking `ownerOf` for every id with code
//! that runs inside `eth_call` and is never deployed. Progress is cached: only new ids are scanned later.
use crate::{
    clmm::{self, Leg},
    reader::{Answer, FEE_NOTE, Part, Reader, address, by_chain, parallel, uint},
};
use odb_core::{
    Address, Ctx, Error, Kind, Position, Result, Snapshot, Source, U256,
    abi::{Call, Data, hex, keccak, selector, unhex},
    addr, chains,
    rpc::Sub,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// Ids per scan call: about 40M gas, under the 50M cap of public nodes.
const SCAN_STEP: u64 = 9_000;
const SCAN_THREADS: usize = 6;
/// The first scan of a chain with millions of ids continues over several refreshes.
const SCAN_TIME: Duration = Duration::from_secs(45);
const MAX_NFTS: usize = 500;

struct Deployment {
    chain: u64,
    manager: &'static str,
    state_view: &'static str,
}
const fn at(chain: u64, manager: &'static str, state_view: &'static str) -> Deployment {
    Deployment { chain, manager, state_view }
}
static DEPLOYMENTS: [Deployment; 10] = [
    at(1, "0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e", "0x7ffe42c4a5deea5b0fec41c94c136cf115597227"),
    at(10, "0x3c3ea4b57a46241e54610e5f022e5c45859a1017", "0xc18a3169788f4f75a170290584eca6395c75ecdb"),
    at(56, "0x7a4a5c919ae2541aed11041a1aeee68f1287f95b", "0xd13dd3d6e93f276fafc9db9e6bb47c1180aee0c4"),
    at(130, "0x4529a01c7a0410167c5740c487a8de60232617bf", "0x86e8631a016f9068c3f085faf484ee3f5fdee8f2"),
    at(137, "0x1ec2ebf4f37e7363fdfe3551602425af0b3ceef9", "0x5ea1bd7974c8a611cbab0bdcafcb1d9cc9b3ba5a"),
    at(143, "0x5b7ec4a94ff9bedb700fb82ab09d5846972f4016", "0x77395f3b2e73ae90843717371294fa97cc419d64"),
    at(8453, "0x7c5f5a4bbd8fd63184577525326123b519429bdc", "0xa3c0c9b65bad0b08107aa264b0f3db444b867a71"),
    at(42161, "0xd88f38f930b7952f2db2432cb002e7abbf3dd869", "0x76fd297e2d437cd7f76d50f01afe6160f86e9990"),
    at(43114, "0xb74b1f14d2754acfcbbe1a221023a5cf50ab8acd", "0xc3c9e198c735a4b97e3e683f391ccbdd60b69286"),
    at(57073, "0x1b35d13a2e2528f192637f14b05f0dc0e7deb566", "0x76fd297e2d437cd7f76d50f01afe6160f86e9990"),
];

pub struct UniswapV4;
impl Source for UniswapV4 {
    fn id(&self) -> &str {
        "uniswap-v4"
    }
    fn label(&self) -> &str {
        "Uniswap V4"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        DEPLOYMENTS.iter().any(|d| ctx.chains.contains(&d.chain))
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let chains: Vec<u64> = DEPLOYMENTS.iter().map(|d| d.chain).collect();
        by_chain(ctx, prev, &chains, |chain| {
            let Some(d) = DEPLOYMENTS.iter().find(|d| d.chain == chain) else { return Ok(Part::default()) };
            // Ids shown before are good candidates even when the scan cache is gone.
            let known = prev.into_iter().flat_map(|p| &p.positions).filter(|p| p.chain == Some(chain));
            let known = known.filter_map(|p| p.id.rsplit(':').next()?.parse().ok()).collect();
            read_chain(ctx, d, account, known)
        })
    }
}

fn read_chain(ctx: &Ctx, d: &Deployment, user: Address, known: BTreeSet<u64>) -> Result<Part> {
    let manager = addr(d.manager);
    let r = Reader::pinned(ctx, d.chain)?;
    let head = r.read(&[
        Sub::new(manager, Call::new("balanceOf(address)").address(user)),
        Sub::new(manager, Call::new("nextTokenId()")),
    ])?;
    let number = |a: &Answer| uint(a).and_then(|n| u64::try_from(n).ok());
    let (Some(balance), Some(next)) = (number(&head[0]), number(&head[1])) else {
        return Err(Error::decode("Uniswap V4 포지션 수"));
    };
    let mut part = Part::default();
    if balance == 0 {
        return Ok(part);
    }
    let wanted = (balance as usize).min(MAX_NFTS);
    let found = discover(ctx, d, user, wanted, next, known)?;
    let ids: Vec<u64> = found.ids.into_iter().collect();
    if ids.len() < wanted {
        let why = found.error.map_or("다음 새로고침에서 계속 찾습니다".into(), |e| e.to_string());
        part.warnings.push(format!("V4 포지션 {balance}개 중 {}개만 찾았습니다 ({why})", ids.len()));
    } else if balance as usize > ids.len() {
        part.warnings.push(format!("V4 포지션 {balance}개 중 최근 {}개만 확인했습니다", ids.len()));
    }
    // The scan may have outlived the block pinned above.
    value(&Reader::pinned(ctx, d.chain)?, d, &ids, &mut part)?;
    Ok(part)
}

/// Scan progress of one account: every id in `lo..hi` was checked.
#[derive(Serialize, Deserialize, Default)]
struct Progress {
    lo: u64,
    hi: u64,
    ids: BTreeSet<u64>,
}
struct Found {
    ids: BTreeSet<u64>,
    /// Why the scan stopped early, if it failed.
    error: Option<Error>,
}

fn discover(ctx: &Ctx, d: &Deployment, user: Address, wanted: usize, next: u64, known: BTreeSet<u64>) -> Result<Found> {
    let key = format!("v4-ids-{}-{user}", d.chain);
    let mut p = ctx.cache.get::<Progress>(&key).map(|c| c.0).filter(|p| p.lo <= p.hi && p.hi <= next).unwrap_or_default();
    if p.hi == 0 {
        (p.lo, p.hi) = (next, next);
    }
    p.ids.extend(known);
    p.ids = still_owned(ctx, d, user, &p.ids)?;

    let scan = |from: u64, to: u64| scan_ids(ctx, d, user, from, to);
    let deadline = Instant::now() + SCAN_TIME;
    let mut error = None;
    let mut restarted = false;
    // New ids first, upwards; then older ones, newest first, until all are found.
    while p.hi < next && error.is_none() && Instant::now() < deadline {
        let steps: Vec<(u64, u64)> = (0..SCAN_THREADS as u64)
            .map(|i| (p.hi + i * SCAN_STEP, (p.hi + (i + 1) * SCAN_STEP).min(next)))
            .filter(|s| s.0 < s.1)
            .collect();
        for (step, got) in steps.iter().zip(parallel(&steps, SCAN_THREADS, |s| scan(s.0, s.1))) {
            match got {
                Ok(ids) => {
                    p.ids.extend(ids);
                    p.hi = step.1;
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    while p.ids.len() < wanted && error.is_none() && Instant::now() < deadline {
        if p.lo <= 1 {
            // Everything was checked, so an older id must have moved in since: start over once.
            if std::mem::replace(&mut restarted, true) {
                break;
            }
            p.lo = p.hi;
        }
        let steps: Vec<(u64, u64)> = (0..SCAN_THREADS as u64)
            .map(|i| {
                let to = p.lo.saturating_sub(i * SCAN_STEP).max(1);
                (to.saturating_sub(SCAN_STEP).max(1), to)
            })
            .filter(|s| s.0 < s.1)
            .collect();
        for (step, got) in steps.iter().zip(parallel(&steps, SCAN_THREADS, |s| scan(s.0, s.1))) {
            match got {
                Ok(ids) => {
                    p.ids.extend(ids);
                    p.lo = step.0;
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    while p.ids.len() > MAX_NFTS {
        p.ids.pop_first();
    }
    ctx.cache.put(&key, &p);
    Ok(Found { ids: p.ids, error })
}

fn still_owned(ctx: &Ctx, d: &Deployment, user: Address, ids: &BTreeSet<u64>) -> Result<BTreeSet<u64>> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let calls: Vec<Sub> =
        ids.iter().map(|id| Sub::new(addr(d.manager), Call::new("ownerOf(uint256)").uint(U256::from(*id)))).collect();
    // `ownerOf` reverts for burned ids, so a failed sub-call means gone here.
    let owners = Reader::latest(ctx, d.chain).read(&calls)?;
    Ok(ids.iter().zip(&owners).filter(|(_, o)| address(o) == Some(user)).map(|(id, _)| *id).collect())
}

/// Ids in `from..to` owned by `user`; halves the range when a node finds it too expensive.
fn scan_ids(ctx: &Ctx, d: &Deployment, user: Address, from: u64, to: u64) -> Result<Vec<u64>> {
    let code = scan_code(addr(d.manager), user, from, to);
    let answer = ctx.rpc.call(d.chain, "eth_call", json!([{ "data": hex(&code) }, "latest"]));
    match answer.and_then(|v| unhex(v.as_str().ok_or_else(|| Error::decode("eth_call"))?)) {
        Ok(out) if out.len() % 32 == 0 => {
            let ids: Vec<u64> = (0..out.len() / 32).map(|i| Data(&out).u64(i)).collect::<Result<_>>()?;
            if ids.iter().all(|id| (from..to).contains(id)) { Ok(ids) } else { Err(Error::decode("V4 id 검색")) }
        }
        Ok(_) => Err(Error::decode("V4 id 검색")),
        Err(e) if e.wants_split() && to - from > 1 => {
            let middle = from + (to - from) / 2;
            let mut ids = scan_ids(ctx, d, user, from, middle)?;
            ids.extend(scan_ids(ctx, d, user, middle, to)?);
            Ok(ids)
        }
        Err(e) => Err(e),
    }
}

/// EVM init code that returns every id in `from..to` whose `ownerOf` equals `user`, one word each.
/// Memory: 0x00 calldata of `ownerOf(id)`, 0x40 its answer, 0x60 the result list.
fn scan_code(manager: Address, user: Address, from: u64, to: u64) -> Vec<u8> {
    let mut c = Vec::with_capacity(160);
    c.push(0x63); // PUSH4 selector
    c.extend_from_slice(&selector("ownerOf(uint256)"));
    c.extend_from_slice(&[0x60, 0xe0, 0x1b, 0x60, 0x00, 0x52]); // SHL 224, MSTORE at 0
    c.extend_from_slice(&[0x60, 0x60]); // end of the list: 0x60
    c.push(0x67); // PUSH8 from
    c.extend_from_slice(&from.to_be_bytes());
    let head = c.len() as u8;
    c.push(0x5b); // JUMPDEST; stack: end, id
    c.push(0x67); // PUSH8 to
    c.extend_from_slice(&to.to_be_bytes());
    c.extend_from_slice(&[0x81, 0x10, 0x15, 0x60]); // DUP2 LT ISZERO: id >= to
    let exit = c.len();
    c.extend_from_slice(&[0x00, 0x57]); // JUMPI exit (patched below)
    c.extend_from_slice(&[0x80, 0x60, 0x04, 0x52]); // MSTORE id at 4
    c.extend_from_slice(&[0x60, 0x20, 0x60, 0x40, 0x60, 0x24, 0x60, 0x00, 0x73]); // out 0x40..0x60, in 0..0x24
    c.extend_from_slice(&manager.0);
    c.extend_from_slice(&[0x5a, 0xfa]); // GAS STATICCALL: 1 on success
    c.push(0x73); // PUSH20 user
    c.extend_from_slice(&user.0);
    c.extend_from_slice(&[0x60, 0x40, 0x51, 0x14, 0x16]); // MLOAD(0x40) == user AND success
    // A miss also writes the id, but the next one overwrites it.
    c.extend_from_slice(&[0x81, 0x83, 0x52]); // MSTORE id at end
    c.extend_from_slice(&[0x60, 0x05, 0x1b, 0x91, 0x90, 0x91, 0x01, 0x90]); // end += hit * 32
    c.extend_from_slice(&[0x60, 0x01, 0x01, 0x60, head, 0x56]); // id += 1, JUMP head
    c[exit] = c.len() as u8;
    c.extend_from_slice(&[0x5b, 0x50]); // JUMPDEST POP
    c.extend_from_slice(&[0x60, 0x60, 0x80, 0x91, 0x03, 0x90, 0xf3]); // RETURN(0x60, end - 0x60)
    c
}

/// `getPoolAndPositionInfo` with the packed ticks taken apart.
struct Info {
    currencies: [Address; 2],
    fee: u64,
    hooked: bool,
    pool: [u8; 32],
    lower: i32,
    upper: i32,
}
impl Info {
    fn decode(a: &Answer) -> Option<Self> {
        let bytes = a.as_ref()?;
        let d = Data(bytes);
        let packed = d.uint(5).ok()?;
        let tick = |shift: usize| {
            let bits: u32 = (packed >> shift).wrapping_to();
            (bits << 8) as i32 >> 8
        };
        Some(Self {
            currencies: [d.address(0).ok()?, d.address(1).ok()?],
            fee: d.u64(2).ok()?,
            hooked: !d.address(4).ok()?.is_zero(),
            pool: keccak(bytes.get(..160)?),
            lower: tick(8),
            upper: tick(32),
        })
    }
}

fn value(r: &Reader, d: &Deployment, ids: &[u64], part: &mut Part) -> Result<()> {
    let (manager, view) = (addr(d.manager), addr(d.state_view));
    let key = |id: u64| format!("uniswap-v4:{}:{id}", d.chain);
    let calls: Vec<Sub> = ids
        .iter()
        .flat_map(|id| {
            let id = U256::from(*id);
            [
                Sub::new(manager, Call::new("getPoolAndPositionInfo(uint256)").uint(id)),
                Sub::new(manager, Call::new("getPositionLiquidity(uint256)").uint(id)),
            ]
        })
        .collect();
    let mut open = Vec::new();
    for (id, a) in ids.iter().zip(r.read(&calls)?.as_chunks::<2>().0) {
        match (Info::decode(&a[0]), uint(&a[1])) {
            // Fees are paid out with every liquidity change, so nothing is left at zero.
            (_, Some(l)) if l.is_zero() => {}
            (Some(info), Some(_)) => open.push((*id, info)),
            _ => part.lose(key(*id), format!("V4 #{id} 읽기 실패")),
        }
    }
    let calls: Vec<Sub> = open
        .iter()
        .flat_map(|(id, i)| {
            let (lower, upper) = (i.lower as i128, i.upper as i128);
            [
                Sub::new(view, Call::new("getSlot0(bytes32)").word(i.pool)),
                Sub::new(
                    view,
                    Call::new("getPositionInfo(bytes32,address,int24,int24,bytes32)")
                        .word(i.pool)
                        .address(manager)
                        .int(lower)
                        .int(upper)
                        .uint(U256::from(*id)),
                ),
                Sub::new(view, Call::new("getFeeGrowthInside(bytes32,int24,int24)").word(i.pool).int(lower).int(upper)),
            ]
        })
        .collect();
    let states = r.read(&calls)?;
    let metas = r.tokens(open.iter().flat_map(|o| o.1.currencies))?;
    for ((id, info), a) in open.iter().zip(states.as_chunks::<3>().0) {
        let build = || -> Option<Position> {
            let (slot0, position, growth) = (Data(a[0].as_ref()?), Data(a[1].as_ref()?), Data(a[2].as_ref()?));
            let tick = i32::try_from(slot0.int(1).ok()?).ok()?;
            let liquidity = u128::try_from(position.uint(0).ok()?).ok()?;
            let (a0, a1) = clmm::amounts(liquidity, slot0.uint(0).ok()?, info.lower, info.upper)?;
            let [t0, t1] = info.currencies;
            let (m0, m1) = (metas.get(&t0)?, metas.get(&t1)?);
            let fee =
                |k: usize| Some(U256::from(clmm::fees(liquidity, growth.uint(k).ok()?, position.uint(1 + k).ok()?)));
            let legs = [
                Leg { token: t0, meta: m0, amount: a0, fee: fee(0)? },
                Leg { token: t1, meta: m1, amount: a1, fee: fee(1)? },
            ];
            // The top bit of the fee marks a fee chosen by the hook.
            let tier = if info.fee & 0x80_0000 != 0 { "동적 수수료".into() } else { format!("{}%", info.fee as f64 / 10_000.0) };
            let mut note = clmm::range_note(tick, info.lower, info.upper, m0, m1);
            if info.hooked {
                note += " · 훅 사용 풀";
            }
            Some(Position {
                id: key(*id),
                protocol: "uniswap-v4".into(),
                protocol_name: "Uniswap V4".into(),
                chain: Some(d.chain),
                kind: Kind::Liquidity,
                title: format!("{}/{} {tier}", m0.symbol, m1.symbol),
                // A hook may change what is really paid out.
                holdings: clmm::holdings(d.chain, &legs, if info.hooked { "미수령 수수료(추정)" } else { FEE_NOTE }),
                perps: Vec::new(),
                health_factor: None,
                note,
                url: "https://app.uniswap.org/positions".into(),
                as_of: r.as_of,
            })
        };
        match build() {
            Some(p) if clmm::is_dust(&p.holdings) => {}
            Some(p) => part.positions.push(p),
            None => part.lose(key(*id), format!("{} V4 #{id} 읽기 실패", chains::chain_name(d.chain))),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::testing;
    use odb_core::Role;

    #[test]
    fn packed_position_info() {
        // Ethereum id 576010.
        let words = [
            "419d0d8bdd9af5e606ae2232ed285aff190e711b",
            "dac17f958d2ee523a2206206994597c13d831ec7",
            "64",
            "1",
            "0",
            "747ba49077e00554e47f76dd716006ec3aa6786db984141eacfe62b3fe62a900",
        ];
        let data = words.iter().flat_map(|w| U256::from_str_radix(w, 16).unwrap().to_be_bytes::<32>()).collect();
        let info = Info::decode(&Some(data)).unwrap();
        assert_eq!((info.lower, info.upper, info.fee, info.hooked), (-105_815, -105_805, 100, false));
        // The word starts with the first 25 bytes of the pool id.
        assert!(hex(&info.pool).starts_with("0x747ba49077e00554e47f76dd716006ec3aa6786db984141eac"));
    }

    #[test]
    fn scan_code_jumps_land_on_jumpdests() {
        let c = scan_code(Address([1; 20]), Address([2; 20]), 1, 9001);
        let head = c.iter().position(|b| *b == 0x5b).unwrap();
        let exit = c.len() - 9;
        assert_eq!((c[exit], c[exit - 1], c[exit - 2] as usize), (0x5b, 0x56, head));
        assert!(c.windows(3).any(|w| w == [0x60, exit as u8, 0x57]));
    }

    /// Simulates a full withdrawal and compares what the user receives with the local maths.
    #[test]
    #[ignore = "live"]
    fn live_simulated_exit() {
        let mut compared = 0;
        for user in ["0xa87f6e104a7465fbc9b221396b8b2f181857b989", testing::VITALIK] {
            let (ctx, d, user) = (testing::ctx(&[1]), &DEPLOYMENTS[0], addr(user));
            let s = UniswapV4.fetch(&ctx, user, None).unwrap();
            testing::print(&s);
            let ids: Vec<u64> = s.positions.iter().map(|p| p.id.rsplit(':').next().unwrap().parse().unwrap()).collect();
            let r = Reader::pinned(&ctx, 1).unwrap();
            let mut part = Part::default();
            value(&r, d, &ids, &mut part).unwrap();
            for (id, p) in ids.iter().zip(&part.positions).filter(|x| !x.1.note.contains("훅")).take(8) {
                let paid = withdraw(&r, d, user, *id);
                for (k, (token, raw)) in paid.into_iter().enumerate() {
                    let meta = &r.tokens([token]).unwrap()[&token];
                    let real = odb_core::abi::units(raw, meta.decimals);
                    let shown: f64 =
                        p.holdings.iter().filter(|h| h.token.unwrap().address == token && h.role != Role::Info).map(|h| h.amount).sum();
                    println!("{} {k} {shown} / {real}", p.id);
                    // Rounding: amount and fee are floored separately.
                    assert!((shown - real).abs() <= real * 1e-12 + 1.5 * 10f64.powi(-(meta.decimals as i32)));
                }
                compared += 1;
            }
        }
        assert!(compared > 2);
    }

    /// Token amounts paid by `DECREASE_LIQUIDITY` (everything) and `TAKE_PAIR`.
    fn withdraw(r: &Reader, d: &Deployment, user: Address, id: u64) -> [(Address, U256); 2] {
        let manager = addr(d.manager);
        let id = U256::from(id);
        let a = r
            .read(&[
                Sub::new(manager, Call::new("getPoolAndPositionInfo(uint256)").uint(id)),
                Sub::new(manager, Call::new("getPositionLiquidity(uint256)").uint(id)),
            ])
            .unwrap();
        let currencies = Info::decode(&a[0]).unwrap().currencies;
        let n = |v: u64| U256::from(v);
        let unlock = Call(Vec::new())
            .uint(n(0x40)).uint(n(0x80)) // actions, params
            .bytes_tail(&[0x01, 0x11])
            .uint(n(2)).uint(n(0x40)).uint(n(0x40 + 0x20 + 0xc0))
            .uint(n(0xc0)).uint(id).uint(uint(&a[1]).unwrap()).uint(n(0)).uint(n(0)).uint(n(0xa0)).uint(n(0))
            .uint(n(0x60)).address(currencies[0]).address(currencies[1]).address(user)
            .0;
        let data = Call::new("modifyLiquidities(bytes,uint256)").uint(n(0x40)).uint(n(u32::MAX as u64)).bytes_tail(&unlock).0;
        let call = json!({ "from": user, "to": manager, "data": hex(&data) });
        let params = json!([{ "blockStateCalls": [{ "calls": [call] }], "traceTransfers": true }, r.block]);
        let out = r.ctx.rpc.call(d.chain, "eth_simulateV1", params).unwrap();
        let tx = &out[0]["calls"][0];
        assert_eq!(tx["status"], "0x1", "{tx}");
        let transfer = hex(&keccak(b"Transfer(address,address,uint256)"));
        let to = format!("0x{:0>64}", &user.to_string()[2..]);
        currencies.map(|c| {
            // Native transfers are reported under this marker address.
            let emitter = if c.is_zero() { addr("0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE") } else { c };
            let sum = tx["logs"].as_array().unwrap().iter().filter(|l| {
                let from_token = l["address"].as_str().unwrap().eq_ignore_ascii_case(&emitter.to_string());
                from_token && l["topics"][0] == *transfer && l["topics"][2] == *to
            });
            let sum = sum.fold(U256::ZERO, |s, l| s + U256::from_be_slice(&unhex(l["data"].as_str().unwrap()).unwrap()));
            (c, sum)
        })
    }

    #[test]
    #[ignore = "live"]
    fn live_all_chains() {
        let chains: Vec<u64> = DEPLOYMENTS.iter().map(|d| d.chain).collect();
        let t = Instant::now();
        let s = UniswapV4.fetch(&testing::ctx(&chains), addr(testing::VITALIK), None).unwrap();
        testing::print(&s);
        println!("{:?}", t.elapsed());
        assert!(!s.positions.is_empty());
    }

    /// The scan finds exactly what `balanceOf` promises, first from scratch and then from the cache.
    #[test]
    #[ignore = "live"]
    fn live_discovery() {
        let ctx = testing::ctx(&[8453]);
        let d = DEPLOYMENTS.iter().find(|d| d.chain == 8453).unwrap();
        let user = addr("0x5d94043ec03b7ca4a5d4790cdf6dffee313e9d96");
        let r = Reader::pinned(&ctx, d.chain).unwrap();
        let manager = addr(d.manager);
        let a = r.read(&[
            Sub::new(manager, Call::new("balanceOf(address)").address(user)),
            Sub::new(manager, Call::new("nextTokenId()")),
        ]);
        let a: Vec<u64> = a.unwrap().iter().map(|a| uint(a).unwrap().try_into().unwrap()).collect();
        let _ = std::fs::remove_file(std::env::temp_dir().join(format!("odb-liquidity-test/v4-ids-8453-{user}.json")));
        for _ in 0..4 {
            let t = Instant::now();
            let found = discover(&ctx, d, user, a[0] as usize, a[1], BTreeSet::new()).unwrap();
            println!("{:?} of {} in {:?} ({:?})", found.ids, a[0], t.elapsed(), found.error);
            if found.ids.len() == a[0] as usize {
                return;
            }
        }
        panic!("not all ids found");
    }
}
