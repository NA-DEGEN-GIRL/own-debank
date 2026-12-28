//! Uniswap v3 and its forks: wallet NFTs, PancakeSwap farm stakes and Aero / Aerodrome gauge stakes.
use crate::{
    clmm::{self, Leg},
    reader::{Answer, FEE_NOTE, Part, Reader, address, array, by_chain, uint},
};
use odb_core::{
    Address, Ctx, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256,
    abi::{Call, Data, units},
    addr,
    rpc::Sub,
};
use std::collections::{BTreeSet, HashMap};

const DAY: u64 = 86_400;
/// Newest NFTs read per owner and contract; some wallets hold thousands.
const MAX_NFTS: usize = 500;

/// Emissions of every new gauge end up as this token: paid directly on Base, elsewhere as xAERO redeemable 1:1.
const AERO: &str = "0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee";
const AERO_OLD: &str = "0x940181a94A35A4569E4529A3CDfB74e38FD98631";
const AERODROME_VOTER: &str = "0x16613524e02ad97eDfeF371bC883F2F5d6C480A5";

#[derive(Clone, Copy, PartialEq)]
enum Farm {
    None,
    /// PancakeSwap MasterChefV3 and the chain's CAKE token.
    MasterChef(&'static str, &'static str),
    /// `pool.gauge()`; rewards in new AERO.
    AeroGauges,
    /// `voter.gauges(pool)`; killed gauges still hold stakes. Rewards in old AERO.
    AerodromeGauges,
}
impl Farm {
    /// Slipstream forks identify pools by tick spacing instead of the fee.
    fn slipstream(self) -> bool {
        matches!(self, Self::AeroGauges | Self::AerodromeGauges)
    }
}

struct Deployment {
    protocol: &'static str,
    name: &'static str,
    chain: u64,
    manager: &'static str,
    farm: Farm,
    url: &'static str,
}
impl Deployment {
    /// Prefix of its position ids; Aerodrome has three managers with separate id ranges on one chain.
    fn id(&self) -> String {
        match self.farm {
            Farm::AerodromeGauges => format!("{}:{}:{}", self.protocol, self.chain, self.manager[2..8].to_ascii_lowercase()),
            _ => format!("{}:{}", self.protocol, self.chain),
        }
    }
}

const fn uniswap(chain: u64, manager: &'static str) -> Deployment {
    Deployment { protocol: "uniswap-v3", name: "Uniswap V3", chain, manager, farm: Farm::None, url: "https://app.uniswap.org/positions" }
}
const fn pancake(chain: u64, chef: &'static str, cake: &'static str) -> Deployment {
    Deployment {
        protocol: "pancakeswap-v3",
        name: "PancakeSwap V3",
        chain,
        manager: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364",
        farm: Farm::MasterChef(chef, cake),
        url: "https://pancakeswap.finance/liquidity/positions",
    }
}
const fn aero(chain: u64) -> Deployment {
    Deployment {
        protocol: "aero",
        name: "Aero",
        chain,
        manager: "0x4857DB576eE0e45F10525eC59527BfD10beeC60b",
        farm: Farm::AeroGauges,
        url: "https://aero.finance/dash",
    }
}
const fn aerodrome(manager: &'static str) -> Deployment {
    Deployment { protocol: "aerodrome", name: "Aerodrome", chain: 8453, manager, farm: Farm::AerodromeGauges, url: "https://aerodrome.finance/dash" }
}

static DEPLOYMENTS: [Deployment; 24] = [
    uniswap(1, "0xC36442b4a4522E871399CD717aBDD847Ab11FE88"),
    uniswap(10, "0xC36442b4a4522E871399CD717aBDD847Ab11FE88"),
    uniswap(137, "0xC36442b4a4522E871399CD717aBDD847Ab11FE88"),
    uniswap(42161, "0xC36442b4a4522E871399CD717aBDD847Ab11FE88"),
    uniswap(8453, "0x03a520b32C04BF3bEEf7BEb72E919cf822Ed34f1"),
    uniswap(56, "0x7b8A01B39D58278b5DE7e48c8449c9f4F5170613"),
    uniswap(130, "0x943e6e07a7E8E791dAFC44083e54041D743C46E9"),
    uniswap(43114, "0x655C406EBFa14EE2006250925e54ec43AD184f8B"),
    uniswap(143, "0x7197E214c0b767cFB76Fb734ab638E2c192F4E53"),
    pancake(1, "0x556B9306565093C855AEA9AE92A594704c2Cd59e", "0x152649eA73beAb28c5b49B26eb48f7EAD6d4c898"),
    pancake(56, "0x556B9306565093C855AEA9AE92A594704c2Cd59e", "0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82"),
    pancake(8453, "0xC6A2Db661D5a5690172d8eB0a7DEA2d3008665A3", "0x3055913c90Fcc1A6CE9a358911721eEb942013A1"),
    pancake(42161, "0x5e09ACf80C0296740eC5d6F643005a4ef8DaA694", "0x1b896893dfc86bb67Cf57767298b9073D2c1bA2c"),
    aero(1),
    aero(10),
    aero(8453),
    aero(42161),
    aero(57073),
    aero(4663),
    aerodrome("0x827922686190790b37229fd06084350E74485b72"),
    aerodrome("0xa990c6a764b73bf43cee5bb40339c3322fb9d55f"),
    aerodrome("0xe1f8cd9ac4e4a65f54f38a5cdafca44f6dd68b53"),
    Deployment {
        protocol: "project-x",
        name: "Project X",
        chain: 999,
        manager: "0xeaD19AE861c29bBb2101E834922B2FEee69B9091",
        farm: Farm::None,
        url: "https://www.prjx.com/portfolio",
    },
    Deployment {
        protocol: "hyperswap-v3",
        name: "HyperSwap V3",
        chain: 999,
        manager: "0x6eDA206207c09e5428F281761DdC0D300851fBC8",
        farm: Farm::None,
        url: "https://app.hyperswap.exchange",
    },
];

/// Where an NFT sits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Wallet,
    Chef,
    Gauge(Address),
}
struct Nft<'a> {
    at: &'a Deployment,
    place: Place,
    id: U256,
}
impl Nft<'_> {
    fn key(&self) -> String {
        format!("{}:{}", self.at.id(), self.id)
    }
}

/// `positions(uint256)` without the parts the app does not need.
#[derive(Clone)]
struct Info {
    token0: Address,
    token1: Address,
    /// Fee in hundredths of a bip, or the tick spacing on Slipstream.
    tier: u32,
    lower: i32,
    upper: i32,
    liquidity: u128,
    last: [U256; 2],
    owed: [u128; 2],
}
impl Info {
    fn decode(a: &Answer) -> Option<Self> {
        let d = Data(a.as_ref()?);
        let read = || -> Result<Self> {
            let small = |v: i128| i32::try_from(v).map_err(odb_core::Error::decode);
            let big = |v: U256| u128::try_from(v).map_err(odb_core::Error::decode);
            Ok(Self {
                token0: d.address(2)?,
                token1: d.address(3)?,
                tier: d.u64(4)? as u32,
                lower: small(d.int(5)?)?,
                upper: small(d.int(6)?)?,
                liquidity: big(d.uint(7)?)?,
                last: [d.uint(8)?, d.uint(9)?],
                owed: [big(d.uint(10)?)?, big(d.uint(11)?)?],
            })
        };
        read().ok()
    }
}

/// Pool state around one position: slot0, the two global counters, the two ticks.
struct State {
    sqrt_price: U256,
    tick: i32,
    inside: [U256; 2],
}
impl State {
    const CALLS: usize = 5;
    fn calls(pool: Address, info: &Info) -> [Sub; Self::CALLS] {
        [
            Sub::new(pool, Call::new("slot0()")),
            Sub::new(pool, Call::new("feeGrowthGlobal0X128()")),
            Sub::new(pool, Call::new("feeGrowthGlobal1X128()")),
            Sub::new(pool, Call::new("ticks(int24)").int(info.lower as i128)),
            Sub::new(pool, Call::new("ticks(int24)").int(info.upper as i128)),
        ]
    }
    fn decode(a: &[Answer], info: &Info, slipstream: bool) -> Option<Self> {
        let slot0 = Data(a[0].as_ref()?);
        let tick = i32::try_from(slot0.int(1).ok()?).ok()?;
        let (lower, upper) = (Data(a[3].as_ref()?), Data(a[4].as_ref()?));
        // Slipstream has `stakedLiquidityNet` before the outside counters.
        let first = if slipstream { 3 } else { 2 };
        let inside = |i: usize| {
            let (out_lower, out_upper) = (lower.uint(first + i).ok()?, upper.uint(first + i).ok()?);
            Some(clmm::growth_inside(tick, info.lower, info.upper, uint(&a[1 + i])?, out_lower, out_upper))
        };
        Some(Self { sqrt_price: slot0.uint(0).ok()?, tick, inside: [inside(0)?, inside(1)?] })
    }
}

pub struct UniswapV3;
impl Source for UniswapV3 {
    fn id(&self) -> &str {
        "uniswap-v3"
    }
    fn label(&self) -> &str {
        "Uniswap V3 계열"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        DEPLOYMENTS.iter().any(|d| ctx.chains.contains(&d.chain))
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let chains: Vec<u64> = DEPLOYMENTS.iter().map(|d| d.chain).collect::<BTreeSet<_>>().into_iter().collect();
        by_chain(ctx, prev, &chains, |chain| read_chain(ctx, chain, account))
    }
}

fn read_chain(ctx: &Ctx, chain: u64, user: Address) -> Result<Part> {
    let mut part = Part::default();
    let here: Vec<&Deployment> = DEPLOYMENTS.iter().filter(|d| d.chain == chain).collect();
    let mut gauges: Vec<(&Deployment, Address)> = Vec::new();
    for d in here.iter().filter(|d| d.farm.slipstream()) {
        match gauge_list(ctx, d) {
            Ok(g) => gauges.extend(g.into_iter().map(|g| (*d, g))),
            Err(e) => part.lose(d.id(), format!("{} 게이지 목록을 읽지 못했습니다 ({e})", d.name)),
        }
    }
    let r = Reader::pinned(ctx, chain)?;
    let nfts = find(&r, &here, &gauges, user, &mut part)?;
    if !nfts.is_empty() {
        value(&r, user, nfts, &mut part)?;
    }
    Ok(part)
}

/// Every gauge of a Slipstream deployment. New pools and gauges are rare, so the list is cached.
fn gauge_list(ctx: &Ctx, d: &Deployment) -> Result<Vec<Address>> {
    // The old voter no longer creates gauges, and walking its 12,000 pools takes a while.
    let max_age = if d.farm == Farm::AeroGauges { DAY } else { 30 * DAY };
    ctx.cache.get_or(&format!("gauges-{}", d.id()), max_age, || {
        let all = |v: Vec<Answer>| {
            v.iter().map(address).collect::<Option<Vec<_>>>().ok_or_else(|| odb_core::Error::decode("게이지 목록"))
        };
        let r = Reader::latest(ctx, d.chain);
        let factory = all(r.read(&[Sub::new(addr(d.manager), Call::new("factory()"))])?)?[0];
        let count = r.read(&[Sub::new(factory, Call::new("allPoolsLength()"))])?;
        let count = uint(&count[0]).and_then(|n| u64::try_from(n).ok()).filter(|n| *n < 100_000);
        let count = count.ok_or_else(|| odb_core::Error::decode("풀 개수"))?;
        let pools: Vec<Sub> = (0..count).map(|i| Sub::new(factory, Call::new("allPools(uint256)").uint(U256::from(i)))).collect();
        let gauges: Vec<Sub> = all(r.read(&pools)?)?
            .into_iter()
            .map(|p| match d.farm {
                Farm::AeroGauges => Sub::new(p, Call::new("gauge()")),
                _ => Sub::new(addr(AERODROME_VOTER), Call::new("gauges(address)").address(p)),
            })
            .collect();
        Ok(all(r.read(&gauges)?)?.into_iter().filter(|g| !g.is_zero()).collect())
    })
}

/// All NFTs of the user, in the wallet or staked, plus Aero emissions left behind after unstaking.
fn find<'a>(
    r: &Reader, here: &[&'a Deployment], gauges: &[(&'a Deployment, Address)], user: Address, part: &mut Part,
) -> Result<Vec<Nft<'a>>> {
    // Contracts with an ERC-721 style index, then gauges.
    let mut indexed: Vec<(&Deployment, Place, Address)> = Vec::new();
    for d in here {
        indexed.push((*d, Place::Wallet, addr(d.manager)));
        if let Farm::MasterChef(chef, _) = d.farm {
            indexed.push((*d, Place::Chef, addr(chef)));
        }
    }
    let mut calls: Vec<Sub> =
        indexed.iter().map(|x| Sub::new(x.2, Call::new("balanceOf(address)").address(user))).collect();
    calls.extend(gauges.iter().map(|g| Sub::new(g.1, Call::new("stakedLength(address)").address(user))));
    let new_gauges: Vec<_> = gauges.iter().filter(|g| g.0.farm == Farm::AeroGauges).collect();
    calls.extend(new_gauges.iter().map(|g| Sub::new(g.1, Call::new("deferredEmissions(address)").address(user))));
    let counts: Vec<Option<U256>> = r.read(&calls)?.iter().map(uint).collect();
    let (index_counts, rest) = counts.split_at(indexed.len());
    let (staked, deferred) = rest.split_at(gauges.len());

    let mut calls = Vec::new();
    let mut owners = Vec::new();
    for ((d, place, contract), n) in indexed.iter().zip(index_counts) {
        let Some(n) = n.and_then(|n| usize::try_from(n).ok()) else {
            part.lose(d.id(), format!("{} 포지션 수를 읽지 못했습니다", d.name));
            continue;
        };
        if n > MAX_NFTS {
            part.warnings.push(format!("{} NFT {n}개 중 최근 {MAX_NFTS}개만 확인했습니다", d.name));
        }
        for i in n.saturating_sub(MAX_NFTS)..n {
            calls.push(Sub::new(*contract, Call::new("tokenOfOwnerByIndex(address,uint256)").address(user).uint(U256::from(i))));
            owners.push((*d, *place));
        }
    }
    let first_gauge = calls.len();
    let mut unread = BTreeSet::new();
    for ((d, gauge), n) in gauges.iter().zip(staked) {
        match n {
            Some(n) if n.is_zero() => {}
            Some(_) => {
                calls.push(Sub::new(*gauge, Call::new("stakedValues(address)").address(user)));
                owners.push((*d, Place::Gauge(*gauge)));
            }
            None => {
                unread.insert(d.id());
            }
        }
    }
    let answers = r.read(&calls)?;
    let mut nfts = Vec::new();
    for (i, ((d, place), a)) in owners.into_iter().zip(&answers).enumerate() {
        let ids = if i < first_gauge { uint(a).map(|id| vec![id]) } else { a.as_ref().and_then(|a| array(a, 0)) };
        match ids {
            Some(ids) => nfts.extend(ids.into_iter().map(|id| Nft { at: d, place, id })),
            None => {
                unread.insert(d.id());
            }
        }
    }
    for id in unread {
        part.lose(&id, format!("{id} 일부 포지션을 읽지 못했습니다"));
    }
    // By count, not by `nfts`: ids that could not be read are carried over with their rewards.
    let empty: BTreeSet<Address> =
        gauges.iter().zip(staked).filter(|(_, n)| n.is_some_and(|n| n.is_zero())).map(|(g, _)| g.1).collect();
    for ((d, gauge), amount) in new_gauges.into_iter().zip(deferred) {
        let id = format!("{}:gauge:{gauge}", d.id());
        let Some(amount) = *amount else {
            part.lose(id, format!("{} 게이지 보상을 읽지 못했습니다", d.name));
            continue;
        };
        // While something is staked `earned` already contains the deferred part.
        if !amount.is_zero() && empty.contains(gauge) {
            let mut p = position(d, id, r.as_of);
            p.kind = Kind::Rewards;
            p.title = "해제한 스테이킹의 보상".into();
            p.holdings.push(reward(d, amount));
            part.positions.push(p);
        }
    }
    Ok(nfts)
}

fn position(d: &Deployment, id: String, as_of: u64) -> Position {
    Position {
        id,
        protocol: d.protocol.into(),
        protocol_name: d.name.into(),
        chain: Some(d.chain),
        kind: Kind::Liquidity,
        title: String::new(),
        holdings: Vec::new(),
        perps: Vec::new(),
        health_factor: None,
        note: String::new(),
        url: d.url.into(),
        as_of,
    }
}

fn reward(d: &Deployment, amount: U256) -> Holding {
    let (symbol, token, note) = match d.farm {
        Farm::MasterChef(_, cake) => ("CAKE", TokenRef::new(d.chain, addr(cake)), "파밍 보상"),
        Farm::AerodromeGauges => ("AERO", TokenRef::new(8453, addr(AERO_OLD)), "게이지 보상"),
        _ if d.chain == 8453 => ("AERO", TokenRef::new(8453, addr(AERO)), "게이지 보상"),
        // Named like the token it refers to, whose address can be looked up.
        _ => ("AERO", TokenRef::new(8453, addr(AERO)), "게이지 보상 · xAERO로 지급, Base AERO로 1:1 상환"),
    };
    Holding::token(symbol, Role::Reward, units(amount, 18), token).note(note)
}

fn value(r: &Reader, user: Address, nfts: Vec<Nft>, part: &mut Part) -> Result<()> {
    // Details, plus the reward call of staked NFTs. A new gauge pays for all ids of the user in one sum.
    let mut calls: Vec<Sub> =
        nfts.iter().map(|n| Sub::new(addr(n.at.manager), Call::new("positions(uint256)").uint(n.id))).collect();
    let mut reward_of: HashMap<usize, usize> = HashMap::new();
    let mut summed = BTreeSet::new();
    for (i, n) in nfts.iter().enumerate() {
        let call = match (n.place, n.at.farm) {
            (Place::Chef, Farm::MasterChef(chef, _)) => Sub::new(addr(chef), Call::new("pendingCake(uint256)").uint(n.id)),
            (Place::Gauge(g), Farm::AerodromeGauges) => {
                Sub::new(g, Call::new("earned(address,uint256)").address(user).uint(n.id))
            }
            (Place::Gauge(g), _) if summed.insert(g) => Sub::new(g, Call::new("earned(address)").address(user)),
            _ => continue,
        };
        reward_of.insert(i, calls.len());
        calls.push(call);
    }
    let answers = r.read(&calls)?;

    let mut open = Vec::new();
    for (i, n) in nfts.iter().enumerate() {
        match Info::decode(&answers[i]) {
            Some(info) if info.liquidity > 0 || info.owed != [0, 0] => open.push((i, n, info)),
            // Closed positions stay in the wallet as empty NFTs; in a farm they may still hold a reward.
            Some(info) => match reward_of.get(&i).map(|a| uint(&answers[*a])) {
                None => {}
                Some(Some(x)) if x.is_zero() => {}
                Some(Some(_)) => open.push((i, n, info)),
                Some(None) => part.lose(n.key(), format!("{} #{} 보상을 읽지 못했습니다", n.at.name, n.id)),
            },
            None => part.lose(n.key(), format!("{} #{} 읽기 실패", n.at.name, n.id)),
        }
    }
    let managers: Vec<Address> = open.iter().map(|o| addr(o.1.at.manager)).collect::<BTreeSet<_>>().into_iter().collect();
    let factories = r.read(&managers.iter().map(|m| Sub::new(*m, Call::new("factory()"))).collect::<Vec<_>>())?;
    let factories: HashMap<Address, Address> =
        managers.into_iter().zip(&factories).filter_map(|(m, f)| Some((m, address(f)?))).collect();
    let metas = r.tokens(open.iter().flat_map(|o| [o.2.token0, o.2.token1]))?;

    let pools = r.read(
        &open
            .iter()
            .map(|(_, n, i)| {
                let signature = if n.at.farm.slipstream() { "getPool(address,address,int24)" } else { "getPool(address,address,uint24)" };
                let factory = factories.get(&addr(n.at.manager)).copied().unwrap_or_default();
                Sub::new(factory, Call::new(signature).address(i.token0).address(i.token1).uint(U256::from(i.tier)))
            })
            .collect::<Vec<_>>(),
    )?;
    let states: Vec<Sub> =
        open.iter().zip(&pools).flat_map(|(o, p)| State::calls(address(p).unwrap_or_default(), &o.2)).collect();
    let states = r.read(&states)?;

    for ((i, n, info), state) in open.into_iter().zip(states.as_chunks::<{ State::CALLS }>().0) {
        let build = || -> Option<Position> {
            let state = State::decode(state, &info, n.at.farm.slipstream())?;
            let (m0, m1) = (metas.get(&info.token0)?, metas.get(&info.token1)?);
            let (a0, a1) = clmm::amounts(info.liquidity, state.sqrt_price, info.lower, info.upper)?;
            // Swap fees of a gauge stake belong to the gauge, not to the staker.
            let fee = |k: usize| match n.place {
                Place::Gauge(_) => U256::ZERO,
                _ => U256::from(info.owed[k].wrapping_add(clmm::fees(info.liquidity, state.inside[k], info.last[k]))),
            };
            let legs = [
                Leg { token: info.token0, meta: m0, amount: a0, fee: fee(0) },
                Leg { token: info.token1, meta: m1, amount: a1, fee: fee(1) },
            ];
            let mut p = position(n.at, n.key(), r.as_of);
            let tier = if n.at.farm.slipstream() {
                format!("틱 간격 {}", info.tier)
            } else {
                format!("{}%", info.tier as f64 / 10_000.0)
            };
            p.title = format!("{}/{} {tier}", m0.symbol, m1.symbol);
            p.holdings = clmm::holdings(n.at.chain, &legs, FEE_NOTE);
            p.note = if info.liquidity == 0 {
                "유동성 회수됨 · 미수령분만 남음".into()
            } else {
                clmm::range_note(state.tick, info.lower, info.upper, m0, m1)
            };
            match n.place {
                Place::Wallet => {}
                Place::Chef => p.note += " · 파밍 중",
                Place::Gauge(_) => p.note += " · 게이지 예치",
            }
            Some(p)
        };
        let Some(mut p) = build() else {
            part.lose(n.key(), format!("{} #{} 읽기 실패", n.at.name, n.id));
            continue;
        };
        match reward_of.get(&i).map(|a| uint(&answers[*a])) {
            Some(None) => {
                part.warnings.push(format!("{} #{} 보상을 읽지 못했습니다", n.at.name, n.id));
                part.incomplete.push(p);
                continue;
            }
            Some(Some(amount)) if !amount.is_zero() => {
                let mut row = reward(n.at, amount);
                let shared = nfts.iter().filter(|o| o.place == n.place).count();
                if shared > 1 && n.at.farm == Farm::AeroGauges {
                    row.note += &format!(" · 같은 게이지 {shared}개 합계");
                }
                p.holdings.push(row);
            }
            _ => {}
        }
        if !clmm::is_dust(&p.holdings) {
            part.positions.push(p);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::testing;
    use serde_json::json;

    /// Answer from comma separated hex words.
    fn words(text: &str) -> Answer {
        let word = |w: &str| U256::from_str_radix(w, 16).unwrap().to_be_bytes::<32>();
        Some(text.split(',').flat_map(word).collect())
    }

    /// Chain state captured in one block with the results of simulated `collect` and `decreaseLiquidity` calls.
    fn check(slipstream: bool, position: &str, state: [&str; 5], collected: [u128; 2], removed: [u64; 2]) {
        let info = Info::decode(&words(position)).unwrap();
        let state = State::decode(&state.map(words), &info, slipstream).unwrap();
        let fee = |k: usize| info.owed[k] + clmm::fees(info.liquidity, state.inside[k], info.last[k]);
        assert_eq!([fee(0), fee(1)], collected);
        let got = clmm::amounts(info.liquidity, state.sqrt_price, info.lower, info.upper).unwrap();
        assert_eq!(got, (U256::from(removed[0]), U256::from(removed[1])));
    }

    /// Ethereum block 26723608, NFT 1429854.
    #[test]
    fn uniswap_matches_simulation() {
        check(
            false,
            "0,0,c02aaa39b223fe8d0a0e5c4f27ead9083c756cc2,dac17f958d2ee523a2206206994597c13d831ec7,1f4,fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffce6e0,fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffcea64,ebc73336681,fffffffffffffffffffffffffffffe5d1b4377d18a8e6ea0ec68ca893cfbb64d,ffffffffffffffffffffffffffffffffffffef5bc491fee538bf2880368f8eae,0,0",
            [
                "2a0c35eca93df538fafdd,fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffce903",
                "21034b939c13a64512757392c07d60c53c47",
                "11cb75bd40cc1d1d1150e7e1ac36a",
                "435c30cf70142d,ffffffffffffffffffffffffffffffffffffffffffffffffffbcc14816f6b8d5,20f15ff5796d48fd2d93da438116c46f8b3f,11c3ce179ae927fc62c27f90feb4c,ffffffffffffffffffffffffffffffffffffffffffffffffffffdfeb593994c9",
                "68bee608ceb2,4b45ffa201b0,1b48e0576e37e8528c5a1df21703260b9c8,111ca816301acdef0ebe840f51d5,fffffffffffffffffffffffffffffffffffffffffffffffffffffc18a4264bfc",
            ],
            [4198284586930, 7746],
            [7066746058161493, 17531203],
        );
    }

    /// Base block 76038228, NFT 9856905.
    #[test]
    fn slipstream_matches_simulation() {
        check(
            true,
            "0,0,833589fcd6edb6e08f4c7c32d4f71b54bda02913,cbb7c0000ab88b473b1f5afd9ef808440eed33bf,32,ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff0c40,ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff0f2e,3cd7f958,9b2bd7783f76ace5ea22d91bc02ffe4,4f529b8762ae5df9793d0a8ecefd0,13346c,ba9",
            [
                "b6dc820e5457e3fd25053e3,ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff0d18",
                "5e339ff3f707d243e825d039b9be3cc6",
                "30bf43e1d1a2e648b8d3838e43221a",
                "3ecd068d56,3ecd068d56,3d5ad46191,1ff3e7d0587f60f71bbf521abd6ebb12,d0fa35e2c04c300370aaed2c38a30",
                "7562d5d51,fffffffffffffffffffffffffffffffffffffffffffffffffffffffa1b1e5c05,fffffffffffffffffffffffffffffffffffffffffffffffffffffffabcd8cff4,3433874e431fb6bdfd3398afe8b1e923,1e8c4bb641f6a832b060d47aef6dfe",
            ],
            [2651885, 5794],
            [602242345, 489803],
        );
    }

    /// Runs the real contracts from the owner's address and compares them with the local maths, in the same block.
    fn compare(chain: u64, user: &str) -> usize {
        let (ctx, user) = (testing::ctx(&[chain]), addr(user));
        let here: Vec<&Deployment> = DEPLOYMENTS.iter().filter(|d| d.chain == chain).collect();
        let gauges: Vec<_> = here
            .iter()
            .filter(|d| d.farm.slipstream())
            .flat_map(|d| gauge_list(&ctx, d).unwrap().into_iter().map(|g| (*d, g)))
            .collect();
        let r = Reader::pinned(&ctx, chain).unwrap();
        let mut part = Part::default();
        let nfts = find(&r, &here, &gauges, user, &mut part).unwrap();
        let places: HashMap<String, (Place, &Deployment, U256)> =
            nfts.iter().map(|n| (n.key(), (n.place, n.at, n.id))).collect();
        value(&r, user, nfts, &mut part).unwrap();
        assert_eq!(part.lost, Vec::<String>::new());
        let send = |from: Address, to: Address, call: Call| -> [U256; 2] {
            let tx = json!({ "from": from, "to": to, "data": odb_core::abi::hex(&call.0) });
            let out = ctx.rpc.call(chain, "eth_call", json!([tx, r.block])).unwrap();
            let out = odb_core::abi::unhex(out.as_str().unwrap()).unwrap();
            [Data(&out).uint(0).unwrap(), Data(&out).uint(1).unwrap()]
        };
        let open: Vec<_> = part.positions.iter().filter(|p| p.kind == Kind::Liquidity).take(4).collect();
        for p in &open {
            let (place, at, id) = places[&p.id];
            let manager = addr(at.manager);
            let (from, to) = match (place, at.farm) {
                (Place::Chef, Farm::MasterChef(chef, _)) => (user, addr(chef)),
                (Place::Gauge(g), _) => (g, manager),
                _ => (user, manager),
            };
            let all = U256::from(u128::MAX);
            let collect = Call::new("collect((uint256,address,uint128,uint128))").uint(id).address(user).uint(all).uint(all);
            let fees = send(from, to, collect);
            let info = r.read(&[Sub::new(manager, Call::new("positions(uint256)").uint(id))]).unwrap();
            let info = Info::decode(&info[0]).unwrap();
            let amounts = if info.liquidity == 0 {
                [U256::ZERO; 2]
            } else {
                let call = Call::new("decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))").uint(id);
                let call = call.uint(U256::from(info.liquidity)).uint(U256::ZERO).uint(U256::ZERO).uint(U256::from(u64::MAX));
                match place {
                    // Staked liquidity is locked in the pool: unstake first.
                    Place::Gauge(g) => {
                        let tx = |to: Address, call: &Call| json!({ "from": user, "to": to, "data": odb_core::abi::hex(&call.0) });
                        let calls = [tx(g, &Call::new("withdraw(uint256)").uint(id)), tx(manager, &call)];
                        let params = json!([{ "blockStateCalls": [{ "calls": calls }] }, r.block]);
                        let out = ctx.rpc.call(chain, "eth_simulateV1", params).unwrap();
                        let out = odb_core::abi::unhex(out[0]["calls"][1]["returnData"].as_str().unwrap()).unwrap();
                        [Data(&out).uint(0).unwrap(), Data(&out).uint(1).unwrap()]
                    }
                    _ => send(from, to, call),
                }
            };
            let metas = r.tokens([info.token0, info.token1]).unwrap();
            for (k, token) in [info.token0, info.token1].into_iter().enumerate() {
                for (role, note, raw) in [(Role::Asset, "", amounts[k]), (Role::Reward, "미수령 수수료", fees[k])] {
                    let shown = p.holdings.iter().find(|h| {
                        h.role == role && h.note == note && h.token == Some(TokenRef::new(chain, token))
                    });
                    let shown = shown.map_or(0.0, |h| h.amount);
                    let real = units(raw, metas[&token].decimals);
                    println!("{} {role:?} {shown} / {real}", p.id);
                    // The pool keeps one rounded balance for all NFTs with the same range: a few raw units less.
                    let rounding = 10.0 / 10f64.powi(metas[&token].decimals as i32);
                    assert!((shown - real).abs() <= real * 1e-12 + rounding, "{} {role:?}: {shown} != {real}", p.id);
                }
            }
        }
        open.len()
    }

    #[test]
    #[ignore = "live"]
    fn live_simulated_exit() {
        let compared: Vec<usize> = [
            (1, "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"),
            (1, "0x1723a0c1d2a612d53acd204ac5aec8a68fe258ed"),
            (42161, "0x0973e2e34dd7ae1d7cbff7c938f1428d99f27250"),
            (8453, "0x6f58659d10cea5bdca93b224ebcde1c00952b0c6"),
            (8453, "0x6c0b0320c3149eb764eaa811b9321e24c74252ea"),
            (8453, "0xa3e0b53d826c71beb030c4ebd8deb8a8c0743fb4"),
            // Stake in a killed Aerodrome gauge.
            (8453, "0x69277e83462042fe759f83c1279e2eb7a4318f37"),
            (999, "0x8d4db682b73701b1efc8478f1b538c0575983111"),
            (56, "0xb16b39f0b940b11f094b9b6feb01a7b1853a5efe"),
            // xAERO rewards outside Base, two stakes in one gauge.
            (10, "0xe8d0f82a4e4c4ac39529ddba6b0558055be25a95"),
        ]
        .into_iter()
        .map(|(chain, user)| compare(chain, user))
        .collect();
        println!("{compared:?}");
        // Single owners may close their positions; most of them going empty means something broke.
        assert!(compared.iter().filter(|n| **n > 0).count() > 5);
    }

    /// All liquidity was taken out of this farmed NFT (Base 377997), but its CAKE was never harvested.
    #[test]
    #[ignore = "live"]
    fn live_closed_farm_position_keeps_its_reward() {
        let s = UniswapV3.fetch(&testing::ctx(&[8453]), addr("0x7b72ae2577c9a9f42a36564137a94ec2583eeef4"), None).unwrap();
        testing::print(&s);
        let p = s.positions.iter().find(|p| p.id == "pancakeswap-v3:8453:377997").unwrap();
        assert!(p.holdings.len() == 1 && p.holdings[0].symbol == "CAKE" && p.holdings[0].amount > 0.7);
    }

    #[test]
    #[ignore = "live"]
    fn live_all_chains() {
        let chains: Vec<u64> = odb_core::chains::CHAINS.iter().map(|c| c.id).collect();
        let s = UniswapV3.fetch(&testing::ctx(&chains), testing::VITALIK.parse().unwrap(), None).unwrap();
        testing::print(&s);
        assert!(!s.positions.is_empty());
        assert_eq!(s.warnings, Vec::<String>::new());
    }
}
