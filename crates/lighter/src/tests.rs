use crate::{CORE, Deployment, ROBINHOOD, Read, Timed, api::*, build::build};
use odb_core::{Address, Ctx, Error, Kind, Position, Role, Snapshot, Source, addr, cache::Cache, http::Http, now, rpc::RpcPool};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    io::{Read as _, Write as _},
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}},
};

const CORE_POOLS: [&str; 4] = ["core_pool_llp", "core_pool_user", "core_pool_user2", "core_pool_lit_staking"];

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/lighter/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn read(account: Value, core: bool) -> Read {
    let page: AccountPage = serde_json::from_value(account).unwrap();
    let mut assets = fixture(if core { "core_asset_details" } else { "rh_asset_details" });
    let pools = if core { &CORE_POOLS[..] } else { &["rh_pool_llp"] };
    let pools = pools.iter().map(|p| serde_json::from_value::<Pool>(fixture(p)["public_pools"][0].take()).unwrap());
    Read {
        at: 1_798_393_500,
        accounts: page.accounts.into_iter().map(|a| (a.index, a)).collect(),
        incomplete: false,
        assets: Some(Timed { v: serde_json::from_value(assets["asset_details"].take()).unwrap(), at: 1_798_393_400 }),
        pools: pools.map(|p| (p.account_index, Timed { v: p, at: 1_798_393_300 })).collect(),
        withdrawals: BTreeMap::new(),
        marks: Some(BTreeMap::new()),
        warnings: Vec::new(),
    }
}

fn value(p: &Position) -> f64 {
    let sign = |r| if r == Role::Debt { -1.0 } else { 1.0 };
    p.holdings.iter().map(|h| sign(h.role) * h.amount * h.price_usd.expect("priced")).sum()
}
fn sum(s: &Snapshot, kinds: &[Kind]) -> f64 {
    s.positions.iter().filter(|p| kinds.contains(&p.kind)).map(value).sum()
}
fn total(s: &Snapshot) -> f64 {
    s.positions.iter().map(value).sum()
}
fn find<'a>(s: &'a Snapshot, id: &str) -> &'a Position {
    s.positions.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no {id}"))
}
#[track_caller]
fn close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b}");
}

#[test]
fn matches_expected_totals() {
    let Value::Object(expected) = fixture("expected_totals") else { panic!() };
    let mut seen = 0;
    for (name, e) in expected.iter().filter(|(k, _)| !k.starts_with('_')) {
        let core = name.starts_with("core");
        let s = build(if core { &CORE } else { &ROBINHOOD }, &read(fixture(name), core), None);
        let e = |k: &str| e[k].as_str().unwrap().parse::<f64>().unwrap();
        close(total(&s), e("total"), 0.001);
        close(sum(&s, &[Kind::Spot]), e("spot"), 0.001);
        close(sum(&s, &[Kind::Staked]), e("staking"), 0.001);
        close(sum(&s, &[Kind::Pending]), e("pending_unlocks"), 0.001);
        close(sum(&s, &[Kind::Other]), e("bo_at_cost_included_in_perp"), 0.001);
        // The oracle files the operator's pool share under perps, the model under vaults.
        close(sum(&s, &[Kind::Perps, Kind::Other, Kind::Vault]), e("perp_equity") + e("margin_assets") + e("pool_shares"), 0.001);
        let ids: std::collections::HashSet<_> = s.positions.iter().map(|p| &p.id).collect();
        assert_eq!(ids.len(), s.positions.len());
        seen += 1;
    }
    assert_eq!(seen, 10);
}

#[test]
fn negative_collateral_is_debt() {
    let s = build(&CORE, &read(fixture("core_account_negative_collateral"), true), None);
    let h = &find(&s, "lighter:429451:perps").holdings;
    assert_eq!(h.len(), 2);
    assert_eq!((h[0].role, h[0].symbol.as_str(), h[0].amount), (Role::Debt, "USDC", 0.173925));
    assert_eq!((h[1].role, h[1].symbol.as_str(), h[1].amount), (Role::Asset, "ETH", 0.000078312));
}

#[test]
fn perp_details() {
    let s = build(&CORE, &read(fixture("core_account_isolated_subaccounts"), true), None);
    let p = &find(&s, "lighter:192626:perps").perps[0];
    assert_eq!((p.market.as_str(), p.size, p.leverage, p.isolated), ("BTC", 700.0, Some(5.0), true));
    close(p.mark, 49960.8, 1e-6);
    close(p.liquidation.unwrap(), 35802.5935, 1e-3);
    close(p.funding.unwrap(), -150030.58468, 1e-6);
    assert_eq!(find(&s, "lighter:281474976665535:perps").title, "하위 계정 #281474976665535");

    let s = build(&CORE, &read(fixture("core_account_pool_operator"), true), None);
    assert_eq!(find(&s, "lighter:716856:perps").perps[0].size, -100.0);
    // The pool's own trades are not the user's.
    assert!(find(&s, "lighter:281474976622846:operated").perps.is_empty());
}

#[test]
fn funding_may_be_missing() {
    let mut f = fixture("core_account_isolated_subaccounts");
    f["accounts"][0]["positions"][0].as_object_mut().unwrap().remove("total_funding_paid_out");
    let s = build(&CORE, &read(f, true), None);
    assert_eq!(find(&s, "lighter:192626:perps").perps[0].funding, None);
}

#[test]
fn ages_follow_the_oldest_input() {
    let s = build(&CORE, &read(fixture("core_account_llp_stake_unlock"), true), None);
    for p in &s.positions {
        let want = match p.kind {
            Kind::Vault | Kind::Staked => 1_798_393_300,
            Kind::Pending => 1_798_393_400,
            Kind::Perps => 1_798_393_500,
            _ => continue,
        };
        assert_eq!(p.as_of, want, "{}", p.id);
    }
    assert_eq!(s.positions.iter().find(|p| p.kind == Kind::Vault).unwrap().title, "LLP");
    let pending = s.positions.iter().find(|p| p.kind == Kind::Pending).unwrap();
    assert_eq!(pending.holdings[0].note, "8시간 뒤 출금 가능");
}

#[test]
fn options_use_the_mid_of_their_side_or_the_cost() {
    let mut r = read(fixture("core_account_binary_options"), true);
    let mark = |title: &str, up| Mark { title: title.into(), up };
    r.marks = Some(BTreeMap::from([(26084, mark("ETH", Some(0.9))), (26085, mark("BTC", Some(0.9))), (26223, mark("SOL", None))]));
    let s = build(&CORE, &r, None);
    let h = &find(&s, "lighter:763239:options").holdings;
    assert_eq!((h[0].symbol.as_str(), h[0].price_usd), ("ETH (Up)", Some(0.9)));
    assert_eq!(h[1].symbol, "BTC (Down)");
    close(h[1].price_usd.unwrap(), 0.1, 1e-12);
    let sol = h.iter().find(|h| h.symbol == "SOL (Down)").unwrap();
    close(sol.price_usd.unwrap(), 9.95 / 25.0, 1e-12);
    assert_eq!(sol.note, "매입가 기준");
    close(total(&s), 2319.416855 - 39.1938 - 6.14 + 46.66 * 0.9 + 20.0 * 0.1, 1e-6);

    // Lost marks: the last known value, as long as it is about the same options.
    r.marks = None;
    r.at += 1000;
    let kept = build(&CORE, &r, Some(&s));
    assert_eq!(find(&kept, "lighter:763239:options"), find(&s, "lighter:763239:options"));
    r.accounts.get_mut(&763239).unwrap().bo_positions[0].size += 1.0;
    let changed = build(&CORE, &r, Some(&s));
    let changed = find(&changed, "lighter:763239:options");
    assert_eq!((changed.as_of, changed.holdings[0].note.as_str()), (r.at, "매입가 기준"));
}

#[test]
fn unread_parts_are_never_zero() {
    let fresh = build(&CORE, &read(fixture("core_account_llp_stake_unlock"), true), None);
    let lost = || {
        let mut r = read(fixture("core_account_llp_stake_unlock"), true);
        r.at += 1000;
        r.pools.clear();
        r.assets = None;
        r
    };
    // Carried over with the old time.
    let s = build(&CORE, &lost(), Some(&fresh));
    close(total(&s), total(&fresh), 1e-6);
    for p in s.positions.iter().filter(|p| p.kind != Kind::Perps) {
        assert_eq!(p, find(&fresh, &p.id));
    }
    // Nothing to carry over: the cost, and amounts without a price.
    let s = build(&CORE, &lost(), None);
    let vault = s.positions.iter().find(|p| p.kind == Kind::Vault).unwrap();
    close(value(vault), 25000000.097148, 1e-6);
    assert_eq!(vault.holdings[0].note, "원금 기준 추정");
    let staked = &s.positions.iter().find(|p| p.kind == Kind::Staked).unwrap().holdings[0];
    assert_eq!((staked.amount, staked.price_usd), (2495894.13402105, None));
}

#[test]
fn zero_price_is_unknown() {
    let mut r = read(fixture("core_account_multi_asset_margin"), true);
    r.assets.as_mut().unwrap().v.iter_mut().filter(|a| a.symbol == "ETH").for_each(|a| a.index_price = 0.0);
    let s = build(&CORE, &r, None);
    let eth = find(&s, "lighter:202090:perps").holdings.iter().find(|h| h.symbol == "ETH").unwrap();
    assert_eq!((eth.amount, eth.price_usd), (2002.0, None));
}

/// Substring of the request path, status, body.
type Route = (&'static str, u16, String);
/// Serves the first matching route, else 404.
struct Server {
    dep: Deployment,
    routes: Arc<Mutex<Vec<Route>>>,
    log: Arc<Mutex<Vec<String>>>,
}
fn serve(routes: Vec<Route>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap()).leak();
    let (routes, log) = (Arc::new(Mutex::new(routes)), Arc::new(Mutex::new(Vec::new())));
    let (r, l) = (routes.clone(), log.clone());
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let (mut head, mut buf) = (Vec::new(), [0; 1024]);
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf) {
                    Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head);
            let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
            let (status, body) = r.lock().unwrap().iter().find(|x| path.contains(x.0))
                .map_or((404, "{}".into()), |x| (x.1, x.2.clone()));
            l.lock().unwrap().push(path);
            let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    Server { dep: Deployment { base_url, ..CORE }, routes, log }
}

fn ctx() -> Ctx {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("odb-lighter-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let http = Arc::new(Http::new());
    Ctx {
        rpc: Arc::new(RpcPool::new(http.clone(), &HashMap::new())),
        http,
        cache: Cache::new(dir),
        chains: Arc::default(),
        zerion_key: "".into(),
        manual: false,
        custom_tokens: Arc::default(),
    }
}

fn account(index: u64, kind: u8, collateral: &str, transaction_time: u64) -> Value {
    json!({"index": index, "account_type": kind, "transaction_time": transaction_time, "collateral": collateral,
        "total_asset_value": collateral, "positions": [], "bo_positions": null, "assets": [], "shares": [],
        "pending_unlocks": [], "pool_info": null})
}
fn page(accounts: Vec<Value>, cursor: Option<&str>) -> String {
    json!({"code": 200, "accounts": accounts, "next_cursor": cursor}).to_string()
}
const NOT_FOUND: &str = r#"{"code":21100,"message":"account not found"}"#;

#[test]
fn only_account_not_found_means_empty() {
    let body = |f: &str| fixture(f)["body"].to_string();
    let s = serve(vec![("/account?", 400, body("error_account_not_found"))]);
    let r = s.dep.fetch(&ctx(), Address::ZERO, None).unwrap();
    assert!(r.positions.is_empty() && r.warnings.is_empty() && r.as_of > 0);
    assert_eq!(s.log.lock().unwrap().len(), 1);

    s.routes.lock().unwrap()[0].2 = body("error_invalid_address");
    assert!(matches!(s.dep.fetch(&ctx(), Address::ZERO, None), Err(Error::Http { status: 400, .. })));
    *s.routes.lock().unwrap() = vec![("/account?", 200, "<html>".into())];
    assert!(matches!(s.dep.fetch(&ctx(), Address::ZERO, None), Err(Error::Decode(_))));
}

#[test]
fn follows_cursors_and_keeps_accounts_of_a_lost_page() {
    let s = serve(vec![
        ("cursor=a%2Bb%3D", 200, page(vec![account(2, 1, "20", 0)], Some("end"))),
        ("cursor=end", 400, NOT_FOUND.into()),
        ("/account?", 200, page(vec![account(1, 0, "10", 0)], Some("a+b="))),
        ("/assetDetails", 200, fixture("core_asset_details").to_string()),
    ]);
    let ctx = ctx();
    let full = s.dep.fetch(&ctx, Address::ZERO, None).unwrap();
    assert!(full.warnings.is_empty(), "{:?}", full.warnings);
    close(total(&full), 30.0, 1e-9);

    s.routes.lock().unwrap()[0].1 = 403;
    s.routes.lock().unwrap()[2].2 = page(vec![account(1, 0, "11", 0)], Some("a+b="));
    let part = s.dep.fetch(&ctx, Address::ZERO, Some(&full)).unwrap();
    assert_eq!(part.warnings.len(), 1);
    close(total(&part), 31.0, 1e-9);
    assert_eq!(find(&part, "lighter:2:perps"), find(&full, "lighter:2:perps"));
}

#[test]
fn stops_paging_when_the_cursor_repeats() {
    let s = serve(vec![
        ("/account?", 200, page(vec![account(1, 0, "10", 0)], Some("x"))),
        ("/assetDetails", 200, fixture("core_asset_details").to_string()),
    ]);
    let r = s.dep.fetch(&ctx(), Address::ZERO, None).unwrap();
    close(total(&r), 10.0, 1e-9);
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(s.log.lock().unwrap().iter().filter(|p| p.contains("/account?")).count(), 5);
}

#[test]
fn withdrawals_in_flight() {
    let rows = json!({"code": 200, "withdraws": [
        {"asset_id": 2, "amount": "851.30000001", "status": "pending"},
        {"asset_id": 2, "amount": "534.47999999", "status": "claimable"},
        {"asset_id": 3, "amount": "1000", "status": "failed"}]});
    let recent = now() * 1_000_000;
    let s = serve(vec![
        ("account_index=1", 200, rows.to_string()),
        ("/account?", 200, page(vec![account(1, 0, "10", recent), account(2, 1, "5", 0)], None)),
        ("/assetDetails", 200, fixture("core_asset_details").to_string()),
    ]);
    let ctx = ctx();
    let first = s.dep.fetch(&ctx, Address::ZERO, None).unwrap();
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    close(sum(&first, &[Kind::Pending]), 851.30000001 * 2.654899, 1e-6);
    // The idle sub-account was not asked for.
    assert!(!s.log.lock().unwrap().iter().any(|p| p.contains("account_index=2")));

    // Checked again although now idle, and kept when that fails.
    s.routes.lock().unwrap()[0].1 = 403;
    s.routes.lock().unwrap()[1].2 = page(vec![account(1, 0, "10", 0)], None);
    let second = s.dep.fetch(&ctx, Address::ZERO, Some(&first)).unwrap();
    assert_eq!(find(&second, "lighter:1:withdrawals"), find(&first, "lighter:1:withdrawals"));
    assert_eq!(second.warnings.len(), 1);
    assert!(!second.warnings[0].contains("http"));
}

#[test]
fn stale_shared_data_keeps_its_time() {
    let ctx = ctx();
    let key = "lighter-assets";
    let (first, err) = crate::shared(&ctx.cache, key, || Ok(7u32));
    assert!(err.is_none() && first.unwrap().v == 7);
    let (again, err) = crate::shared(&ctx.cache, key, || -> odb_core::Result<u32> { panic!("still fresh") });
    assert!(err.is_none() && again.unwrap().v == 7);
    let (none, err) = crate::shared(&ctx.cache, "lighter-other", || Err::<u32, _>(Error::other("x")));
    assert!(none.is_none() && err.is_some());
}

#[test]
fn a_different_pool_is_an_error() {
    let s = serve(vec![("publicPoolsMetadata", 200, fixture("core_pool_llp").to_string())]);
    let http = Http::new();
    let api = Api { http: &http, base: s.dep.base_url };
    assert!(api.pool(281474976624800, false).is_err());
    assert_eq!(api.pool(281474976710654, false).unwrap().account_type, 3);
}

fn live_get(dep: &Deployment, path: &str) -> Value {
    serde_json::from_slice(&Http::new().get(&format!("{}/api/v1/{path}", dep.base_url), &[]).unwrap()).unwrap()
}

/// Compares every account of `owner` with the exchange's own cumulative PnL and flow series.
fn check_against_pnl(dep: &Deployment, ctx: &Ctx, owner: &str, tolerance: f64) {
    let s = dep.fetch(ctx, addr(owner), None).unwrap();
    // Busy addresses have more accounts than withdrawal checks.
    assert!(s.warnings.iter().all(|w| w.contains("생략")), "{:?}", s.warnings);
    let mut accounts: Vec<&str> = s.positions.iter().filter(|p| !p.id.ends_with(":operated"))
        .map(|p| p.id.split(':').nth(1).unwrap()).collect();
    accounts.dedup();
    let end = now();
    let mut reported = 0.0;
    for a in &accounts {
        let v = live_get(dep, &format!(
            "pnl?by=index&value={a}&resolution=1h&start_timestamp={}&end_timestamp={end}&count_back=1", end - 7200));
        let row = v["pnl"].as_array().unwrap().last().unwrap();
        let f = |k: &str| row[k].as_f64().unwrap();
        // The series books an operator's pool share on the master and again on every sub-account.
        let master = a.len() < 15;
        let holds_pool = s.positions.iter().any(|p| p.id.starts_with(&format!("{}:{a}:pool-", dep.id)));
        if master || holds_pool {
            reported += f("pool_pnl") + f("pool_inflow") - f("pool_outflow");
        }
        reported += f("trade_pnl") + f("inflow") - f("outflow") + f("trade_spot_pnl") + f("spot_inflow") - f("spot_outflow")
            + f("staking_pnl") + f("staking_inflow") - f("staking_outflow");
    }
    // Pending unlocks are part of the reported staking value.
    let ours = total(&s);
    println!("{} {owner}: {} accounts, {ours:.2}, pnl {reported:.2} ({:+.4}%)", dep.id, accounts.len(), (ours / reported - 1.0) * 100.0);
    close(ours, reported, tolerance * reported.abs());
}

#[test]
#[ignore = "live"]
fn live_no_account() {
    for s in crate::sources() {
        let r = s.fetch(&ctx(), addr("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"), None).unwrap();
        assert!(r.positions.is_empty() && r.warnings.is_empty());
    }
}

#[test]
#[ignore = "live"]
fn live_totals_match_the_pnl_identity() {
    let ctx = ctx();
    for name in ["llp_stake_unlock", "multi_asset_margin", "isolated_subaccounts", "simple_mode_spot", "user_pool_depositor", "pool_operator"] {
        let f = fixture(&format!("core_account_{name}"));
        check_against_pnl(&CORE, &ctx, f["accounts"][0]["l1_address"].as_str().unwrap(), 0.005);
    }
    for name in ["plain", "stock_margin"] {
        let f = fixture(&format!("rh_account_{name}"));
        check_against_pnl(&ROBINHOOD, &ctx, f["accounts"][0]["l1_address"].as_str().unwrap(), 0.005);
    }
}

#[test]
#[ignore = "live"]
fn live_cursor_continues_after_an_account() {
    let http = Http::new();
    let api = Api { http: &http, base: CORE.base_url };
    let owner = addr("0x2b804617c6f63c040377e95bb276811747006f4b");
    // {"index":281474976619106}
    let page = api.account_page(owner, Some("eyJpbmRleCI6MjgxNDc0OTc2NjE5MTA2fQ==")).unwrap();
    assert!(!page.accounts.is_empty() && page.accounts.iter().all(|a| a.index > 281474976619106));
}

/// Addresses nobody picked by hand.
#[test]
#[ignore = "live"]
fn live_leaderboard_sample() {
    let ctx = ctx();
    for (dep, offset) in [(&CORE, 300), (&ROBINHOOD, 40)] {
        let v = live_get(dep, &format!("pnlLeaderboard?time_window=all&sort_by=account_value&sort_dir=desc&limit=100&offset={offset}"));
        for e in v["entries"].as_array().unwrap().iter().take(4) {
            check_against_pnl(dep, &ctx, e["l1_address"].as_str().unwrap(), 0.01);
        }
    }
}

/// Fresh leaderboard accounts and pool operators, one after the other.
#[test]
#[ignore = "live"]
fn live_random_accounts() {
    let ctx = ctx();
    for (dep, owners) in [
        (&CORE, &[
            "0x27Ab45F0Afb9f876b5462f0E611a981fA663A23a", // simple mode, pools
            "0x195C866EF82EA9aFF46Bc7443FB37794352AF6cc", // sub-accounts, pools, options
            "0xEeC9D2796E4134d595b3D275198DeFc46F6332Ea", // unified, pool
            "0x7EAb5A11d072a3F335E7FF2F160EA34853513700", // sub-accounts in both modes
            "0x4D3D6272c7EBF06251bA391Ede5bA014aCaFc61e", // abandoned pool
            "0xf139964Cc16e83df6e36f4cB21F29da44DE800e0", // pool operator
        ][..]),
        (&ROBINHOOD, &[
            "0x9fDB1BFE2bdedCA34e28babD750a2A680c4b25DE", // sub-accounts
            "0xA34449bd3EAB6f5bB0034824eE5623F681C95917",
            "0x907BE5882608700B4b94A7b6d8E8741734c30021",
        ][..]),
    ] {
        for owner in owners {
            check_against_pnl(dep, &ctx, owner, 0.005);
        }
    }
}

/// Short-lived markets: the account may hold none at the moment.
#[test]
#[ignore = "live"]
fn live_options() {
    let s = CORE.fetch(&ctx(), addr("0xa0B4ED5CCFC91Ef092636aA33807962FC3acE05c"), None).unwrap();
    assert!(!s.positions.is_empty() && s.warnings.is_empty(), "{:?}", s.warnings);
    for h in s.positions.iter().filter(|p| p.kind == Kind::Other).flat_map(|p| &p.holdings) {
        println!("{} {} @ {:?} {}", h.symbol, h.amount, h.price_usd, h.note);
        assert!(h.price_usd.is_some_and(|p| (0.0..=1.0).contains(&p)));
    }
}
