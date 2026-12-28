//! Withdrawals in progress: value that has left the wallet and shows in no token balance.
use crate::common::{
    AVAX, Asset, ETH, HYPE, Part, Protocol, Reader, STETH, by_chain, need, sub, sub_user, uints, withdrawable,
};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Result, Role, Snapshot, Source, U256, addr,
    abi::{Call, Data, hex, selector, unhex},
    rpc::Sub,
};
use serde_json::{Value, json};

static LIDO: Protocol = Protocol { id: "lido", name: "Lido", url: "https://stake.lido.fi/withdrawals/claim" };
static ETHERFI: Protocol = Protocol { id: "ether-fi", name: "ether.fi", url: "https://app.ether.fi/" };
static ETHENA: Protocol = Protocol { id: "ethena", name: "Ethena", url: "https://app.ethena.fi/" };
static RENZO: Protocol = Protocol { id: "renzo", name: "Renzo", url: "https://app.renzoprotocol.com/" };
static KELP: Protocol = Protocol { id: "kelp", name: "Kelp DAO", url: "https://kerneldao.com/kelp/" };
static MAPLE: Protocol = Protocol { id: "maple", name: "Maple", url: "https://app.maple.finance/earn" };
static KINETIQ: Protocol = Protocol { id: "kinetiq", name: "Kinetiq", url: "https://kinetiq.xyz/" };
static STHYPE: Protocol = Protocol { id: "valantis-sthype", name: "stHYPE", url: "https://www.staked-hype.fi/" };
static BENQI: Protocol = Protocol { id: "benqi", name: "BENQI", url: "https://staking.benqi.fi/" };
static PENDLE: Protocol = Protocol { id: "pendle", name: "Pendle", url: "https://app.pendle.finance/sPENDLE" };

static USDE: Asset = Asset { symbol: "USDe", chain: 1, address: "0x4c9EDD5852cd905f086C759E8383e09bff1E68B3", decimals: 18 };
static ENA: Asset = Asset { symbol: "ENA", chain: 1, address: "0x57e114B691Db790C35207b2e685D4A43181e6061", decimals: 18 };
static PENDLE_TOKEN: Asset =
    Asset { symbol: "PENDLE", chain: 1, address: "0x808507121B80c02388fAd14726482e061B8da827", decimals: 18 };
static USDC: Asset = Asset { symbol: "USDC", chain: 1, address: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", decimals: 6 };
static USDT: Asset = Asset { symbol: "USDT", chain: 1, address: "0xdAC17F958D2ee523a2206206994597C13D831ec7", decimals: 6 };
static ETHX: Asset = Asset { symbol: "ETHx", chain: 1, address: "0xA35b1B31Ce002FBF2058D22F30f95D405200A15b", decimals: 18 };

/// More requests than anyone but a protocol contract has open.
const MAX_REQUESTS: usize = 500;
/// Every earlier stHYPE burn was completed on 2026-12-28 (checked one by one); a completed burn never reopens.
const FIRST_OPEN_BURN: u64 = 39_178;
const READY: &str = "출금 가능";
const WAITING: &str = "출금 대기";

pub struct Withdrawals;
impl Source for Withdrawals {
    fn id(&self) -> &str {
        "withdrawals"
    }
    fn label(&self) -> &str {
        "출금 대기"
    }
    fn min_interval(&self) -> u64 {
        120
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        by_chain(ctx, prev, "withdrawals", &[1, 999, 43114], |r| {
            let mut part = Part::default();
            let mut add = |protocol: &Protocol, name: &str, read: &dyn Fn() -> Result<Vec<Holding>>| {
                part.add(format!("withdrawals:{}:{name}", r.chain), protocol.name, |p, id| {
                    let holdings = read()?;
                    if !holdings.is_empty() {
                        p.positions.push(protocol.position(id.into(), r.chain, Kind::Pending, WAITING, holdings));
                    }
                    Ok(())
                });
            };
            match r.chain {
                1 => {
                    add(&LIDO, "lido", &|| lido(r, account));
                    add(&ETHERFI, "ether-fi", &|| etherfi(r, account));
                    add(&ETHENA, "susde", &|| cooldown(r, account, "0x9D39A5DE30e57443BfF2A8307A4256c8797A3497", &USDE));
                    add(&ETHENA, "sena", &|| cooldown(r, account, "0x8bE3460A480c80728a8C4D7a5D5303c85ba7B3b9", &ENA));
                    add(&PENDLE, "spendle", &|| spendle(r, account));
                    add(&RENZO, "renzo", &|| renzo(r, account));
                    add(&KELP, "kelp", &|| kelp(r, account));
                    add(&MAPLE, "syrup-usdc", &|| {
                        let manager = "0x1bc47a0Dd0FdaB96E9eF982fdf1F34DC6207cfE3";
                        maple(r, account, manager, "0x80ac24aA929eaF5013f6436cdA2a7ba190f5Cc0b", &USDC)
                    });
                    add(&MAPLE, "syrup-usdt", &|| {
                        let manager = "0x86eBDf902d800F2a82038290B6DBb2A5eE29eB8C";
                        maple(r, account, manager, "0x356B8d89c1e1239Cbbb9dE4815c39A1474d5BA7D", &USDT)
                    });
                }
                999 => {
                    add(&KINETIQ, "kinetiq", &|| kinetiq(r, account));
                    add(&STHYPE, "sthype", &|| sthype(r, account));
                }
                _ => add(&BENQI, "benqi", &|| benqi(r, account)),
            }
            Ok(part)
        })
    }
}

/// One word answered by one call.
fn count(r: &Reader, call: Sub) -> Result<usize> {
    limited(need(&r.read(&[call])?[0])?.uint(0)?)
}
fn limited(n: U256) -> Result<usize> {
    n.try_into().ok().filter(|n| *n <= MAX_REQUESTS).ok_or_else(|| Error::other("출금 요청이 너무 많습니다"))
}

fn lido(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const QUEUE: &str = "0x889edC2eDab5f40e902b864aD4d7AdE8E412F9B1";
    let ids = r.read(&[sub_user(QUEUE, "getWithdrawalRequests(address)", account)])?;
    let ids = uints(need(&ids[0])?, 0)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let call = Call::new("getWithdrawalStatus(uint256[])").uint(U256::from(32)).uint(U256::from(ids.len()));
    let call = ids.iter().fold(call, |c, id| c.uint(*id));
    lido_status(need(&r.read(&[Sub::new(addr(QUEUE), call)])?[0])?, ids.len())
}
/// (stETH, shares, owner, timestamp, isFinalized, isClaimed)[]
fn lido_status(d: Data, n: usize) -> Result<Vec<Holding>> {
    let t = d.tail(d.usize(0)?)?;
    if t.usize(0)? != n {
        return Err(Error::decode("Lido"));
    }
    let mut out = Vec::new();
    for i in (0..n).map(|i| 1 + 6 * i) {
        if !t.bool(i + 5)? {
            let note = if t.bool(i + 4)? { READY } else { WAITING };
            out.push(ETH.raw(1, Role::Asset, t.uint(i)?).note(note));
        }
    }
    Ok(out)
}

const ETHERFI_NFT: &str = "0x7d5706f6ef3F89B3951E23e557CDFBC3239D4E2c";
fn etherfi(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    let nft = addr(ETHERFI_NFT);
    let a = r.read(&[sub_user(ETHERFI_NFT, "balanceOf(address)", account), sub(nft, "nextRequestId()")])?;
    let (owned, mut end) = (limited(need(&a[0])?.uint(0)?)?, need(&a[1])?.u64(0)?);
    // The NFT has no owner index. Claimed requests are burned, so open ones are mostly among the newest.
    let scan = OwnerScan { contract: nft, function: "ownerOf(uint256)", word: 0, owner: account };
    let mut ids = Vec::new();
    while ids.len() < owned && end > 0 {
        let start = end.saturating_sub(8_000);
        ids.extend(found(r.ctx.rpc.call(r.chain, "eth_call", scan.params(start, end)?)?)?);
        end = start;
    }
    if ids.len() < owned {
        return Err(Error::other("출금 NFT를 모두 찾지 못했습니다"));
    }
    let calls: Vec<Sub> = ids
        .iter()
        .flat_map(|id| ["getRequest(uint256)", "isFinalized(uint256)"].map(|f| Sub::new(nft, Call::new(f).uint(*id))))
        .collect();
    let a = r.read(&calls)?;
    ids.iter()
        .zip(a.as_chunks::<2>().0)
        .map(|(id, a)| {
            // (amountOfEEth, shareOfEEth, isValid, fee); an invalidated request cannot be claimed for now.
            let (request, ready) = (need(&a[0])?, need(&a[1])?.bool(0)?);
            let state = if !request.bool(2)? { "보류됨" } else if ready { READY } else { WAITING };
            Ok(ETH.raw(1, Role::Asset, request.uint(0)?).note(format!("#{id} · {state}")))
        })
        .collect()
}

/// Finds ids by owner in a contract without an index.
struct OwnerScan {
    contract: Address,
    /// Takes an id and returns the owner in result word `word` (0 or 1).
    function: &'static str,
    word: u8,
    owner: Address,
}
/// The ids after the leading zero word. That word tells "none" from an unfinished scan, and keeps proxies that
/// distrust an empty answer from retrying it for half a minute.
fn found(answer: Value) -> Result<Vec<U256>> {
    let words = unhex(answer.as_str().ok_or_else(|| Error::decode("eth_call"))?)?;
    if !Data(&words).uint(0)?.is_zero() {
        return Err(Error::decode("NFT 검색"));
    }
    (1..words.len() / 32).map(|i| Data(&words).uint(i)).collect()
}
impl OwnerScan {
    /// `eth_call` parameters for the ids in `start..end`. Public nodes cap the gas, so ask for some thousands.
    fn params(&self, start: u64, end: u64) -> Result<Value> {
        Ok(json!([{"data": hex(&self.code(start, end)?)}, "latest"]))
    }
    /// Init code, run by an `eth_call` without `to`; it returns a zero word and the ids; nothing is deployed.
    fn code(&self, start: u64, end: u64) -> Result<Vec<u8>> {
        let id = |v: u64| u32::try_from(v).map(u32::to_be_bytes).map_err(Error::decode);
        // The result is placed so that the owner always lands at 0x40.
        let (size, offset) = (0x20 * (self.word + 1), 0x40 - 0x20 * self.word);
        Ok([
            // mem[0..4] = selector; stack: [out pointer 0x80, id]
            &[0x63][..],
            &selector(self.function),
            &[0x60, 0xe0, 0x1b, 0x60, 0x00, 0x52, 0x60, 0x80, 0x63],
            &id(start)?,
            // loop (0x12): stop at `end`
            &[0x5b, 0x80, 0x63],
            &id(end)?,
            &[0x14, 0x60, 0x6d, 0x57],
            // mem[4..36] = id; staticcall(gas, contract, 0, 0x24, offset, size)
            &[0x80, 0x60, 0x04, 0x52, 0x60, size, 0x60, offset, 0x60, 0x24, 0x60, 0x00, 0x73],
            &self.contract.0,
            &[0x5a, 0xfa],
            // success and mem[0x40] == owner, else skip to `next`
            &[0x60, 0x40, 0x51, 0x73],
            &self.owner.0,
            &[0x14, 0x16, 0x15, 0x60, 0x66, 0x57],
            // mem[out] = id; out += 32
            &[0x80, 0x82, 0x52, 0x90, 0x60, 0x20, 0x01, 0x90],
            // next (0x66): id += 1
            &[0x5b, 0x60, 0x01, 0x01, 0x60, 0x12, 0x56],
            // done (0x6d): return mem[0x60..out]; the word at 0x60 is never written
            &[0x5b, 0x50, 0x60, 0x60, 0x90, 0x03, 0x60, 0x60, 0xf3],
        ]
        .concat())
    }
}

/// `cooldowns` of Ethena's staking contracts: (uint104 end, uint152 underlying).
fn cooldown(r: &Reader, account: Address, token: &str, asset: &Asset) -> Result<Vec<Holding>> {
    let a = r.read(&[sub_user(token, "cooldowns(address)", account)])?;
    let d = need(&a[0])?;
    let amount = d.uint(1)?;
    if amount.is_zero() {
        return Ok(Vec::new());
    }
    Ok(vec![asset.raw(1, Role::Asset, amount).note(withdrawable(d.u64(0)?))])
}

fn spendle(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const SPENDLE: &str = "0x999999999991E178D52Cd95AFd4b00d066664144";
    let a = r.read(&[sub_user(SPENDLE, "userCooldown(address)", account), sub(addr(SPENDLE), "cooldownDuration()")])?;
    // (start, amount)
    let (d, period) = (need(&a[0])?, need(&a[1])?.u64(0)?);
    let amount = d.uint(1)?;
    if amount.is_zero() {
        return Ok(Vec::new());
    }
    Ok(vec![PENDLE_TOKEN.raw(1, Role::Asset, amount).note(withdrawable(d.u64(0)?.saturating_add(period)))])
}

/// How some contracts write "ether" where a token address is expected.
const ETHER: &str = "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE";

fn renzo(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const QUEUE: &str = "0x5efc9D10E42FB517456f4ac41EB5e2eBe42C8918";
    let a = r.read(&[
        sub_user(QUEUE, "getOutstandingWithdrawRequests(address)", account),
        sub(addr(QUEUE), "coolDownPeriod()"),
    ])?;
    let (n, period) = (limited(need(&a[0])?.uint(0)?)?, need(&a[1])?.u64(0)?);
    let request = "withdrawRequests(address,uint256)";
    let a = r.indexed(n, |i| Sub::new(addr(QUEUE), Call::new(request).address(account).uint(U256::from(i))))?;
    // (collateral, id, amountToRedeem, ezETHLocked, createdAt)
    a.iter()
        .map(|a| {
            let d = need(a)?;
            let token = d.address(0)?;
            let asset = if token == addr(ETHER) {
                &ETH
            } else if token == STETH.token().address {
                &STETH
            } else {
                return Err(Error::other("알 수 없는 출금 자산"));
            };
            Ok(asset.raw(1, Role::Asset, d.uint(2)?).note(withdrawable(d.u64(4)?.saturating_add(period))))
        })
        .collect()
}

fn kelp(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    let manager = addr("0x62De59c08eB5dAE4b7E6F7a8cAd3006d6965ec16");
    let assets = [(addr(ETHER), &ETH), (STETH.token().address, &STETH), (ETHX.token().address, &ETHX)];
    let calls: Vec<Sub> = assets
        .iter()
        .flat_map(|(a, _)| {
            [
                Sub::new(manager, Call::new("userAssociatedNonces(address,address)").address(*a).address(account)),
                Sub::new(manager, Call::new("nextLockedNonce(address)").address(*a)),
            ]
        })
        .collect();
    let a = r.read(&calls)?;
    let mut out = Vec::new();
    for ((token, asset), a) in assets.into_iter().zip(a.as_chunks::<2>().0) {
        // Open requests are a queue: (begin, end). Those below the next locked nonce can be claimed.
        let (queue, locked) = (need(&a[0])?, need(&a[1])?.uint(0)?);
        let n = limited(queue.uint(1)?.saturating_sub(queue.uint(0)?))?;
        let request = "getUserWithdrawalRequest(address,address,uint256)";
        let rows = r.indexed(n, |i| {
            Sub::new(manager, Call::new(request).address(token).address(account).uint(U256::from(i)))
        })?;
        for row in &rows {
            // (rsETH, expected asset amount, start block, nonce)
            let d = need(row)?;
            let note = if d.uint(3)? < locked { READY } else { WAITING };
            out.push(asset.raw(1, Role::Asset, d.uint(1)?).note(note));
        }
    }
    Ok(out)
}

/// Shares wait in the withdrawal manager until the queue reaches them, then assets are sent without a claim.
fn maple(r: &Reader, account: Address, manager: &str, pool: &str, asset: &Asset) -> Result<Vec<Holding>> {
    let a = r.read(&[sub_user(manager, "userEscrowedShares(address)", account)])?;
    let shares = need(&a[0])?.uint(0)?;
    if shares.is_zero() {
        return Ok(Vec::new());
    }
    let a = r.read(&[Sub::new(addr(pool), Call::new("convertToAssets(uint256)").uint(shares))])?;
    Ok(vec![asset.raw(1, Role::Asset, need(&a[0])?.uint(0)?).note(WAITING)])
}

fn kinetiq(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const MANAGER: &str = "0x393D0B87Ed38fc779FD9611144aE649BA6082109";
    let a = r.read(&[
        sub_user(MANAGER, "nextWithdrawalId(address)", account),
        sub(addr(MANAGER), "withdrawalDelay()"),
    ])?;
    let (n, delay) = (limited(need(&a[0])?.uint(0)?)?, need(&a[1])?.u64(0)?);
    let request = "withdrawalRequests(address,uint256)";
    let a = r.indexed(n, |i| Sub::new(addr(MANAGER), Call::new(request).address(account).uint(U256::from(i))))?;
    kinetiq_requests(&a, delay)
}
/// (hypeAmount, kHYPEAmount, kHYPEFee, bufferUsed, timestamp); a confirmed request is cleared.
fn kinetiq_requests(answers: &[Option<Vec<u8>>], delay: u64) -> Result<Vec<Holding>> {
    let mut out = Vec::new();
    for a in answers {
        let d = need(a)?;
        let amount = d.uint(0)?;
        if !amount.is_zero() {
            out.push(HYPE.raw(999, Role::Asset, amount).note(withdrawable(d.u64(4)?.saturating_add(delay))));
        }
    }
    Ok(out)
}

fn sthype(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const OVERSEER: &str = "0xB96f07367e69e86d6e9C3F29215885104813eeAE";
    let overseer = addr(OVERSEER);
    let ids = burn_ids(r, overseer, account)?;
    let burn = |f: &str, i: usize| Sub::new(overseer, Call::new(f).uint(ids[i]));
    let burns = r.indexed(ids.len(), |i| burn("burns(uint256)", i))?;
    let mut open = Vec::new();
    for (i, a) in burns.iter().enumerate() {
        // (amount, user, completed, running sum)
        let d = need(a)?;
        if d.address(1)? == account && !d.bool(2)? {
            open.push((i, d.uint(0)?));
        }
    }
    let ready = r.indexed(open.len(), |k| burn("redeemable(uint256)", open[k].0))?;
    let rows = open.iter().zip(&ready).map(|((_, amount), ready)| {
        // `redeemable` reads HyperCore through a precompile that many nodes lack. The amount is known all the same.
        let note = match need(ready).and_then(|d| d.bool(0)) {
            Ok(true) => READY,
            Ok(false) => WAITING,
            Err(_) => "출금 가능 여부 확인 불가",
        };
        HYPE.raw(999, Role::Asset, *amount).note(note)
    });
    Ok(rows.collect())
}

/// The contract's own `getBurnIds` walks every burn ever made and is over the gas cap of most nodes.
fn burn_ids(r: &Reader, overseer: Address, owner: Address) -> Result<Vec<U256>> {
    let total = need(&r.read(&[sub(overseer, "burnCount()")])?[0])?.u64(0)?;
    let s = OwnerScan { contract: overseer, function: "burns(uint256)", word: 1, owner };
    // One request for all parts, so that a slow node costs only one timeout.
    let calls = (FIRST_OPEN_BURN..total)
        .step_by(3_000)
        .map(|start| Ok(("eth_call", s.params(start, total.min(start + 3_000))?)))
        .collect::<Result<Vec<_>>>()?;
    let mut ids = Vec::new();
    for answer in r.ctx.rpc.batch(r.chain, &calls)? {
        ids.extend(found(answer?)?);
    }
    Ok(ids)
}

fn benqi(r: &Reader, account: Address) -> Result<Vec<Holding>> {
    const SAVAX: &str = "0x2b2C81e08f1Af8835a78Bb2A90AE924ACE0eA4bE";
    let token = addr(SAVAX);
    let n = count(r, sub_user(SAVAX, "getUnlockRequestCount(address)", account))?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let request = "userUnlockRequests(address,uint256)";
    let requests = r.indexed(n, |i| Sub::new(token, Call::new(request).address(account).uint(U256::from(i))))?;
    // (startedAt, shares)
    let requests = requests
        .iter()
        .map(|a| need(a).and_then(|d| Ok((d.u64(0)?, d.uint(1)?))))
        .collect::<Result<Vec<_>>>()?;
    let mut calls = vec![sub(token, "cooldownPeriod()")];
    calls.extend(requests.iter().map(|q| Sub::new(token, Call::new("getPooledAvaxByShares(uint256)").uint(q.1))));
    let a = r.read(&calls)?;
    let period = need(&a[0])?.u64(0)?;
    requests
        .iter()
        .zip(&a[1..])
        .map(|(q, a)| {
            Ok(AVAX.raw(43114, Role::Asset, need(a)?.uint(0)?).note(withdrawable(q.0.saturating_add(period))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{VITALIK, all_chains, ctx, find, first, near, show};

    fn words(w: &[u128]) -> Vec<u8> {
        w.iter().fold(Call(vec![]), |c, v| c.uint(U256::from(*v))).0
    }

    /// Request 145322 as captured, a finalized one, and one already claimed.
    #[test]
    fn lido_requests() {
        let d = words(&[
            32, 3, 10_193_505_401_995_494_402, 1, 2, 3, 0, 0, 2_000_000_000_000_000_000, 1, 2, 3, 1, 0, 5, 1, 2, 3, 1, 1,
        ]);
        let h = lido_status(Data(&d), 3).unwrap();
        assert_eq!(h.iter().map(|h| (h.amount, h.note.as_str())).collect::<Vec<_>>(), [
            (10.193505401995494, WAITING), (2.0, READY),
        ]);
        assert!(lido_status(Data(&d), 2).is_err());
    }

    /// Captured for 0xdc1d6b0697ae05a693c76b64ae3da4dd5cb0fd78, plus a cleared one.
    #[test]
    fn kinetiq_requests_use_the_hype_amount() {
        let a = [
            Some(words(&[16_493_560_098_107_931_455, 16_006_776_773_408_447_009, 0, 0, 4_102_444_800])),
            Some(words(&[0; 5])),
        ];
        let h = kinetiq_requests(&a, 604_800).unwrap();
        assert_eq!(h.len(), 1);
        near(h[0].amount, 16.49356009810793, 1e-12);
        assert_eq!(h[0].note, "2100-01-08 이후 출금 가능");
        assert!(kinetiq_requests(&[None], 0).is_err());
    }

    #[test]
    fn scan_code_jumps_to_its_labels() {
        let s = OwnerScan { contract: Address([1; 20]), function: "ownerOf(uint256)", word: 0, owner: Address([2; 20]) };
        let code = s.code(7, 9).unwrap();
        for label in [0x12, 0x66, 0x6d] {
            assert_eq!(code[label], 0x5b);
        }
        assert!(s.code(0, u64::MAX).is_err());
        assert!(found(json!("0x")).is_err());
        assert_eq!(found(json!(hex(&words(&[0, 7])))).unwrap(), [U256::from(7)]);
    }

    #[test]
    #[ignore = "live"]
    fn live_default_wallet() {
        show(&Withdrawals, &all_chains(), VITALIK);
    }

    /// The contract's own `getBurnIds` gave these two on 2026-12-27.
    #[test]
    #[ignore = "live"]
    fn live_burn_scan() {
        let ctx = ctx(&[999]);
        let r = Reader::latest(&ctx, 999).unwrap();
        let (overseer, owner) =
            (addr("0xB96f07367e69e86d6e9C3F29215885104813eeAE"), addr("0x4b136393452063423ef86ecb46fcd8838a862783"));
        let found = burn_ids(&r, overseer, owner).unwrap();
        println!("{found:?}");
        assert!([45_538, 45_550].iter().all(|id| found.contains(&U256::from(*id))));
    }

    /// Owners of open requests on 2026-12-27. A missing position may just mean that the owner has claimed since.
    #[test]
    #[ignore = "live"]
    fn live_holders() {
        let ctx = ctx(&[1, 999, 43114]);
        for (id, holder) in [
            ("withdrawals:1:lido", "0xf4e997e044dd5397a7c1f1a134e2fe1ebef56afd"),
            ("withdrawals:1:ether-fi", "0x61fe6fa4bfe840c7389199ee8aca2a3b40637b6f"),
            ("withdrawals:1:sena", "0x06d79c9ea7cb50a4e5527337d5f85b854accc219"),
            ("withdrawals:1:spendle", "0xa712b4b40f21867ccefcb4000db3bb31c68d9d26"),
            ("withdrawals:1:renzo", "0x1415a15e6a48b32f721ee3446ce928b274670b78"),
            ("withdrawals:1:kelp", "0x6ba3d9912d07d054a9185eeb5b121365b709f7e9"),
            ("withdrawals:999:kinetiq", "0xdc1d6b0697ae05a693c76b64ae3da4dd5cb0fd78"),
            ("withdrawals:999:sthype", "0x4b136393452063423ef86ecb46fcd8838a862783"),
            ("withdrawals:43114:benqi", "0xc67324729cbf9f64875b7eef58dc130688893e61"),
        ] {
            let s = show(&Withdrawals, &ctx, holder);
            assert!(first(find(&s, id), Role::Asset).amount > 0.0);
        }
    }
}
