//! Compound v3 (Comet): a user either supplies or borrows the base asset; collateral earns nothing.
use crate::common::{Part, Reader, Token, by_chain, enabled, need, price8};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, U256, addr,
    abi::{Call, units},
    now,
    rpc::Sub,
};

struct Market {
    chain: u64,
    base: &'static str,
    /// False where the price feeds quote in the base asset (ETH, BTC): those are no USD fallback.
    usd: bool,
    comet: &'static str,
    rewards: &'static str,
}
macro_rules! markets { ($($chain:literal $base:literal $usd:literal $comet:literal $rewards:literal;)+) => {
    static MARKETS: &[Market] = &[$(Market { chain: $chain, base: $base, usd: $usd, comet: $comet, rewards: $rewards }),+];
}}
// Source: compound-finance/comet, deployments/*/*/roots.json.
markets! {
    42161 "USDC.e" true "0xA5EDBDD9646f8dFF606d7448e414884C7d905dCA" "0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae";
    42161 "USDC" true "0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf" "0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae";
    42161 "USDT" true "0xd98Be00b5D27fc98112BdE293e487f8D4cA57d07" "0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae";
    42161 "WETH" false "0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486" "0x88730d254A2f7e6AC8388c3198aFd694bA9f7fae";
    8453 "AERO" true "0x784efeB622244d2348d4F2522f8860B96fbEcE89" "0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1";
    8453 "USDbC" true "0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf" "0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1";
    8453 "USDC" true "0xb125E6687d4313864e53df431d5425969c15Eb2F" "0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1";
    8453 "USDS" true "0x2c776041CCFe903071AF44aa147368a9c8EEA518" "0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1";
    8453 "WETH" false "0x46e6b214b524310239732D51387075E0e70970bf" "0x123964802e6ABabBE1Bc9547D72Ef1B69B00A6b1";
    59144 "USDC" true "0x8D38A3d6B3c3B7d96D6536DA7Eef94A9d7dbC991" "0x2c7118c4C88B9841FCF839074c26Ae8f035f2921";
    59144 "WETH" false "0x60F2058379716A64a7A5d29219397e79bC552194" "0x2c7118c4C88B9841FCF839074c26Ae8f035f2921";
    1 "USDC" true "0xc3d688B66703497DAA19211EEdff47f25384cdc3" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    1 "USDS" true "0x5D409e56D886231aDAf00c8775665AD0f9897b56" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    1 "USDT" true "0x3Afdc9BCA9213A35503b077a6072F3D0d5AB0840" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    1 "WBTC" false "0xe85Dc543813B8c2CFEaAc371517b925a166a9293" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    1 "WETH" false "0xA17581A9E3356d9A858b789D68B4d866e593aE94" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    1 "wstETH" false "0x3D0bb1ccaB520A66e607822fC55BC921738fAFE3" "0x1B0e765F6224C21223AeA2af16c1C46E38885a40";
    5000 "USDe" true "0x606174f62cd968d8e684c645080fa694c1D7786E" "0xCd83CbBFCE149d141A5171C3D6a0F0fCCeE225Ab";
    10 "USDC" true "0x2e44e174f7D53F0212823acC11C01A11d58c5bCB" "0x443EA0340cb75a160F31A440722dec7b5bc3C2E9";
    10 "USDT" true "0x995E394b8B2437aC8Ce61Ee0bC610D617962B214" "0x443EA0340cb75a160F31A440722dec7b5bc3C2E9";
    10 "WETH" false "0xE36A30D249f7761327fd973001A32010b521b6Fd" "0x443EA0340cb75a160F31A440722dec7b5bc3C2E9";
    137 "USDC" true "0xF25212E676D1F7F89Cd72fFEe66158f541246445" "0x45939657d1CA34A8FA39A924B71D28Fe8431e581";
    137 "USDT" true "0xaeB318360f27748Acb200CE616E389A6C9409a07" "0x45939657d1CA34A8FA39A924B71D28Fe8431e581";
    534352 "USDC" true "0xB2f97c1Bd3bf02f5e74d13f02E3e26F93D77CE44" "0x70167D30964cbFDc315ECAe02441Af747bE0c5Ee";
    130 "USDC" true "0x2c7118c4C88B9841FCF839074c26Ae8f035f2921" "0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486";
    130 "WETH" false "0x6C987dDE50dB1dcDd32Cd4175778C2a291978E2a" "0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486";
}
impl Market {
    fn id(&self) -> String {
        format!("compound-v3:{}:{}", self.chain, self.comet.to_ascii_lowercase())
    }
    fn label(&self) -> String {
        format!("Compound {}", self.base)
    }
    fn position(&self, id: String, kind: Kind, holdings: Vec<Holding>, health_factor: Option<f64>) -> Position {
        Position {
            id,
            protocol: "compound-v3".into(),
            protocol_name: "Compound V3".into(),
            chain: Some(self.chain),
            kind,
            title: self.base.into(),
            holdings,
            perps: Vec::new(),
            health_factor,
            note: String::new(),
            url: "https://app.compound.finance/".into(),
            as_of: now(),
        }
    }
}

pub struct CompoundV3;
impl CompoundV3 {
    fn chains() -> Vec<u64> {
        MARKETS.iter().map(|m| m.chain).collect()
    }
}
impl Source for CompoundV3 {
    fn id(&self) -> &str {
        "compound-v3"
    }
    fn label(&self) -> &str {
        "Compound V3"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !enabled(ctx, &Self::chains()).is_empty()
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        by_chain(ctx, prev, "compound-v3", &Self::chains(), |r| read_chain(r, account))
    }
}

type Raw = [Option<Vec<u8>>];

const PER_MARKET: usize = 7;
fn discovery_calls(m: &Market, user: Address) -> [Sub; PER_MARKET] {
    let (comet, rewards) = (addr(m.comet), addr(m.rewards));
    [
        Sub::new(comet, Call::new("balanceOf(address)").address(user)),
        Sub::new(comet, Call::new("borrowBalanceOf(address)").address(user)),
        Sub::new(comet, Call::new("userBasic(address)").address(user)),
        Sub::new(comet, Call::new("numAssets()")),
        Sub::new(comet, Call::new("baseToken()")),
        Sub::new(comet, Call::new("baseTokenPriceFeed()")),
        // Not `view`, but eth_call answers it with interest up to date.
        Sub::new(rewards, Call::new("getRewardOwed(address,address)").address(comet).address(user)),
    ]
}

struct Account {
    market: &'static Market,
    supplied: U256,
    debt: U256,
    /// Number of collateral assets to look at; 0 when the user has none.
    assets: usize,
    base: Address,
    base_feed: Address,
}
fn account(market: &'static Market, d: &Raw) -> Result<Option<Account>> {
    let (supplied, debt) = (need(&d[0])?.uint(0)?, need(&d[1])?.uint(0)?);
    // `assetsIn` holds the first 16 collateral bits, the next field the others.
    let basic = need(&d[2])?;
    let has_collateral = !basic.uint(3)?.is_zero() || !basic.uint(4)?.is_zero();
    if supplied.is_zero() && debt.is_zero() && !has_collateral {
        return Ok(None);
    }
    let assets = if has_collateral { need(&d[3])?.usize(0)? } else { 0 };
    if assets > 255 {
        return Err(Error::decode("담보 자산 수"));
    }
    Ok(Some(Account {
        market, supplied, debt, assets, base: need(&d[4])?.address(0)?, base_feed: need(&d[5])?.address(0)?,
    }))
}

struct Collateral {
    asset: Address,
    feed: Address,
    liquidate_factor: U256,
}
fn collateral(d: &Option<Vec<u8>>) -> Result<Collateral> {
    let d = need(d)?;
    Ok(Collateral { asset: d.address(1)?, feed: d.address(2)?, liquidate_factor: d.uint(5)? })
}

fn read_chain(r: &Reader, user: Address) -> Result<Part> {
    let mut part = Part::default();
    let markets: Vec<&'static Market> = MARKETS.iter().filter(|m| m.chain == r.chain).collect();
    let calls: Vec<Sub> = markets.iter().flat_map(|m| discovery_calls(m, user)).collect();
    let mut accounts = Vec::new();
    let mut owed = Vec::new();
    for (m, d) in markets.into_iter().zip(r.read(&calls)?.as_chunks::<PER_MARKET>().0.iter()) {
        match account(m, d) {
            Ok(a) => accounts.extend(a),
            Err(e) => part.unread(m.id(), &m.label(), &e),
        }
        match need(&d[6]).and_then(|d| Ok((d.address(0)?, d.uint(1)?))) {
            Ok((_, raw)) if raw.is_zero() => {}
            Ok((token, raw)) => owed.push((m, token, raw)),
            Err(e) => part.unread(format!("{}:rewards", m.id()), &format!("{} 보상", m.label()), &e),
        }
    }

    let calls: Vec<Sub> = accounts
        .iter()
        .flat_map(|a| {
            (0..a.assets)
                .map(|i| Sub::new(addr(a.market.comet), Call::new("getAssetInfo(uint8)").uint(U256::from(i))))
        })
        .collect();
    let infos = r.read(&calls)?;
    let mut rest = infos.as_slice();
    let mut detailed = Vec::new();
    for a in accounts {
        let (mine, tail) = rest.split_at(a.assets);
        rest = tail;
        match mine.iter().map(collateral).collect::<Result<Vec<_>>>() {
            Ok(c) => detailed.push((a, c)),
            Err(e) => part.unread(a.market.id(), &a.market.label(), &e),
        }
    }

    let calls: Vec<Sub> = detailed.iter().flat_map(|(a, c)| detail_calls(a, c, user)).collect();
    let results = r.read(&calls)?;
    let mut rest = results.as_slice();
    for (a, c) in &detailed {
        let (mine, tail) = rest.split_at(PER_BASE + c.len() * PER_ASSET);
        rest = tail;
        match market_position(a, c, mine) {
            Ok(p) => {
                part.positions.push(p);
                part.claimed.push(r.token_ref(addr(a.market.comet)));
            }
            Err(e) => part.unread(a.market.id(), &a.market.label(), &e),
        }
    }

    let tokens = r.tokens(owed.iter().map(|x| x.1));
    for (m, token, raw) in owed {
        let id = format!("{}:rewards", m.id());
        match &tokens {
            Ok(t) if t.contains_key(&token) => {
                let row = t[&token].holding(m.chain, Role::Reward, raw, None);
                part.positions.push(m.position(id, Kind::Rewards, vec![row], None));
            }
            _ => part.unread(id, &format!("{} 보상", m.label()), &Error::other("토큰 정보를 읽지 못했습니다")),
        }
    }
    Ok(part)
}

const PER_BASE: usize = 3;
const PER_ASSET: usize = 4;
fn detail_calls(a: &Account, assets: &[Collateral], user: Address) -> Vec<Sub> {
    let comet = addr(a.market.comet);
    let price = |feed| Sub::new(comet, Call::new("getPrice(address)").address(feed));
    let mut calls = Vec::from(Token::calls(a.base));
    calls.push(price(a.base_feed));
    for c in assets {
        calls.extend(Token::calls(c.asset));
        calls.push(price(c.feed));
        calls.push(Sub::new(comet, Call::new("collateralBalanceOf(address,address)").address(user).address(c.asset)));
    }
    calls
}

fn market_position(a: &Account, assets: &[Collateral], d: &Raw) -> Result<Position> {
    let chain = a.market.chain;
    let usd = |p: Option<f64>| p.filter(|_| a.market.usd);
    let base = Token::decode(a.base, &d[..2])?;
    let base_price = price8(&d[2]);
    let mut holdings = Vec::new();
    if !a.supplied.is_zero() {
        holdings.push(base.holding(chain, Role::Asset, a.supplied, usd(base_price)).note("공급"));
    }
    // Liquidation limit in the market's own unit; None as soon as one price is unknown.
    let mut limit = Some(0.0);
    for (c, d) in assets.iter().zip(d[PER_BASE..].as_chunks::<PER_ASSET>().0.iter()) {
        let raw = need(&d[3])?.uint(0)?;
        if raw.is_zero() {
            continue;
        }
        let row = Token::decode(c.asset, &d[..2])?.holding(chain, Role::Asset, raw, usd(price8(&d[2]))).note("담보");
        limit = limit.zip(price8(&d[2])).map(|(l, p)| l + row.amount * p * units(c.liquidate_factor, 18));
        holdings.push(row);
    }
    let mut health = None;
    if !a.debt.is_zero() {
        let row = base.holding(chain, Role::Debt, a.debt, usd(base_price));
        health = limit.zip(base_price).map(|(l, p)| l / (row.amount * p)).filter(|h| h.is_finite());
        holdings.push(row);
    }
    Ok(a.market.position(a.market.id(), Kind::Lending, holdings, health))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{amount, find, near, net, show};

    #[test]
    fn table_parses() {
        for m in MARKETS {
            assert!(!addr(m.comet).is_zero() && !addr(m.rewards).is_zero());
        }
        assert_eq!(MARKETS.len(), 26);
    }

    fn words(w: &[u128]) -> Option<Vec<u8>> {
        Some(w.iter().flat_map(|x| U256::from(*x).to_be_bytes::<32>()).collect())
    }
    fn text(s: &str) -> Option<Vec<u8>> {
        Some(Call(Vec::new()).uint(U256::from(32)).bytes_tail(s.as_bytes()).0)
    }
    fn weth_market() -> &'static Market {
        MARKETS.iter().find(|m| m.chain == 1 && m.base == "WETH").unwrap()
    }

    #[test]
    fn collateral_without_debt_is_found_and_unknown_is_an_error() {
        let zero = words(&[0]);
        let head = |basic| [zero.clone(), zero.clone(), basic, words(&[17]), words(&[1]), words(&[2]), None];
        assert!(account(weth_market(), &head(words(&[0; 5]))).unwrap().is_none());
        // Bit 16 of the asset map is kept in the fifth field.
        assert_eq!(account(weth_market(), &head(words(&[0, 0, 0, 0, 1]))).unwrap().unwrap().assets, 17);
        assert!(account(weth_market(), &head(None)).is_err());
    }

    #[test]
    fn eth_quoted_market_gives_health_but_no_usd_price() {
        let a = Account {
            market: weth_market(), supplied: U256::ZERO, debt: U256::from(2_000_000_000_000_000_000u64), assets: 1,
            base: Address::ZERO, base_feed: Address::ZERO,
        };
        let c = [Collateral {
            asset: addr("0x00000000000000000000000000000000000000aa"), feed: Address::ZERO,
            liquidate_factor: U256::from(900_000_000_000_000_000u64),
        }];
        let d = [
            text("WETH"), words(&[18]), words(&[100_000_000]),
            text("wstETH"), words(&[18]), words(&[125_000_000]), words(&[4_000_000_000_000_000_000]),
        ];
        let p = market_position(&a, &c, &d).unwrap();
        near(p.health_factor.unwrap(), 4.0 * 1.25 * 0.9 / 2.0, 1e-12);
        assert!(p.holdings.iter().all(|h| h.price_usd.is_none()));
        assert_eq!((p.holdings[0].amount, p.holdings[1].role), (4.0, Role::Debt));
    }

    /// Every market must answer: a wrong table row shows up as a warning.
    #[test]
    #[ignore = "live"]
    fn live() {
        let s = show(&CompoundV3, &CompoundV3::chains(), "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(s.warnings, Vec::<String>::new());
        let s = show(&CompoundV3, &[1], "0x9c6787437e76e0cf2e9c0b26cfa0c15b3a7a0663");
        let p = find(&s, "compound-v3:1:0xc3d688b66703497daa19211eedff47f25384cdc3");
        assert!(amount(p, Role::Debt, "USDC") > 0.0 && net(p) > 0.0);
    }
}
