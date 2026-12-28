//! Embedded token list, read in place. Written by scripts/tokenlist/build.py.
//!
//! Per chain, little endian: `chain u32, count u32, symbol bytes u32`, then `count` sorted 20-byte addresses,
//! `count` 4-byte records (symbol offset u16, symbol length with flag bits u8, decimals u8), then the symbols.
use odb_core::Address;

static DATA: &[u8] = include_bytes!("../data/tokens.bin");
const HOT: u8 = 0x80;
const MAJOR: u8 = 0x40;

#[derive(Clone, Copy, Default)]
pub struct List {
    addresses: &'static [[u8; 20]],
    meta: &'static [[u8; 4]],
    symbols: &'static [u8],
}
#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub address: Address,
    pub symbol: &'static str,
    pub decimals: u8,
    /// Top ranked on its chain: read on every refresh.
    pub hot: bool,
    /// Among the largest coins overall: its price needs no liquidity check.
    pub major: bool,
}

impl List {
    /// Empty for a chain without a list.
    pub fn of(chain: u64) -> Self {
        let mut rest = DATA;
        while let Some((id, list, next)) = section(rest) {
            if id == chain {
                return list;
            }
            rest = next;
        }
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.addresses.len()
    }
    pub fn iter(self) -> impl Iterator<Item = Token> {
        (0..self.len()).map(move |i| self.get(i))
    }
    pub fn find(&self, a: Address) -> Option<Token> {
        self.addresses.binary_search(&a.0).ok().map(|i| self.get(i))
    }
    fn get(&self, i: usize) -> Token {
        let [lo, hi, len, decimals] = self.meta[i];
        let start = u16::from_le_bytes([lo, hi]) as usize;
        let symbol = &self.symbols[start..start + (len & !(HOT | MAJOR)) as usize];
        Token {
            address: Address(self.addresses[i]),
            symbol: std::str::from_utf8(symbol).unwrap_or("?"),
            decimals,
            hot: len & HOT != 0,
            major: len & MAJOR != 0,
        }
    }
}

fn section(d: &'static [u8]) -> Option<(u64, List, &'static [u8])> {
    let (head, d) = d.split_first_chunk::<12>()?;
    let n = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]) as usize;
    let (addresses, d) = d.split_at_checked(n(4) * 20)?;
    let (meta, d) = d.split_at_checked(n(4) * 4)?;
    let (symbols, d) = d.split_at_checked(n(8))?;
    Some((n(0) as u64, List { addresses: addresses.as_chunks().0, meta: meta.as_chunks().0, symbols }, d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use odb_core::{addr, chains::CHAINS};

    #[test]
    fn whole_list_is_well_formed() {
        let mut total = 0;
        for c in CHAINS {
            let l = List::of(c.id);
            assert!(l.len() > 0, "{}", c.name);
            assert!(l.addresses.is_sorted_by(|a, b| a < b), "{}", c.name);
            for t in l.iter() {
                assert!(!t.symbol.is_empty() && t.symbol != "?" && !t.symbol.chars().any(char::is_control), "{t:?}");
                assert_eq!(l.find(t.address).map(|x| x.symbol), Some(t.symbol));
            }
            assert!(l.iter().filter(|t| t.hot).count() <= 1200);
            total += l.len();
        }
        assert!(total > 19_000, "{total}");
        assert_eq!(List::of(0).len(), 0);
    }

    #[test]
    fn known_tokens() {
        let find = |c, a| List::of(c).find(addr(a));
        let usdc = find(1, "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48").unwrap();
        assert_eq!((usdc.symbol, usdc.decimals, usdc.hot, usdc.major), ("USDC", 6, true, true));
        // Bridged forms of the largest coins need no liquidity check either.
        assert!(find(56, "0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c").is_some_and(|t| t.major && t.hot && t.symbol == "BTCB"));
        // The public list says 6; the chain says 18.
        assert_eq!(find(8453, "0x46080f31351a6568f44575e3effde7f0c86867f9").map(|t| t.decimals), Some(18));
        // Native mirrors and replaced contracts would count twice.
        assert!(find(137, "0x0000000000000000000000000000000000001010").is_none());
        assert!(find(5000, "0xdeaddeaddeaddeaddeaddeaddeaddeaddead0000").is_none());
        assert!(find(137, "0x18ec0a6e18e5bc3784fdd3a3634b31245ab704f6").is_none());
        assert!(find(100, "0xcb444e90d8198415266c6a2724b7900fb12fc56e").is_none());
    }
}
