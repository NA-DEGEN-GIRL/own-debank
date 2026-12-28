use crate::{Hyperliquid, account::*, api::*, market::*, owner, reward_position};
use odb_core::{Address, Ctx, Error, Holding, Kind, Position, Role, Snapshot, Source, addr, cache::Cache, http::Http, rpc::RpcPool};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Write as _,
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    user: Address,
    user_abstraction: String,
    spot_clearinghouse_state: SpotState,
    clearinghouse_state: HashMap<String, PerpState>,
    user_vault_equities: Vec<VaultEquity>,
    delegator_summary: Staking,
    borrow_lend_user_state: Lending,
    spot_asset_ctxs: HashMap<String, Value>,
    expected: Expected,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    computed_total: f64,
    portfolio_total: String,
}

const ACCOUNTS: [&str; 11] = [
    "account_default_pending_unstake",
    "account_portfolio_margin_borrowing",
    "account_portfolio_margin_supplied",
    "account_standard_all_buckets",
    "account_standard_outcomes",
    "account_unified_collateralized_borrow",
    "account_unified_multi_stable",
    "account_unified_outcomes",
    "account_unified_perps_isolated",
    "account_unified_vault_staking",
    "account_unified_with_supply",
];

fn fixture<T: DeserializeOwned>(name: &str) -> T {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/hyperliquid/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn marks(by_coin: &HashMap<String, Value>) -> Marks {
    let ctxs = by_coin.iter().map(|(coin, c)| AssetCtx {
        coin: coin.clone(),
        mark_px: serde_json::from_value(c["markPx"].clone()).unwrap(),
        day_ntl_vlm: None,
    });
    Marks::new(fixture("spotMeta"), ctxs.collect())
}
fn all_dexes() -> Vec<Dex> {
    let names: Vec<Value> = fixture("perpDexs");
    let metas: Vec<Value> = fixture("allPerpMetas");
    let dex = |(n, m): (Value, Value)| Dex {
        name: n["name"].as_str().unwrap_or("").into(),
        collateral: m["collateralToken"].as_u64().unwrap() as u32,
    };
    names.into_iter().zip(metas).map(dex).collect()
}
fn empty_perps() -> PerpState {
    PerpState { margin_summary: MarginSummary { account_value: Num(0.0) }, asset_positions: Vec::new() }
}
fn outcomes_with(fallbacks: &[u32]) -> Outcomes {
    let outcome = |id: &u32| {
        (*id, Outcome { name: String::new(), question: String::new(), sides: Vec::new(), fallback: true })
    };
    Outcomes(fallbacks.iter().map(outcome).collect())
}

/// Same sum as the engine's.
fn total(positions: &[Position]) -> f64 {
    positions.iter().flat_map(|p| &p.holdings).map(signed_usd).sum()
}
fn signed_usd(h: &Holding) -> f64 {
    let usd = h.amount * h.price_usd.unwrap_or(0.0);
    match h.role {
        Role::Debt => -usd,
        Role::Info => 0.0,
        _ => usd,
    }
}
fn part<'a>(positions: &'a [Position], key: &str) -> &'a Position {
    positions.iter().find(|p| p.id.ends_with(&format!(":{key}"))).unwrap_or_else(|| panic!("no {key}"))
}

struct Case {
    address: Address,
    marks: Marks,
    dexes: Vec<Dex>,
    expected: Expected,
}
impl Case {
    fn load(name: &str) -> (Self, Raw) {
        let mut f: Fixture = fixture(name);
        let dexes = all_dexes();
        let mode = match f.user_abstraction.as_str() {
            "unifiedAccount" => Mode::Unified,
            "portfolioMargin" => Mode::PortfolioMargin,
            _ => Mode::Standard,
        };
        let raw = Raw {
            mode,
            perps: dexes.iter().map(|d| Ok(f.clearinghouse_state.remove(&d.name).unwrap_or_else(empty_perps))).collect(),
            outcomes: Some(Ok(Outcomes::new(fixture("outcomeMeta"), Vec::new()))),
            spot: Ok(f.spot_clearinghouse_state),
            vaults: Ok(f.user_vault_equities),
            vault_names: HashMap::new(),
            staking: Ok(f.delegator_summary),
            lending: (mode != Mode::PortfolioMargin).then_some(Ok(f.borrow_lend_user_state)),
            thin: HashSet::new(),
            unsure: None,
        };
        assert!(f.clearinghouse_state.is_empty(), "{name}: unknown dex");
        (Self { address: f.user, marks: marks(&f.spot_asset_ctxs), dexes, expected: f.expected }, raw)
    }
    fn value(&self, raw: Raw, prev: &[Position], at: u64) -> Part {
        Account { address: self.address, name: "", marks: &self.marks, dexes: &self.dexes, prev, at }.value(raw)
    }
}
fn down<T>() -> odb_core::Result<T> {
    Err(Error::Network("api.hyperliquid.xyz 시간 초과".into()))
}

#[test]
fn every_account_fixture_adds_up() {
    for name in ACCOUNTS {
        let (case, raw) = Case::load(name);
        let part = case.value(raw, &[], 1);
        let got = total(&part.positions);
        assert!((got - case.expected.computed_total).abs() < 0.02, "{name}: {got} != {}", case.expected.computed_total);
        let portfolio: f64 = case.expected.portfolio_total.parse().unwrap();
        assert!((got / portfolio - 1.0).abs() < 2e-4, "{name}: {got} vs portfolio {portfolio}");
        assert!(part.warnings.is_empty(), "{name}: {:?}", part.warnings);
        assert!(part.positions.iter().flat_map(|p| &p.holdings).all(|h| h.amount > 0.0));
    }
}

#[test]
fn shared_modes_split_the_collateral() {
    let (case, raw) = Case::load("account_portfolio_margin_borrowing");
    let read = case.value(raw, &[], 1);
    let usdc = &part(&read.positions, "spot").holdings.iter().find(|h| h.symbol == "USDC").unwrap();
    assert_eq!((usdc.role, usdc.note.as_str()), (Role::Debt, "차입"));
    assert!((usdc.amount - 57298.03).abs() < 0.01, "{}", usdc.amount);
    assert!((part(&read.positions, "perp:").holdings[0].amount - 23303.209482).abs() < 1e-6);

    let (case, raw) = Case::load("account_unified_perps_isolated");
    let read = case.value(raw, &[], 1);
    let (main, xyz) = (part(&read.positions, "perp:"), part(&read.positions, "perp:xyz"));
    assert_eq!((main.kind, main.perps.len()), (Kind::Perps, 12));
    assert_eq!(xyz.perps.iter().filter(|p| p.isolated).count(), 2);
    for p in main.perps.iter().chain(&xyz.perps) {
        let pnl = (p.mark - p.entry) * p.size;
        assert!((pnl - p.unrealized_pnl).abs() < 1.0 + p.notional * 1e-4, "{p:?}");
    }
}

#[test]
fn failed_dex_keeps_its_old_value_and_the_total_stays_true() {
    let name = "account_unified_perps_isolated";
    let (case, raw) = Case::load(name);
    let old = case.value(raw, &[], 1).positions;

    let (_, mut raw) = Case::load(name);
    raw.perps[0] = down();
    let read = case.value(raw, &old, 2);
    assert_eq!((part(&read.positions, "perp:").as_of, part(&read.positions, "spot").as_of), (1, 2));
    assert_eq!(read.warnings, ["선물: 네트워크 오류: api.hyperliquid.xyz 시간 초과"]);
    assert!((total(&read.positions) - case.expected.computed_total).abs() < 0.02);

    // Without an old value the equity simply stays in the spot row.
    let (_, mut raw) = Case::load(name);
    raw.perps[0] = down();
    assert!((total(&case.value(raw, &[], 2).positions) - case.expected.computed_total).abs() < 0.02);
}

#[test]
fn failed_spot_keeps_the_linked_set_together() {
    let name = "account_unified_with_supply";
    let (case, raw) = Case::load(name);
    let old = case.value(raw, &[], 1).positions;
    let (_, mut raw) = Case::load(name);
    raw.spot = down();
    raw.outcomes = None;
    raw.perps[0] = Ok(empty_perps());
    let read = case.value(raw, &old, 2);
    assert!((total(&read.positions) - case.expected.computed_total).abs() < 0.02);
    assert_eq!((part(&read.positions, "spot").as_of, read.warnings.len()), (1, 1));

    // Nothing to fall back to: say so instead of showing perp equity as the whole.
    let (_, mut raw) = Case::load(name);
    raw.spot = down();
    let read = case.value(raw, &[], 2);
    assert!(read.positions.iter().all(|p| !p.id.contains(":perp:")));
    assert_eq!(read.warnings.len(), 1);
}

#[test]
fn standard_parts_fail_independently() {
    let name = "account_standard_all_buckets";
    let (case, raw) = Case::load(name);
    let old = case.value(raw, &[], 1).positions;
    let (_, mut raw) = Case::load(name);
    (raw.staking, raw.spot, raw.outcomes) = (down(), down(), None);
    let read = case.value(raw, &old, 2);
    let at = |key| part(&read.positions, key).as_of;
    assert_eq!((at("staking"), at("spot"), at("vaults"), at("lending"), at("perp:xyz")), (1, 1, 2, 2, 2));
    assert_eq!(read.warnings.len(), 2);
    assert!((total(&read.positions) - case.expected.computed_total).abs() < 0.02);
}

#[test]
fn pending_withdrawals_are_counted() {
    let (case, raw) = Case::load("account_default_pending_unstake");
    let read = case.value(raw, &[], 1);
    let staking = part(&read.positions, "staking");
    assert_eq!(staking.holdings[2].note, "출금 대기 3건");
    assert_eq!(staking.holdings[2].amount, 569.10206503);
}

#[test]
fn untraded_fallback_outcome_is_worth_nothing() {
    let f: Value = fixture("outcome_fallback_valuation");
    let field = |k: &str| f[k].clone();
    let fallbacks: Vec<u32> = serde_json::from_value(field("heldFallbackOutcomeIds")).unwrap();
    let marks = marks(&serde_json::from_value(field("spotAssetCtxs")).unwrap());
    let account = Account { address: Address::ZERO, name: "", marks: &marks, dexes: &[], prev: &[], at: 1 };
    let value = |fallbacks: &[u32]| {
        let zero = || Num(0.0);
        let part = account.value(Raw {
            mode: Mode::Standard,
            spot: Ok(serde_json::from_value(field("spotClearinghouseState")).unwrap()),
            perps: Vec::new(),
            vaults: Ok(Vec::new()),
            vault_names: HashMap::new(),
            staking: Ok(Staking {
                delegated: zero(),
                undelegated: zero(),
                total_pending_withdrawal: zero(),
                n_pending_withdrawals: 0,
            }),
            lending: None,
            outcomes: Some(Ok(outcomes_with(fallbacks))),
            thin: HashSet::new(),
            unsure: None,
        });
        total(&part.positions)
    };
    let last = |k: &str| -> f64 { f[k][1].as_str().unwrap().parse().unwrap() };
    let expected = last("portfolioDay") - last("portfolioPerpDay");
    assert!((value(&fallbacks) / expected - 1.0).abs() < 2e-4, "{} vs {expected}", value(&fallbacks));
    assert!((value(&[]) - value(&fallbacks) - 53_406.0).abs() < 1.0);
}

#[test]
fn contexts_are_joined_by_coin() {
    let f: Value = fixture("spotAssetCtxs_misaligned_sample");
    let rows = f["rows"].as_array().unwrap();
    let take = |k: &str| Value::Array(rows.iter().map(|r| r[k].clone()).collect());
    let universe: Vec<Pair> = serde_json::from_value(take("universe")).unwrap();
    let ctxs: Vec<AssetCtx> = serde_json::from_value(take("assetCtx")).unwrap();
    let expected: Vec<(u32, Option<f64>)> = universe
        .iter()
        .map(|p| (p.tokens[0], ctxs.iter().find(|c| c.coin == p.name).and_then(|c| Some(c.mark_px?.0))))
        .collect();
    let marks = Marks::new(SpotMeta { universe, tokens: Vec::new() }, ctxs);
    for (token, px) in expected {
        assert_eq!(marks.price(token), px, "{token}");
    }
}

#[test]
fn outcome_names_come_from_templates() {
    let o = Outcomes::new(fixture("outcomeMeta"), fixture("outcomeTemplates")).0;
    let arsenal = &o[&1473];
    assert_eq!((arsenal.name.as_str(), arsenal.fallback), ("Arsenal", false));
    assert_eq!(arsenal.question, "2026/2027 English Premier League winner");
    assert_eq!((o[&1472].name.as_str(), o[&1472].fallback), ("기타", true));
    assert_eq!(o[&53892].name, "HYPE touches 80 by 20270101-0000");
    assert_eq!(o[&89702].sides, ["Long", "Short"]);
}

#[test]
fn rewards_cover_every_token_once() {
    let marks = marks(&HashMap::new());
    let account = Account { address: Address::ZERO, name: "", marks: &marks, dexes: &[], prev: &[], at: 1 };
    let p = reward_position(&account, fixture("referral")).unwrap();
    let rows: Vec<_> = p.holdings.iter().map(|h| (h.symbol.as_str(), h.amount, h.role)).collect();
    assert_eq!(rows[0], ("USDC", 1968.10423204, Role::Reward));
    assert_eq!((rows[1], rows.len()), (("USDE", 36.684618, Role::Reward), 4));
    // No mark: shown without a value.
    assert_eq!(p.holdings[1].price_usd, None);
}

fn live_ctx() -> Ctx {
    let http = Arc::new(Http::new());
    Ctx {
        rpc: Arc::new(RpcPool::new(http.clone(), &HashMap::new())),
        http,
        cache: Cache::new(std::env::temp_dir().join("odb-hyperliquid-test")),
        chains: Arc::default(),
        zerion_key: "".into(),
        manual: false,
        custom_tokens: Arc::default(),
    }
}
/// Compares one address of a snapshot with the exchange's own total.
fn check(ctx: &Ctx, positions: &[Position], address: Address) {
    let own: Vec<Position> =
        positions.iter().filter(|p| owner(p) == Some(address) && p.kind != Kind::Rewards).cloned().collect();
    let (got, expected) = (total(&own), portfolio_total(&ctx.http, address).unwrap());
    println!("{} {got:.2} vs portfolio {expected:.2}", address.short());
    // The two reads can be a minute apart, and leverage multiplies the price move in between.
    let notional: f64 = own.iter().flat_map(|p| &p.perps).map(|p| p.notional).sum();
    assert!((got - expected).abs() < 0.05 + (expected.abs() + notional) * 1e-3, "{address}: {got} vs {expected}");
}

#[test]
#[ignore = "live"]
fn live_accounts_match_the_portfolio_endpoint() {
    let (ctx, source) = (live_ctx(), Hyperliquid::default());
    for a in [
        "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045", // vitalik.eth, standard
        "0x0afe2b931a1f8b8772c22d07ad495c83df839465", // standard, every bucket
        "0x25773676902085225ae5751075e4161369334897", // standard, outcomes incl. fallbacks
        "0xd610086899bbe55f08f4590b2197aed9966e8c73", // unified, collateralised borrow
        "0xcac2edcd082628ba3ba31b3b74537792550319e6", // unclaimed rewards
    ] {
        let snapshot = source.fetch(&ctx, addr(a), None).unwrap();
        for p in &snapshot.positions {
            println!("  {} | {:.2} | {}", p.title, total(std::slice::from_ref(p)), p.note);
            for h in p.holdings.iter().take(6) {
                println!("      {:?} {} {} @{:?} {}", h.role, h.amount, h.symbol, h.price_usd, h.note);
            }
        }
        assert!(snapshot.warnings.is_empty(), "{:?}", snapshot.warnings);
        check(&ctx, &snapshot.positions, addr(a));
    }
}

/// A unified master whose six sub-accounts use all four modes: they take more than one refresh.
#[test]
#[ignore = "live"]
fn live_sub_accounts_fill_in_and_match() {
    let (ctx, source) = (live_ctx(), Hyperliquid::default());
    let master = addr("0x484bc1608211d0604bf70bae72792a56884562f8");
    let first = source.fetch(&ctx, master, None).unwrap();
    println!("{:?}", first.warnings);
    let mut last = source.fetch(&ctx, master, Some(&first)).unwrap();
    for _ in 0..3 {
        last = source.fetch(&ctx, master, Some(&last)).unwrap();
    }
    println!("{:?}", last.warnings);
    assert!(last.positions.iter().all(|p| !p.id.ends_with(":summary")), "details missing");
    let mut owners: Vec<Address> = last.positions.iter().filter_map(owner).collect();
    owners.sort();
    owners.dedup();
    assert_eq!(owners.len(), 7);
    for a in owners {
        check(&ctx, &last.positions, a);
    }
}

/// Leaderboard accounts nobody picked by hand: every mode, some with sub-accounts.
#[test]
#[ignore = "live"]
fn live_random_accounts() {
    let (ctx, source) = (live_ctx(), Hyperliquid::default());
    for a in [
        "0x70e09792e94b04cdb76abf7aa24781dcb4d37e2e", // default
        "0x81f6b887657b679d9e23153ffcd703e111010240", // disabled
        "0x8802fdc33b133d36dbd70b774443bf40e89f0d93", // portfolio margin
        "0x8be9bb37c7c9cee371fa0d16000695c22aabb81e", // portfolio margin
        "0x197149259418265dff49d2f6007930d131066ecb", // unified
        "0xeb769d8db951064bb2defa04e0e750e2694930fb", // unified
        "0xf5e7ffe523d0491709958490b4877e1d9de6c6f7", // unified, sub-accounts
        "0x9cc53c5af67fb83a16cc41f61e242bade875ab3d", // unified, sub-accounts
    ] {
        let snapshot = source.fetch(&ctx, addr(a), None).unwrap();
        println!("{:?}", snapshot.warnings);
        let mut owners: Vec<Address> = snapshot.positions.iter().filter_map(owner).collect();
        owners.sort();
        owners.dedup();
        for o in owners {
            check(&ctx, &snapshot.positions, o);
        }
    }
}

static MOCKS: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
/// The local server that stands in for the exchange for this client.
pub fn mock_url(http: &Http) -> Option<String> {
    let id = std::ptr::from_ref(http) as usize;
    MOCKS.lock().unwrap().iter().find(|m| m.0 == id).map(|m| m.1.clone())
}

/// Answers by request type and user. `None` is a refusal.
type Answers = Arc<Mutex<HashMap<(&'static str, Address), Option<Value>>>>;
struct Mock {
    ctx: Ctx,
    answers: Answers,
    /// Request types in order.
    log: Arc<Mutex<Vec<String>>>,
}
const MASTER: Address = Address([1; 20]);
const SUB: Address = Address([2; 20]);

/// Every account is a standard one holding nothing, until told otherwise.
fn mock(name: &str) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/info", listener.local_addr().unwrap());
    let dir = std::env::temp_dir().join(format!("odb-hyperliquid-{}-{name}", std::process::id()));
    let ctx = Ctx { cache: Cache::new(dir), ..live_ctx() };
    MOCKS.lock().unwrap().push((Arc::as_ptr(&ctx.http) as usize, url));
    let (answers, log) = (Answers::default(), Arc::new(Mutex::new(Vec::new())));
    let (a, l) = (answers.clone(), log.clone());
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let body = request_body(&mut c);
            let kind = body["type"].as_str().unwrap_or_default().to_owned();
            let user = body["user"].as_str().map_or(Address::ZERO, addr);
            let set = a.lock().unwrap().iter().find(|(k, _)| k.0 == kind && k.1 == user).map(|(_, v)| v.clone());
            let (status, answer) = match set.unwrap_or_else(|| Some(nothing(&kind))) {
                Some(v) => (200, v.to_string()),
                None => (403, String::new()),
            };
            l.lock().unwrap().push(kind);
            let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    Mock { ctx, answers, log }
}
fn request_body(c: &mut impl std::io::Read) -> Value {
    let (mut data, mut buf) = (Vec::new(), [0; 4096]);
    while let Ok(n) = c.read(&mut buf) {
        data.extend_from_slice(&buf[..n]);
        let start = data.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        if let Some(Ok(v)) = start.map(|i| serde_json::from_slice(&data[i..])) {
            return v;
        }
        if n == 0 {
            break;
        }
    }
    Value::Null
}
fn nothing(kind: &str) -> Value {
    match kind {
        "spotMetaAndAssetCtxs" => json!([
            {"universe": [{"name": "@107", "tokens": [150, 0]}], "tokens": [{"index": 0, "name": "USDC"}, {"index": 150, "name": "HYPE"}]},
            [{"coin": "@107", "markPx": "60"}]]),
        "perpDexs" => json!([null]),
        "allPerpMetas" => json!([{"collateralToken": 0}]),
        "userAbstraction" => json!("default"),
        "spotClearinghouseState" => usdc("0"),
        "clearinghouseState" => perps("0"),
        "userVaultEquities" => json!([]),
        "delegatorSummary" => staked("0"),
        "borrowLendUserState" => json!({"tokenToState": [], "healthFactor": null}),
        "referral" => rewards("0"),
        "subAccounts" => Value::Null,
        "portfolio" => portfolio("0"),
        _ => panic!("unexpected request {kind}"),
    }
}
fn usdc(total: &str) -> Value {
    json!({"balances": [{"coin": "USDC", "token": 0, "total": total}]})
}
fn perps(equity: &str) -> Value {
    json!({"marginSummary": {"accountValue": equity}, "assetPositions": []})
}
fn staked(hype: &str) -> Value {
    json!({"delegated": hype, "undelegated": "0", "totalPendingWithdrawal": "0", "nPendingWithdrawals": 0})
}
fn rewards(usdc: &str) -> Value {
    json!({"unclaimedRewards": usdc, "tokenToState": []})
}
fn portfolio(total: &str) -> Value {
    json!([["day", {"accountValueHistory": [[1, "7"], [2, total]]}]])
}
/// The list carries its own incomplete copy of the state.
fn listed(perp_equity: &str) -> Value {
    json!([{"name": "A", "subAccountUser": SUB, "clearinghouseState": perps(perp_equity), "spotState": {"balances": []}}])
}
impl Mock {
    fn set(&self, kind: &'static str, user: Address, answer: impl Into<Option<Value>>) {
        self.answers.lock().unwrap().insert((kind, user), answer.into());
    }
    fn fetch(&self, source: &Hyperliquid, prev: Option<&Snapshot>) -> Snapshot {
        source.fetch(&self.ctx, MASTER, prev).unwrap()
    }
}

#[test]
fn a_total_is_not_replaced_by_incomplete_details() {
    let (m, source) = (mock("total"), Hyperliquid::default());
    m.set("portfolio", MASTER, portfolio("700"));
    m.set("userAbstraction", MASTER, None);
    let first = m.fetch(&source, None);
    assert_eq!((total(&first.positions), first.warnings.len()), (700.0, 1));

    m.set("userAbstraction", MASTER, json!("default"));
    m.set("clearinghouseState", MASTER, perps("100"));
    m.set("delegatorSummary", MASTER, None);
    let second = m.fetch(&source, Some(&first));
    assert_eq!((total(&second.positions), second.warnings.len()), (700.0, 1));

    m.set("delegatorSummary", MASTER, staked("10"));
    let third = m.fetch(&source, Some(&second));
    assert_eq!((total(&third.positions), third.warnings.len()), (700.0, 0));
    assert!(third.positions.len() == 2, "details: {:?}", third.positions);
}

#[test]
fn a_mode_note_does_not_hold_back_the_details_of_a_sub_account() {
    let (m, source) = (mock("note"), Hyperliquid::default());
    m.set("subAccounts", MASTER, listed("50"));
    m.set("portfolio", SUB, portfolio("50"));
    m.set("userAbstraction", SUB, json!("dexAbstraction"));
    m.set("clearinghouseState", SUB, perps("50"));
    let s = m.fetch(&source, None);
    assert_eq!(total(&s.positions), 50.0);
    assert!(part(&s.positions, "perp:").title.contains("하위 계정 A"));
    assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
}

#[test]
fn funds_moved_to_an_empty_sub_account_do_not_vanish() {
    let (m, source) = (mock("moved"), Hyperliquid::default());
    m.set("subAccounts", MASTER, listed("0"));
    m.set("clearinghouseState", MASTER, perps("100"));
    let first = m.fetch(&source, None);
    assert_eq!((total(&first.positions), first.warnings.len()), (100.0, 0));

    m.set("clearinghouseState", MASTER, perps("40"));
    m.set("subAccounts", MASTER, listed("60"));
    m.set("portfolio", SUB, portfolio("60"));
    m.set("clearinghouseState", SUB, perps("60"));
    let second = m.fetch(&source, Some(&first));
    assert_eq!((total(&second.positions), second.warnings.len()), (100.0, 0));

    // The list and the sub-account fail: the old part stays.
    m.set("subAccounts", MASTER, None);
    m.set("userAbstraction", SUB, None);
    let third = m.fetch(&source, Some(&second));
    assert_eq!((total(&third.positions), third.warnings.len()), (100.0, 2));
    // The same without a remembered list.
    let third = m.fetch(&Hyperliquid::default(), Some(&second));
    assert_eq!((total(&third.positions), third.warnings.len()), (100.0, 1));
}

#[test]
fn claimed_rewards_are_not_counted_twice() {
    let (m, source) = (mock("claimed"), Hyperliquid::default());
    m.set("referral", MASTER, rewards("30"));
    let first = m.fetch(&source, None);
    assert_eq!(total(&first.positions), 30.0);
    m.set("referral", MASTER, None);
    let kept = m.fetch(&source, Some(&first));
    assert_eq!((total(&kept.positions), kept.warnings.len()), (30.0, 1));

    m.set("referral", MASTER, rewards("0"));
    m.set("spotClearinghouseState", MASTER, usdc("30"));
    let claimed = m.fetch(&source, Some(&kept));
    assert_eq!(total(&claimed.positions), 30.0);

    // Without rewards the question is not repeated, unless the user refreshes.
    let asked = || m.log.lock().unwrap().iter().filter(|k| *k == "referral").count();
    let before = asked();
    m.fetch(&source, Some(&claimed));
    assert_eq!(asked(), before);
    source.fetch(&Ctx { manual: true, ..m.ctx.clone() }, MASTER, Some(&claimed)).unwrap();
    assert_eq!(asked(), before + 1);
}

#[test]
fn many_vaults_do_not_use_up_the_request_budget() {
    let (m, source) = (mock("vaults"), Hyperliquid::default());
    let vaults: Vec<Value> = (0..100u8).map(|i| json!({"vaultAddress": Address([i; 20]), "equity": "1"})).collect();
    m.set("userVaultEquities", MASTER, Value::Array(vaults));
    m.set("vaultDetails", Address::ZERO, json!({"name": "V"}));
    let s = m.fetch(&source, None);
    assert_eq!(total(&s.positions), 100.0);
    assert_eq!(m.log.lock().unwrap().iter().filter(|k| *k == "vaultDetails").count(), 8);
}

/// Real case: a coin with 100 million units marked at 14,000 USD, with bids for 12 USD.
#[test]
fn a_mark_without_buyers_adds_nothing() {
    let (m, source) = (mock("thin"), Hyperliquid::default());
    let market = |volume: &str| {
        json!([
            {"universe": [{"name": "@9", "tokens": [9, 0]}], "tokens": [{"index": 0, "name": "USDC"}, {"index": 9, "name": "RUB"}]},
            [{"coin": "@9", "markPx": "14000", "dayNtlVlm": volume}]])
    };
    let held = |amount: &str| json!({"balances": [{"coin": "USDC", "token": 0, "total": "5"}, {"coin": "RUB", "token": 9, "total": amount}]});
    let spot = |s: &Snapshot| (total(&s.positions), part(&s.positions, "spot").holdings.len(), s.warnings.len());
    m.set("spotMetaAndAssetCtxs", Address::ZERO, market("0"));
    m.set("spotClearinghouseState", MASTER, held("99999999"));
    m.set("l2Book", Address::ZERO, None);
    assert_eq!(spot(&m.fetch(&source, None)), (5.0, 2, 1));
    m.set("l2Book", Address::ZERO, json!({"levels": [[{"px": "14000", "sz": "0.001"}, {"px": "1", "sz": "900000"}], []]}));
    assert_eq!(spot(&m.fetch(&source, None)), (5.0, 2, 0));
    // A small holding, or a coin that is traded, keeps its value.
    m.set("spotClearinghouseState", MASTER, held("0.01"));
    assert_eq!(spot(&m.fetch(&source, None)), (145.0, 2, 0));
    m.set("spotClearinghouseState", MASTER, held("2"));
    m.set("spotMetaAndAssetCtxs", Address::ZERO, market("50000"));
    assert_eq!(spot(&m.fetch(&Hyperliquid::default(), None)), (28_005.0, 2, 0));
}
