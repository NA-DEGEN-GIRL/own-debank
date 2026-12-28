//! Compact `balanceOf` scanner: 20 bytes of calldata per token, and only non-zero balances come back.
use odb_core::{
    Address, Error, Result, U256, addr,
    abi::{Call, Data, hex, unhex},
    rpc::{RpcPool, Sub},
};
use serde_json::{Value, json};

/// Tokens per call; the limit is gas (about 15M here), not size.
pub const CHUNK: usize = 1500;
/// Loops over the packed addresses that follow the code and the `balanceOf(owner)` template. Returns records of
/// (code offset of the address, balance); a balance of 2^256-1 means the call failed. 1M gas per token.
const CODE: &str = "602461008c6000396100b061010052610200610120525b610100513881101561007e57601481604c39600060605260206060602460006040\
51620f4240fa3d601f10161561005457606051156100725761005b565b6000196060525b610120518181526060518160200152604001610120525b60140\
161010052610016565b610120516102009003610200f3";
/// Code offset of the first token.
const FIRST: usize = 176;
/// Has no code, so the scanner must report it as failed. Sent last in every request: an answer without it did not
/// come from a finished scan (an RPC that ignores state overrides answers "0x", which would read as all zero).
const CANARY: &str = "0x00000000000000000000000000000000c0de0002";
/// Any address without code; the state override puts the scanner there.
const HOST: &str = "0x00000000000000000000000000000000c0de0001";

/// Non-zero balances, and `None` for tokens that could not be read. A token absent from the result has balance zero.
pub type Found = Vec<(Address, Option<U256>)>;

pub fn scan(rpc: &RpcPool, chain: u64, owner: Address, tokens: &[Address], block: &str) -> Result<Found> {
    let mut found = match compact(rpc, chain, owner, tokens, block) {
        Ok(f) => f,
        Err(e) if e.wants_split() && tokens.len() > 1 => {
            let (a, b) = tokens.split_at(tokens.len() / 2);
            let mut f = scan(rpc, chain, owner, a, block)?;
            f.extend(scan(rpc, chain, owner, b, block)?);
            return Ok(f);
        }
        Err(e) if unreachable(&e) => return Err(e),
        // The node may also have rejected the pinned block.
        Err(_) => return multicall(rpc, chain, owner, tokens, "latest"),
    };
    // Some tokens need more gas than the scanner grants.
    let failed: Vec<_> = found.iter().filter(|f| f.1.is_none()).map(|f| f.0).collect();
    if !failed.is_empty() && let Ok(again) = multicall(rpc, chain, owner, &failed, block) {
        found.retain(|f| f.1.is_some());
        found.extend(again);
    }
    Ok(found)
}

/// Another request form would not help.
fn unreachable(e: &Error) -> bool {
    matches!(e, Error::Network(_)) || e.is_rate_limit()
}

fn compact(rpc: &RpcPool, chain: u64, owner: Address, tokens: &[Address], block: &str) -> Result<Found> {
    let program = program(owner, tokens);
    let ask = |params: Value| {
        let v = rpc.call(chain, "eth_call", params)?;
        decode(&unhex(v.as_str().ok_or_else(|| Error::decode("eth_call"))?)?, tokens)
    };
    match ask(json!([{"to": HOST, "data": "0x"}, block, {HOST: {"code": program}}])) {
        Err(e) if !e.wants_split() && !unreachable(&e) => ask(json!([{"data": program}, block])),
        r => r,
    }
}

fn program(owner: Address, tokens: &[Address]) -> String {
    let mut tail = Call::new("balanceOf(address)").address(owner).0;
    tail.extend(tokens.iter().flat_map(|t| t.0));
    tail.extend(addr(CANARY).0);
    format!("0x{CODE}{}", &hex(&tail)[2..])
}

fn decode(data: &[u8], tokens: &[Address]) -> Result<Found> {
    let d = Data(data);
    let mut out = Vec::with_capacity(d.words() / 2);
    for i in 0..d.words() / 2 {
        let n = d.usize(2 * i)?.checked_sub(FIRST).filter(|p| p % 20 == 0).ok_or_else(|| Error::decode("스캐너 위치"))? / 20;
        let balance = Some(d.uint(2 * i + 1)?).filter(|b| *b != U256::MAX);
        match tokens.get(n) {
            Some(t) => out.push((*t, balance)),
            None if n == tokens.len() && balance.is_none() => return Ok(out),
            None => break,
        }
    }
    Err(Error::decode("스캐너 응답이 완전하지 않습니다"))
}

fn multicall(rpc: &RpcPool, chain: u64, owner: Address, tokens: &[Address], block: &str) -> Result<Found> {
    let call = Call::new("balanceOf(address)").address(owner);
    let subs: Vec<_> = tokens.iter().map(|t| Sub::new(*t, call.clone())).collect();
    let results = rpc.multicall(chain, &subs, block)?;
    let read = |r: Option<Vec<u8>>| r.and_then(|r| Data(&r).uint(0).ok());
    Ok(tokens.iter().copied().zip(results.into_iter().map(read)).filter(|f| f.1 != Some(U256::ZERO)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_ctx, tokens::List};
    use std::collections::BTreeMap;

    fn record(n: usize, v: U256) -> Vec<u8> {
        [U256::from(FIRST + 20 * n).to_be_bytes::<32>(), v.to_be_bytes::<32>()].concat()
    }

    #[test]
    fn program_layout() {
        let (o, t) = (addr("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"), addr(HOST));
        let p = unhex(&program(o, &[t])).unwrap();
        assert_eq!(p.len(), FIRST + 40);
        assert_eq!(p[140..144], [0x70, 0xa0, 0x82, 0x31]);
        assert_eq!(p[156..176], o.0);
        assert_eq!(p[176..196], t.0);
    }

    #[test]
    fn decode_requires_the_canary() {
        let t = [addr(HOST), addr(CANARY), addr(MULTICALL)];
        let five = record(0, U256::from(5));
        let failed = record(2, U256::MAX);
        let end = record(3, U256::MAX);
        let ok = decode(&[five.clone(), failed, end.clone()].concat(), &t).unwrap();
        assert_eq!(ok, [(t[0], Some(U256::from(5))), (t[2], None)]);
        assert_eq!(decode(&end, &t).unwrap(), []);
        assert!(decode(&[], &t).is_err());
        assert!(decode(&five, &t).is_err());
        assert!(decode(&[vec![0; 64], end].concat(), &t).is_err());
    }
    const MULTICALL: &str = odb_core::rpc::MULTICALL3;

    /// Every chain: the scanner and Multicall3 agree at one block.
    #[test]
    #[ignore = "live"]
    fn live_matches_multicall() {
        let ctx = test_ctx("scan");
        let owner = addr("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        let mut bad = Vec::new();
        for c in odb_core::chains::CHAINS {
            let list = List::of(c.id);
            let mut tokens: Vec<_> = list.iter().filter(|t| t.hot).map(|t| t.address).collect();
            tokens.truncate(600);
            let block = format!("0x{:x}", ctx.rpc.block_number(c.id).unwrap());
            let a = compact(&ctx.rpc, c.id, owner, &tokens, &block).map(BTreeMap::from_iter);
            let b = multicall(&ctx.rpc, c.id, owner, &tokens, &block).map(BTreeMap::from_iter);
            println!("{}: {} tokens, {:?} / {:?} hits", c.name, tokens.len(), a.as_ref().map(BTreeMap::len), b.as_ref().map(BTreeMap::len));
            if a.is_err() || a != b {
                bad.push(c.name);
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }
}
