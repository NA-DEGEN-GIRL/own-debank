//! Optional long tail through the user's own Zerion key. Built from the documentation (no key was available to test
//! with). Everything a direct adapter covers is dropped, also while that adapter fails.
use crate::common::clean;
use odb_core::{
    Address, Ctx, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, chains::chain, now,
};
use serde::Deserialize;

/// Zerion's own chain ids.
const CHAIN_IDS: &[(&str, u64)] = &[
    ("ethereum", 1), ("arbitrum", 42161), ("base", 8453), ("optimism", 10), ("binance-smart-chain", 56),
    ("polygon", 137), ("avalanche", 43114), ("hyperevm", 999), ("xdai", 100), ("linea", 59144), ("scroll", 534352),
    ("sonic", 146), ("unichain", 130), ("mantle", 5000), ("berachain", 80094), ("robinhood", 4663), ("ink", 57073),
    ("monad", 143), ("plasma", 9745), ("megaeth", 4326), ("katana", 747474),
];

#[derive(Deserialize)]
struct Response {
    data: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    id: String,
    attributes: Attributes,
    relationships: Relationships,
}
#[derive(Deserialize)]
struct Attributes {
    protocol: Option<String>,
    name: Option<String>,
    protocol_module: Option<String>,
    position_type: Option<String>,
    group_id: Option<String>,
    quantity: Quantity,
    price: Option<f64>,
    health_factor: Option<f64>,
    fungible_info: Option<Fungible>,
    flags: Option<Flags>,
    application_metadata: Option<App>,
    receipt: Option<Receipt>,
}
#[derive(Deserialize)]
struct Quantity {
    float: f64,
}
#[derive(Deserialize)]
struct Flags {
    displayable: bool,
}
#[derive(Deserialize)]
struct App {
    name: Option<String>,
    url: Option<String>,
}
#[derive(Deserialize)]
struct Receipt {
    fungible_info: Option<Fungible>,
}
#[derive(Deserialize)]
struct Fungible {
    symbol: String,
    #[serde(default)]
    implementations: Vec<Implementation>,
}
#[derive(Deserialize)]
struct Implementation {
    chain_id: String,
    /// Null for the native coin. Text, because coins also list their Solana address here.
    address: Option<String>,
}
impl Fungible {
    fn on(&self, chain_name: &str, chain: Option<u64>) -> Option<TokenRef> {
        let i = self.implementations.iter().find(|i| i.chain_id == chain_name)?;
        let address = i.address.as_ref().map_or(Ok(Address::ZERO), |a| a.parse());
        Some(TokenRef::new(chain?, address.ok()?))
    }
}
#[derive(Deserialize)]
struct Relationships {
    chain: Link,
    dapp: Option<Link>,
}
#[derive(Deserialize)]
struct Link {
    data: LinkId,
}
#[derive(Deserialize)]
struct LinkId {
    id: String,
}

pub struct Zerion;
impl Source for Zerion {
    fn id(&self) -> &str {
        "zerion"
    }
    fn label(&self) -> &str {
        "Zerion"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !ctx.zerion_key.is_empty()
    }
    /// The free plan allows about 500 position requests a day for all accounts together.
    fn min_interval(&self) -> u64 {
        15 * 60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, _prev: Option<&Snapshot>) -> Result<Snapshot> {
        let url = format!(
            "https://api.zerion.io/v1/wallets/{account}/positions/?currency=usd&filter%5Bpositions%5D=only_complex&sort=value"
        );
        let auth = format!("Basic {}", base64(format!("{}:", ctx.zerion_key).as_bytes()));
        parse(&ctx.http.get(&url, &[("Authorization", &auth)])?, &ctx.chains)
    }
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = c.iter().fold(0, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            let used = i <= c.len();
            out.push(if used { ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

fn parse(body: &[u8], chains: &[u64]) -> Result<Snapshot> {
    let response: Response = serde_json::from_slice(body)?;
    let mut s = Snapshot { as_of: now(), ..Snapshot::default() };
    for row in response.data {
        let a = &row.attributes;
        let chain_name = row.relationships.chain.data.id.as_str();
        let id = CHAIN_IDS.iter().find(|c| c.0 == chain_name).map(|c| c.1);
        if id.is_some_and(|c| chains.contains(&c)) || (id.is_none() && !chain_name.is_empty()) {
            let dapp = row.relationships.dapp.as_ref().map(|d| d.data.id.as_str());
            let protocol = slug(dapp.or(a.protocol.as_deref()).unwrap_or("zerion"));
            let receipt = a.receipt.as_ref().and_then(|r| r.fungible_info.as_ref()?.on(chain_name, id));
            let token = a.fungible_info.as_ref().and_then(|f| f.on(chain_name, id));
            if !owned(&protocol, id, a.protocol_module.as_deref()) && ![receipt, token].into_iter().flatten().any(covered) {
                add(&mut s, &row, protocol, id, token);
                s.claimed.extend(receipt);
            }
        }
    }
    s.claimed.sort_unstable();
    s.claimed.dedup();
    Ok(s)
}
fn covered(t: TokenRef) -> bool {
    crate::staking::covers(t) || crate::locked::covers(t)
}

/// `Aave V3` and `aave-v3` are the same protocol.
fn slug(name: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty());
    words.map(str::to_ascii_lowercase).collect::<Vec<_>>().join("-")
}

/// Rows with the same `group_id` are one position: LP legs with their fees, collateral with its debt.
fn add(s: &mut Snapshot, row: &Row, protocol: String, chain_id: Option<u64>, token: Option<TokenRef>) {
    let a = &row.attributes;
    let chain_name = &row.relationships.chain.data.id;
    let id = format!("zerion:{chain_name}:{}", a.group_id.as_ref().unwrap_or(&row.id));
    let shown = a.flags.as_ref().is_none_or(|f| f.displayable);
    let role = match a.position_type.as_deref() {
        _ if !shown => Role::Info,
        Some("loan") => Role::Debt,
        Some("reward") => Role::Reward,
        _ => Role::Asset,
    };
    let symbol = a.fungible_info.as_ref().and_then(|f| clean(&f.symbol)).unwrap_or_else(|| "?".into());
    let holding = Holding {
        symbol,
        role,
        amount: a.quantity.float,
        token,
        price_usd: a.price.filter(|p| p.is_finite() && *p > 0.0),
        note: String::new(),
    };
    let i = s.positions.iter().position(|p| p.id == id).unwrap_or_else(|| {
        let app = a.application_metadata.as_ref();
        let name = app.and_then(|m| m.name.as_deref()).or(a.protocol.as_deref()).and_then(clean);
        let place = if chain_id.and_then(chain).is_none() { format!(" · {chain_name}") } else { String::new() };
        s.positions.push(Position {
            id,
            protocol_name: name.unwrap_or_else(|| protocol.clone()),
            protocol,
            chain: chain_id,
            kind: kind(a.protocol_module.as_deref()),
            title: a.name.as_deref().and_then(clean).unwrap_or_default(),
            holdings: Vec::new(),
            perps: Vec::new(),
            health_factor: None,
            note: format!("Zerion 제공{place}"),
            url: app.and_then(|m| m.url.clone()).filter(|u| u.starts_with("https://")).unwrap_or_default(),
            as_of: s.as_of,
        });
        s.positions.len() - 1
    });
    let p = &mut s.positions[i];
    p.holdings.push(holding);
    p.health_factor = p.health_factor.or(a.health_factor);
}

fn kind(module: Option<&str>) -> Kind {
    match module.unwrap_or_default() {
        "lending" => Kind::Lending,
        "liquidity_pool" | "farming" | "leveraged_farming" => Kind::Liquidity,
        "staked" | "nft_staked" => Kind::Staked,
        "locked" | "vesting" => Kind::Locked,
        "deposit" | "yield" | "investment" => Kind::Vault,
        "rewards" => Kind::Rewards,
        _ => Kind::Other,
    }
}

/// Every chain.
const ALL: &[u64] = &[];
/// Protocol, chains that this app reads directly, and the modules it does not cover there. Must follow the adapters
/// of `odb-lending`, `odb-liquidity` and this crate. Staking tokens are matched by address instead.
const OWNED: &[(&str, &[u64], &[&str])] = &[
    ("aave-v3", &[1, 10, 56, 100, 137, 143, 146, 4326, 5000, 8453, 9745, 42161, 43114, 57073, 59144, 534352], &[]),
    ("aave-v4", &[1, 10, 8453, 43114], &[]),
    ("tydro", ALL, &[]),
    ("spark", ALL, &[]),
    ("hyperlend", ALL, &[]),
    ("hypurrfi", ALL, &[]),
    ("compound-v3", &[1, 10, 130, 137, 5000, 8453, 42161, 59144, 534352], &[]),
    ("morpho", ALL, &[]),
    ("euler", &[1, 56, 130, 143, 999, 8453, 9745, 42161, 43114, 59144], &[]),
    ("fluid", &[1, 56, 137, 8453, 9745, 42161], &[]),
    ("uniswap-v3", &[1, 10, 56, 130, 137, 143, 8453, 42161, 43114], &[]),
    ("uniswap-v4", &[1, 10, 56, 130, 137, 143, 8453, 42161, 43114, 57073], &[]),
    ("pancakeswap-v3", &[1, 56, 8453, 42161], &[]),
    ("aero", ALL, &[]),
    ("aerodrome", ALL, &[]),
    ("velodrome", ALL, &["liquidity_pool", "farming", "deposit", "rewards"]),
    ("project-x", ALL, &[]),
    ("hyperswap-v3", ALL, &[]),
    ("curve", &[1, 10, 56, 100, 137, 146, 999, 8453, 42161, 43114], &["lending"]),
    ("convex", &[1], &[]),
    ("pendle", &[1, 10, 56, 143, 146, 999, 4663, 5000, 8453, 9745, 42161, 80094], &[]),
    ("gmx", &[42161, 43114], &["liquidity_pool", "deposit", "yield", "lending", "investment"]),
    ("lido", ALL, &[]),
    ("ether-fi", ALL, &[]),
    ("renzo", ALL, &[]),
    ("ethena", ALL, &[]),
    ("kelp", &[1], &[]),
    ("benqi", &[43114], &["lending"]),
    ("maple", &[1], &[]),
    ("kinetiq", ALL, &[]),
    ("eigenlayer", &[1], &[]),
    ("merkl", ALL, &[]),
];
fn owned(protocol: &str, chain: Option<u64>, module: Option<&str>) -> bool {
    let same = |name: &str| {
        protocol.replace('-', "") == name.replace('-', "")
            || protocol.strip_prefix(name).is_some_and(|rest| rest.starts_with('-'))
    };
    OWNED.iter().any(|(name, chains, uncovered)| {
        same(name)
            && chain.is_some_and(|c| chains.is_empty() || chains.contains(&c))
            && !module.is_some_and(|m| uncovered.contains(&m))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::near;

    /// Hand-made after the documented response schema (developers.zerion.io, 2026-12), not a captured answer.
    const SAMPLE: &str = include_str!("../testdata/zerion_documented.json");

    #[test]
    fn documented_sample() {
        let s = parse(SAMPLE.as_bytes(), &[1, 8453]).unwrap();
        let ids: Vec<&str> = s.positions.iter().map(|p| p.id.as_str()).collect();
        // Dropped: Aave V3 (owned), a stETH receipt (staking table), Polygon (switched off).
        assert_eq!(ids, ["zerion:ethereum:lp1", "zerion:base:loan1", "zerion:celo:single"]);

        let lp = &s.positions[0];
        assert_eq!((lp.protocol.as_str(), lp.protocol_name.as_str(), lp.kind), ("uniswap-v2", "Uniswap V2", Kind::Liquidity));
        assert_eq!(lp.holdings.iter().map(|h| h.role).collect::<Vec<_>>(), [Role::Asset, Role::Asset, Role::Reward]);
        assert_eq!(lp.holdings[0].token, Some(TokenRef::native(1)));
        near(lp.holdings[1].amount, 123.45678, 1e-12);

        let loan = &s.positions[1];
        assert_eq!((loan.holdings[1].role, loan.health_factor), (Role::Debt, Some(1.85)));
        assert_eq!(loan.holdings[1].price_usd, None);

        let other = &s.positions[2];
        assert_eq!((other.chain, other.holdings[0].token, other.holdings[0].role), (None, None, Role::Info));
        assert_eq!(s.claimed.len(), 1, "the LP token is claimed once per group");
    }

    #[test]
    fn a_solana_address_does_not_spoil_the_answer() {
        let mut v: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        v["data"][0]["attributes"]["fungible_info"]["implementations"].as_array_mut().unwrap().insert(0, serde_json::json!(
            {"chain_id": "solana", "address": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "decimals": 6}
        ));
        let s = parse(v.to_string().as_bytes(), &[1, 8453]).unwrap();
        assert_eq!(s.positions[0].holdings[0].token, Some(TokenRef::native(1)));
    }

    #[test]
    fn ownership() {
        for chain in [1, 10, 8453, 43114] {
            assert!(owned("aave-v4", Some(chain), None));
        }
        assert!(owned("kelp-dao", Some(1), Some("locked")) && !owned("benqi", Some(43114), Some("lending")));
        assert!(owned("morpho-blue", Some(1), None) && owned("pancake-swap-v3", Some(56), None));
        assert!(!owned("aave-v2", Some(1), None) && !owned("skydrome", Some(534352), None));
        assert!(!owned("uniswap-v3", Some(42220), None) && !owned("lido", None, None));
        assert!(owned("gmx", Some(42161), Some("staked")) && !owned("gmx", Some(42161), Some("liquidity_pool")));
        assert_eq!(slug("Aave V3"), "aave-v3");
    }

    #[test]
    fn authorization_text() {
        assert_eq!(base64(b"zk_dev_x:"), "emtfZGV2X3g6");
        assert_eq!(base64(b"ab:"), "YWI6");
        assert_eq!(base64(b"a:"), "YTo=");
        assert_eq!(base64(b"abc:"), "YWJjOg==");
    }

    /// Only shows that the address and the header are understood: a made-up key must get 401, not 400 or 404.
    #[test]
    #[ignore = "live"]
    fn live_rejects_unknown_key() {
        let mut ctx = crate::testing::all_chains();
        assert!(!Zerion.enabled(&ctx));
        ctx.zerion_key = "zk_dev_invalid".into();
        let e = Zerion.fetch(&ctx, odb_core::addr(crate::testing::VITALIK), None).unwrap_err();
        assert!(matches!(e, odb_core::Error::Http { status: 401, .. }), "{e:?}");
    }
}
