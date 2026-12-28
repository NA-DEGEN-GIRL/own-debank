//! Claimable Merkl rewards. Many Aave, Morpho and Euler incentives are paid this way.
use crate::common::{Protocol, clean};
use odb_core::{Address, Ctx, Error, Holding, Kind, Result, Role, Snapshot, Source, TokenRef, U256, abi::units, now};
use serde::Deserialize;

static MERKL: Protocol = Protocol { id: "merkl", name: "Merkl", url: "https://app.merkl.xyz/" };

#[derive(Deserialize)]
struct Group {
    chain: Chain,
    rewards: Vec<Reward>,
}
#[derive(Deserialize)]
struct Chain {
    id: u64,
}
/// Raw integers as text. `pending` is not claimable yet and is left out.
#[derive(Deserialize)]
struct Reward {
    amount: String,
    claimed: String,
    token: Token,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Token {
    chain_id: u64,
    address: Address,
    decimals: u8,
    symbol: String,
    price: Option<f64>,
}

pub struct Merkl;
impl Source for Merkl {
    fn id(&self) -> &str {
        "merkl"
    }
    fn label(&self) -> &str {
        "Merkl 보상"
    }
    fn min_interval(&self) -> u64 {
        300
    }
    fn fetch(&self, ctx: &Ctx, account: Address, _prev: Option<&Snapshot>) -> Result<Snapshot> {
        if ctx.chains.is_empty() {
            return Ok(Snapshot { as_of: now(), ..Snapshot::default() });
        }
        let chains: Vec<String> = ctx.chains.iter().map(u64::to_string).collect();
        let url = format!("https://api.merkl.xyz/v4/users/{account}/rewards?chainId={}", chains.join(","));
        parse(&ctx.http.get(&url, &[])?)
    }
}

fn parse(body: &[u8]) -> Result<Snapshot> {
    let groups: Vec<Group> = serde_json::from_slice(body)?;
    let mut s = Snapshot { as_of: now(), ..Snapshot::default() };
    for g in groups {
        let mut holdings = Vec::new();
        for r in g.rewards {
            let left = uint(&r.amount)?.saturating_sub(uint(&r.claimed)?);
            if left.is_zero() || r.token.decimals > 77 {
                continue;
            }
            let t = TokenRef::new(r.token.chain_id, r.token.address);
            let symbol = clean(&r.token.symbol).unwrap_or_else(|| t.address.short());
            holdings.push(Holding {
                price_usd: r.token.price.filter(|p| p.is_finite() && *p > 0.0),
                ..Holding::token(symbol, Role::Reward, units(left, r.token.decimals), t)
            });
        }
        if !holdings.is_empty() {
            s.positions.push(MERKL.position(format!("merkl:{}", g.chain.id), g.chain.id, Kind::Rewards, "", holdings));
        }
    }
    Ok(s)
}
fn uint(s: &str) -> Result<U256> {
    U256::from_str_radix(s, 10).map_err(|_| Error::decode("정수가 아닌 값"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{VITALIK, all_chains, near, show};

    /// Captured 2026-12-27 for vitalik.eth (proofs removed), plus a partly claimed and a fully claimed row.
    const SAMPLE: &str = r#"[{"chain":{"id":1,"name":"Ethereum"},"rewards":[
      {"distributionChainId":1,"amount":"1930798206241","claimed":"0","pending":"0","token":{"chainId":1,
       "address":"0xb755506531786C8aC63B756BaB1ac387bACB0C04","decimals":18,"symbol":"ZARP","price":0.05610131504342866}},
      {"amount":"5000000","claimed":"2000000","pending":"900","token":{"chainId":1,
       "address":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","decimals":6,"symbol":"USDC","price":0}},
      {"amount":"7","claimed":"7","pending":"0","token":{"chainId":1,
       "address":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48","decimals":6,"symbol":"USDC","price":1}}]},
      {"chain":{"id":10},"rewards":[]}]"#;

    #[test]
    fn claimable_is_amount_minus_claimed() {
        let s = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(s.positions.len(), 1);
        let h = &s.positions[0].holdings;
        assert_eq!(h.len(), 2);
        near(h[0].amount, 1.930798206241e-6, 1e-12);
        assert_eq!((h[1].amount, h[1].price_usd, h[1].role), (3.0, None, Role::Reward));
        assert!(parse(br#"{"error":"x"}"#).is_err());
    }

    #[test]
    #[ignore = "live"]
    fn live() {
        show(&Merkl, &all_chains(), VITALIK);
    }
}
