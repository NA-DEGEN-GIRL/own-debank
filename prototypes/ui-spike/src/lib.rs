use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

slint::include_modules!();

const URL: &str = "https://api.hyperliquid.xyz/info";

/// Shared entry point. `data_dir` holds the last-good response.
pub fn run(data_dir: PathBuf) -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    if cfg!(windows) {
        ui.set_font("Malgun Gothic".into());
    }
    let names = ["이더리움", "비트코인", "솔라나", "하이퍼리퀴드", "USD 코인"];
    let rows: Vec<Row> = (0..500)
        .map(|i| Row {
            title: format!("{} #{:03}", names[i % names.len()], i + 1).into(),
            sub: format!("{:.4} 개 · 하이퍼리퀴드", 0.1234 * (i + 1) as f64).into(),
            value: format!("${:.2}", 12_345.67 / (i + 1) as f64).into(),
        })
        .collect();
    ui.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));

    // 1. cached value first, 2. refresh in the background.
    let cache = data_dir.join("last.json");
    match std::fs::read_to_string(&cache).ok().as_deref().and_then(summary) {
        Some(s) => ui.set_status(format!("{s} · 저장됨 {}", age(&cache)).into()),
        None => ui.set_status("저장된 데이터 없음".into()),
    }
    let (weak, dir) = (ui.as_weak(), data_dir.clone());
    ui.on_refresh(move || refresh(weak.clone(), dir.clone()));
    ui.on_valid_address(|s: SharedString| is_address(&s));
    ui.invoke_refresh();
    ui.run()
}

fn refresh(weak: Weak<App>, dir: PathBuf) {
    if let Some(ui) = weak.upgrade() {
        ui.set_loading(true);
    }
    std::thread::spawn(move || {
        let result = fetch();
        if let Ok(body) = &result {
            let _ = std::fs::create_dir_all(&dir);
            let tmp = dir.join("last.json.tmp");
            if std::fs::write(&tmp, body).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join("last.json"));
            }
        }
        // Err only means that the window has gone; nothing to do then.
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_loading(false);
            match result {
                Ok(body) => {
                    ui.set_status(summary(&body).unwrap_or_default().into());
                    ui.set_error("".into());
                }
                // The previous status stays on screen.
                Err(e) => ui.set_error(format!("새로고침 실패: {e}").into()),
            }
        });
    });
}

fn fetch() -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    let body = agent
        .post(URL)
        .header("Content-Type", "application/json")
        .send(r#"{"type":"allMids"}"#)
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| e.to_string())?;
    summary(&body).ok_or("알 수 없는 응답")?;
    Ok(body)
}

fn summary(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    Some(format!("BTC ${} · ETH ${}", v["BTC"].as_str()?, v["ETH"].as_str()?))
}

fn age(p: &Path) -> String {
    let t = std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
    let s = SystemTime::now().duration_since(t).map_or(0, |d| d.as_secs());
    if s < 60 { format!("{s}초 전") } else { format!("{}분 전", s / 60) }
}

fn is_address(s: &str) -> bool {
    let s = s.trim();
    s.len() == 42 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Runs once per activity, NOT once per process: Back finishes the activity and a
/// relaunch calls this again in the same process, so it must not rely on one-shot statics.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    let dir = app.internal_data_path().unwrap_or_else(std::env::temp_dir);
    slint::android::init(app).unwrap();
    run(dir).unwrap();
}
