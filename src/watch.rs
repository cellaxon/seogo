//! File watcher for servers: reads answer from memory at once, and changes
//! made outside seogo are applied in the background when the server is idle.
//!
//! Without a watcher, every call checks the path, mtime and size of every
//! source file (about a thousand on a large workspace) and reloads the graph
//! when one changed; the call waits for both. A watcher (notify: inotify,
//! FSEvents, ReadDirectoryChangesW) only collects the paths that changed in
//! the folders the sources live in. It is an [`IdleJob`]: the workspace's
//! idle scheduler ([`crate::idle`]) applies the collected changes when no
//! call has run for a moment, or after the longest allowed delay, on its own
//! thread. It looks only at the paths that were reported
//! ([`Workspace::refresh_paths`]); a folder stands for everything below it.
//! Reads never wait for it: they get
//! the last loaded snapshot, and their answer says so while changes wait
//! ([`Watch::pending`]).
//!
//! Safety nets: a lost or overflowing event queue, a watch error, or a
//! watched folder that is removed or replaced triggers a full check and a new
//! watch. Every [`crate::idle::Settings::full_check`] everything is checked,
//! whatever was reported, so a missed event is made good by then. Files that
//! could not be loaded are tried again after a few seconds, then less often:
//! nothing reports that another program let go of one. When no watch can
//! be set up the workspace falls back to checking on every call, as before,
//! and tries again now and then. seogo's own writes are put into the snapshot
//! by the writing call ([`crate::store::Workspace::wrote`]), so the next read
//! sees them; the files are read again here, in the background.

use crate::config::{Config, SourceDef};
use crate::idle::{IdleJob, Reason, Scheduler, Waiting};
use crate::store::Workspace;
use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, NoCache};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Events closer than this are merged by the debouncer.
const DEBOUNCE: Duration = Duration::from_millis(500);

/// Most paths kept; more mean a full check anyway.
const MAX_PATHS: usize = 10_000;

/// Paths collected since the last apply.
#[derive(Default)]
struct Pending {
    paths: BTreeSet<PathBuf>,
    /// Paths not kept because the set was full (a full check covers them).
    dropped: usize,
    /// When the oldest waiting change arrived.
    first: Option<Instant>,
    /// Check everything (overflow, error, new watch).
    rescan: bool,
    /// Set up the watch again.
    rewatch: bool,
    /// Bumped on every change, so a reload clears only what it has seen.
    generation: u64,
}

#[derive(Default, Clone)]
struct Stats {
    overflows: u64,
    errors: u64,
    applies: u64,
    full_checks: u64,
    reloads: u64,
    last_apply: Option<String>,
    last_apply_ms: f64,
    last_error: Option<String>,
    watches: u64,
}

type Watcher = Debouncer<RecommendedWatcher, NoCache>;

/// The file watcher of one workspace (see the module docs).
pub struct Watch {
    /// This watcher (for the event handler).
    me: Weak<Watch>,
    ws: Weak<Workspace>,
    sched: Arc<Scheduler>,
    pending: Mutex<Pending>,
    /// None: watching; Some(reason): checking on every call instead.
    fallback: Mutex<Option<String>>,
    watcher: Mutex<Option<Watcher>>,
    roots: Mutex<Vec<(PathBuf, bool)>>,
    stats: Mutex<Stats>,
    last_retry: Mutex<Instant>,
    log: Option<Arc<crate::calllog::CallLog>>,
    /// When everything was checked last, whatever the events said.
    last_full: Mutex<Instant>,
    /// Calls in [`Watch::catch_up`].
    waiters: AtomicUsize,
    /// When seogo itself wrote and the files were not read again since. The
    /// snapshot already has the write, so this is not a pending change.
    own_write: Mutex<Option<Instant>>,
    #[cfg(feature = "fault-injection")]
    delay_ms: std::sync::atomic::AtomicU64,
    #[cfg(feature = "fault-injection")]
    delay_end_ms: std::sync::atomic::AtomicU64,
}

#[cfg(feature = "fault-injection")]
thread_local! {
    static FAIL_WATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: the next watch set-up on this thread fails (as on a drive that
/// cannot be watched).
#[cfg(feature = "fault-injection")]
pub fn fail_next_watch() {
    FAIL_WATCH.with(|f| f.set(true));
}

/// Start watching `ws` (servers) and register the watcher with the
/// workspace's idle scheduler. Falls back to checking on every call when the
/// watch cannot be set up or is turned off (`[idle] watch = false`).
pub fn start(ws: &Arc<Workspace>, log: Option<Arc<crate::calllog::CallLog>>) -> Arc<Watch> {
    let sched = ws.scheduler().clone();
    let w = Arc::new_cyclic(|me| Watch {
        me: me.clone(),
        ws: Arc::downgrade(ws),
        sched: sched.clone(),
        pending: Mutex::new(Pending::default()),
        fallback: Mutex::new(Some("starting".into())),
        watcher: Mutex::new(None),
        roots: Mutex::new(Vec::new()),
        stats: Mutex::new(Stats::default()),
        last_retry: Mutex::new(Instant::now()),
        log,
        last_full: Mutex::new(Instant::now()),
        waiters: AtomicUsize::new(0),
        own_write: Mutex::new(None),
        #[cfg(feature = "fault-injection")]
        delay_end_ms: Default::default(),
        #[cfg(feature = "fault-injection")]
        delay_ms: std::sync::atomic::AtomicU64::new(std::env::var("SEOGO_TEST_RELOAD_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0)),
    });
    if !ws.set_watcher(w.clone()) {
        return ws.watcher().cloned().unwrap_or(w);
    }
    if !sched.settings.watch {
        w.set_fallback(Some("turned off ([idle] watch = false or SEOGO_WATCH=off)".into()));
        return w;
    }
    // load once before reads start relying on the snapshot
    let _ = ws.refresh();
    w.watch_now(ws);
    // a change after that load and before the watch is reported by nobody
    let _ = ws.refresh();
    sched.register(w.clone());
    w
}

impl IdleJob for Watch {
    fn name(&self) -> &'static str {
        "files"
    }

    fn waiting(&self) -> Waiting {
        // without its workspace nothing can be applied: the scheduler would try without a pause
        if !self.active() || self.ws.strong_count() == 0 {
            return Waiting::default();
        }
        let first = self.pending.lock().unwrap_or_else(|e| e.into_inner()).first;
        let own = *self.own_write.lock().unwrap_or_else(|e| e.into_inner());
        let again = self.ws.upgrade().and_then(|ws| ws.failed()).filter(|f| f.due()).map(|f| f.at);
        let since = first.into_iter().chain(own).chain(again).min();
        Waiting { count: self.pending() + usize::from(own.is_some()) + usize::from(again.is_some()), since, urgent: self.waiters.load(Ordering::SeqCst) > 0 }
    }

    fn run(&self, reason: Reason) {
        if let Some(ws) = self.ws.upgrade()
            && self.active()
        {
            self.apply(&ws, reason);
        }
    }

    fn tick(&self, idle: bool) {
        let Some(ws) = self.ws.upgrade() else { return };
        if !idle {
            return;
        }
        if self.active() {
            // a watched folder that was removed or replaced is watched again
            if self.roots.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(p, _)| !p.is_dir()) {
                let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                p.rewatch = true;
                p.rescan = true;
                p.first.get_or_insert_with(Instant::now);
                p.generation += 1;
            }
            if self.pending.lock().unwrap_or_else(|e| e.into_inner()).rewatch {
                self.watch_now(&ws);
            }
        } else if self.sched.settings.watch {
            // after a fallback, try again now and then
            let mut last = self.last_retry.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() >= self.sched.settings.full_check {
                *last = Instant::now();
                drop(last);
                self.watch_now(&ws);
            }
        }
    }
}

impl Watch {
    /// True while the watcher serves reads from memory.
    pub fn active(&self) -> bool {
        self.fallback.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }

    /// seogo wrote: read the files again in the background, when idle.
    pub(crate) fn own_write(&self) {
        self.own_write.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Instant::now);
        self.sched.notify();
    }

    fn set_fallback(&self, reason: Option<String>) {
        *self.fallback.lock().unwrap_or_else(|e| e.into_inner()) = reason;
    }

    /// Changes seen but not applied yet (0 when the snapshot is current as
    /// far as the watcher knows). Some may turn out to change nothing.
    pub fn pending(&self) -> usize {
        let p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.paths.len() + p.dropped + usize::from(p.rescan && p.paths.is_empty() && p.dropped == 0)
    }

    /// How long the oldest waiting change has waited, reload included.
    fn oldest_waiting(&self) -> Option<Duration> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).first.map(|t| t.elapsed())
    }

    /// Have the waiting changes applied now, busy or not, and wait for it at
    /// most `limit`. Returns whether nothing waits any more. The scheduler
    /// thread does the work, so it goes on after the limit.
    pub fn catch_up(&self, limit: Duration) -> bool {
        struct Waiter<'a>(&'a AtomicUsize);
        impl Drop for Waiter<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let _w = Waiter(&self.waiters);
        self.sched.notify();
        let start = Instant::now();
        while self.active() && self.pending() > 0 {
            if start.elapsed() >= limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// The state for /health, doctor and answers.
    pub fn status(&self) -> Value {
        let st = self.stats.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let fallback = self.fallback.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let roots = self.roots.lock().unwrap_or_else(|e| e.into_inner()).len();
        let s = &self.sched.settings;
        json!({
            "mode": if fallback.is_none() { "watching" } else { "checking every call" },
            "fallback_reason": fallback,
            "folders": roots,
            "pending_changes": self.pending(),
            "oldest_waiting_ms": self.oldest_waiting().map(|d| d.as_millis() as u64),
            "last_apply": st.last_apply,
            "last_apply_ms": st.last_apply_ms,
            "applies": st.applies,
            "reloads": st.reloads,
            "full_checks": st.full_checks,
            "overflows": st.overflows,
            "errors": st.errors,
            "last_error": st.last_error,
            "watches": st.watches,
            "quiet_ms": s.quiet.as_millis() as u64,
            "max_delay_ms": s.max_delay.as_millis() as u64,
        })
    }

    /// The change generation (see [`Watch::clear_seen`]).
    pub(crate) fn generation(&self) -> u64 {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).generation
    }

    /// A reload that started at generation `g` has seen every change
    /// collected so far, unless more arrived meanwhile.
    pub(crate) fn clear_seen(&self, g: u64) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if p.generation == g {
            p.paths.clear();
            p.dropped = 0;
            p.first = None;
            p.rescan = false;
        }
    }

    /// Tests: lose the collected changes (as when events are missed).
    #[doc(hidden)]
    pub fn forget_pending(&self) {
        let g = self.generation();
        self.clear_seen(g);
    }

    /// Tests: treat the event queue as overflowed (a full check follows).
    #[doc(hidden)]
    pub fn simulate_overflow(&self) {
        use notify_debouncer_full::notify::{Event, EventKind, event::Flag};
        self.on_events(Ok(vec![notify_debouncer_full::DebouncedEvent::new(Event::new(EventKind::Other).set_flag(Flag::Rescan), Instant::now())]));
    }

    /// Tests: every reload takes this much longer, before it reads the files.
    /// 0 also ends a delay that is running.
    #[cfg(feature = "fault-injection")]
    pub fn set_test_delay(&self, ms: u64) {
        self.delay_ms.store(ms, Ordering::SeqCst);
    }

    /// Tests: like [`Watch::set_test_delay`], after the files were read and
    /// before the result is used.
    #[cfg(feature = "fault-injection")]
    pub fn set_test_delay_end(&self, ms: u64) {
        self.delay_end_ms.store(ms, Ordering::SeqCst);
    }

    #[cfg(feature = "fault-injection")]
    pub(crate) fn test_delay(&self, end: bool) {
        let ms = if end { &self.delay_end_ms } else { &self.delay_ms };
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms.load(Ordering::SeqCst)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn on_events(&self, res: DebounceEventResult) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        match res {
            Ok(events) => {
                for e in events {
                    if e.need_rescan() {
                        self.stats.lock().unwrap_or_else(|e| e.into_inner()).overflows += 1;
                        p.rescan = true;
                        changed = true;
                    }
                    // something changed, and nobody knows where
                    if e.paths.is_empty() && !e.need_rescan() && !e.kind.is_access() {
                        p.rescan = true;
                        changed = true;
                    }
                    for path in &e.paths {
                        if !crate::touched::relevant(path) {
                            continue;
                        }
                        changed = true;
                        if p.paths.len() < MAX_PATHS {
                            p.paths.insert(path.clone());
                        } else if !p.paths.contains(path) {
                            p.dropped += 1;
                            p.rescan = true;
                        }
                    }
                }
            }
            Err(errs) => {
                let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                st.errors += errs.len() as u64;
                st.last_error = errs.last().map(|e| e.to_string());
                p.rescan = true;
                p.rewatch = true;
                changed = true;
            }
        }
        if changed {
            p.generation += 1;
            p.first.get_or_insert_with(Instant::now);
            drop(p);
            self.sched.notify();
        }
    }

    /// Set up (or renew) the OS watch on the folders the sources live in.
    fn watch_now(&self, ws: &Workspace) {
        let roots = match ws.config() {
            Ok(cfg) => watch_roots(ws, &cfg),
            Err(e) => {
                self.set_fallback(Some(format!("config: {e}")));
                return;
            }
        };
        // drop the old watch first (Windows keeps one handle per folder)
        *self.watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let weak: Weak<Watch> = self.me.clone();
        let made = (|| -> Result<Watcher, String> {
            #[cfg(feature = "fault-injection")]
            if FAIL_WATCH.with(|f| f.replace(false)) {
                return Err("injected watch failure".into());
            }
            let cfg = notify_debouncer_full::Config::default().with_timeout(DEBOUNCE);
            let mut d = notify_debouncer_full::new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
                cfg,
                move |res: DebounceEventResult| {
                    if let Some(w) = weak.upgrade() {
                        w.on_events(res);
                    }
                },
                NoCache,
            )
            .map_err(|e| e.to_string())?;
            for (p, recursive) in &roots {
                d.watch(p, if *recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive })
                    .map_err(|e| format!("{}: {e}", crate::util::display_path(p)))?;
            }
            Ok(d)
        })();
        match made {
            Ok(d) => {
                *self.watcher.lock().unwrap_or_else(|e| e.into_inner()) = Some(d);
                *self.roots.lock().unwrap_or_else(|e| e.into_inner()) = roots;
                let renewed = {
                    let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                    st.watches += 1;
                    st.watches > 1
                };
                self.set_fallback(None);
                let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                p.rewatch = false;
                if renewed {
                    // changes made while not watching are found by a full check
                    p.rescan = true;
                    p.generation += 1;
                    p.first.get_or_insert_with(Instant::now);
                }
            }
            Err(e) => {
                let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                st.errors += 1;
                st.last_error = Some(e.clone());
                drop(st);
                *self.last_retry.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                self.set_fallback(Some(format!("cannot watch: {e}")));
            }
        }
    }

    /// Apply what was collected: look at the paths that were reported, or at
    /// every source when that is not enough, and reload if anything changed. Runs on the scheduler thread.
    fn apply(&self, ws: &Workspace, reason: Reason) {
        self.own_write.lock().unwrap_or_else(|e| e.into_inner()).take();
        let (g, paths, mut all) = {
            let p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            (p.generation, p.paths.clone(), p.rescan || p.rewatch || p.dropped > 0)
        };
        let n = self.pending();
        let again = ws.failed().is_some_and(|f| f.due());
        all |= again || reason == Reason::Periodic || self.last_full.lock().unwrap_or_else(|e| e.into_inner()).elapsed() >= self.sched.settings.full_check;
        let roots = self.roots.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let ts = crate::util::now_rfc3339();
        let start = Instant::now();
        crate::calllog::begin();
        let r = if all { ws.refresh() } else { ws.refresh_paths(&paths, &roots, &mut all) };
        if all && r.is_ok() {
            *self.last_full.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            // also a file the graph is not made from
            ws.saver().into_iter().for_each(|s| s.look_outside(ws, false));
        }
        let steps = crate::calllog::finish();
        let ms = (start.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
        self.clear_seen(g);
        let (reloaded, error) = match &r {
            Ok((Ok(_), reloaded)) => (*reloaded, None),
            Ok((Err(e), reloaded)) => (*reloaded, Some(e.clone())),
            Err(e) => (false, Some(e.clone())),
        };
        {
            let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
            st.applies += 1;
            st.full_checks += u64::from(all);
            st.reloads += u64::from(reloaded);
            st.last_apply = Some(ts.clone());
            st.last_apply_ms = ms;
        }
        if let Some(log) = &self.log {
            let mut e = json!({"ts": ts, "event": "apply", "job": self.name(), "reason": reason.as_str(), "pending_changes": n, "checked": if all { "all" } else { "paths" }, "paths_looked_at": ws.paths_looked_at(), "reloaded": reloaded, "files_read": if reloaded { ws.files_read() } else { 0 }, "ms": ms, "pid": std::process::id(), "workspace": crate::util::display_path(&ws.root), "steps": steps});
            if again {
                e["again"] = json!(true);
            }
            if let Some(err) = error {
                e["error"] = crate::calllog::error_entry("load", &err, &[]);
            }
            log.write(&e);
        }
        // a changed config may add or move source folders
        if reloaded
            && let Ok(cfg) = ws.config()
            && watch_roots(ws, &cfg) != *self.roots.lock().unwrap_or_else(|e| e.into_inner())
        {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).rewatch = true;
        }
    }
}

/// The folders to watch: (path, recursive). The folders of every source
/// glob recursively; the folder of every single source file (records, event
/// logs, sections, bundle documents, the resource registry, the config) by
/// itself. A folder that does not exist yet is replaced by its nearest
/// existing parent (not recursive), so its creation is seen.
pub fn watch_roots(ws: &Workspace, cfg: &Config) -> Vec<(PathBuf, bool)> {
    let root = &ws.root;
    let mut want: Vec<(PathBuf, bool)> = Vec::new();
    let dir_of = |p: PathBuf, want: &mut Vec<(PathBuf, bool)>| {
        if let Some(d) = p.parent() {
            want.push((d.to_path_buf(), false));
        }
    };
    for t in &cfg.types {
        for s in &t.sources {
            match s {
                SourceDef::Files { pattern, .. } | SourceDef::Dirs { pattern, .. } => {
                    for p in pattern.list() {
                        want.push((root.join(crate::util::glob_base(&p)), true));
                    }
                }
                SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => dir_of(root.join(path), &mut want),
                SourceDef::Events(e) => dir_of(root.join(&e.path), &mut want),
                SourceDef::Inline { .. } => {}
            }
        }
    }
    for b in &cfg.bundles {
        for c in &b.cases {
            for p in &c.pick_docs {
                dir_of(root.join(p), &mut want);
            }
        }
    }
    if let Some(r) = &cfg.resources {
        dir_of(root.join(&r.registry), &mut want);
    }
    if let Some(w) = &cfg.wiki {
        for p in w.pages.list() {
            want.push((root.join(crate::util::glob_base(&p)), true));
        }
    }
    if let Some(m) = &cfg.memory {
        want.push((root.join(m.path.trim_end_matches('/')), true));
        if let Some(d) = m.export_dir() {
            want.push((root.join(d), true));
        }
    }
    dir_of(ws.config_path.clone(), &mut want);
    // folders that do not exist yet: watch the nearest existing parent
    let mut out: Vec<(PathBuf, bool)> = Vec::new();
    for (p, rec) in want {
        let (p, rec) = if p.is_dir() {
            (p, rec)
        } else {
            let mut q = p.as_path();
            while let Some(parent) = q.parent() {
                q = parent;
                if q.is_dir() {
                    break;
                }
            }
            if !q.is_dir() {
                continue;
            }
            (q.to_path_buf(), false)
        };
        match out.iter_mut().find(|(x, _)| *x == p) {
            Some(e) => e.1 |= rec,
            None => out.push((p, rec)),
        }
    }
    // a folder under a recursive one is already covered
    let rec: Vec<PathBuf> = out.iter().filter(|(_, r)| *r).map(|(p, _)| p.clone()).collect();
    out.retain(|(p, _)| !rec.iter().any(|r| r != p && p.starts_with(r)));
    out.sort();
    out
}
