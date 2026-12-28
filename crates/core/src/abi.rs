//! Minimal ABI helpers. Calldata is built word by word; results are read by word index.
use crate::{Address, Error, Result, U256};
use tiny_keccak::{Hasher, Keccak};

pub fn keccak(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    let mut k = Keccak::v256();
    k.update(data);
    k.finalize(&mut out);
    out
}
pub fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(2 + b.len() * 2);
    s.push_str("0x");
    for x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}
/// Accepts with or without 0x.
pub fn unhex(s: &str) -> Result<Vec<u8>> {
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s).as_bytes();
    let n = |c: u8| (c as char).to_digit(16).map(|d| d as u8).ok_or_else(|| Error::decode("잘못된 16진수"));
    if !s.len().is_multiple_of(2) {
        return Err(Error::decode("잘못된 16진수"));
    }
    s.as_chunks::<2>().0.iter().map(|p| Ok(n(p[0])? << 4 | n(p[1])?)).collect()
}
pub fn selector(signature: &str) -> [u8; 4] {
    let h = keccak(signature.as_bytes());
    [h[0], h[1], h[2], h[3]]
}

/// Calldata builder for static arguments; append dynamic parts by hand with `word`/`bytes_tail`.
#[derive(Clone)]
pub struct Call(pub Vec<u8>);
impl Call {
    pub fn new(signature: &str) -> Self {
        Self(selector(signature).to_vec())
    }
    pub fn address(mut self, a: Address) -> Self {
        self.0.extend_from_slice(&[0; 12]);
        self.0.extend_from_slice(&a.0);
        self
    }
    pub fn uint(mut self, v: impl TryInto<U256>) -> Self {
        let v = v.try_into().unwrap_or_else(|_| panic!("uint out of range"));
        self.0.extend_from_slice(&v.to_be_bytes::<32>());
        self
    }
    /// int24/int256 etc., sign-extended.
    pub fn int(mut self, v: i128) -> Self {
        self.0.extend_from_slice(&[if v < 0 { 0xff } else { 0 }; 16]);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn word(mut self, w: [u8; 32]) -> Self {
        self.0.extend_from_slice(&w);
        self
    }
    /// Length word plus right-padded data.
    pub fn bytes_tail(self, b: &[u8]) -> Self {
        let mut s = self.uint(U256::from(b.len()));
        s.0.extend_from_slice(b);
        s.0.resize(s.0.len() + (32 - b.len() % 32) % 32, 0);
        s
    }
}

/// Bounds-checked reader over returned data. `offset` arguments are byte offsets.
#[derive(Clone, Copy)]
pub struct Data<'a>(pub &'a [u8]);
impl<'a> Data<'a> {
    pub fn words(&self) -> usize {
        self.0.len() / 32
    }
    pub fn word(&self, i: usize) -> Result<&'a [u8; 32]> {
        i.checked_mul(32)
            .and_then(|s| self.0.get(s..s.checked_add(32)?))
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| Error::decode(format!("반환값이 짧습니다 (word {i})")))
    }
    pub fn uint(&self, i: usize) -> Result<U256> {
        Ok(U256::from_be_bytes(*self.word(i)?))
    }
    pub fn u64(&self, i: usize) -> Result<u64> {
        self.uint(i)?.try_into().map_err(|_| Error::decode("숫자가 너무 큽니다"))
    }
    pub fn usize(&self, i: usize) -> Result<usize> {
        Ok(self.u64(i)? as usize)
    }
    /// Signed value that fits in i128 (int24, int128...).
    pub fn int(&self, i: usize) -> Result<i128> {
        let w = self.word(i)?;
        let v = i128::from_be_bytes(w[16..].try_into().unwrap());
        if w[..16].iter().all(|b| *b == if v < 0 { 0xff } else { 0 }) { Ok(v) } else { Err(Error::decode("int 범위")) }
    }
    pub fn bool(&self, i: usize) -> Result<bool> {
        Ok(!self.uint(i)?.is_zero())
    }
    pub fn address(&self, i: usize) -> Result<Address> {
        Ok(Address(self.word(i)?[12..].try_into().unwrap()))
    }
    /// Sub-slice starting at a byte offset (ABI "tail").
    pub fn tail(&self, byte_offset: usize) -> Result<Data<'a>> {
        self.0.get(byte_offset..).map(Data).ok_or_else(|| Error::decode("offset 범위"))
    }
    /// `bytes`/`string` whose offset (relative to this slice) is in word `i`.
    pub fn bytes(&self, i: usize) -> Result<&'a [u8]> {
        let t = self.tail(self.usize(i)?)?;
        let n = t.usize(0)?;
        t.0[32..].get(..n).ok_or_else(|| Error::decode("bytes 길이"))
    }
    /// Text from `string`, or from an old-style `bytes32` symbol.
    pub fn string(&self, i: usize) -> Result<String> {
        if self.0.len() == 32 {
            let w = self.word(0)?;
            let end = w.iter().position(|b| *b == 0).unwrap_or(32);
            return Ok(String::from_utf8_lossy(&w[..end]).into_owned());
        }
        Ok(String::from_utf8_lossy(self.bytes(i)?).into_owned())
    }
}

/// Raw integer to whole units. Display precision only (f64).
pub fn units(raw: U256, decimals: u8) -> f64 {
    f64::from(raw) / 10f64.powi(decimals as i32)
}
