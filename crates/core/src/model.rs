use crate::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Address(pub [u8; 20]);

impl Address {
    pub const ZERO: Self = Self([0; 20]);
    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
    /// `0x1234…abcd`
    pub fn short(&self) -> String {
        let s = self.to_string();
        format!("{}…{}", &s[..6], &s[38..])
    }
}
impl Address {
    /// Mixed-case form of EIP-55, which wallets and explorers can check for typing errors.
    pub fn checksum(&self) -> String {
        let plain = self.to_string();
        let hash = crate::abi::keccak(&plain.as_bytes()[2..]);
        let digit = |(i, c): (usize, char)| {
            let nibble = hash[i / 2] >> (4 * (1 - i % 2)) & 15;
            if nibble > 7 { c.to_ascii_uppercase() } else { c }
        };
        "0x".chars().chain(plain[2..].chars().enumerate().map(digit)).collect()
    }
}
impl fmt::Display for Address {
    /// Lowercase hex with 0x.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("0x")?;
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}
impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl FromStr for Address {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        let bytes = crate::abi::unhex(s.trim())?;
        Ok(Self(bytes.try_into().map_err(|_| Error::decode("주소 길이가 맞지 않습니다"))?))
    }
}
/// Compile-time-looking address literal for tables: `addr("0x...")`. Panics on a malformed literal.
pub fn addr(s: &str) -> Address {
    s.parse().unwrap_or_else(|_| panic!("bad address literal {s}"))
}

/// A token on a chain. The native coin is `Address::ZERO`. Text form: `1:0xabc...`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct TokenRef {
    pub chain: u64,
    pub address: Address,
}
impl TokenRef {
    pub fn new(chain: u64, address: Address) -> Self {
        Self { chain, address }
    }
    pub fn native(chain: u64) -> Self {
        Self { chain, address: Address::ZERO }
    }
}
impl fmt::Display for TokenRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.chain, self.address)
    }
}
impl FromStr for TokenRef {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        let (c, a) = s.split_once(':').ok_or_else(|| Error::decode("token ref"))?;
        Ok(Self { chain: c.parse().map_err(Error::decode)?, address: a.parse()? })
    }
}
macro_rules! serde_as_text {
    ($t:ty) => {
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}
serde_as_text!(Address);
serde_as_text!(TokenRef);

/// How a holding contributes to the total.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Plain balance, supplied asset, LP leg, perp collateral/equity...: added.
    Asset,
    /// Debt. `amount` is positive; it is subtracted.
    Debt,
    /// Claimable reward or uncollected fee: added.
    Reward,
    /// Shown but not added (for example a part already inside another row).
    Info,
}

/// One token line. `amount` is in whole units and never negative unless the venue really reports a negative balance.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Holding {
    pub symbol: String,
    pub role: Role,
    pub amount: f64,
    /// Priced by the shared price service when set. Express vault shares and receipts as the UNDERLYING amount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenRef>,
    /// Price from the source itself, USD per unit. Wins over the price service when `token` is None;
    /// otherwise it is only the fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_usd: Option<f64>,
    /// Extra text, e.g. "공급", "격리", "2일 뒤 출금 가능".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}
impl Holding {
    pub fn token(symbol: impl Into<String>, role: Role, amount: f64, token: TokenRef) -> Self {
        Self { symbol: symbol.into(), role, amount, token: Some(token), price_usd: None, note: String::new() }
    }
    pub fn priced(symbol: impl Into<String>, role: Role, amount: f64, price_usd: f64) -> Self {
        Self { symbol: symbol.into(), role, amount, token: None, price_usd: Some(price_usd), note: String::new() }
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }
}

/// Perp position details. DISPLAY ONLY: its PnL must already be inside the position's holdings.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Perp {
    pub market: String,
    /// Signed: negative is short.
    pub size: f64,
    pub entry: f64,
    pub mark: f64,
    /// Always positive, USD.
    pub notional: f64,
    pub unrealized_pnl: f64,
    /// USD, positive = received by the user.
    pub funding: Option<f64>,
    pub leverage: Option<f64>,
    pub liquidation: Option<f64>,
    pub isolated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Wallet,
    Spot,
    Perps,
    Lending,
    Liquidity,
    Vault,
    Staked,
    Locked,
    Rewards,
    /// Withdrawal or unlock in progress.
    Pending,
    Other,
}

/// One card section, e.g. "Aave v3 / Ethereum Core / lending".
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Position {
    /// Stable within its source, e.g. `aave-v3:1:core`.
    pub id: String,
    /// Grouping key shared by all sections of a protocol, e.g. `aave-v3`; `wallet` for wallet tokens.
    pub protocol: String,
    /// e.g. "Aave V3".
    pub protocol_name: String,
    /// None for Hyperliquid core and Lighter.
    pub chain: Option<u64>,
    pub kind: Kind,
    /// Market, pool or sub-account name; may be empty.
    #[serde(default)]
    pub title: String,
    pub holdings: Vec<Holding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub perps: Vec<Perp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_factor: Option<f64>,
    /// In range / out of range, price range, APY...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Protocol page, opened on tap.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// When this part was really read (unix seconds). Older than the snapshot if carried over.
    pub as_of: u64,
}

/// Last good result of one source for one account; stored on disk as is.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub as_of: u64,
    pub positions: Vec<Position>,
    /// Receipt/debt/duplicate tokens this source accounts for; the wallet view hides them.
    #[serde(default)]
    pub claimed: Vec<TokenRef>,
    /// Parts that could not be read this time (their old positions were carried over), in Korean.
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Price {
    pub usd: f64,
    /// Percent.
    #[serde(default)]
    pub change_24h: Option<f64>,
    /// When the price itself was made (unix seconds).
    pub at: u64,
    /// Too little liquidity to trust; shown but left out of the total.
    #[serde(default)]
    pub illiquid: bool,
}
