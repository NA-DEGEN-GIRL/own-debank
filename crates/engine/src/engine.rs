use crate::{
    Account, Filter, Settings,
    history::{self, Point},
    queue::{Job, Key, Pick, Queue},
    store::{Entry, PriceBook, Store},
    value::{Part, Valued, Valuer, WALLET, sub_account},
    view::{PortfolioView, SourceStatus},
};
use odb_core::{Address, Ctx, Error, PriceSource, Result, Role, Snapshot, Source, TokenRef, abi, cache::Cache, error::without_urls, http::Http, now, rpc::RpcPool};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::{AtomicBool, Ordering}},
    thread,
    time::Duration,
};

pub type NameResolver = Arc<dyn Fn(&Ctx, &str) -> Result<Address> + Send + Sync>;
/// Turns the user's QuickNode URL into RPC URLs per chain id; empty when the URL is not understood.
pub type UrlDeriver = fn(&str) -> HashMap<u64, Vec<String>>;

/// Everything the engine gets from the outside.
pub struct Deps {
    pub sources: Vec<Arc<dyn Source>>,
    pub prices: Arc<dyn PriceSource>,
    pub resolver: NameResolver,
    pub url_deriver: UrlDeriver,
    /// Called on a worker thread without engine locks; it may call back into the engine.
    pub on_change: Arc<dyn Fn() + Send + Sync>,
}

/// Fetches at once, in all and per source. A paid RPC takes more than the free ones; other services do not.
const WORKERS: (usize, usize) = (6, 2);
const FAST_WORKERS: (usize, usize) = (12, 3);
/// Reserved, not committed. Room for TLS and JSON parsing in debug builds.
const STACK: usize = 1024 * 1024;
const NOTIFY_WINDOW: Duration = Duration::from_millis(50);
const PRICE_WINDOW: Duration = Duration::from_millis(300);
const PRICE_MIN_INTERVAL: u64 = 60;
const KRW_INTERVAL: u64 = 600;
/// A failed source may be read again after this long, however slowly its data changes.
const RETRY_INTERVAL: u64 = 30;
const BACKOFF: [Duration; 2] =
    if cfg!(test) { [Duration::from_millis(20), Duration::from_secs(2)] } else { [Duration::from_secs(15), Duration::from_secs(60)] };
/// Data older than this must not become a history point.
const BADLY_STALE: u64 = 6 * 3600;
/// Pseudo source in the status list.
const PRICES_ID: &str = "prices";

#[derive(Clone, Copy, PartialEq)]
enum PricePhase {
    Idle,
    Queued,
    Running,
    /// New tokens arrived while running.
    Again,
}

struct State {
    settings: Settings,
    ctx: Ctx,
    /// Counts context changes; a result from an older one is fetched again.
    generation: u64,
    /// Which sources are switched on in this context.
    active: Vec<bool>,
    scope: String,
    entries: HashMap<Key, Entry>,
    prices: PriceBook,
    price_phase: PricePhase,
    price_error: String,
    price_tried: u64,
    /// Tokens already looked up since the last refresh, found or not, with the wallet amount at that time.
    asked: HashMap<TokenRef, Option<f64>>,
    /// Some of them were not answered, so `price_error` stays until they are asked again.
    unanswered: bool,
    history: Vec<Point>,
    queue: Queue,
    /// Fetches queued, running or waiting for a retry.
    pending: HashSet<Key>,
    /// Fetches the user asked for.
    manual: HashSet<Key>,
    done: u32,
    total: u32,
    workers: usize,
    /// One idle worker stays while delayed jobs exist.
    waiting: bool,
    stopped: bool,
    last_refresh: u64,
}

pub struct Engine {
    deps: Deps,
    http: Arc<Http>,
    store: Store,
    /// Serializes settings changes and file writes. Taken before `state`, never after it.
    io: Mutex<()>,
    state: Mutex<State>,
    wake: Condvar,
    notifying: AtomicBool,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Engine {
    /// Loads the disk cache only. Without a `UrlDeriver` a QuickNode URL is rejected; see `with_deps`.
    pub fn new(
        data_dir: PathBuf,
        sources: Vec<Arc<dyn Source>>,
        prices: Arc<dyn PriceSource>,
        resolver: NameResolver,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Self::with_deps(data_dir, Deps { sources, prices, resolver, url_deriver: |_| HashMap::new(), on_change })
    }

    pub fn with_deps(data_dir: PathBuf, deps: Deps) -> Arc<Self> {
        let store = Store::new(data_dir);
        let http = Arc::new(Http::new());
        let settings = store.load_settings();
        let ctx = build_ctx(&http, &store, &settings, deps.url_deriver);
        let active = active_sources(&deps.sources, &ctx);
        let mut entries = HashMap::new();
        for a in &settings.accounts {
            for (i, s) in deps.sources.iter().enumerate() {
                if let Some(e) = store.load_entry(a.address, s.id()) {
                    entries.insert((a.address, i), e);
                }
            }
        }
        let state = State {
            scope: scope(&deps.sources, &active, &settings),
            settings,
            ctx,
            generation: 0,
            active,
            entries,
            prices: store.load_prices(),
            price_phase: PricePhase::Idle,
            price_error: String::new(),
            price_tried: 0,
            asked: HashMap::new(),
            unanswered: false,
            history: store.load_history(),
            queue: Queue::default(),
            pending: HashSet::new(),
            manual: HashSet::new(),
            done: 0,
            total: 0,
            workers: 0,
            waiting: false,
            stopped: false,
            last_refresh: 0,
        };
        Arc::new(Self {
            deps,
            http,
            store,
            io: Mutex::new(()),
            state: Mutex::new(state),
            wake: Condvar::new(),
            notifying: AtomicBool::new(false),
        })
    }

    pub fn settings(&self) -> Settings {
        guard(&self.state).settings.clone()
    }

    /// Validates, saves, applies, then fetches what is new. `edit` gets the current settings, so that nothing
    /// saved meanwhile is lost.
    pub fn edit_settings(self: &Arc<Self>, edit: impl FnOnce(&mut Settings)) -> Result<()> {
        let io = guard(&self.io);
        let mut s = self.settings();
        edit(&mut s);
        self.apply(&io, s)
    }

    /// Blocking when a name has to be resolved. Adding a known address switches it on again.
    pub fn add_account(self: &Arc<Self>, input: &str, label: &str) -> Result<Address> {
        let (input, label) = (input.trim(), label.trim());
        let (address, name) = match input.parse::<Address>() {
            Ok(a) => (a, ""),
            Err(_) if input.contains('.') => {
                let ctx = guard(&self.state).ctx.clone();
                ((self.deps.resolver)(&ctx, input)?, input)
            }
            Err(_) => return Err(Error::other("0x로 시작하는 주소나 ENS 이름을 입력하세요")),
        };
        let label = if label.is_empty() { name } else { label };
        self.edit_settings(|s| match s.accounts.iter_mut().find(|a| a.address == address) {
            Some(a) => {
                a.enabled = true;
                if !label.is_empty() {
                    a.label = label.to_owned();
                }
            }
            None => s.accounts.push(Account { address, label: label.to_owned(), enabled: true }),
        })?;
        Ok(address)
    }

    /// Also deletes the stored data of that account.
    pub fn remove_account(self: &Arc<Self>, a: Address) -> Result<()> {
        self.edit_settings(|s| s.accounts.retain(|x| x.address != a))
    }

    /// The caller holds the `io` lock.
    fn apply(self: &Arc<Self>, _io: &MutexGuard<()>, new: Settings) -> Result<()> {
        let new = new.validated(self.deps.url_deriver)?;
        let old = self.settings();
        if new == old {
            return Ok(());
        }
        self.store.save_settings(&new)?;
        let urls_changed = new.quicknode_url != old.quicknode_url || new.rpc_overrides != old.rpc_overrides;
        let ctx_changed = urls_changed
            || new.zerion_key != old.zerion_key
            || new.custom_tokens != old.custom_tokens
            || new.disabled_chains != old.disabled_chains;
        // Switching a chain off only hides rows.
        let refetch = urls_changed
            || new.zerion_key != old.zerion_key
            || new.custom_tokens != old.custom_tokens
            || old.disabled_chains.iter().any(|c| !new.disabled_chains.contains(c));
        let ctx = ctx_changed.then(|| {
            let ctx = build_ctx(&self.http, &self.store, &new, self.deps.url_deriver);
            let active = active_sources(&self.deps.sources, &ctx);
            (ctx, active)
        });
        let was_on: HashSet<Address> = old.accounts.iter().filter(|a| a.enabled).map(|a| a.address).collect();
        let removed: Vec<Address> =
            old.accounts.iter().map(|a| a.address).filter(|a| !new.accounts.iter().any(|n| n.address == *a)).collect();

        let mut s = guard(&self.state);
        s.settings = new;
        let was_active = s.active.clone();
        if let Some((ctx, active)) = ctx {
            s.ctx = ctx;
            s.active = active;
            s.generation += 1;
        }
        s.scope = scope(&self.deps.sources, &s.active, &s.settings);
        s.entries.retain(|k, _| !removed.contains(&k.0));
        for p in &mut s.history {
            p.usd.retain(|a, _| !removed.contains(a));
        }
        s.history.retain(|p| !p.usd.is_empty());
        let wanted: HashSet<Key> = s.wanted().collect();
        s.queue.drop_fetches(|k| !wanted.contains(&k));
        // A running one ends in the background; nobody waits for it any more.
        let before = s.pending.len();
        s.pending.retain(|k| wanted.contains(k));
        s.manual.retain(|k| wanted.contains(k));
        s.done += (before - s.pending.len()) as u32;
        self.enqueue(&mut s, |s, k| {
            if refetch && !is_venue(self.deps.sources[k.1].id()) {
                return true;
            }
            (!was_on.contains(&k.0) || !was_active[k.1]) && self.is_due(s, k)
        });
        self.request_prices(&mut s);
        self.start(&mut s);
        drop(s);
        if !removed.is_empty() {
            removed.iter().for_each(|a| self.store.remove_account(*a));
            let history = guard(&self.state).history.clone();
            self.store.save_history(&history);
        }
        Ok(())
    }

    /// Returns at once. Automatic refreshes honour each source's minimum interval.
    pub fn refresh(self: &Arc<Self>, manual: bool) {
        let mut s = guard(&self.state);
        s.last_refresh = now();
        if manual {
            s.manual = s.wanted().collect();
        }
        self.enqueue(&mut s, |s, k| manual || self.is_due(s, k));
        if manual || now().saturating_sub(s.prices.at) >= PRICE_MIN_INTERVAL {
            s.asked.clear();
            s.unanswered = false;
        }
        self.request_prices(&mut s);
        self.start(&mut s);
    }

    /// Automatic refresh without a timer thread: call it from a UI timer (say every 30 s) and when the
    /// window becomes visible. Does nothing until the interval in the settings has passed.
    pub fn tick(self: &Arc<Self>) {
        let due = {
            let s = guard(&self.state);
            let every = s.settings.auto_refresh_secs;
            every != 0 && now().abs_diff(s.last_refresh) >= every
        };
        if due {
            self.refresh(false);
        }
    }

    /// Final: running requests finish in the background and their results are dropped.
    pub fn shutdown(&self) {
        // Let a file write in progress finish: the process may exit right after this.
        let _io = guard(&self.io);
        let mut s = guard(&self.state);
        s.stopped = true;
        s.queue.clear();
        s.pending.clear();
        s.price_phase = PricePhase::Idle;
        self.wake.notify_all();
    }

    pub fn view(&self, f: &Filter) -> PortfolioView {
        let s = guard(&self.state);
        let now = now();
        let selected = |a: Address| f.account.is_none_or(|x| x == a);
        let v = s.value(|k| selected(k.0), f.chain, now);
        let accounts: Vec<Address> =
            s.settings.accounts.iter().filter(|a| a.enabled && selected(a.address)).map(|a| a.address).collect();
        // Totals per chain are not recorded.
        let points = if f.chain.is_none() { &s.history[..] } else { &[] };
        let scope = s.scope();
        let complete = s.wanted().filter(|k| selected(k.0)).all(|k| s.snapshot(k).is_some());
        let mut sources: Vec<_> = s
            .wanted()
            .filter(|k| selected(k.0))
            .map(|k| {
                let src = &self.deps.sources[k.1];
                let e = s.entries.get(&k);
                let snap = s.snapshot(k);
                SourceStatus {
                    id: src.id().into(),
                    label: src.label().into(),
                    account: k.0,
                    refreshing: s.pending.contains(&k),
                    as_of: snap.map_or(0, |x| x.as_of),
                    tried: e.map_or(0, |e| e.tried),
                    error: e.map_or_else(String::new, |e| e.error.clone()),
                    warnings: snap.map_or_else(Vec::new, |x| x.warnings.clone()),
                }
            })
            .collect();
        if !accounts.is_empty() {
            let rows = v.groups.iter().flat_map(|g| &g.sections).flat_map(|x| &x.rows);
            let debts: BTreeSet<&str> =
                rows.filter(|r| r.role == Role::Debt && r.excluded && r.amount != 0.0).map(|r| r.symbol.as_str()).collect();
            let names = debts.into_iter().take(5).collect::<Vec<_>>().join(", ");
            let warning = (!names.is_empty())
                .then(|| format!("가격을 모르는 부채({names})가 빠져 있어 합계가 실제보다 클 수 있습니다"));
            sources.push(SourceStatus {
                id: PRICES_ID.into(),
                label: "가격".into(),
                account: Address::ZERO,
                refreshing: s.price_phase != PricePhase::Idle,
                as_of: s.prices.at,
                tried: s.price_tried.max(s.prices.at),
                error: s.price_error.clone(),
                warnings: warning.into_iter().collect(),
            });
        }
        PortfolioView {
            total_usd: v.total,
            change_24h_usd: history::day_ago(points, &accounts, &scope, now).filter(|_| complete).map(|then| v.total - then),
            usd_krw: s.prices.usd_krw,
            oldest: v.oldest,
            newest: v.newest,
            refreshing: s.busy(),
            progress: if s.pending.is_empty() { (0, 0) } else { (s.done, s.total) },
            chains: v.chains,
            groups: v.groups,
            sources,
            history: history::series(points, &accounts),
            unpriced: v.unpriced,
        }
    }

    fn is_due(&self, s: &State, k: Key) -> bool {
        // What was never read, for example after a start without a connection, does not wait.
        s.entries.get(&k).filter(|e| e.snapshot.is_some()).is_none_or(|e| {
            let every = self.deps.sources[k.1].min_interval();
            now().abs_diff(e.tried) >= if e.error.is_empty() { every } else { every.min(RETRY_INTERVAL) }
        })
    }

    /// Queues wanted fetches that are not under way yet.
    fn enqueue(&self, s: &mut State, due: impl Fn(&State, Key) -> bool) {
        if s.stopped {
            return;
        }
        let keys: Vec<Key> = s.wanted().filter(|k| !s.pending.contains(k) && due(s, *k)).collect();
        if s.pending.is_empty() {
            (s.done, s.total) = (0, 0);
        }
        for key in keys {
            let rank = self.rank(s, key);
            s.pending.insert(key);
            s.total += 1;
            s.queue.push(Job::Fetch { key, attempt: 0 }, rank, Duration::ZERO);
        }
    }

    /// Venues first, then parts never read, then by last known value.
    fn rank(&self, s: &State, key: Key) -> (u8, u64) {
        let class = if is_venue(self.deps.sources[key.1].id()) { 1 } else { 2 };
        let value = match s.snapshot(key) {
            Some(_) => s.value(|k| k == key, None, now()).total.max(0.0) as u64,
            None => u64::MAX,
        };
        (class, u64::MAX - value)
    }

    fn request_prices(&self, s: &mut State) {
        if s.stopped {
            return;
        }
        match s.price_phase {
            PricePhase::Idle => {
                s.price_phase = PricePhase::Queued;
                s.queue.push(Job::Prices { attempt: 0 }, (0, 1), PRICE_WINDOW);
            }
            PricePhase::Running => s.price_phase = PricePhase::Again,
            PricePhase::Queued | PricePhase::Again => {}
        }
    }

    /// Tells the UI about new state and makes sure someone works on the queue.
    fn start(self: &Arc<Self>, s: &mut State) {
        if s.stopped {
            return;
        }
        s.queue.push(Job::Notify, (0, 0), Duration::ZERO);
        for _ in 0..s.queue.len().min(s.workers().0.saturating_sub(s.workers)) {
            let me = self.clone();
            if thread::Builder::new().name("odb-worker".into()).stack_size(STACK).spawn(move || me.work()).is_err() {
                break;
            }
            s.workers += 1;
        }
        self.wake.notify_one();
    }

    /// Worker thread: ends as soon as there is nothing for it to do.
    fn work(&self) {
        while let Some(job) = self.next_job() {
            match job {
                Job::Notify => {}
                Job::Prices { attempt } => self.run_prices(attempt),
                Job::Fetch { key, attempt } => self.run_fetch(key, attempt),
            }
            self.changed();
        }
    }

    fn next_job(&self) -> Option<Job> {
        let mut s = guard(&self.state);
        while !s.stopped {
            let per_source = s.workers().1;
            match s.queue.pick(|i| if has_own_api(self.deps.sources[i].id()) { WORKERS.1 } else { per_source }) {
                Pick::Run(job) => return Some(job),
                Pick::Wait(d) if !s.waiting => {
                    s.waiting = true;
                    s = self.wake.wait_timeout(s, d).unwrap_or_else(|e| e.into_inner()).0;
                    s.waiting = false;
                }
                // The waiting worker may sleep past a job that was queued since.
                Pick::Wait(_) => {
                    self.wake.notify_one();
                    break;
                }
                Pick::Idle => break,
            }
        }
        s.workers -= 1;
        None
    }

    /// Changes within a short window become one call.
    fn changed(&self) {
        if self.notifying.swap(true, Ordering::AcqRel) {
            return;
        }
        thread::sleep(NOTIFY_WINDOW);
        self.notifying.store(false, Ordering::Release);
        if !guard(&self.state).stopped {
            (self.deps.on_change)();
        }
    }

    fn run_fetch(&self, key: Key, attempt: usize) {
        let (ctx, generation, prev) = {
            let s = guard(&self.state);
            (Ctx { manual: s.manual.contains(&key), ..s.ctx.clone() }, s.generation, s.snapshot(key).cloned())
        };
        let source = &self.deps.sources[key.1];
        let result = source.fetch(&ctx, key.0, prev.as_deref());

        let mut s = guard(&self.state);
        s.queue.release(key.1);
        if s.stopped {
            return;
        }
        let wanted = s.wanted().any(|k| k == key);
        if wanted && s.generation != generation {
            // Read with outdated settings: again.
            let rank = self.rank(&s, key);
            s.queue.push(Job::Fetch { key, attempt }, rank, Duration::ZERO);
            return;
        }
        let mut retry = false;
        if wanted {
            let e = s.entries.entry(key).or_default();
            e.tried = now();
            match result {
                Ok(mut snap) => {
                    snap.warnings.iter_mut().for_each(|w| *w = without_urls(w));
                    e.succeed(snap);
                    self.request_prices(&mut s);
                }
                Err(err) => {
                    e.error = without_urls(&err.to_string());
                    if let Some(delay) = BACKOFF.get(attempt).filter(|_| err.is_rate_limit()) {
                        let rank = self.rank(&s, key);
                        s.queue.push(Job::Fetch { key, attempt: attempt + 1 }, rank, *delay);
                        retry = true;
                    }
                }
            }
        }
        if wanted && !retry && !ctx.manual && prev.is_some() && s.manual.contains(&key) {
            // The user asked while a shortened automatic read was under way.
            let rank = self.rank(&s, key);
            s.queue.push(Job::Fetch { key, attempt: 0 }, rank, Duration::ZERO);
            retry = true;
        }
        if !retry {
            s.manual.remove(&key);
            if s.pending.remove(&key) {
                s.done += 1;
            }
        }
        drop(s);

        let _io = guard(&self.io);
        // Gone when the account was removed meanwhile.
        let entry = guard(&self.state).entries.get(&key).cloned();
        if let Some(e) = entry.filter(|_| wanted) {
            self.store.save_entry(key.0, source.id(), &e);
        }
        self.record_history();
    }

    fn run_prices(&self, attempt: usize) {
        let (ctx, tokens, want_krw) = {
            let mut s = guard(&self.state);
            s.price_phase = PricePhase::Running;
            // The amount decides whether a pool is deep enough, so a holding that grew is asked again.
            let new = |t: &TokenRef, amount: Option<f64>| {
                s.asked.get(t).is_none_or(|old| amount.is_some_and(|a| old.is_none_or(|o| a > o * 1.5)))
            };
            let tokens: HashMap<_, _> = s.tokens().into_iter().filter(|(t, a)| new(t, *a)).collect();
            s.asked.extend(&tokens);
            let want_krw = s.prices.usd_krw.is_none() || now().abs_diff(s.prices.krw_at) >= KRW_INTERVAL;
            (s.ctx.clone(), tokens, want_krw)
        };
        let mut new = HashMap::new();
        let prices = if tokens.is_empty() { Ok(()) } else { self.deps.prices.prices(&ctx, &tokens, &mut new) };
        let krw = want_krw.then(|| self.deps.prices.usd_krw(&ctx));

        let mut s = guard(&self.state);
        if s.stopped {
            return;
        }
        let t = now();
        let mut error = None;
        if !tokens.is_empty() || want_krw {
            s.price_tried = t;
        }
        if let Err(e) = prices {
            if new.is_empty() || e.is_rate_limit() {
                tokens.keys().filter(|t| !new.contains_key(t)).for_each(|t| _ = s.asked.remove(t));
            } else {
                // Not again before the next refresh: a dead host would hold up every other price.
                s.unanswered = true;
            }
            error = Some(e);
        }
        if !tokens.is_empty() && (error.is_none() || !new.is_empty()) {
            s.prices.at = t;
            let used = s.tokens();
            s.prices.map.retain(|k, _| used.contains_key(k));
        }
        s.prices.map.extend(new.into_iter().filter(|(_, p)| p.usd.is_finite() && p.usd >= 0.0));
        match krw {
            Some(Ok(v)) if v.is_finite() && v > 0.0 => {
                s.prices.usd_krw = Some(v);
                s.prices.krw_at = t;
            }
            Some(Err(e)) => error = error.or(Some(e)),
            _ => {}
        }
        match &error {
            Some(e) => s.price_error = without_urls(&e.to_string()),
            None if s.unanswered => {}
            None => s.price_error.clear(),
        }
        let again = s.price_phase == PricePhase::Again;
        let delay = match &error {
            Some(e) if e.is_rate_limit() => BACKOFF.get(attempt).copied().or(again.then_some(BACKOFF[1])),
            _ => again.then_some(PRICE_WINDOW),
        };
        s.price_phase = PricePhase::Idle;
        if let Some(delay) = delay {
            s.price_phase = PricePhase::Queued;
            let attempt = if error.is_some() { attempt + 1 } else { 0 };
            s.queue.push(Job::Prices { attempt }, (0, 1), delay);
        }
        drop(s);

        let _io = guard(&self.io);
        if !tokens.is_empty() || want_krw {
            self.store.save_prices(&guard(&self.state).prices);
        }
        self.record_history();
    }

    /// Adds a point when a refresh is over and every part of every account is known. Caller holds `io`.
    fn record_history(&self) {
        let mut s = guard(&self.state);
        let t = now();
        if s.busy() || !s.price_error.is_empty() || !history::is_due(&s.history, t) {
            return;
        }
        let known = |k: Key| {
            s.entries.get(&k).is_some_and(|e| e.settled())
                && s.snapshot(k).is_some_and(|x| {
                    x.positions.iter().map(|p| p.as_of).chain([x.as_of]).all(|at| t.saturating_sub(at) < BADLY_STALE)
                })
        };
        if s.wanted().next().is_none() || !s.wanted().all(known) {
            return;
        }
        let accounts = s.settings.accounts.iter().filter(|a| a.enabled).map(|a| a.address);
        let usd = accounts.map(|a| (a, s.value(|k| k.0 == a, None, t).total)).collect();
        let point = Point { t, scope: s.scope(), usd };
        history::push(&mut s.history, point);
        let points = s.history.clone();
        drop(s);
        self.store.save_history(&points);
    }
}

impl State {
    /// Every switched-on source of every switched-on account.
    fn wanted(&self) -> impl Iterator<Item = Key> {
        self.settings.accounts.iter().filter(|a| a.enabled).flat_map(|a| {
            self.active.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| (a.address, i))
        })
    }
    fn snapshot(&self, k: Key) -> Option<&Arc<Snapshot>> {
        self.entries.get(&k)?.snapshot.as_ref()
    }
    fn workers(&self) -> (usize, usize) {
        if self.settings.quicknode_url.is_empty() { WORKERS } else { FAST_WORKERS }
    }
    fn busy(&self) -> bool {
        !self.pending.is_empty() || self.price_phase != PricePhase::Idle
    }
    /// Sub-accounts that a master's snapshot repeats although they are accounts of their own.
    fn tracked(&self) -> BTreeSet<Key> {
        let on: HashSet<Address> = self.settings.accounts.iter().filter(|a| a.enabled).map(|a| a.address).collect();
        self.wanted()
            .filter_map(|k| Some((k, self.snapshot(k)?)))
            .flat_map(|(k, x)| x.positions.iter().filter_map(move |p| Some((sub_account(p, k.0)?, k.1))))
            .filter(|sub| on.contains(&sub.0) && self.snapshot(*sub).is_some())
            .collect()
    }
    /// Tracking a sub-account moves value between accounts, so that too makes totals incomparable.
    fn scope(&self) -> String {
        let tracked = self.tracked();
        if tracked.is_empty() {
            return self.scope.clone();
        }
        format!("{}{}", self.scope, abi::hex(&abi::keccak(format!("{tracked:?}").as_bytes())[..6]))
    }
    fn value(&self, select: impl Fn(Key) -> bool, chain: Option<u64>, now: u64) -> Valued {
        let label = |a| self.settings.accounts.iter().find(|x| x.address == a).map_or("", |x| x.label.as_str());
        let parts: Vec<Part> = self
            .wanted()
            .filter(|k| select(*k))
            .filter_map(|k| {
                let e = self.entries.get(&k)?;
                Some(Part { key: k, label: label(k.0), snapshot: e.snapshot.as_deref()?, failed: !e.error.is_empty() })
            })
            .collect();
        let tracked = self.tracked();
        Valuer { prices: &self.prices.map, disabled_chains: &self.settings.disabled_chains, tracked: &tracked, now }
            .value(&parts, chain)
    }
    /// Every token that needs a shared price, with the largest amount in a wallet.
    fn tokens(&self) -> HashMap<TokenRef, Option<f64>> {
        let mut out = HashMap::new();
        for p in self.wanted().filter_map(|k| self.snapshot(k)).flat_map(|x| &x.positions) {
            for h in &p.holdings {
                let Some(t) = h.token.filter(|t| !self.settings.disabled_chains.contains(&t.chain)) else { continue };
                let most: &mut Option<f64> = out.entry(t).or_default();
                if p.protocol == WALLET {
                    *most = Some(most.unwrap_or(0.0).max(h.amount));
                }
            }
        }
        out
    }
}

/// Fast exchanges with their own balances: shown first, and independent of chain settings.
fn is_venue(id: &str) -> bool {
    ["hyperliquid", "lighter", "arcus"].iter().any(|v| id.starts_with(v))
}
/// Mostly read from a service of its own instead of an RPC.
fn has_own_api(id: &str) -> bool {
    is_venue(id) || ["fluid", "euler", "morpho", "merkl", "zerion"].contains(&id)
}
fn build_ctx(http: &Arc<Http>, store: &Store, s: &Settings, derive: UrlDeriver) -> Ctx {
    Ctx {
        http: http.clone(),
        rpc: Arc::new(RpcPool::new(http.clone(), &s.rpc_urls(derive))),
        cache: Cache::new(store.cache_dir()),
        chains: Arc::new(s.enabled_chains()),
        zerion_key: s.zerion_key.as_str().into(),
        manual: false,
        custom_tokens: Arc::new(s.custom_tokens.clone()),
    }
}
fn active_sources(sources: &[Arc<dyn Source>], ctx: &Ctx) -> Vec<bool> {
    sources.iter().map(|s| s.enabled(ctx)).collect()
}
/// Totals are only comparable while this stays the same.
fn scope(sources: &[Arc<dyn Source>], active: &[bool], s: &Settings) -> String {
    let ids: Vec<&str> = sources.iter().zip(active).filter(|x| *x.1).map(|x| x.0.id()).collect();
    abi::hex(&abi::keccak(format!("{ids:?}{:?}{:?}", s.enabled_chains(), s.custom_tokens).as_bytes())[..6])
}
