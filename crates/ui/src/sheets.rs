//! Contents of the chain filter and of the account, status and settings pages.
use crate::{AccountItem, ChainItem, SourceItem, TokenItem, Tone, account_name, format::{self, Money}, rows::{color_of, initial}};
use odb_core::{Address, chains::{CHAINS, chain_name}, now};
use odb_engine::{PortfolioView, Settings};

/// The first item clears the filter.
pub fn chains(view: &PortfolioView, money: Money) -> Vec<ChainItem> {
    let all = ChainItem { id: 0, name: "전체 체인".into(), ..Default::default() };
    let each = view.chains.iter().map(|c| ChainItem {
        id: c.chain as i32,
        name: c.name.as_str().into(),
        value: money.value(c.usd).into(),
        on: true,
    });
    std::iter::once(all).chain(each).collect()
}

pub fn accounts(settings: &Settings, selected: Option<Address>) -> Vec<AccountItem> {
    let all = AccountItem {
        label: "전체 계정".into(),
        badge: settings.accounts.len().to_string().into(),
        color: color_of(""),
        enabled: true,
        selected: selected.is_none(),
        ..Default::default()
    };
    let each = settings.accounts.iter().map(|a| AccountItem {
        address: a.address.to_string().into(),
        sub: {
            let short = if a.label.is_empty() { String::new() } else { a.address.short() };
            if a.enabled { short } else { format!("{short} 꺼짐").trim_start().to_owned() }.into()
        },
        label: account_name(a).into(),
        name: a.label.as_str().into(),
        badge: if a.label.is_empty() { a.address.to_string()[2..4].into() } else { initial(&a.label) },
        color: color_of(&a.address.to_string()),
        enabled: a.enabled,
        selected: selected == Some(a.address),
    });
    // With one account there is nothing to choose.
    std::iter::once(all).filter(|_| settings.accounts.len() > 1).chain(each).collect()
}

/// Troubled ones first.
pub fn sources(view: &PortfolioView, settings: &Settings) -> Vec<SourceItem> {
    let now = now();
    let mut list: Vec<_> = view.sources.iter().collect();
    list.sort_by_key(|s| (s.error.is_empty(), s.warnings.is_empty()));
    list.into_iter()
        .map(|s| {
            let bad = !s.error.is_empty();
            let account = settings.accounts.iter().find(|a| a.address == s.account).map(account_name);
            let title = match account.filter(|_| settings.accounts.len() > 1) {
                Some(a) => format!("{} · {a}", s.label),
                None => s.label.clone(),
            };
            let age = if s.as_of == 0 { "아직 없음".into() } else { format::age(now, s.as_of) };
            let problem: Vec<_> = Some(&s.error).filter(|e| !e.is_empty()).into_iter().chain(&s.warnings).map(String::as_str).collect();
            SourceItem {
                title: title.into(),
                sub: if s.refreshing { format!("{age} · 조회 중") } else { age }.into(),
                problem: problem.join("\n").into(),
                tone: if bad { Tone::Down } else if s.warnings.is_empty() { Tone::Dim } else { Tone::Warn },
            }
        })
        .collect()
}

pub fn all_chains(settings: &Settings) -> Vec<ChainItem> {
    CHAINS
        .iter()
        .map(|c| ChainItem { id: c.id as i32, name: c.name.into(), on: !settings.disabled_chains.contains(&c.id), ..Default::default() })
        .collect()
}

pub fn tokens(settings: &Settings) -> Vec<TokenItem> {
    settings
        .custom_tokens
        .iter()
        .map(|t| TokenItem { id: t.to_string().into(), title: format!("{} · {}", chain_name(t.chain), t.address.short()).into() })
        .collect()
}

/// Age line under the total. Names the parts that were never read: the total lacks them.
pub fn updated(view: &PortfolioView, now: u64) -> (String, Tone) {
    let missing = view.sources.iter().filter(|s| s.as_of == 0).count();
    if view.refreshing {
        let (done, all) = view.progress;
        // Without counted sources only the prices are under way.
        let text = if all == 0 { "가격 확인 중".into() } else { format!("새로고침 중 {done}/{all}") };
        return if missing > 0 && view.newest != 0 { (format!("{text} · {missing}개 미조회"), Tone::Warn) } else { (text, Tone::Dim) };
    }
    if view.newest == 0 {
        return ("아직 조회하지 않음".into(), Tone::Dim);
    }
    if missing > 0 {
        return (format!("합계에 {missing}개 항목이 빠져 있습니다"), Tone::Warn);
    }
    let newest = format::age(now, view.newest);
    // Name the oldest part when it lags behind visibly.
    if view.oldest != 0 && view.oldest + 1800 < view.newest {
        return (format!("{newest} · 가장 오래된 값 {}", format::age(now, view.oldest)), Tone::Warn);
    }
    (format!("{newest} 업데이트"), Tone::Dim)
}

/// How much time the history line covers.
pub fn span(history: &[(u64, f64)]) -> String {
    let [(first, _), .., (last, _)] = history else { return String::new() };
    match last.saturating_sub(*first) {
        s @ 0..3600 => format!("최근 {}분", (s / 60).max(1)),
        s @ 3600..172_800 => format!("최근 {}시간", s / 3600),
        s => format!("최근 {}일", s / 86400),
    }
}

/// Enough to recognise the provider. The path holds the key and the first label names the endpoint.
pub fn masked_host(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let host = odb_core::http::host_of(url);
    let mut labels = host.split(':').next().unwrap_or(host).rsplit('.');
    match (labels.next(), labels.next()) {
        (Some(tld), Some(name)) => format!("저장됨 (…{name}.{tld})"),
        _ => "저장됨".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use odb_engine::SourceStatus;

    #[test]
    fn secrets_stay_hidden() {
        assert_eq!(masked_host("https://quiet-lake.ethereum-mainnet.quiknode.pro/0123secret/"), "저장됨 (…quiknode.pro)");
        assert_eq!(masked_host("http://localhost:8545/key"), "저장됨");
        assert_eq!(masked_host(""), "");
    }
    #[test]
    fn age_line_names_an_old_part() {
        let v = |oldest, newest| PortfolioView { oldest, newest, ..Default::default() };
        assert_eq!(updated(&v(0, 0), 100_000).0, "아직 조회하지 않음");
        assert_eq!(updated(&v(99_700, 99_700), 100_000).0, "5분 전 업데이트");
        let status = |as_of| SourceStatus {
            id: "x".into(), label: "x".into(), account: Address::ZERO, refreshing: false, as_of, tried: 99_700, error: String::new(), warnings: vec![],
        };
        let partial = PortfolioView { sources: vec![status(99_700), status(0)], ..v(99_700, 99_700) };
        assert_eq!(updated(&partial, 100_000), ("합계에 1개 항목이 빠져 있습니다".into(), Tone::Warn));
        assert_eq!(updated(&v(90_000, 100_000), 100_000), ("방금 · 가장 오래된 값 2시간 전".into(), Tone::Warn));
    }
    #[test]
    fn spans() {
        assert_eq!(span(&[(0, 1.0)]), "");
        assert_eq!(span(&[(0, 1.0), (7200, 1.0)]), "최근 2시간");
        assert_eq!(span(&[(0, 1.0), (604_800, 1.0)]), "최근 7일");
    }
}
