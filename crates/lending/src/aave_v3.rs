//! Aave v3 and forks with the same ABI. One call per market finds every reserve of a user.
use crate::common::{Part, Reader, Token, by_chain, enabled, health18, need, price8};
use odb_core::{
    Address, Ctx, Error, Holding, Kind, Position, Result, Role, Snapshot, Source, U256, addr,
    abi::{Call, Data},
    now,
    rpc::Sub,
};

struct Protocol {
    id: &'static str,
    name: &'static str,
    url: &'static str,
}
static AAVE: Protocol = Protocol { id: "aave-v3", name: "Aave V3", url: "https://app.aave.com/" };
static SPARK: Protocol = Protocol { id: "spark", name: "Spark", url: "https://app.spark.fi/" };
static HYPERLEND: Protocol = Protocol { id: "hyperlend", name: "HyperLend", url: "https://app.hyperlend.finance/" };
static HYPURRFI: Protocol = Protocol { id: "hypurrfi", name: "HypurrFi", url: "https://app.hypurr.fi/" };

struct Market {
    chain: u64,
    protocol: &'static Protocol,
    key: &'static str,
    title: &'static str,
    pool: &'static str,
    provider: &'static str,
    /// UiPoolDataProvider.
    ui: &'static str,
    /// ProtocolDataProvider.
    data: &'static str,
    oracle: &'static str,
    /// IncentivesController; empty when the market has none.
    rewards: &'static str,
}
macro_rules! markets { ($($chain:literal $p:ident $key:literal $title:literal $pool:literal $provider:literal $ui:literal $data:literal $oracle:literal $rewards:literal;)+) => {
    static MARKETS: &[Market] = &[$(Market {
        chain: $chain, protocol: &$p, key: $key, title: $title, pool: $pool, provider: $provider, ui: $ui, data: $data,
        oracle: $oracle, rewards: $rewards,
    }),+];
}}
// Source: bgd-labs/aave-address-book; the rewards column was read from getIncentivesController() of the aTokens.
markets! {
    42161 AAVE "core" "Arbitrum"
        "0x794a61358D6845594F94dc1DB02A252b5b4814aD" "0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb" "0x91E04cf78e53aEBe609e8a7f2003e7EECD743F2B"
        "0x243Aa95cAC2a25651eda86e80bEe66114413c43b" "0xb56c2F0B653B2e0b10C9b928C8580Ac5Df02C7C7" "0x929ec64c34a17401f460460d4b9390518e5b473e";
    43114 AAVE "core" "Avalanche"
        "0x794a61358D6845594F94dc1DB02A252b5b4814aD" "0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb" "0xFBa4Df643205c5400BC3e05a1E67E0dFaEeeb41F"
        "0x243Aa95cAC2a25651eda86e80bEe66114413c43b" "0xEBd36016B3eD09D4693Ed4251c67Bd858c3c7C9C" "0x929ec64c34a17401f460460d4b9390518e5b473e";
    56 AAVE "core" "BNB Chain"
        "0x6807dc923806fE8Fd134338EABCA509979a7e0cB" "0xff75B6da14FfbbfD355Daf7a2731456b3562Ba6D" "0x68100bD5345eA474D93577127C11F39FF8463e93"
        "0xc90Df74A7c16245c5F5C5870327Ceb38Fe5d5328" "0x39bc1bfDa2130d6Bb6DBEfd366939b4c7aa7C697" "0xc206c2764a9dbf27d599613b8f9a63acd1160ab4";
    8453 AAVE "core" "Base"
        "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" "0xe20fCBdBfFC4Dd138cE8b2E6FBb6CB49777ad64D" "0x0C6BC4a12039788be08F87e87Cff87FEDbd1D386"
        "0x0F43731EB8d45A581f4a36DD74F5f358bc90C73A" "0x2Cc0Fc26eD4563A5ce5e8bdcfe1A2878676Ae156" "0xf9cc4f0d883f1a1eb2c253bdb46c254ca51e1f44";
    1 AAVE "core" "Ethereum Core"
        "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2" "0x2f39d218133AFaB8F2B819B1066c7E434Ad94E9e" "0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2"
        "0x0a16f2FCC0D44FaE41cc54e079281D84A363bECD" "0x54586bE62E3c3580375aE3723C145253060Ca0C2" "0x8164cc65827dcfe994ab23944cbc90e0aa80bfcb";
    1 AAVE "etherfi" "Ethereum EtherFi"
        "0x0AA97c284e98396202b6A04024F5E2c65026F3c0" "0xeBa440B438Ad808101d1c451C1C5322c90BEFCdA" "0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2"
        "0x7c8509591f9693D21280d96e149a08A3bf69Cd0c" "0x43b64f28A678944E0655404B0B98E443851cC34F" "0x8164cc65827dcfe994ab23944cbc90e0aa80bfcb";
    1 AAVE "horizon" "Ethereum Horizon"
        "0xAe05Cd22df81871bc7cC2a04BeCfb516bFe332C8" "0x5D39E06b825C1F2B80bf2756a73e28eFAA128ba0" "0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2"
        "0x53519c32f73fE1797d10210c4950fFeBa3b21504" "0x985BcfAB7e0f4EF2606CC5b64FC1A16311880442" "0x1d5d386a90cea8acea9fa75389e97cf5f1ae21d3";
    1 AAVE "prime" "Ethereum Prime"
        "0x4e033931ad43597d96D6bcc25c280717730B58B1" "0xcfBf336fe147D643B9Cb705648500e101504B16d" "0x2dAd8162A989cd99D673dE4425Bb2298Db1E1aA2"
        "0xB85B2bFEbeC4F5f401dbf92ac147A3076391fCD5" "0xE3C061981870C0C7b1f3C4F4bB36B95f1F260BE6" "0x8164cc65827dcfe994ab23944cbc90e0aa80bfcb";
    100 AAVE "core" "Gnosis"
        "0xb50201558B00496A145fE76f7424749556E326D8" "0x36616cf17557639614c1cdDb356b1B83fc0B2132" "0x0C6BC4a12039788be08F87e87Cff87FEDbd1D386"
        "0xF1F5acB596568895393cB5E4D0452D6592A2fA70" "0xeb0a051be10228213BAEb449db63719d6742F7c4" "0xad4f91d26254b6b0c6346b390dda2991fde2f20d";
    57073 AAVE "core" "Ink (Tydro)"
        "0x2816cf15F6d2A220E789aA011D5EE4eB6c47FEbA" "0x4172E6aAEC070ACB31aaCE343A58c93E4C70f44D" "0x2E549104c516b8657A7D888494DfbAbD7C70b464"
        "0x96086C25d13943C80Ff9a19791a40Df6aFC08328" "0x4758213271BFdC72224A7a8742dC865fC97756e1" "0xd93e3ae8f69d04d484d1652ca569d4b0522414df";
    59144 AAVE "core" "Linea"
        "0xc47b8C00b0f69a36fa203Ffeac0334874574a8Ac" "0x89502c3731F69DDC95B65753708A07F8Cd0373F4" "0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763"
        "0x47cd4b507B81cB831669c71c7077f4daF6762FF4" "0xCFDAdA7DCd2e785cF706BaDBC2B8Af5084d595e9" "0xc67bb8f2314fa0df50cba314c6509a7bdad500c0";
    5000 AAVE "core" "Mantle"
        "0x458F293454fE0d67EC0655f3672301301DD51422" "0xba50Cd2A20f6DA35D788639E581bca8d0B5d4D5f" "0xc851e6147dcE6A469CC33BE3121b6B2D4CaD2763"
        "0x487c5c669D9eee6057C44973207101276cf73b68" "0x47a063CfDa980532267970d478EC340C0F80E8df" "0x682482a584ee20fefc01f4575c45c5d84de6f619";
    4326 AAVE "core" "MegaETH"
        "0x7e324AbC5De01d112AfC03a584966ff199741C28" "0x46Dcd5F4600319b02649Fd76B55aA6c1035CA478" "0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034"
        "0x9588b453A4EE24a420830CB3302195cA7aA3b403" "0x421117D7319E96d831972b3F7e970bbfe29C4F21" "0x3691ff69e22c1353df9f8b2c0b1b16aa5feec389";
    143 AAVE "core" "Monad"
        "0x69a5F9AD4f96ebf0a0C792dD42a01cC5C0102fef" "0x34793Fb9935F7bB5E5aE920fb963F39063E7A615" "0xa7D38785be3422c25677A8aa4a44D3a0853A3a17"
        "0xB65A68B98274ef7D9a60E0C0747dD1BEc3D32fad" "0x0c02b2c2038066C10Eab8fe1D5Cdb73d5a78A1Bf" "0x6f275486dc3ef07691b846e500556774b2d98f59";
    10 AAVE "core" "Optimism"
        "0x794a61358D6845594F94dc1DB02A252b5b4814aD" "0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb" "0x68100bD5345eA474D93577127C11F39FF8463e93"
        "0x243Aa95cAC2a25651eda86e80bEe66114413c43b" "0xD81eb3728a631871a7eBBaD631b5f424909f0c77" "0x929ec64c34a17401f460460d4b9390518e5b473e";
    9745 AAVE "core" "Plasma"
        "0x925a2A7214Ed92428B5b1B090F80b25700095e12" "0x061D8e131F26512348ee5FA42e2DF1bA9d6505E9" "0x2E549104c516b8657A7D888494DfbAbD7C70b464"
        "0xf2D6E38B407e31E7E7e4a16E6769728b76c7419F" "0x33E0b3fc976DC9C516926BA48CfC0A9E10a2aAA5" "0x3a57eaa3ca3794d66977326af7991eb3f6dd5a5a";
    137 AAVE "core" "Polygon"
        "0x794a61358D6845594F94dc1DB02A252b5b4814aD" "0xa97684ead0e402dC232d5A977953DF7ECBaB3CDb" "0x66E1aBdb06e7363a618D65a910c540dfED23754f"
        "0x243Aa95cAC2a25651eda86e80bEe66114413c43b" "0xb023e699F5a33916Ea823A16485e259257cA8Bd1" "0x929ec64c34a17401f460460d4b9390518e5b473e";
    534352 AAVE "core" "Scroll"
        "0x11fCfe756c05AD438e312a7fd934381537D3cFfe" "0x69850D0B276776781C063771b161bd8894BCdD04" "0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034"
        "0xBEa2B648f05887eCbF1d115da8b7E4A317975A51" "0x04421D8C506E2fA2371a08EfAaBf791F624054F3" "0xa3f3100c4f1d0624db9db97b40c13885ce297799";
    146 AAVE "core" "Sonic"
        "0x5362dBb1e601abF3a4c14c22ffEdA64042E5eAA3" "0x5C2e738F6E27bCE0F7558051Bf90605dD6176900" "0xE28E2c8d240dd5eBd0adcab86fbD79df7a052034"
        "0xc0a344397cfa89dF1e1d3e4fb330834D789cF2CD" "0xD63f7658C66B2934Bd234D79D06aEF5290734B30" "0x24bd6e9ca54f1737467def82dca9702925b3aa59";
    1 SPARK "spark" "Ethereum"
        "0xC13e21B648A5Ee794902342038FF3aDAB66BE987" "0x02C3eA4e34C0cBd694D2adFa2c690EECbC1793eE" "0x56b7A1012765C285afAC8b8F25C69Bf10ccfE978"
        "0xFc21d6d146E6086B8359705C8b28512a983db0cb" "0x8105f69D9C41644c6A0803fDA7D03Aa70996cFD9" "0x4370d3b6c9588e02ce9d22e684387859c7ff5b34";
    100 SPARK "spark" "Gnosis"
        "0x2Dae5307c5E3FD1CF5A72Cb6F698f915860607e0" "0xA98DaCB3fC964A6A0d2ce3B77294241585EAbA6d" "0xF028c2F4b19898718fD0F77b9b881CbfdAa5e8Bb"
        "0x2a002054A06546bB5a264D57A81347e23Af91D18" "0x8105f69D9C41644c6A0803fDA7D03Aa70996cFD9" "0x98e6bcba7d5dafbfa4a92daf08d3d7512820c30c";
    999 HYPERLEND "hyperlend" "Core"
        "0x00A89d7a5A02160f20150EbEA7a2b5E4879A1A8b" "0x72c98246a98bFe64022a3190e7710E157497170C" "0x3Bb92CF81E38484183cc96a4Fb8fBd2d73535807"
        "0x4f4d4ca1e0a8a21fe0b460613bebe917f2eb4326" "0xC9Fb4fbE842d57EAc1dF3e641a281827493A630e" "0x2af0d6754a58723c50b5e73e45d964bfdd99fe2f";
    999 HYPURRFI "hypurrfi" "Pooled"
        "0xceCcE0EB9DD2Ef7996e01e25DD70e461F918A14b" "0xA73ff12D177D8F1Ec938c3ba0e87D33524dD5594" "0x7b883191011AEAe40581d3Fa1B112413808C9c00"
        "0x895C799a5bbdCb63B80bEE5BD94E7b9138D977d6" "0x9BE2ac1ff80950DCeb816842834930887249d9A8" "";
}

pub struct AaveV3;
impl AaveV3 {
    fn chains() -> Vec<u64> {
        MARKETS.iter().map(|m| m.chain).collect()
    }
}
impl Source for AaveV3 {
    fn id(&self) -> &str {
        "aave-v3"
    }
    fn label(&self) -> &str {
        "Aave V3 · Spark · HyperLend"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !enabled(ctx, &Self::chains()).is_empty()
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        by_chain(ctx, prev, "aave-v3", &Self::chains(), |r| read_chain(r, account))
    }
}

struct Reserve {
    asset: Address,
    scaled_supply: U256,
    collateral: bool,
    scaled_debt: U256,
}

fn read_chain(r: &Reader, user: Address) -> Result<Part> {
    let markets: Vec<&Market> = MARKETS.iter().filter(|m| m.chain == r.chain).collect();
    let discovery: Vec<Sub> = markets
        .iter()
        .map(|m| {
            let call = Call::new("getUserReservesData(address,address)").address(addr(m.provider)).address(user);
            Sub::new(addr(m.ui), call)
        })
        .collect();
    let mut part = Part::default();
    let mut active = Vec::new();
    for (m, d) in markets.into_iter().zip(r.read(&discovery)?) {
        match need(&d).and_then(user_reserves) {
            Ok(v) if v.is_empty() => {}
            Ok(v) => active.push((m, v)),
            Err(e) => part.unread(m.id(), &m.label(), &e),
        }
    }
    let calls: Vec<Sub> = active.iter().flat_map(|(m, v)| detail_calls(m, v, user)).collect();
    let results = r.read(&calls)?;
    let mut rest = results.as_slice();
    let mut rewards = Vec::new();
    for (m, reserves) in &active {
        let (mine, tail) = rest.split_at(1 + reserves.len() * PER_RESERVE);
        rest = tail;
        match market_position(m, reserves, mine) {
            Ok((p, receipts)) => {
                part.positions.push(p);
                part.claimed.extend(receipts.iter().map(|a| r.token_ref(*a)));
                if !m.rewards.is_empty() {
                    rewards.push((*m, receipts));
                }
            }
            Err(e) => part.unread(m.id(), &m.label(), &e),
        }
    }
    read_rewards(r, user, &rewards, &mut part);
    Ok(part)
}

impl Market {
    fn id(&self) -> String {
        format!("aave-v3:{}:{}", self.chain, self.key)
    }
    fn label(&self) -> String {
        format!("{} {}", self.protocol.name, self.title)
    }
    fn position(&self, id: String, kind: Kind, holdings: Vec<Holding>, health_factor: Option<f64>) -> Position {
        Position {
            id,
            protocol: self.protocol.id.into(),
            protocol_name: self.protocol.name.into(),
            chain: Some(self.chain),
            kind,
            title: self.title.into(),
            holdings,
            perps: Vec::new(),
            health_factor,
            note: String::new(),
            url: self.protocol.url.into(),
            as_of: now(),
        }
    }
}

/// Non-empty rows of `((address asset, uint256 scaledSupply, bool collateral, uint256 scaledDebt)[], uint8)`.
/// Older deployments (Spark Gnosis, HypurrFi) have 7 fields: stable rate, scaled debt, stable debt, stable update time
/// follow the collateral flag.
fn user_reserves(d: Data) -> Result<Vec<Reserve>> {
    let t = d.tail(d.usize(0)?)?;
    let n = t.usize(0)?;
    if n == 0 {
        return Ok(Vec::new());
    }
    // Any other layout must fail here instead of giving wrong numbers.
    let width = match (t.words() - 1) / n {
        w @ (4 | 7) if (t.words() - 1) % n == 0 => w,
        _ => return Err(Error::decode("예상과 다른 예치 목록 형식")),
    };
    let mut out = Vec::new();
    for i in (0..n).map(|i| 1 + i * width) {
        let r = Reserve {
            asset: t.address(i)?,
            scaled_supply: t.uint(i + 1)?,
            collateral: t.bool(i + 2)?,
            scaled_debt: t.uint(i + if width == 7 { 4 } else { 3 })?,
        };
        if !r.scaled_supply.is_zero() || !r.scaled_debt.is_zero() {
            out.push(r);
        }
    }
    Ok(out)
}

const PER_RESERVE: usize = 6;
fn detail_calls(m: &Market, reserves: &[Reserve], user: Address) -> Vec<Sub> {
    let (pool, oracle, data) = (addr(m.pool), addr(m.oracle), addr(m.data));
    let mut calls = vec![Sub::new(pool, Call::new("getUserAccountData(address)").address(user))];
    for a in reserves.iter().map(|r| r.asset) {
        let [symbol, decimals] = Token::calls(a);
        calls.extend([
            symbol,
            decimals,
            Sub::new(pool, Call::new("getReserveNormalizedIncome(address)").address(a)),
            Sub::new(pool, Call::new("getReserveNormalizedVariableDebt(address)").address(a)),
            Sub::new(data, Call::new("getReserveTokensAddresses(address)").address(a)),
            Sub::new(oracle, Call::new("getAssetPrice(address)").address(a)),
        ]);
    }
    calls
}

/// The position and its receipt tokens (aToken and debt token of each used reserve).
fn market_position(m: &Market, reserves: &[Reserve], r: &[Option<Vec<u8>>]) -> Result<(Position, Vec<Address>)> {
    let health = health18(need(&r[0])?.uint(5)?);
    let mut holdings = Vec::new();
    let mut receipts = Vec::new();
    for (v, r) in reserves.iter().zip(r[1..].as_chunks::<PER_RESERVE>().0.iter()) {
        let token = Token::decode(v.asset, &r[..2])?;
        let receipt = need(&r[4])?;
        let price = price8(&r[5]);
        if !v.scaled_supply.is_zero() {
            let raw = ray_mul(v.scaled_supply, need(&r[2])?.uint(0)?)?;
            let note = if v.collateral { "담보" } else { "공급" };
            holdings.push(token.holding(m.chain, Role::Asset, raw, price).note(note));
            receipts.push(receipt.address(0)?);
        }
        if !v.scaled_debt.is_zero() {
            let raw = ray_mul(v.scaled_debt, need(&r[3])?.uint(0)?)?;
            holdings.push(token.holding(m.chain, Role::Debt, raw, price));
            receipts.push(receipt.address(2)?);
        }
    }
    Ok((m.position(m.id(), Kind::Lending, holdings, health), receipts))
}

/// `scaled * index / 1e27`
fn ray_mul(scaled: U256, index: U256) -> Result<U256> {
    let product = scaled.checked_mul(index).ok_or_else(|| Error::decode("금액 범위"))?;
    Ok(product / U256::from(10u64.pow(9)) / U256::from(10u64.pow(18)))
}

/// Unclaimed incentives, as a section of their own so that they can fail alone.
fn read_rewards(r: &Reader, user: Address, markets: &[(&Market, Vec<Address>)], part: &mut Part) {
    let calls: Vec<Sub> = markets
        .iter()
        .map(|(m, receipts)| {
            let mut call = Call::new("getAllUserRewards(address[],address)").uint(U256::from(64)).address(user);
            call = call.uint(U256::from(receipts.len()));
            Sub::new(addr(m.rewards), receipts.iter().fold(call, |c, a| c.address(*a)))
        })
        .collect();
    let mut read = || -> Result<()> {
        let mut owed = Vec::new();
        for ((m, _), d) in markets.iter().zip(r.read(&calls)?) {
            match need(&d).and_then(user_rewards) {
                Ok(v) if v.is_empty() => {}
                Ok(v) => owed.push((*m, v)),
                Err(e) => part.unread(format!("{}:rewards", m.id()), &format!("{} 보상", m.label()), &e),
            }
        }
        let tokens = r.tokens(owed.iter().flat_map(|(_, v)| v.iter().map(|x| x.0)))?;
        for (m, v) in owed {
            let id = format!("{}:rewards", m.id());
            let rows: Option<Vec<Holding>> =
                v.iter().map(|(a, raw)| Some(tokens.get(a)?.holding(m.chain, Role::Reward, *raw, None))).collect();
            match rows {
                Some(rows) => part.positions.push(m.position(id, Kind::Rewards, rows, None)),
                None => part.unread(id, &format!("{} 보상", m.label()), &Error::other("토큰 정보를 읽지 못했습니다")),
            }
        }
        Ok(())
    };
    if let Err(e) = read() {
        for (m, _) in markets {
            part.unread(format!("{}:rewards", m.id()), &format!("{} 보상", m.label()), &e);
        }
    }
}
/// Non-zero entries of `(address[] rewards, uint256[] amounts)`.
fn user_rewards(d: Data) -> Result<Vec<(Address, U256)>> {
    let (tokens, amounts) = (d.tail(d.usize(0)?)?, d.tail(d.usize(1)?)?);
    let mut out = Vec::new();
    for i in 1..=tokens.usize(0)?.min(tokens.words()) {
        let raw = amounts.uint(i)?;
        if !raw.is_zero() {
            out.push((tokens.address(i)?, raw));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{amount, find, near, net, show};
    use odb_core::abi::units;

    #[test]
    fn table_parses_and_ids_are_unique() {
        let mut ids: Vec<String> = MARKETS.iter().map(Market::id).collect();
        for m in MARKETS {
            assert!([m.pool, m.provider, m.ui, m.data, m.oracle].iter().all(|a| !addr(a).is_zero()));
            assert!(m.rewards.is_empty() || !addr(m.rewards).is_zero());
            assert!(odb_core::chains::chain(m.chain).is_some());
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), MARKETS.len());
    }

    /// Real values of 0x08bf75d1... at Ethereum block 26723141.
    #[test]
    fn supplied_amount_from_scaled_balance() {
        let v = ray_mul(
            U256::from(7672593249399643740300u128),
            U256::from(1001469667787117987537728761u128),
        ).unwrap();
        assert_eq!(v, U256::from(7683869412541945324179u128));
        near(units(v, 18) * units(U256::from(199659551670u64), 8), 15_341_579.22, 1e-8);
        assert!(ray_mul(U256::MAX, U256::MAX).is_err());
    }

    fn words(w: &[u64]) -> Vec<u8> {
        w.iter().flat_map(|x| U256::from(*x).to_be_bytes::<32>()).collect()
    }
    #[test]
    fn reserve_rows() {
        let ok = words(&[64, 1, 2, 0xaa, 0, 0, 0, 0xbb, 5, 1, 7]);
        let r = user_reserves(Data(&ok)).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].scaled_supply, r[0].collateral, r[0].scaled_debt), (U256::from(5), true, U256::from(7)));
        let old = words(&[64, 1, 1, 0xbb, 5, 1, 99, 7, 0, 0]);
        assert_eq!(user_reserves(Data(&old)).unwrap()[0].scaled_debt, U256::from(7));
        assert!(user_reserves(Data(&words(&[64, 1, 2, 0xaa, 0, 0, 0, 0xbb, 5, 1, 7, 0, 0]))).is_err());
        assert!(user_reserves(Data(&ok[..200])).is_err());
    }
    #[test]
    fn reward_rows() {
        let d = words(&[64, 160, 2, 0xaa, 0xbb, 2, 0, 9]);
        let r = user_rewards(Data(&d)).unwrap();
        assert_eq!(r, [(addr("0x00000000000000000000000000000000000000bb"), U256::from(9))]);
    }

    /// Every market must answer: a wrong table row shows up as a warning.
    #[test]
    #[ignore = "live"]
    fn live_default_wallet_all_chains() {
        let s = show(&AaveV3, &AaveV3::chains(), "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(s.warnings, Vec::<String>::new());
    }
    #[test]
    #[ignore = "live"]
    fn live_borrowers() {
        let s = show(&AaveV3, &[1], "0x08bf75d17046412ae08c95b6106993f714487872");
        let p = find(&s, "aave-v3:1:core");
        assert!(amount(p, Role::Asset, "wstETH") > 0.0 && net(p) > 0.0);
        assert_eq!(s.claimed.len(), p.holdings.len());
        let s = show(&AaveV3, &[999], "0xc1bcf818d1f3e9059f75a992d6eec1128e4c0ec1");
        assert_eq!(find(&s, "aave-v3:999:hyperlend").protocol, "hyperlend");
        let s = show(&AaveV3, &[1], "0xb8a451107a9f87fde481d4d686247d6e43ed715e");
        assert_eq!(find(&s, "aave-v3:1:spark").protocol, "spark");
        show(&AaveV3, &[8453], "0x11cf152ec6b01de4d068efceff683002aaac4de3");
    }
    /// Fee treasuries hold aTokens: the old 7-field layout, and unclaimed incentives.
    #[test]
    #[ignore = "live"]
    fn live_treasuries() {
        let s = show(&AaveV3, &[100], "0xb9e6dbfa4de19cced908bcbfe1d015190678ab5f");
        assert_eq!(find(&s, "aave-v3:100:spark").holdings.len(), 9);
        let s = show(&AaveV3, &[999], "0xdc6e5b7aa6fcbdecc1fda2b1e337ed8569730288");
        assert!(!find(&s, "aave-v3:999:hypurrfi").holdings.is_empty());
        for (chain, treasury) in [
            (1, "0x464c71f6c2f760dda6093dcb91c24c39e5d6e18c"),
            (42161, "0x053d55f9b5af8694c503eb288a1b7e552f590710"),
            (10, "0xb2289e329d2f85f1ed31adbb30ea345278f21bcf"),
        ] {
            show(&AaveV3, &[chain], treasury);
        }
    }
}
