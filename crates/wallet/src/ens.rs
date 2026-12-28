use odb_core::{
    Address, Ctx, Error, Result, addr,
    abi::{Call, Data, hex, keccak, selector, unhex},
    rpc::MULTICALL3,
};
use serde::Deserialize;
use serde_json::json;

/// ENS Universal Resolver, an upgradable proxy owned by the ENS DAO: https://docs.ens.domains/resolvers/universal
const RESOLVER: &str = "0xeEeEEEeE14D718C2B47D9923Deab1335E144EeEe";
/// EIP-3668 allows chained lookups; the standard's own example stops at 4.
const MAX_LOOKUPS: usize = 4;

/// Ethereum address of an ENS name, or the address itself when one is given. The zero address, which ENS returns for
/// a cleared record, is an error.
pub fn resolve_name(ctx: &Ctx, input: &str) -> Result<Address> {
    let input = input.trim();
    if input.starts_with("0x") && !input.contains('.') {
        return nonzero(input.parse()?);
    }
    let name = normalize(input)?;
    let record = Call::new("addr(bytes32)").word(namehash(&name)).0;
    let mut call = two_bytes(Call::new("resolve(bytes,bytes)"), &dns_encode(&name), &record);
    for _ in 0..=MAX_LOOKUPS {
        match eth_call(ctx, &call)? {
            Ok(r) => {
                // An unset record may be empty instead of zero.
                let r = Data(&r).bytes(0)?;
                return nonzero(if r.is_empty() { Address::ZERO } else { Data(r).address(0)? });
            }
            Err(revert) => call = offchain(ctx, &revert)?,
        }
    }
    Err(Error::other("ENS 외부 조회가 너무 많이 이어집니다"))
}

fn nonzero(a: Address) -> Result<Address> {
    if a.is_zero() { Err(Error::other("이 이름에는 이더리움 주소가 설정되어 있지 않습니다")) } else { Ok(a) }
}

/// Lowercase ASCII and Hangul names. Full ENSIP-15 needs large tables, and a name normalized wrongly could belong to
/// somebody else, so anything else is refused.
fn normalize(name: &str) -> Result<String> {
    let name = name.to_ascii_lowercase();
    let valid = |l: &str| {
        let body = l.trim_start_matches('_');
        !body.is_empty()
            && l.len() <= 255
            && body.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '가'..='힣'))
            && l.as_bytes().get(2..4) != Some(b"--")
    };
    if !name.contains('.') || !name.split('.').all(valid) {
        return Err(Error::other("주소 또는 ENS 이름(영문, 숫자, 한글)이 아닙니다"));
    }
    Ok(name)
}
fn namehash(name: &str) -> [u8; 32] {
    name.rsplit('.').fold([0; 32], |node, label| keccak(&[node, keccak(label.as_bytes())].concat()))
}
fn dns_encode(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 2);
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend(label.as_bytes());
    }
    out.push(0);
    out
}
/// Arguments `(bytes, bytes)`.
fn two_bytes(call: Call, a: &[u8], b: &[u8]) -> Vec<u8> {
    let second = 96 + a.len().next_multiple_of(32) as u64;
    call.uint(64u64).uint(second).bytes_tail(a).bytes_tail(b).0
}

/// Return data, or revert data as the inner `Err`. Goes through Multicall3 because `RpcPool` errors drop the revert data.
fn eth_call(ctx: &Ctx, data: &[u8]) -> Result<std::result::Result<Vec<u8>, Vec<u8>>> {
    let call = Call::new("aggregate3((address,bool,bytes)[])")
        .uint(32u64).uint(1u64).uint(32u64).address(addr(RESOLVER)).uint(1u64).uint(96u64).bytes_tail(data);
    let r = ctx.rpc.eth_call(1, addr(MULTICALL3), &call.0, "latest")?;
    let array = Data(&r).tail(Data(&r).usize(0)?)?.tail(32)?;
    let result = array.tail(array.usize(0)?)?;
    let bytes = result.bytes(1)?.to_vec();
    Ok(if result.bool(0)? { Ok(bytes) } else { Err(bytes) })
}

/// CCIP-read (EIP-3668): ask the gateway named in the revert, then return the callback's calldata.
fn offchain(ctx: &Ctx, revert: &[u8]) -> Result<Vec<u8>> {
    let is = |s: &str| revert.starts_with(&selector(s));
    if is("ResolverNotFound(bytes)") || is("ResolverNotContract(bytes,address)") {
        return Err(Error::other("등록되지 않은 ENS 이름입니다"));
    }
    if is("UnsupportedResolverProfile(bytes4)") {
        return nonzero(Address::ZERO).map(|_| Vec::new());
    }
    if !is("OffchainLookup(address,string[],bytes,bytes4,bytes)") {
        return Err(Error::other("ENS 이름을 조회하지 못했습니다"));
    }
    let d = Data(&revert[4..]);
    let sender = d.address(0)?;
    if sender != addr(RESOLVER) {
        return Err(Error::decode("CCIP sender"));
    }
    let (data, callback, extra) = (hex(d.bytes(2)?), &d.word(3)?[..4], d.bytes(4)?);
    let list = d.tail(d.usize(1)?)?;
    let urls = list.tail(32)?;
    let mut last = Error::other("ENS 외부 조회 서버가 없습니다");
    for i in 0..list.usize(0)?.min(5) {
        let url = String::from_utf8_lossy(urls.bytes(i)?).into_owned();
        if !url.starts_with("https://") {
            continue;
        }
        match gateway(ctx, &url, sender, &data) {
            Ok(answer) => return Ok(two_bytes(Call(callback.to_vec()), &answer, extra)),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn gateway(ctx: &Ctx, url: &str, sender: Address, data: &str) -> Result<Vec<u8>> {
    #[derive(Deserialize)]
    struct Answer {
        data: String,
    }
    let sender = sender.to_string();
    let bytes = if url.contains("{data}") {
        ctx.http.get(&url.replace("{sender}", &sender).replace("{data}", data), &[])?
    } else {
        ctx.http.post(&url.replace("{sender}", &sender), &json!({"data": data, "sender": sender}), 1.0)?
    };
    unhex(&serde_json::from_slice::<Answer>(&bytes)?.data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ctx;

    #[test]
    fn hashes_and_encoding() {
        // Vectors of EIP-137.
        assert_eq!(hex(&namehash("eth")), "0x93cdeb708b7545dc668eb9280176169d1c33cfd8ed6f04690a0bcc88a93fc4ae");
        assert_eq!(hex(&namehash("foo.eth")), "0xde9b09fd7c5f901e23a3f19fecc54828e9c848539801e86591bd9801b019f84f");
        assert_eq!(dns_encode("foo.eth"), b"\x03foo\x03eth\x00");
        let c = two_bytes(Call(vec![]), &[1; 33], &[2]);
        assert_eq!((Data(&c).bytes(0).unwrap(), Data(&c).bytes(1).unwrap()), (&[1; 33][..], &[2][..]));
    }

    #[test]
    fn only_safe_names() {
        assert_eq!(normalize("Vitalik.ETH").unwrap(), "vitalik.eth");
        assert_eq!(normalize("한글.eth").unwrap(), "한글.eth");
        for n in ["", "vitalik", ".eth", "a..eth", "vitаlik.eth", "a b.eth", "xn--ls8h.eth", "a_b.eth", "ﬁ.eth", "__.eth"] {
            assert!(normalize(n).is_err(), "{n}");
        }
        assert!(resolve_name(&test_ctx("ens"), "0x0000000000000000000000000000000000000000").is_err());
        assert!(resolve_name(&test_ctx("ens"), "0x1234").is_err());
    }

    #[test]
    #[ignore = "live"]
    fn live_names() {
        let ctx = test_ctx("ens-live");
        let vitalik = addr("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(resolve_name(&ctx, " Vitalik.eth ").unwrap(), vitalik);
        for n in ["jesse.base.eth", "1.offchainexample.eth", "nick.eth", "this-name-does-not-exist-9f3a7.eth", "ens.eth", "eth.eth"] {
            println!("{n}: {:?}", resolve_name(&ctx, n));
        }
        assert!(resolve_name(&ctx, "this-name-does-not-exist-9f3a7.eth").is_err());
    }
}
