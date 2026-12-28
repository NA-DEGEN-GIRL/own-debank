use super::*;
use odb_core::{cache::Cache, http::Http, rpc::RpcPool};
use serde_json::{Value, json};
use std::{io::{Read, Write}, net::TcpListener, sync::atomic::{AtomicU32, Ordering}};

fn perp(id: u32, name: &str, size: f64, entry: f64, mark: f64, mode: &str, margin: f64) -> Value {
    json!({"marketId": id, "marketDisplayName": name, "size": size.to_string(), "averageEntryPrice": entry.to_string(),
        "leverage": "10", "marginMode": mode, "marginUsed": margin.to_string(), "markPx": mark.to_string(),
        "positionValueNotional": (size * mark).to_string(), "unrealizedPnl": (size * (mark - entry)).to_string(),
        "cumulativeFunding": {"allTime": "-9", "sinceOpen": "-2.5", "sinceChange": "0"}})
}
fn account(equity: f64, positions: Value) -> Value {
    json!({"accountIndex": 0, "address": "0x0", "netQuoteBalance": "0", "equity": equity.to_string(), "freeCollateral": "0",
        "netDeposits": "0", "pendingDeposits": "0", "pendingWithdrawals": "0", "positions": positions, "sequenceNumber": 1})
}
fn parse(v: Value) -> Account {
    serde_json::from_value(v).unwrap()
}
fn total(p: &Position) -> f64 {
    let signed = |h: &Holding| h.amount * h.price_usd.unwrap() * if h.role == Role::Debt { -1.0 } else { 1.0 };
    p.holdings.iter().filter(|h| h.role != Role::Info).map(signed).sum()
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6 * b.abs().max(1.0)
}

#[test]
fn equity_is_the_sum() {
    let mut v = account(1500.0, json!({}));
    v["spotPositions"] = json!({
        "4": {"spotAssetId": 4, "spotAssetDisplayName": "NVDA-USD-SPOT", "size": "2", "value": "300", "oraclePrice": "149"},
        "9": {"spotAssetId": 9, "spotAssetDisplayName": "WETH-USD-SPOT", "size": "1", "value": "1600", "oraclePrice": "1600"}});
    v["pendingWithdrawals"] = json!("7");
    let p = parse(v).position(0, &Fractions::new(), 5).unwrap();
    // 1900 in tokens against 1500 of equity: the account borrows 400.
    assert_eq!((p.holdings[0].role, p.holdings[0].amount), (Role::Debt, 400.0));
    assert_eq!((p.holdings[1].symbol.as_str(), p.holdings[1].price_usd), ("NVDA", Some(150.0)));
    assert!(close(total(&p), 1500.0));
    assert!(parse(account(0.0, json!({}))).position(0, &Fractions::new(), 5).is_none());
}

#[test]
fn margin_checks_hold_at_the_liquidation_price() {
    let f = Fractions::from([(1, 0.02), (2, 0.05)]);
    // Equity 1000 of which the isolated position holds 100 + 20.
    let a = parse(account(1000.0, json!({
        "1": perp(1, "BTC-USD", 0.1, 50_000.0, 48_000.0, "CROSS", 0.0),
        "2": perp(2, "ETH-USD", -2.0, 1500.0, 1600.0, "CROSS", 0.0),
        "3": perp(2, "SOL-USD", 10.0, 60.0, 62.0, "ISOLATED", 100.0)})));
    let perps = a.perps(&f);
    assert_eq!(perps.iter().map(|p| p.market.as_str()).collect::<Vec<_>>(), ["BTC", "ETH", "SOL"]);
    let (btc, eth, sol) = (&perps[0], &perps[1], &perps[2]);
    assert_eq!((btc.funding, btc.leverage, btc.isolated, sol.isolated), (Some(-2.5), Some(10.0), false, true));
    let cross = 1000.0 - 120.0;
    let p = btc.liquidation.unwrap();
    assert!(p < 48_000.0 && close(cross + 0.1 * (p - 48_000.0), 0.1 * p * 0.02 + 3200.0 * 0.05), "{p}");
    let p = eth.liquidation.unwrap();
    assert!(p > 1600.0 && close(cross - 2.0 * (p - 1600.0), 4800.0 * 0.02 + 2.0 * p * 0.05), "{p}");
    let p = sol.liquidation.unwrap();
    assert!(p < 62.0 && close(120.0 + 10.0 * (p - 62.0), 10.0 * p * 0.05), "{p}");
    // An unknown margin fraction is no liquidation price, not a wrong one.
    assert!(a.perps(&Fractions::new()).iter().all(|p| p.liquidation.is_none()));
}

fn ctx() -> Ctx {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("odb-arcus-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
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

/// Answers by account index.
fn serve(answer: impl Fn(u8) -> (u16, String) + Send + 'static) -> Arcus {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut buf = [0; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_owned();
            let index = line.split("accountIndex=").nth(1).and_then(|s| s[..1].parse().ok());
            let (status, body) = index.map_or_else(|| (200, json!({"markets": [{"marketId": 7, "maintenanceMarginFraction": "0.05"}]}).to_string()), &answer);
            let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    Arcus { api }
}
const NONE: &str = r#"{"error":"this account has no activity yet"}"#;

#[test]
fn an_unread_account_keeps_its_old_position() {
    let good = serve(|i| if i < 2 { (200, account(10.0, json!({})).to_string()) } else { (404, NONE.into()) });
    let ctx = ctx();
    let first = good.fetch(&ctx, Address::ZERO, None).unwrap();
    assert_eq!(first.positions.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["", "하위 계정 #1"]);

    let half = serve(|i| match i {
        0 => (200, account(20.0, json!({})).to_string()),
        1 => (400, "{}".into()),
        _ => (404, NONE.into()),
    });
    let next = half.fetch(&ctx, Address::ZERO, Some(&first)).unwrap();
    assert_eq!(next.positions.iter().map(total).collect::<Vec<_>>(), [20.0, 10.0]);
    assert_eq!(next.warnings.len(), 1);
    assert!(serve(|_| (400, "{}".into())).fetch(&ctx, Address::ZERO, Some(&first)).is_err());
    // Unknown all of a sudden is not empty.
    let lost = serve(|i| if i == 0 { (200, account(20.0, json!({})).to_string()) } else { (404, NONE.into()) });
    let kept = lost.fetch(&ctx, Address::ZERO, Some(&first)).unwrap();
    assert_eq!((kept.positions.len(), kept.warnings.len()), (2, 1));
}

#[test]
fn a_new_market_is_looked_up_at_once() {
    let ctx = ctx();
    ctx.cache.put(MARGINS_KEY, &Fractions::from([(1, 0.02)]));
    let s = Arcus { api: "http://127.0.0.1:9".into() };
    assert_eq!(s.fractions(&ctx, &[1]), Fractions::from([(1, 0.02)]));
    let s = serve(|_| unreachable!());
    assert_eq!(s.fractions(&ctx, &[1, 7]), Fractions::from([(7, 0.05)]));
}

#[test]
fn an_unknown_address_has_nothing() {
    let s = serve(|_| (403, r#"{"error":"address not on access whitelist"}"#.into()));
    assert!(s.fetch(&ctx(), Address::ZERO, None).unwrap().positions.is_empty());
    // Any other refusal is not an empty account.
    assert!(serve(|_| (403, r#"{"error":"blocked"}"#.into())).fetch(&ctx(), Address::ZERO, None).is_err());
}

#[test]
#[ignore = "network"]
fn live_accounts_add_up() {
    let ctx = ctx();
    let s = Arcus { api: API.into() };
    let top: Value = serde_json::from_slice(&ctx.http.get(&format!("{API}/v1/leaderboard"), &[]).unwrap()).unwrap();
    let mut liquidations = 0;
    for e in top["entries"].as_array().unwrap().iter().take(8) {
        let owner = e["address"].as_str().unwrap().parse().unwrap();
        let snap = s.fetch(&ctx, owner, None).unwrap();
        assert!(snap.warnings.is_empty());
        let account = s.account(&ctx, owner, 0).unwrap().unwrap();
        let Some(p) = snap.positions.iter().find(|p| p.id == "arcus:0") else { continue };
        println!("{:.2} / {:.2}, {} perps", total(p), account.equity, p.perps.len());
        // Prices move between the two reads.
        assert!((total(p) - account.equity).abs() <= 0.02 * account.equity.abs() + 0.01 * p.perps.iter().map(|x| x.notional).sum::<f64>());
        liquidations += p.perps.iter().filter(|x| x.liquidation.is_some()).count();
    }
    assert!(liquidations > 0);
}
