//! Aave v4: positions live in spokes, by reserve id, and have no receipt tokens, so there is nothing to claim.
//! The ERC-4626 shares of the separate "tokenization spokes" are not read here.
use crate::common::{Part, Reader, Token, by_chain, enabled, health18, holding, need, price8, small};
use odb_core::{
    Address, Ctx, Error, Kind, Position, Result, Role, Snapshot, Source, U256, addr,
    abi::{Call, units},
    now,
    rpc::Sub,
};

struct Spoke {
    chain: u64,
    title: &'static str,
    address: &'static str,
}
macro_rules! spokes { ($($chain:literal $title:literal $address:literal;)+) => {
    static SPOKES: &[Spoke] = &[$(Spoke { chain: $chain, title: $title, address: $address }),+];
}}
// Source: bgd-labs/aave-address-book, AaveV4*.
spokes! {
    1 "Main" "0x94e7A5dCbE816e498b89aB752661904E2F56c485";
    1 "Bluechip" "0x973a023A77420ba610f06b3858aD991Df6d85A08";
    1 "Ethena Correlated" "0x58131E79531caB1d52301228d1f7b842F26B9649";
    1 "Ethena Ecosystem" "0xba1B3D55D249692b669A164024A838309B7508AF";
    1 "Forex" "0xD8B93635b8C6d0fF98CbE90b5988E3F2d1Cd9da1";
    1 "Gold" "0x65407b940966954b23dfA3caA5C0702bB42984DC";
    1 "Lombard BTC" "0x7EC68b5695e803e98a21a9A05d744F28b0a7753D";
    1 "PAXG Gold" "0xAD75cE6354f87F3135cE10621d385d8D1e2562C2";
    1 "USDG Pendle" "0x956d8e0A89cfa3744428C4641b5a53B56167a7f9";
    1 "ether.fi" "0xbF10BDfE177dE0336aFD7fcCF80A904E15386219";
    1 "Kelp" "0x3131FE68C4722e726fe6B2819ED68e514395B9a4";
    1 "Lido" "0xe1900480ac69f0B296841Cd01cC37546d92F35Cd";
    1 "PAXG Paxos" "0x115aF1C2db26cD8ECa3f29055E4E424AF4edF616";
    1 "USDG Maple" "0x774b9655413c34809c1f1b16b654465A89EBE989";
    1 "Sentora 1" "0x9EbF0C19BF7dFE859820Cc09E846114b53814e52";
    1 "Sentora 2" "0xbb97b61Ad6747D337E5805F2d159d275BB1f0828";
    1 "Sentora 3" "0xA37e7cdC557f3C7f745FB3F337b6439979662c46";
    8453 "MAG7" "0x17905Db0e4A3514467539956c084180616AE7B8D";
    43114 "Main" "0x435272CefF93a1E657E8ABfdf0A13e95900A3a56";
    43114 "Forex" "0x6a37776B5E026dBdF043b4F933c323C84DD1B514";
    43114 "AVAX Correlated" "0x3b517594277c67307CF2d7CBE6FE1D4399B68c41";
    43114 "Ethena" "0xaf22446124e566e54845f65b722E4dCbf12b650A";
    10 "ether.fi Cash" "0xdffcC3536D932eb51Df51a7F5FA407c4270d5308";
}
impl Spoke {
    fn id(&self) -> String {
        format!("aave-v4:{}:{}", self.chain, self.address.to_ascii_lowercase())
    }
    fn label(&self) -> String {
        format!("Aave V4 {}", self.title)
    }
}

pub struct AaveV4;
impl AaveV4 {
    fn chains() -> Vec<u64> {
        SPOKES.iter().map(|s| s.chain).collect()
    }
}
impl Source for AaveV4 {
    fn id(&self) -> &str {
        "aave-v4"
    }
    fn label(&self) -> &str {
        "Aave V4"
    }
    fn enabled(&self, ctx: &Ctx) -> bool {
        !enabled(ctx, &Self::chains()).is_empty()
    }
    fn min_interval(&self) -> u64 {
        60
    }
    fn fetch(&self, ctx: &Ctx, account: Address, prev: Option<&Snapshot>) -> Result<Snapshot> {
        by_chain(ctx, prev, "aave-v4", &Self::chains(), |r| read_chain(r, account))
    }
}

/// One used reserve; amounts are in underlying units.
struct Used {
    id: usize,
    supplied: U256,
    debt: U256,
}
struct Active {
    spoke: &'static Spoke,
    oracle: Address,
    used: Vec<Used>,
}
type Raw = [Option<Vec<u8>>];

fn read_chain(r: &Reader, user: Address) -> Result<Part> {
    let mut part = Part::default();
    let spokes: Vec<&'static Spoke> = SPOKES.iter().filter(|s| s.chain == r.chain).collect();
    let heads: Vec<Sub> = spokes
        .iter()
        .flat_map(|s| ["getReserveCount()", "ORACLE()"].map(|f| Sub::new(addr(s.address), Call::new(f))))
        .collect();
    let mut listed = Vec::new();
    for (s, d) in spokes.into_iter().zip(r.read(&heads)?.as_chunks::<2>().0.iter()) {
        match head(d) {
            Ok((count, oracle)) => listed.push((s, count, oracle)),
            Err(e) => part.unread(s.id(), &s.label(), &e),
        }
    }

    let calls: Vec<Sub> = listed
        .iter()
        .flat_map(|(s, count, _)| (0..*count).flat_map(|id| amount_calls(s, id, user)))
        .collect();
    let results = r.read(&calls)?;
    let mut rest = results.as_slice();
    let mut active = Vec::new();
    for (spoke, count, oracle) in listed {
        let (mine, tail) = rest.split_at(count * 2);
        rest = tail;
        match used_reserves(mine) {
            Ok(used) if used.is_empty() => {}
            Ok(used) => active.push(Active { spoke, oracle, used }),
            Err(e) => part.unread(spoke.id(), &spoke.label(), &e),
        }
    }

    let calls: Vec<Sub> = active.iter().flat_map(|a| detail_calls(a, user)).collect();
    let results = r.read(&calls)?;
    let underlying = |d: &Option<Vec<u8>>| need(d).and_then(|d| d.address(0));
    let mut parts = Vec::new();
    let mut rest = results.as_slice();
    for a in active {
        let (mine, tail) = rest.split_at(1 + a.used.len() * PER_RESERVE);
        rest = tail;
        parts.push((a, mine));
    }
    let tokens = r.tokens(
        parts.iter().flat_map(|(_, d)| d[1..].as_chunks::<PER_RESERVE>().0.iter()).filter_map(|d| underlying(&d[0]).ok()),
    )?;
    for (a, d) in parts {
        let symbol = |t: &Address| tokens.get(t).map(|t: &Token| t.symbol.clone()).unwrap_or_else(|| t.short());
        match spoke_position(&a, d, symbol) {
            Ok(p) => part.positions.push(p),
            Err(e) => part.unread(a.spoke.id(), &a.spoke.label(), &e),
        }
    }
    Ok(part)
}

fn head(d: &Raw) -> Result<(usize, Address)> {
    let count = need(&d[0])?.usize(0)?;
    if count > 1000 {
        return Err(Error::decode("예치 자산 수"));
    }
    Ok((count, need(&d[1])?.address(0)?))
}
fn amount_calls(s: &Spoke, id: usize, user: Address) -> [Sub; 2] {
    ["getUserSuppliedAssets(uint256,address)", "getUserTotalDebt(uint256,address)"]
        .map(|f| Sub::new(addr(s.address), Call::new(f).uint(U256::from(id)).address(user)))
}
fn used_reserves(d: &Raw) -> Result<Vec<Used>> {
    let mut out = Vec::new();
    for (id, d) in d.as_chunks::<2>().0.iter().enumerate() {
        let (supplied, debt) = (need(&d[0])?.uint(0)?, need(&d[1])?.uint(0)?);
        if !supplied.is_zero() || !debt.is_zero() {
            out.push(Used { id, supplied, debt });
        }
    }
    Ok(out)
}

const PER_RESERVE: usize = 3;
fn detail_calls(a: &Active, user: Address) -> Vec<Sub> {
    let spoke = addr(a.spoke.address);
    let mut calls = vec![Sub::new(spoke, Call::new("getUserAccountData(address)").address(user))];
    for id in a.used.iter().map(|u| U256::from(u.id)) {
        calls.extend([
            Sub::new(spoke, Call::new("getReserve(uint256)").uint(id)),
            Sub::new(spoke, Call::new("getUserReserveStatus(uint256,address)").uint(id).address(user)),
            Sub::new(a.oracle, Call::new("getReservePrice(uint256)").uint(id)),
        ]);
    }
    calls
}

fn spoke_position(a: &Active, d: &Raw, symbol: impl Fn(&Address) -> String) -> Result<Position> {
    let health_factor = health18(need(&d[0])?.uint(2)?);
    let mut holdings = Vec::new();
    for (u, d) in a.used.iter().zip(d[1..].as_chunks::<PER_RESERVE>().0.iter()) {
        let reserve = need(&d[0])?;
        let token = odb_core::TokenRef::new(a.spoke.chain, reserve.address(0)?);
        let decimals = small(reserve.uint(3)?)?;
        let price = price8(&d[2]);
        let row = |role, raw| holding(&symbol(&token.address), role, units(raw, decimals), token, price);
        if !u.supplied.is_zero() {
            let note = if need(&d[1])?.bool(0)? { "담보" } else { "공급" };
            holdings.push(row(Role::Asset, u.supplied).note(note));
        }
        if !u.debt.is_zero() {
            holdings.push(row(Role::Debt, u.debt));
        }
    }
    Ok(Position {
        id: a.spoke.id(),
        protocol: "aave-v4".into(),
        protocol_name: "Aave V4".into(),
        chain: Some(a.spoke.chain),
        kind: Kind::Lending,
        title: a.spoke.title.into(),
        holdings,
        perps: Vec::new(),
        health_factor,
        note: String::new(),
        url: "https://app.aave.com/".into(),
        as_of: now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{find, near, net, show};

    fn word(v: U256) -> Option<Vec<u8>> {
        Some(v.to_be_bytes::<32>().to_vec())
    }
    fn words(w: &[U256]) -> Option<Vec<u8>> {
        Some(w.iter().flat_map(|x| x.to_be_bytes::<32>()).collect())
    }
    /// Real values of 0xa3a7ff7b... on the Main spoke at block 26723157.
    #[test]
    fn main_spoke_fixture() {
        let n = U256::from;
        let weth = U256::from_str_radix("c02aaa39b223fe8d0a0e5c4f27ead9083c756cc2", 16).unwrap();
        let usdc = U256::from_str_radix("a0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", 16).unwrap();
        let used = used_reserves(&[
            word(n(315002446133732730u64)), word(n(0)), word(n(0)), word(n(0)), word(n(0)), word(n(250006304)),
        ]).unwrap();
        assert_eq!(used.iter().map(|u| u.id).collect::<Vec<_>>(), [0, 2]);
        let a = Active { spoke: &SPOKES[0], oracle: Address::ZERO, used };
        let p = spoke_position(&a, &[
            words(&[n(0), n(0), n(1686700000000000000u64)]),
            words(&[weth, n(0), n(0), n(18)]), words(&[n(1), n(0)]), word(n(159328952500u64)),
            words(&[usdc, n(0), n(0), n(6)]), words(&[n(0), n(1)]), word(n(99976036)),
        ], |a| a.short()).unwrap();
        near(p.holdings[0].amount * p.holdings[0].price_usd.unwrap(), 501.89, 1e-4);
        near(p.holdings[1].amount, 250.006304, 1e-12);
        assert_eq!((p.holdings[0].role, p.holdings[1].role), (Role::Asset, Role::Debt));
        near(p.health_factor.unwrap(), 1.6867, 1e-9);
    }
    #[test]
    fn unread_amount_is_not_zero() {
        assert!(used_reserves(&[word(U256::ZERO), None]).is_err());
    }

    #[test]
    #[ignore = "live"]
    fn live() {
        let s = show(&AaveV4, &AaveV4::chains(), "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(s.warnings, Vec::<String>::new());
        let s = show(&AaveV4, &[1], "0xa3a7ff7b3833977b7a59e3c5d604b6a418d706fd");
        assert!(net(find(&s, &SPOKES[0].id())) > 0.0);
        show(&AaveV4, &[1], "0x07cb1f8ffc981353ff94021233f926e97fbff6c6");
    }
}
