//! Slint UI over the engine, shared by the Windows and Android apps.
#[cfg(target_os = "android")]
pub mod android;
mod backend;
#[cfg(target_os = "android")]
mod fonts;
mod format;
#[cfg(feature = "mock")]
pub mod mock;
mod rows;
mod sheets;
mod sync;
#[cfg(windows)]
pub mod windows;

pub use backend::Backend;

use format::Money;
use odb_core::{Address, now};
use odb_engine::{Account, Currency, Filter, PortfolioView, Settings};
use rows::{Action, Folds, Tab};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::Duration,
};

slint::include_modules!();

/// Called from any thread when the engine has something new.
pub type OnChange = Arc<dyn Fn() + Send + Sync>;

/// Moves the "n minutes ago" texts and starts a due refresh. Runs only in the foreground.
const TICK: Duration = Duration::from_secs(30);

thread_local! {
    static UI: RefCell<std::rc::Weak<Ui>> = const { RefCell::new(std::rc::Weak::new()) };
}
fn current() -> Option<Rc<Ui>> {
    UI.with_borrow(std::rc::Weak::upgrade)
}
/// The app came to the foreground or left it. Call on the UI thread.
pub fn set_active(active: bool) {
    if let Some(ui) = current() {
        ui.set_active(active);
    }
}
/// Android took the drawing surface away in the background and gave a new one.
/// Slint 1.19.1 then clears its text cache, and with it the link from a text to the layout around it: every text
/// would keep its old width and longer amounts would lose their last digits. All layouts depend on the scale factor
/// too, so touching that measures everything again.
#[cfg(target_os = "android")]
fn surface_created() {
    let Some(w) = current().and_then(|ui| ui.window.upgrade()) else { return };
    let scale_factor = w.window().scale_factor();
    for scale_factor in [scale_factor + 1.0, scale_factor] {
        w.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });
    }
}

/// Shows the window until it is closed. On Android this runs once per activity, several times in one process.
pub fn run(data_dir: PathBuf, factory: impl FnOnce(PathBuf, OnChange) -> Arc<dyn Backend>) -> Result<(), slint::PlatformError> {
    let window = App::new()?;
    if cfg!(windows) {
        window.set_font("Malgun Gothic".into());
    }
    #[cfg(target_os = "android")]
    fonts::set_fallbacks();
    let backend = factory(data_dir, on_change(window.as_weak()));
    let ui = Rc::new(Ui {
        window: window.as_weak(),
        backend: backend.clone(),
        filter: Cell::default(),
        folds: RefCell::default(),
        view: RefCell::default(),
        history: Cell::default(),
        rows: Rc::default(),
        timer: Timer::default(),
    });
    ui.connect(&window);
    ui.reload();
    ui.show_settings();
    backend.refresh(false);
    ui.set_active(true);
    UI.set(Rc::downgrade(&ui));
    // The event loop creates the window before it runs this.
    #[cfg(windows)]
    let _ = slint::invoke_from_event_loop(windows::set_icon);
    let result = window.run();
    backend.shutdown();
    result
}

/// Any number of calls before the UI gets to it cause one reload.
fn on_change(window: Weak<App>) -> OnChange {
    let queued = Arc::new(AtomicBool::new(false));
    Arc::new(move || {
        if queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let flag = queued.clone();
        let sent = window.upgrade_in_event_loop(move |w| {
            flag.store(false, Ordering::Release);
            w.global::<State>().invoke_engine_changed();
        });
        if sent.is_err() {
            queued.store(false, Ordering::Release);
        }
    })
}

struct Ui {
    window: Weak<App>,
    backend: Arc<dyn Backend>,
    filter: Cell<Filter>,
    folds: RefCell<Folds>,
    view: RefCell<PortfolioView>,
    history: Cell<i32>,
    rows: Rc<VecModel<Row>>,
    timer: Timer,
}

impl Ui {
    fn with(&self, f: impl FnOnce(State)) {
        if let Some(w) = self.window.upgrade() {
            f(w.global::<State>());
        }
    }

    fn connect(self: &Rc<Self>, window: &App) {
        let s = window.global::<State>();
        s.set_rows(ModelRc::from(self.rows.clone()));
        s.set_mobile(cfg!(target_os = "android"));
        s.set_version(env!("CARGO_PKG_VERSION").into());
        // A callback must not keep the `Ui` alive, or it would never be dropped.
        macro_rules! on {
            ($name:ident, |$ui:ident $(, $arg:ident: $t:ty)*| $body:expr) => {
                let weak = Rc::downgrade(self);
                s.$name(move |$($arg: $t),*| {
                    if let Some($ui) = weak.upgrade() {
                        $body;
                    }
                });
            };
        }
        on!(on_engine_changed, |ui| ui.reload());
        on!(on_settings_changed, |ui| {
            ui.reload();
            ui.show_settings();
        });
        on!(on_tab_selected, |ui| {
            ui.show_rows();
            ui.show_top();
        });
        on!(on_tap, |ui, id: SharedString| ui.tap(&id));
        on!(on_refresh, |ui| ui.backend.refresh(true));
        on!(on_focus_returned, |ui| ui.tick());
        on!(on_select_account, |ui, a: SharedString| {
            // An empty text is the "all accounts" row.
            ui.set_filter(Filter { account: a.parse().ok(), ..ui.filter.get() });
        });
        on!(on_select_chain, |ui, id: i32| {
            let chain = u64::try_from(id).ok().filter(|c| *c != 0 && ui.filter.get().chain != Some(*c));
            ui.set_filter(Filter { chain, ..ui.filter.get() });
        });
        on!(on_toggle_currency, |ui| ui.change(|s| {
            s.currency = if s.currency == Currency::Usd { Currency::Krw } else { Currency::Usd };
        }));
        on!(on_add_account, |ui, input: SharedString, label: SharedString| ui.add_account(&input, &label));
        on!(on_save_account, |ui, a: SharedString, label: SharedString, enabled: bool| ui.change(|s| {
            if let Some(x) = s.accounts.iter_mut().find(|x| x.address.to_string() == a.as_str()) {
                x.label = label.trim().into();
                x.enabled = enabled;
            }
        }));
        on!(on_move_account, |ui, a: SharedString, place: i32| {
            if let Ok(a) = a.parse() {
                ui.change(|s| move_account(&mut s.accounts, a, place.max(0) as usize));
            }
        });
        on!(on_remove_account, |ui, a: SharedString| ui.remove_account(&a));
        on!(on_set_chain, |ui, id: i32, on: bool| ui.change(|s| {
            s.disabled_chains.retain(|c| *c != id as u64);
            if !on {
                s.disabled_chains.push(id as u64);
            }
        }));
        let ui = Rc::downgrade(self);
        window.global::<Fields>().on_commit(move || {
            if let Some(ui) = ui.upgrade() {
                ui.leave_field();
            }
        });
        on!(on_save_quicknode, |ui, v: SharedString| {
            if ui.change(|s| s.quicknode_url = v.trim().into()) {
                ui.with(|s| s.set_new_quicknode(SharedString::new()));
            }
        });
        on!(on_save_zerion, |ui, v: SharedString| {
            if ui.change(|s| s.zerion_key = v.trim().into()) {
                ui.with(|s| s.set_new_zerion(SharedString::new()));
            }
        });
        on!(on_add_token, |ui, chain: i32, address: SharedString| ui.add_token(chain as u64, &address));
        on!(on_remove_token, |ui, id: SharedString| ui.change(|s| s.custom_tokens.retain(|t| t.to_string() != id.as_str())));
        on!(on_set_interval, |ui, secs: i32| ui.change(|s| s.auto_refresh_secs = secs.max(0) as u64));
        on!(on_set_hide_small, |ui, usd: i32| ui.change(|s| s.hide_small_usd = f64::from(usd.max(0))));
        let weak = Rc::downgrade(self);
        s.on_history_path(move |w, h, _| weak.upgrade().map(|ui| history_path(&ui.view.borrow().history, w, h)).unwrap_or_default());
    }

    fn set_active(self: &Rc<Self>, active: bool) {
        if !active {
            self.timer.stop();
            return;
        }
        let weak = Rc::downgrade(self);
        self.timer.start(TimerMode::Repeated, TICK, move || {
            if let Some(ui) = weak.upgrade() {
                ui.tick();
            }
        });
        self.tick();
    }

    fn tick(&self) {
        if self.window.upgrade().is_none_or(|w| w.window().is_minimized()) {
            return;
        }
        self.backend.tick();
        self.show();
    }

    fn reload(&self) {
        let mut view = self.backend.view(&self.filter.get());
        // The account or chain behind the filter may be gone; its chip is then missing too.
        if self.filter.get().chain.is_some_and(|c| view.chains.iter().all(|x| x.chain != c)) {
            self.filter.set(Filter { chain: None, ..self.filter.get() });
            view = self.backend.view(&self.filter.get());
        }
        if view.history != self.view.borrow().history {
            self.history.set(self.history.get() + 1);
        }
        self.view.replace(view);
        self.show();
    }

    /// Other content starts at the top.
    fn show_top(&self) {
        if let Some(w) = self.window.upgrade() {
            w.invoke_show_top();
        }
    }

    fn leave_field(&self) {
        if let Some(w) = self.window.upgrade() {
            w.invoke_leave_field();
        }
    }

    fn set_filter(&self, f: Filter) {
        self.filter.set(f);
        self.reload();
        self.show_top();
        self.show_accounts(&self.backend.settings());
    }

    /// Saves a settings change; false and a message on the settings page if it was refused.
    fn change(&self, mut edit: impl FnMut(&mut Settings)) -> bool {
        let result = self.backend.edit_settings(&mut edit);
        self.with(|s| s.set_settings_error(result.as_ref().err().map(ToString::to_string).unwrap_or_default().into()));
        self.reload();
        self.show_settings();
        result.is_ok()
    }

    fn add_token(&self, chain: u64, address: &str) {
        match address.parse() {
            Ok(address) => {
                if self.change(|s| s.custom_tokens.push(odb_core::TokenRef { chain, address })) {
                    self.with(|s| s.set_new_token(SharedString::new()));
                }
            }
            Err(_) => self.with(|s| s.set_settings_error("토큰 주소 형식이 아닙니다".into())),
        }
    }

    /// Looks up ENS names, so it leaves the UI thread.
    fn add_account(&self, input: &str, label: &str) {
        self.with(|s| {
            s.set_adding(true);
            s.set_account_error(SharedString::new());
        });
        let (backend, window) = (self.backend.clone(), self.window.clone());
        let (input, label) = (input.trim().to_owned(), label.trim().to_owned());
        std::thread::spawn(move || {
            let result = backend.add_account(&input, &label);
            // An error means that the window has gone.
            let _ = window.upgrade_in_event_loop(move |w| {
                let s = w.global::<State>();
                s.set_adding(false);
                match result {
                    Ok(_) => {
                        s.set_new_address(SharedString::new());
                        s.set_new_label(SharedString::new());
                    }
                    Err(e) => s.set_account_error(e.to_string().into()),
                }
                s.invoke_settings_changed();
            });
        });
    }

    fn remove_account(&self, a: &str) {
        let Ok(address) = a.parse::<Address>() else { return };
        let result = self.backend.remove_account(address);
        self.with(|s| s.set_account_error(result.err().map(|e| e.to_string()).unwrap_or_default().into()));
        if self.filter.get().account == Some(address) {
            self.filter.set(Filter { account: None, ..self.filter.get() });
        }
        self.reload();
        self.show_settings();
    }

    fn tap(&self, id: &str) {
        let mut tab = Tab::All;
        self.with(|s| tab = s.get_tab().into());
        let action = self.folds.borrow_mut().tap(tab, id);
        match action {
            Action::Changed => self.show_rows(),
            Action::AddAccount => self.with(|s| s.set_page(Page::Accounts)),
            Action::ShowWallet => self.with(|s| {
                s.set_tab(1);
                s.invoke_tab_selected();
            }),
            Action::Open(group) => {
                if let Some(g) = self.view.borrow().groups.iter().find(|g| g.id == group) {
                    self.open_url(&g.url);
                }
            }
        }
    }

    fn open_url(&self, url: &str) {
        #[cfg(target_os = "android")]
        android::open_url(url);
        #[cfg(not(target_os = "android"))]
        self.with(|s| s.invoke_open_link(url.into()));
    }

    fn money(&self, settings: &Settings) -> Money {
        Money { krw: self.view.borrow().usd_krw.filter(|_| settings.currency == Currency::Krw) }
    }

    fn show(&self) {
        let settings = self.backend.settings();
        self.show_header(&settings);
        self.show_rows();
        self.with(|s| set_model(&s.get_sources(), sheets::sources(&self.view.borrow(), &settings), |m| s.set_sources(m)));
    }

    fn show_header(&self, settings: &Settings) {
        let view = self.view.borrow();
        let money = self.money(settings);
        // Balances can arrive before any price does: that sum is unknown, not zero.
        let known = view.newest != 0 && !(view.total_usd == 0.0 && view.unpriced > 0);
        self.with(|s| {
            s.set_total(if known { money.value(view.total_usd) } else { "–".into() }.into());
            s.set_change(match view.change_24h_usd.filter(|_| known) {
                Some(c) => {
                    let before = view.total_usd - c;
                    let percent = if before > 0.0 { format!(" ({})", format::percent(c / before * 100.0)) } else { String::new() };
                    format!("{}{percent} · 24시간", money.signed(c)).into()
                }
                None if self.filter.get().chain.is_some() => "체인별 변동은 기록하지 않습니다".into(),
                None => "24시간 변동은 기록이 쌓이면 보입니다".into(),
            });
            s.set_change_tone(view.change_24h_usd.filter(|_| known).map_or(Tone::Dim, rows::gain));
            let (updated, tone) = sheets::updated(&view, now());
            s.set_updated(updated.into());
            s.set_updated_tone(tone);
            let failed = view.sources.iter().filter(|x| !x.error.is_empty() || !x.warnings.is_empty()).count();
            s.set_problem(if failed > 0 { format!("확인 필요 {failed}") } else { String::new() }.into());
            s.set_refreshing(view.refreshing);
            let (done, all) = view.progress;
            s.set_progress(if all > 0 { done as f32 / all as f32 } else { 0.0 });
            s.set_has_history(view.history.len() > 1);
            s.set_history_version(self.history.get());
            s.set_history_span(sheets::span(&view.history).into());
            s.set_chain(self.filter.get().chain.unwrap_or(0) as i32);
            set_model(&s.get_chains(), sheets::chains(&view, money), |m| s.set_chains(m));
        });
    }

    fn show_rows(&self) {
        let settings = self.backend.settings();
        let mut tab = Tab::All;
        self.with(|s| tab = s.get_tab().into());
        let enabled = settings.accounts.iter().filter(|a| a.enabled).count();
        let rows = rows::build(&rows::Context {
            view: &self.view.borrow(),
            folds: &self.folds.borrow(),
            tab,
            money: self.money(&settings),
            hide_small: settings.hide_small_usd,
            many_accounts: self.filter.get().account.is_none() && enabled > 1,
            has_accounts: !settings.accounts.is_empty(),
            now: now(),
        });
        sync::sync(&self.rows, rows);
    }

    /// After a form was used or a setting changed.
    fn show_settings(&self) {
        self.leave_field();
        let settings = self.backend.settings();
        self.show_accounts(&settings);
        self.with(|s| {
            s.set_krw(settings.currency == Currency::Krw);
            s.set_interval(settings.auto_refresh_secs as i32);
            s.set_hide_small(settings.hide_small_usd as i32);
            s.set_quicknode_state(sheets::masked_host(&settings.quicknode_url).into());
            s.set_zerion_state(if settings.zerion_key.is_empty() { "" } else { "저장됨" }.into());
            set_model(&s.get_all_chains(), sheets::all_chains(&settings), |m| s.set_all_chains(m));
            set_model(&s.get_tokens(), sheets::tokens(&settings), |m| s.set_tokens(m));
        });
    }

    fn show_accounts(&self, settings: &Settings) {
        let selected = self.filter.get().account;
        self.with(|s| {
            let title = match &settings.accounts[..] {
                [] => "계정 추가".into(),
                [only] => account_name(only),
                all => all.iter().find(|a| Some(a.address) == selected).map_or_else(|| "전체 계정".into(), account_name),
            };
            s.set_account_title(title.into());
            set_model(&s.get_accounts(), sheets::accounts(settings, selected), |m| s.set_accounts(m));
        });
    }
}

fn move_account(accounts: &mut Vec<Account>, address: Address, place: usize) {
    if let Some(i) = accounts.iter().position(|a| a.address == address) {
        let a = accounts.remove(i);
        accounts.insert(place.min(accounts.len()), a);
    }
}

fn account_name(a: &Account) -> String {
    if a.label.is_empty() { a.address.short() } else { a.label.clone() }
}

/// Changes only the items that differ, so an open form or a pressed row is not rebuilt.
fn set_model<T: Clone + PartialEq + 'static>(old: &ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.row_count() != new.len() || new.is_empty() {
        return set(ModelRc::new(VecModel::from(new)));
    }
    for (i, v) in new.into_iter().enumerate() {
        if old.row_data(i).as_ref() != Some(&v) {
            old.set_row_data(i, v);
        }
    }
}

/// SVG path of the total over time, scaled to the box.
fn history_path(points: &[(u64, f64)], w: f32, h: f32) -> SharedString {
    let ([(first, _), .., (last, _)], true) = (points, w > 0.0 && h > 4.0) else { return SharedString::new() };
    let (low, high) = points.iter().fold((f64::MAX, f64::MIN), |(l, u), p| (l.min(p.1), u.max(p.1)));
    let range = if high > low { high - low } else { 1.0 };
    let time = last.saturating_sub(*first).max(1) as f64;
    let mut path = String::with_capacity(points.len() * 14);
    for (i, (t, v)) in points.iter().enumerate() {
        let x = t.saturating_sub(*first) as f64 / time * f64::from(w);
        // Two pixels stay free above and below for the line width.
        let y = 2.0 + (high - v) / range * f64::from(h - 4.0);
        path += &format!("{}{x:.1} {y:.1} ", if i == 0 { 'M' } else { 'L' });
    }
    path.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_moves_to_its_place() {
        let mut list: Vec<_> = (0..4).map(|n| Account { address: Address([n; 20]), label: String::new(), enabled: true }).collect();
        for (who, place, want) in [(0, 2, [1, 2, 0, 3]), (3, 0, [3, 1, 2, 0]), (1, 1, [3, 1, 2, 0]), (3, 9, [1, 2, 0, 3]), (9, 0, [1, 2, 0, 3])] {
            move_account(&mut list, Address([who; 20]), place);
            assert_eq!(list.iter().map(|a| a.address.0[0]).collect::<Vec<_>>(), want);
        }
    }
    #[test]
    fn history_line_fills_the_box() {
        assert_eq!(history_path(&[(10, 1.0), (20, 3.0), (30, 2.0)], 100.0, 24.0), "M0.0 22.0 L50.0 2.0 L100.0 12.0 ");
        assert_eq!(history_path(&[(10, 5.0), (20, 5.0)], 100.0, 24.0), "M0.0 2.0 L100.0 2.0 ");
        assert_eq!(history_path(&[(10, 1.0)], 100.0, 24.0), "");
    }
}
