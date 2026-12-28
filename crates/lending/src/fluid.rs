//! Fluid through its keyless REST API: vault NFTs (borrowing) and fTokens (lending).
use crate::common::{Outcome, Part, Reader, assemble, enabled, get, holding, parallel, small, uint};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, TokenRef, U256, addr,
    abi::units,
    chains::chain_name,
    now,
};
use serde::Deserialize;

const CHAINS: &[u64] = &[1, 8453, 42161, 9745, 137, 56];
/// How Fluid writes the native coin.
const NATIVE: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

#[derive(Deserialize)]
struct Nft {
    id: String,
    supply: String,
    borrow: String,
    vault: Vault,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vault {
    #[serde(rename = "type")]
    kind: String,
    supply_token: Pair,
    borrow_token: Pair,
    /// Basis points.
    liquidation_threshold: f64,
    /// Raw debt units per raw collateral unit, times 1e27.
    oracle_price_liquidate: String,
    supply_dex_data: PerShare,
    borrow_dex_data: PerShare,
}
#[derive(Deserialize)]
struct Pair {
    token0: Token,
    token1: Token,
}
/// An unused second token has an address (zero) only.
#[derive(Deserialize)]
struct Token {
    address: Address,
    #[serde(default)]
    symbol: String,
    decimals: Option<u32>,
    price: Option<String>,
}
#[derive(Deserialize)]
struct PerShare {
    #[serde(rename = "token0PerShare")]
    token0: String,
    #[serde(rename = "token1PerShare")]
    token1: String,
}

#[derive(Deserialize)]
struct Lending {
    data: Vec<LendingRow>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LendingRow {
    token: FToken,
    /// Includes fTokens staked for rewards.
    total_underlying_assets: String,
    user_rewards: UserRewards,
    token_rewards: Option<TokenRewards>,
}
#[derive(Deserialize)]
struct FToken {
    address: Address,
    symbol: String,
    asset: Token,
}
#[derive(Deserialize)]
struct UserRewards {
    earned: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenRewards {
    rewards_token: Address,
}

pub struct Fluid;
impl Source for Fluid {
    fn id(&self) -> &str {
        "fluid"
    }
    fn label(&self) -> &str {
        "Fluid"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !enabled(ctx, CHAINS).is_empty()
    }
    fn min_interval(&self) -> u64 {
        120
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        let jobs: Vec<(u64, bool)> = enabled(ctx, CHAINS).into_iter().flat_map(|c| [(c, true), (c, false)]).collect();
        let outcomes = parallel(&jobs, |&(chain, vaults)| {
            let (key, name) = if vaults { ("nft", "볼트") } else { ("lend", "예치") };
            Outcome {
                id: format!("fluid:{chain}:{key}"),
                label: format!("{} {name}", chain_name(chain)),
                result: if vaults { read_nfts(ctx, chain, account) } else { read_lending(ctx, chain, account) },
            }
        });
        assemble(ctx, prev, outcomes)
    }
}

fn position(id: String, chain: u64, title: String, holdings: Vec<Holding>, health_factor: Option<f64>) -> Position {
    Position {
        id,
        protocol: "fluid".into(),
        protocol_name: "Fluid".into(),
        chain: Some(chain),
        kind: Kind::Lending,
        title,
        holdings,
        perps: Vec::new(),
        health_factor,
        note: String::new(),
        url: "https://fluid.io/".into(),
        as_of: now(),
    }
}

impl Token {
    fn holding(&self, chain: u64, role: Role, raw: U256) -> Result<Holding> {
        let decimals = self.decimals.ok_or_else(|| Error::decode("토큰 정보"))?;
        let token =
            if self.address == addr(NATIVE) { TokenRef::native(chain) } else { TokenRef::new(chain, self.address) };
        let price = self.price.as_deref().and_then(|p| p.parse().ok());
        Ok(holding(&self.symbol, role, units(raw, small(U256::from(decimals))?), token, price))
    }
}

fn read_nfts(ctx: &Ctx, chain: u64, user: Address) -> Result<Part> {
    let nfts: Vec<Nft> = get(ctx, &format!("https://api.fluid.instadapp.io/v2/{chain}/users/{user}/nfts"))?;
    let mut part = Part::default();
    for n in &nfts {
        match vault_position(chain, n) {
            Ok(p) => part.positions.extend(p),
            Err(e) => part.unread(format!("fluid:{chain}:nft:{}", n.id), &format!("Fluid #{}", n.id), &e),
        }
    }
    Ok(part)
}

/// `None` for an emptied NFT.
fn vault_position(chain: u64, n: &Nft) -> Result<Option<Position>> {
    let v = &n.vault;
    let (supply, borrow) = (uint(&n.supply)?, uint(&n.borrow)?);
    if supply.is_zero() && borrow.is_zero() {
        return Ok(None);
    }
    let (smart_supply, smart_borrow) = match v.kind.as_str() {
        "1" => (false, false),
        "2" => (true, false),
        "3" => (false, true),
        "4" => (true, true),
        _ => return Err(Error::decode("모르는 볼트 종류")),
    };
    let mut holdings = side(chain, Role::Asset, supply, &v.supply_token, smart_supply.then_some(&v.supply_dex_data))?;
    holdings.extend(side(chain, Role::Debt, borrow, &v.borrow_token, smart_borrow.then_some(&v.borrow_dex_data))?);
    let health = (!borrow.is_zero())
        .then(|| {
            let collateral = f64::from(supply) * units(uint(&v.oracle_price_liquidate).ok()?, 27);
            Some(collateral * v.liquidation_threshold / 1e4 / f64::from(borrow))
        })
        .flatten();
    let title = format!("#{} {} / {}", n.id, v.supply_token.name(), v.borrow_token.name());
    Ok(Some(position(format!("fluid:{chain}:nft:{}", n.id), chain, title, holdings, health)))
}
impl Pair {
    fn name(&self) -> String {
        if self.token1.address.is_zero() {
            self.token0.symbol.clone()
        } else {
            format!("{}+{}", self.token0.symbol, self.token1.symbol)
        }
    }
}

/// One side of a vault. On a "smart" side `raw` counts DEX pool shares, each worth some of both tokens.
fn side(chain: u64, role: Role, raw: U256, pair: &Pair, smart: Option<&PerShare>) -> Result<Vec<Holding>> {
    if raw.is_zero() {
        return Ok(Vec::new());
    }
    let mut rows = match smart {
        None => vec![pair.token0.holding(chain, role, raw)?],
        Some(per_share) => {
            let (a, b) = (uint(&per_share.token0)?, uint(&per_share.token1)?);
            if a.is_zero() && b.is_zero() {
                return Err(Error::decode("DEX 지분 비율이 없습니다"));
            }
            let amount = |per: U256| {
                let raw = raw.checked_mul(per).ok_or_else(|| Error::decode("금액 범위"))?;
                Ok::<_, Error>(raw / U256::from(1_000_000_000_000_000_000u64))
            };
            vec![pair.token0.holding(chain, role, amount(a)?)?, pair.token1.holding(chain, role, amount(b)?)?]
        }
    };
    if role == Role::Asset {
        rows.iter_mut().for_each(|h| h.note = "담보".into());
    }
    Ok(rows)
}

fn read_lending(ctx: &Ctx, chain: u64, user: Address) -> Result<Part> {
    let rows: Lending =
        get(ctx, &format!("https://api.fluid.instadapp.io/v2/lending/{chain}/users/{user}/positions"))?;
    let mut part = Part::default();
    for r in rows.data {
        let id = format!("fluid:{chain}:lend:{}", r.token.address);
        match lending_position(ctx, chain, &id, &r) {
            Ok(Some(p)) => {
                part.positions.push(p);
                part.claimed.push(TokenRef::new(chain, r.token.address));
            }
            Ok(None) => {}
            Err(e) => part.unread(id, &format!("Fluid {}", r.token.symbol), &e),
        }
    }
    Ok(part)
}
/// The list holds every fToken; `None` for those the user does not hold.
fn lending_position(ctx: &Ctx, chain: u64, id: &str, r: &LendingRow) -> Result<Option<Position>> {
    let mut holdings = Vec::new();
    let raw = uint(&r.total_underlying_assets)?;
    if !raw.is_zero() {
        holdings.push(r.token.asset.holding(chain, Role::Asset, raw)?.note("공급"));
    }
    let earned = uint(&r.user_rewards.earned)?;
    if let (false, Some(rewards)) = (earned.is_zero(), &r.token_rewards) {
        let token = rewards.rewards_token;
        let tokens = Reader::latest(ctx, chain)?.tokens([token])?;
        let token = tokens.get(&token).ok_or_else(|| Error::other("보상 토큰 정보를 읽지 못했습니다"))?;
        holdings.push(token.holding(chain, Role::Reward, earned, None));
    }
    Ok((!holdings.is_empty()).then(|| position(id.into(), chain, r.token.symbol.clone(), holdings, None)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{amount, near, net, show};

    fn nfts() -> Vec<Option<Position>> {
        let list: Vec<Nft> = serde_json::from_slice(include_bytes!("../fixtures/fluid_nfts.json")).unwrap();
        list.iter().map(|n| vault_position(1, n).unwrap()).collect()
    }

    #[test]
    fn normal_vault() {
        let nfts = nfts();
        let p = nfts[0].as_ref().unwrap();
        near(amount(p, Role::Asset, "WBTC"), 1.40220059, 1e-12);
        near(amount(p, Role::Debt, "USDC"), 35000.850004, 1e-12);
        near(p.health_factor.unwrap(), 1.40220059 * 50165.31705463 * 0.9 / 35000.850004, 1e-9);
        assert_eq!(p.title, "#20594 WBTC / USDC");
        assert!(nfts[1].is_none(), "emptied NFT");
    }
    #[test]
    fn smart_sides_are_split_into_tokens() {
        let nfts = nfts();
        let p = nfts[2].as_ref().unwrap();
        near(amount(p, Role::Asset, "reUSD"), 1535.04, 1e-4);
        near(amount(p, Role::Asset, "USDT"), 1573.24, 1e-4);
        near(amount(p, Role::Debt, "USDT"), 2788.179644, 1e-9);
        // The vault's own oracle agrees with the token split to within the DEX spread.
        near(p.health_factor.unwrap(), (1535.04 * 1.120862 + 1573.24 * 0.9995) * 0.9 / 2786.79, 0.005);
        let p = nfts[3].as_ref().unwrap();
        assert_eq!(p.holdings.iter().map(|h| h.role).collect::<Vec<_>>(), [Role::Asset, Role::Asset, Role::Debt, Role::Debt]);
        assert!(net(p) > 0.0);
    }

    #[test]
    #[ignore = "live"]
    fn live() {
        let s = show(&Fluid, CHAINS, "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(s.warnings, Vec::<String>::new());
        assert!(show(&Fluid, &[1], "0x8f8bf736e4c74bc0bfdecaf9aec49746b089808a").positions.len() == 1);
        assert!(!show(&Fluid, &[1], "0xece9c5246a6bc5424121f885d92ee2cef4aa5cca").positions.is_empty());
        let s = show(&Fluid, &[1], "0x273da948aca9261043fbdb2a857bc255ecc29012");
        assert!(s.claimed.contains(&"1:0x9fb7b4477576fe5b32be4c1843afb1e55f251b33".parse().unwrap()));
    }
}
