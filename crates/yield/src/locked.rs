//! Vote-locked, safety-module and restaking positions. None of them is a transferable wallet balance except the
//! Aave stake tokens and the GMX tracker tokens, which are claimed.
use crate::common::{
    Asset, ETH, Part, Protocol, Reader, addresses, by_chain, known, need, opens, sub, sub_user, uints, withdrawable,
};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Result, Role, Snapshot, Source, TokenRef, U256, addr,
    abi::{Call, Data},
    now,
    rpc::Sub,
};

static CURVE: Protocol = Protocol { id: "curve", name: "Curve", url: "https://www.curve.finance/dao/ethereum/vecrv" };
static CONVEX: Protocol = Protocol { id: "convex", name: "Convex", url: "https://curve.convexfinance.com/lock-cvx" };
static PENDLE: Protocol = Protocol { id: "pendle", name: "Pendle", url: "https://app.pendle.finance/vependle" };
static AAVE: Protocol = Protocol { id: "aave-staking", name: "Aave Staking", url: "https://app.aave.com/staking/" };
static EIGEN: Protocol = Protocol { id: "eigenlayer", name: "EigenLayer", url: "https://app.eigenlayer.xyz/" };
static AERO: Protocol = Protocol { id: "aero", name: "Aero", url: "https://aero.finance/dash" };
static AERODROME: Protocol = Protocol { id: "aerodrome", name: "Aerodrome", url: "https://aerodrome.finance/dash" };
static VELODROME: Protocol = Protocol { id: "velodrome", name: "Velodrome", url: "https://velodrome.finance/" };
static GMX: Protocol = Protocol { id: "gmx", name: "GMX", url: "https://app.gmx.io/#/earn" };

static CRV: Asset = Asset { symbol: "CRV", chain: 1, address: "0xD533a949740bb3306d119CC777fa900bA034cd52", decimals: 18 };
static CRVUSD: Asset =
    Asset { symbol: "crvUSD", chain: 1, address: "0xf939E0A03FB07F59A73314E73794Be0E57ac1b4E", decimals: 18 };
static CVX: Asset = Asset { symbol: "CVX", chain: 1, address: "0x4e3FBD56CD56c3e72c1403e103b45Db9da5B9D2B", decimals: 18 };
static PENDLE_TOKEN: Asset =
    Asset { symbol: "PENDLE", chain: 1, address: "0x808507121B80c02388fAd14726482e061B8da827", decimals: 18 };
static AAVE_TOKEN: Asset =
    Asset { symbol: "AAVE", chain: 1, address: "0x7Fc66500c84A76Ad7e9c93437bFc5Ac33E2DDaE9", decimals: 18 };
static EIGEN_TOKEN: Asset =
    Asset { symbol: "EIGEN", chain: 1, address: "0xec53bF9167f50cDEB3Ae105f56099aaaB9061F83", decimals: 18 };

pub struct Locked;
impl Source for Locked {
    fn id(&self) -> &str {
        "locked"
    }
    fn label(&self) -> &str {
        "락업·리스테이킹"
    }
    fn min_interval(&self) -> u64 {
        120
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        by_chain(ctx, prev, "locked", &[1, 8453, 10, 42161, 43114], |r| {
            let mut part = Part::default();
            let id = |name: &str| format!("locked:{}:{name}", r.chain);
            if r.chain == 1 {
                part.add(id("vecrv"), "Curve veCRV", |p, id| vecrv(r, account, p, id));
                part.add(id("vlcvx"), "Convex vlCVX", |p, id| vlcvx(r, account, p, id));
                part.add(id("vependle"), "Pendle vePENDLE", |p, id| vependle(r, account, p, id));
                part.add(id("stkaave"), "Aave stkAAVE", |p, id| stkaave(r, account, p, id));
                part.add(id("umbrella"), "Aave Umbrella", |p, id| umbrella(r, account, p, id));
                part.add(id("eigenlayer"), "EigenLayer", |p, id| eigenlayer(r, account, p, id));
            }
            for v in VES.iter().filter(|v| v.asset.chain == r.chain) {
                part.add(id(v.name), v.name, |p, id| ve_nfts(r, account, v, p, id));
            }
            for g in GMX_CHAINS.iter().filter(|g| g.gmx.chain == r.chain) {
                part.add(id("gmx"), "GMX", |p, id| gmx(r, account, g, p, id));
            }
            Ok(part)
        })
    }
}

/// Tokens other than the staking table that this source reports.
pub fn covers(t: TokenRef) -> bool {
    let is = |chain: u64, a: &str| t == TokenRef::new(chain, addr(a));
    is(1, STKAAVE)
        || UMBRELLA.iter().any(|u| is(1, u.stake))
        || GMX_CHAINS.iter().any(|g| g.trackers.iter().any(|a| is(g.gmx.chain, a)))
}

fn vecrv(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let a = r.read(&[
        sub_user("0x5f3b5DfEb7B28CDbD7FAba78963EE202a494e2A2", "locked(address)", account),
        // Fee distributor; a state-changing function that only returns the amount in an eth_call.
        sub_user("0xD16d5eC345Dd86Fb63C6a9C43c517210F1027914", "claim(address)", account),
    ])?;
    let lock = need(&a[0])?;
    let (amount, end) = (lock.uint(0)?, lock.u64(1)?);
    let mut holdings = Vec::new();
    if !amount.is_zero() {
        holdings.push(CRV.raw(1, Role::Asset, amount).note(opens(end, "잠금 만료", "잠금 해제")));
    }
    push(part, &CURVE, id, 1, Kind::Locked, "veCRV", holdings);
    let fees = need(&a[1]).and_then(|d| d.uint(0)).map(|fees| {
        (!fees.is_zero()).then(|| CRVUSD.raw(1, Role::Reward, fees).note("수수료")).into_iter().collect()
    });
    push_rewards(part, &CURVE, id, "veCRV", "veCRV 수수료", fees);
    Ok(())
}

const VLCVX: &str = "0x72a19342e8F1838460eBFCCEf09F6585e32db86E";
fn vlcvx(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let a = r.read(&[
        sub_user(VLCVX, "lockedBalances(address)", account),
        sub_user(VLCVX, "claimableRewards(address)", account),
    ])?;
    push(part, &CONVEX, id, 1, Kind::Locked, "vlCVX", vlcvx_locks(need(&a[0])?)?);
    // (token, amount)[]
    let rewards = need(&a[1]).and_then(|d| {
        let t = d.tail(d.usize(0)?)?;
        let rows = pairs(t)?;
        Ok(rows.into_iter().filter(|x| !x.1.is_zero()).collect::<Vec<_>>())
    });
    let rewards = rewards.and_then(|rows| {
        let tokens = r.tokens(rows.iter().map(|x| x.0).collect())?;
        rows.into_iter().map(|(t, v)| Ok(known(&tokens, t)?.holding(1, Role::Reward, v))).collect::<Result<Vec<_>>>()
    });
    push_rewards(part, &CONVEX, id, "vlCVX", "vlCVX 보상", rewards);
    Ok(())
}
/// (total, unlockable, locked, (amount, boosted, unlockTime)[]); expired locks are the unlockable part.
fn vlcvx_locks(d: Data) -> Result<Vec<Holding>> {
    let unlockable = d.uint(1)?;
    let mut out = Vec::new();
    if !unlockable.is_zero() {
        out.push(CVX.raw(1, Role::Asset, unlockable).note("잠금 만료"));
    }
    let t = d.tail(d.usize(3)?)?;
    let n = t.usize(0)?;
    if n > t.words() / 3 {
        return Err(Error::decode("vlCVX"));
    }
    for i in 0..n {
        let (amount, unlock) = (t.uint(1 + 3 * i)?, t.u64(3 + 3 * i)?);
        out.push(CVX.raw(1, Role::Asset, amount).note(opens(unlock, "잠금 만료", "잠금 해제")));
    }
    Ok(out)
}
/// Array of (address, uint256), starting at its length word.
fn pairs(t: Data) -> Result<Vec<(Address, U256)>> {
    let n = t.usize(0)?;
    if n > t.words() / 2 {
        return Err(Error::decode("배열 길이"));
    }
    (0..n).map(|i| Ok((t.address(1 + 2 * i)?, t.uint(2 + 2 * i)?))).collect()
}

fn vependle(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let a = r.read(&[sub_user("0x4f30A9D41B80ecC5B94306AB4364951AE3170210", "positionData(address)", account)])?;
    let (amount, end) = (need(&a[0])?.uint(0)?, need(&a[0])?.u64(1)?);
    let mut holdings = Vec::new();
    if !amount.is_zero() {
        holdings.push(PENDLE_TOKEN.raw(1, Role::Asset, amount).note(opens(end, "잠금 만료", "잠금 해제")));
    }
    push(part, &PENDLE, id, 1, Kind::Locked, "vePENDLE", holdings);
    Ok(())
}

const STKAAVE: &str = "0x4da27a545c0c5B758a6BA100e3a049001de870f5";
fn stkaave(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let a = r.read(&[
        sub_user(STKAAVE, "balanceOf(address)", account),
        sub_user(STKAAVE, "getTotalRewardsBalance(address)", account),
    ])?;
    let (staked, rewards) = (need(&a[0])?.uint(0)?, need(&a[1])?.uint(0)?);
    let mut holdings = Vec::new();
    if !staked.is_zero() {
        holdings.push(AAVE_TOKEN.raw(1, Role::Asset, staked));
        part.claimed.push(TokenRef::new(1, addr(STKAAVE)));
    }
    if !rewards.is_zero() {
        holdings.push(AAVE_TOKEN.raw(1, Role::Reward, rewards));
    }
    push(part, &AAVE, id, 1, Kind::Staked, "stkAAVE", holdings);
    Ok(())
}

struct Umbrella {
    stake: &'static str,
    /// Aave wrapper between the stake token and the asset.
    wrapper: Option<&'static str>,
    asset: Asset,
}
static UMBRELLA: &[Umbrella] = &[
    Umbrella {
        stake: "0x6bf183243FdD1e306ad2C4450BC7dcf6f0bf8Aa6",
        wrapper: Some("0xD4fa2D31b7968E448877f69A96DE69f5de8cD23E"),
        asset: Asset { symbol: "USDC", chain: 1, address: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", decimals: 6 },
    },
    Umbrella {
        stake: "0xA484Ab92fe32B143AEE7019fC1502b1dAA522D31",
        wrapper: Some("0x7Bc3485026Ac48b6cf9BaF0A377477Fff5703Af8"),
        asset: Asset { symbol: "USDT", chain: 1, address: "0xdAC17F958D2ee523a2206206994597C13D831ec7", decimals: 6 },
    },
    Umbrella {
        stake: "0xaAFD07D53A7365D3e9fb6F3a3B09EC19676B73Ce",
        wrapper: Some("0x0bfc9d54Fc184518A81162F8fB99c2eACa081202"),
        asset: Asset { symbol: "ETH", chain: 1, address: "", decimals: 18 },
    },
    Umbrella {
        stake: "0x4f827A63755855cDf3e8f3bcD20265C833f15033",
        wrapper: None,
        asset: Asset { symbol: "GHO", chain: 1, address: "0x40D16FC0246aD3160Ccc09B8D0D3A2cD28aE6C2f", decimals: 18 },
    },
];
const ASSETS: &str = "convertToAssets(uint256)";
fn umbrella(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let balances: Vec<Sub> = UMBRELLA.iter().map(|u| sub_user(u.stake, "balanceOf(address)", account)).collect();
    for (u, balance) in UMBRELLA.iter().zip(r.read(&balances)?) {
        let shares = need(&balance)?.uint(0)?;
        if shares.is_zero() {
            continue;
        }
        let stake = addr(u.stake);
        let rewards = Call::new("calculateCurrentUserRewards(address,address)").address(stake).address(account);
        let a = r.read(&[
            Sub::new(stake, Call::new(ASSETS).uint(shares)),
            Sub::new(addr("0x4655Ce3D625a63d30bA704087E52B4C31E38188B"), rewards),
        ])?;
        // Slashing lowers what a stake share is worth, so both steps are needed.
        let mut amount = need(&a[0])?.uint(0)?;
        if let Some(w) = u.wrapper {
            amount = need(&r.read(&[Sub::new(addr(w), Call::new(ASSETS).uint(amount))])?[0])?.uint(0)?;
        }
        let title = format!("Umbrella {}", u.asset.symbol);
        let own = format!("{id}:{stake}");
        let earned = need(&a[1]).and_then(|d| {
            let (tokens, amounts) = (addresses(d, 0)?, uints(d, 1)?);
            let info = r.tokens(tokens.clone())?;
            let rows = tokens.into_iter().zip(amounts).filter(|x| !x.1.is_zero());
            rows.map(|(t, v)| Ok(known(&info, t)?.holding(1, Role::Reward, v))).collect::<Result<Vec<_>>>()
        });
        part.claimed.push(TokenRef::new(1, stake));
        push(part, &AAVE, &own, 1, Kind::Staked, &title, vec![u.asset.raw(1, Role::Asset, amount)]);
        push_rewards(part, &AAVE, &own, &title, "Umbrella 보상", earned);
    }
    Ok(())
}

const DELEGATION: &str = "0x39053D51B77DC0d36036Fc1fCc8Cb819df8Ef37A";
/// Native restaking; not a contract.
const BEACON_ETH: &str = "0xbeaC0eeEeeeeEEeEeEEEEeeEEeEeeeEeeEEBEaC0";
/// The EIGEN strategy holds bEIGEN, which is EIGEN 1:1 but has no market.
const EIGEN_STRATEGY: &str = "0xaCB55C530Acdb2849e6d4f36992Cd8c9D50ED8F7";
fn eigenlayer(r: &Reader, account: Address, part: &mut Part, id: &str) -> Result<()> {
    let a = r.read(&[
        sub_user(DELEGATION, "getDepositedShares(address)", account),
        sub_user(DELEGATION, "getQueuedWithdrawals(address)", account),
        sub(addr(DELEGATION), "minWithdrawalDelayBlocks()"),
    ])?;
    let strategies = addresses(need(&a[0])?, 0)?;
    let queued = queued_withdrawals(need(&a[1])?)?;
    if strategies.is_empty() && queued.is_empty() {
        return Ok(());
    }
    // Shares left after slashing.
    let mut call = Call::new("getWithdrawableShares(address,address[])").address(account).uint(U256::from(64));
    call = strategies.iter().fold(call.uint(U256::from(strategies.len())), |c, s| c.address(*s));
    let withdrawable_shares = r.read(&[Sub::new(addr(DELEGATION), call)])?;
    let shares = uints(need(&withdrawable_shares[0])?, 0)?;
    if shares.len() != strategies.len() {
        return Err(Error::decode("EigenLayer"));
    }

    let staked: Vec<_> = strategies.into_iter().zip(shares).collect();
    push(part, &EIGEN, id, 1, Kind::Staked, "리스테이킹", underlying(r, &staked)?);

    let delay = need(&a[2])?.u64(0)?;
    let latest = r.ctx.rpc.block_number(1)?;
    let mut holdings = Vec::new();
    for q in &queued {
        // Mainnet makes a block every 12 seconds.
        let open = now() + (q.start_block + delay).saturating_sub(latest) * 12;
        let open = if open <= now() { 0 } else { open };
        holdings.extend(underlying(r, &q.shares)?.into_iter().map(|h| h.note(withdrawable(open))));
    }
    push(part, &EIGEN, &format!("{id}:queue"), 1, Kind::Pending, "출금 대기", holdings);
    Ok(())
}
fn underlying(r: &Reader, shares: &[(Address, U256)]) -> Result<Vec<Holding>> {
    let (native, tokens): (Vec<&(Address, U256)>, Vec<_>) =
        shares.iter().filter(|s| !s.1.is_zero()).partition(|s| s.0 == addr(BEACON_ETH));
    let mut out: Vec<Holding> = native.iter().map(|s| ETH.raw(1, Role::Asset, s.1).note("검증인")).collect();
    let calls: Vec<Sub> = tokens
        .iter()
        .flat_map(|s| {
            [sub(s.0, "underlyingToken()"), Sub::new(s.0, Call::new("sharesToUnderlyingView(uint256)").uint(s.1))]
        })
        .collect();
    let a = r.read(&calls)?;
    let mut rows = Vec::new();
    for a in a.as_chunks::<2>().0 {
        rows.push((need(&a[0])?.address(0)?, need(&a[1])?.uint(0)?));
    }
    let info = r.tokens(rows.iter().map(|x| x.0).collect())?;
    for (s, (token, amount)) in tokens.iter().zip(rows) {
        out.push(if s.0 == addr(EIGEN_STRATEGY) {
            EIGEN_TOKEN.raw(1, Role::Asset, amount)
        } else {
            known(&info, token)?.holding(1, Role::Asset, amount)
        });
    }
    Ok(out)
}
#[derive(Debug, PartialEq)]
struct Queued {
    start_block: u64,
    shares: Vec<(Address, U256)>,
}
/// ((staker, delegatedTo, withdrawer, nonce, startBlock, strategies[], scaledShares[])[], shares[][]).
/// The second array has the amounts after slashing.
fn queued_withdrawals(d: Data) -> Result<Vec<Queued>> {
    let (items, shares) = (d.tail(d.usize(0)?)?, d.tail(d.usize(1)?)?);
    let n = items.usize(0)?;
    if n != shares.usize(0)? || n >= items.words() {
        return Err(Error::decode("EigenLayer"));
    }
    let (items, shares) = (items.tail(32)?, shares.tail(32)?);
    (0..n)
        .map(|i| {
            let w = items.tail(items.usize(i)?)?;
            let (strategies, amounts) = (addresses(w, 5)?, uints(shares, i)?);
            if strategies.len() != amounts.len() {
                return Err(Error::decode("EigenLayer"));
            }
            Ok(Queued { start_block: w.u64(4)?, shares: strategies.into_iter().zip(amounts).collect() })
        })
        .collect()
}

/// Vote-escrow NFTs that list their ids per owner.
struct Ve {
    name: &'static str,
    protocol: &'static Protocol,
    escrow: &'static str,
    /// (owner, index) -> id
    id_at: &'static str,
    /// (id) -> (amount, end, isPermanent)
    lock: &'static str,
    asset: Asset,
}
static VES: &[Ve] = &[
    Ve {
        name: "sAERO",
        protocol: &AERO,
        escrow: "0xbF7977e1521E9A3032bF7243Ee4712F311f13915",
        id_at: "tokenOfOwnerByIndex(address,uint256)",
        lock: "staked(uint256)",
        asset: Asset { symbol: "AERO", chain: 8453, address: "0x3f5bF3EdAc59d650D8fDf9657a71F2f904A3a4Ee", decimals: 18 },
    },
    Ve {
        name: "veAERO",
        protocol: &AERODROME,
        escrow: "0xeBf418Fe2512e7E6bd9b87a8F0f294aCDC67e6B4",
        id_at: "ownerToNFTokenIdList(address,uint256)",
        lock: "locked(uint256)",
        asset: Asset { symbol: "AERO", chain: 8453, address: "0x940181a94A35A4569E4529A3CDfB74e38FD98631", decimals: 18 },
    },
    Ve {
        name: "veVELO",
        protocol: &VELODROME,
        escrow: "0xFAf8FD17D9840595845582fCB047DF13f006787d",
        id_at: "ownerToNFTokenIdList(address,uint256)",
        lock: "locked(uint256)",
        asset: Asset { symbol: "VELO", chain: 10, address: "0x9560e827aF36c94D2Ac33a39bCE1Fe78631088Db", decimals: 18 },
    },
];
/// More than anyone but the protocol's own contracts holds.
const MAX_NFTS: usize = 500;
fn ve_nfts(r: &Reader, account: Address, v: &Ve, part: &mut Part, id: &str) -> Result<()> {
    let count = need(&r.read(&[sub_user(v.escrow, "balanceOf(address)", account)])?[0])?.uint(0)?;
    let n = usize::try_from(count).ok().filter(|n| *n <= MAX_NFTS).ok_or_else(|| Error::other("NFT가 너무 많습니다"))?;
    let escrow = addr(v.escrow);
    let ids = r.indexed(n, |i| Sub::new(escrow, Call::new(v.id_at).address(account).uint(U256::from(i))))?;
    let ids = ids.iter().map(|a| need(a)?.uint(0)).collect::<Result<Vec<U256>>>()?;
    let locks = r.indexed(n, |i| Sub::new(escrow, Call::new(v.lock).uint(ids[i])))?;
    let mut holdings = Vec::new();
    for (nft, lock) in ids.iter().zip(&locks) {
        let d = need(lock)?;
        let (amount, end, permanent) = (d.uint(0)?, d.u64(1)?, d.bool(2)?);
        if !amount.is_zero() {
            let when = if permanent { "영구 잠금".into() } else { opens(end, "잠금 만료", "잠금 해제") };
            holdings.push(v.asset.raw(r.chain, Role::Asset, amount).note(format!("#{nft} · {when}")));
        }
    }
    push(part, v.protocol, id, r.chain, Kind::Locked, v.name, holdings);
    Ok(())
}

struct Gmx {
    gmx: Asset,
    es_gmx: Asset,
    /// sGMX, sbGMX, sbfGMX, sbeGMX; the first holds the deposits.
    trackers: [&'static str; 4],
    /// What the sbfGMX tracker pays.
    fee: Asset,
}
static GMX_CHAINS: &[Gmx] = &[
    Gmx {
        gmx: Asset { symbol: "GMX", chain: 42161, address: "0xfc5A1A6EB076a2C7aD06eD22C90d7E710E35ad0a", decimals: 18 },
        es_gmx: Asset { symbol: "esGMX", chain: 42161, address: "0xf42Ae1D54fd613C9bb14810b0588FaAa09a426cA", decimals: 18 },
        trackers: [
            "0x908C4D94D34924765f1eDc22A1DD098397c59dD4", "0x4d268a7d4C16ceB5a606c173Bd974984343fea13",
            "0xd2D1162512F927a7e282Ef43a362659E4F2a728F", "0x0755D33e45eD2B874c9ebF5B279023c8Bd1e5E93",
        ],
        fee: Asset { symbol: "ETH", chain: 42161, address: "", decimals: 18 },
    },
    Gmx {
        gmx: Asset { symbol: "GMX", chain: 43114, address: "0x62edc0692BD897D2295872a9FFCac5425011c661", decimals: 18 },
        es_gmx: Asset { symbol: "esGMX", chain: 43114, address: "0xFf1489227BbAAC61a9209A08929E4c2a526DdD17", decimals: 18 },
        trackers: [
            "0x2bD10f8E93B3669b6d42E74eEedC65dd1B0a1342", "0x908C4D94D34924765f1eDc22A1DD098397c59dD4",
            "0x4d268a7d4C16ceB5a606c173Bd974984343fea13", "0xB0D12Bf95CC1341d6C845C978daaf36F70b5910d",
        ],
        fee: Asset { symbol: "AVAX", chain: 43114, address: "", decimals: 18 },
    },
];
fn gmx(r: &Reader, account: Address, g: &Gmx, part: &mut Part, id: &str) -> Result<()> {
    let [staked, _, fee, extended] = g.trackers;
    let deposit = |a: &Asset| {
        Sub::new(addr(staked), Call::new("depositBalances(address,address)").address(account).address(a.token().address))
    };
    let claimable = |t: &str| sub_user(t, "claimable(address)", account);
    let a = r.read(&[deposit(&g.gmx), deposit(&g.es_gmx), claimable(extended), claimable(fee), claimable(staked)])?;
    // esGMX cannot be sold; it only turns into GMX over a year of vesting.
    let vesting = "베스팅 필요, 합계 제외";
    let rows = [
        (&g.gmx, Role::Asset, ""), (&g.es_gmx, Role::Info, vesting), (&g.gmx, Role::Reward, ""),
        (&g.fee, Role::Reward, ""), (&g.es_gmx, Role::Info, vesting),
    ];
    let mut holdings = Vec::new();
    for (a, (asset, role, note)) in a.iter().zip(rows) {
        let raw = need(a)?.uint(0)?;
        if !raw.is_zero() {
            holdings.push(asset.raw(r.chain, role, raw).note(note));
        }
    }
    if !holdings.is_empty() {
        part.claimed.extend(g.trackers.iter().map(|t| TokenRef::new(r.chain, addr(t))));
    }
    push(part, &GMX, id, r.chain, Kind::Staked, "GMX 스테이킹", holdings);
    Ok(())
}

fn push(part: &mut Part, p: &Protocol, id: &str, chain: u64, kind: Kind, title: &str, holdings: Vec<Holding>) {
    if !holdings.is_empty() {
        part.positions.push(p.position(id.into(), chain, kind, title, holdings));
    }
}
/// Rewards that may fail alone need a section of their own: only whole positions are carried over.
fn push_rewards(part: &mut Part, p: &Protocol, id: &str, title: &str, label: &str, rewards: Result<Vec<Holding>>) {
    let id = format!("{id}:rewards");
    match rewards {
        Ok(h) => push(part, p, &id, 1, Kind::Rewards, title, h),
        Err(e) => part.unread(id, label, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{common::assemble, testing::{VITALIK, all_chains, ctx, find, first, near, show}};

    fn words(w: &[u128]) -> Vec<u8> {
        w.iter().fold(Call(vec![]), |c, v| c.uint(U256::from(*v))).0
    }

    /// Start of the answer for 0x08c6c666e23454a9e1b514922a5ce08bf43c561b, Ethereum block 26723284, with an expired
    /// part added.
    #[test]
    fn vlcvx_parts_add_up_to_the_total() {
        let d = words(&[
            1_785_720_002_186_208_272_136, 5_000_000_000_000_000_000, 1_780_720_002_186_208_272_136, 128, 2,
            780_720_000_000_000_000_000, 780_720_000_000_000_000_000, 4_102_444_800,
            1_000_000_002_186_208_272_136, 1_000_000_002_186_208_272_136, 4_103_049_600,
        ]);
        let h = vlcvx_locks(Data(&d)).unwrap();
        assert_eq!(h.len(), 3);
        near(h.iter().map(|h| h.amount).sum(), 1785.720002186208, 1e-12);
        assert_eq!(h[1].note, "2100-01-01 잠금 해제");
        assert!(vlcvx_locks(Data(&words(&[0, 0, 0, 128, 9]))).is_err());
    }

    #[test]
    fn unread_rewards_keep_their_old_value() {
        let read = |fees: Result<Vec<Holding>>| {
            let mut part = Part::default();
            push(&mut part, &CURVE, "locked:1:vecrv", 1, Kind::Locked, "veCRV", vec![CRV.holding(1, Role::Asset, 5.0)]);
            push_rewards(&mut part, &CURVE, "locked:1:vecrv", "veCRV", "수수료", fees);
            vec![(("locked:1".to_owned(), "one"), Ok(part))]
        };
        let ctx = ctx(&[1]);
        let old = assemble(&ctx, None, read(Ok(vec![CRVUSD.holding(1, Role::Reward, 7.0)]))).unwrap();
        let s = assemble(&ctx, Some(&old), read(Err(Error::other("실패")))).unwrap();
        assert_eq!(first(find(&s, "locked:1:vecrv:rewards"), Role::Reward).amount, 7.0);
        assert_eq!((s.positions.len(), s.warnings.len()), (2, 1));
        assert_eq!(assemble(&ctx, Some(&old), read(Ok(vec![]))).unwrap().positions.len(), 1);
    }

    /// Captured for 0x296adafe76f989bbdb368db93afb8ba9aa0f7b1d; addresses shortened.
    #[test]
    fn eigenlayer_queue() {
        let d = words(&[
            64, 480, 1, 32, 0x296a, 0xd972, 0x296a, 0, 26_723_476, 224, 288, 1, 0x5494, 1, 64_778_789_514_290_677,
            1, 32, 1, 64_778_789_514_290_000,
        ]);
        let strategy = Address(U256::from(0x5494).to_be_bytes::<32>()[12..].try_into().unwrap());
        let expected = Queued { start_block: 26_723_476, shares: vec![(strategy, U256::from(64_778_789_514_290_000u64))] };
        assert_eq!(queued_withdrawals(Data(&d)).unwrap(), [expected]);
        assert!(queued_withdrawals(Data(&words(&[64, 96, 0, 0]))).unwrap().is_empty());
        assert!(queued_withdrawals(Data(&words(&[64, 96, 1, 0]))).is_err());
    }

    #[test]
    #[ignore = "live"]
    fn live_default_wallet() {
        show(&Locked, &all_chains(), VITALIK);
    }

    /// Public holders of each position. The amounts were compared with separate calls when this was written.
    #[test]
    #[ignore = "live"]
    fn live_holders() {
        let ctx = ctx(&[1, 8453, 10, 42161, 43114]);
        for (id, holder, symbol) in [
            ("locked:1:vecrv", "0x989AEb4d175e16225E39E87d0D97A3360524AD80", "CRV"),
            ("locked:1:vlcvx", "0x08c6c666e23454a9e1b514922a5ce08bf43c561b", "CVX"),
            ("locked:1:vependle", "0x6E799758CEE75DAe3d84e09D40dc416eCf713652", "PENDLE"),
            ("locked:1:eigenlayer", "0x371a7ee75b9c11f298a1bae019780653156a3d96", "ETH"),
            ("locked:1:stkaave", "0x0f31f205c2c8bddd1a6f15cf04ac67cc8394a67e", "AAVE"),
            ("locked:1:umbrella:0x6bf183243fdd1e306ad2c4450bc7dcf6f0bf8aa6", "0xd2a1d58eee1bd2dfa248a1d94260d7829e764d06", "USDC"),
            ("locked:1:eigenlayer", "0x640b23e2ef21dfeaccbb8ee211b20d3e3a53aff4", "EIGEN"),
            ("locked:1:eigenlayer:queue", "0x296adafe76f989bbdb368db93afb8ba9aa0f7b1d", ""),
            ("locked:8453:sAERO", "0x358adbfdf95728f8d9f52d872d16caee2cfd9970", "AERO"),
            ("locked:8453:veAERO", "0x7529a896a7a17a72114146c219e81c998666cb12", "AERO"),
            ("locked:10:veVELO", "0xccc96b5db8e2b5c3bed1c95bd0c937f8372f42b0", "VELO"),
            ("locked:42161:gmx", "0xa814847f2fea85235cd993cce4247fe841f261b0", "GMX"),
        ] {
            let s = show(&Locked, &ctx, holder);
            assert!(s.warnings.is_empty());
            let p = find(&s, id);
            assert!(p.holdings.iter().all(|h| h.amount > 0.0));
            assert!(symbol.is_empty() || p.holdings.iter().any(|h| h.symbol == symbol));
            first(p, Role::Asset).token.unwrap();
        }
    }
}
