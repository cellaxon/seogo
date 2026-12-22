//! Background work that waits until the server is idle.
//!
//! A server keeps some work out of the request path: applying file changes
//! made outside seogo ([`crate::watch`]), and any later job of the same kind
//! (for example syncing an in-memory store to its file). Each such job
//! implements [`IdleJob`] and is registered with the one [`Scheduler`] of a
//! workspace. The scheduler runs a job when it has work waiting and either
//! no call has run for [`Settings::quiet`], or the oldest waiting work is
//! [`Settings::max_delay`] old (so a busy server still catches up). While
//! idle it also runs every job once per [`Settings::full_check`] (a safety
//! net for missed changes). One thread runs the jobs one after another.
//!
//! Settings come from this PC's local config `[idle]`
//! (`quiet_ms`, `max_delay_ms`, `full_check_minutes`, `watch`) and the
//! environment (`SEOGO_IDLE_QUIET_MS`, `SEOGO_IDLE_MAX_DELAY_MS`,
//! `SEOGO_WATCH=off`); none of them is in the workspace, so a clone works
//! the same on every PC with the defaults.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// When idle work runs.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Run waiting work after this long without a call (default 2 s: a burst
    /// of calls or writes is over before the work starts).
    pub quiet: Duration,
    /// Run waiting work at the latest this long after it arrived, even when
    /// calls keep coming (default 30 s: under common client timeouts, long
    /// enough to batch a burst).
    pub max_delay: Duration,
    /// Run every job this often while idle, waiting work or not (default 10
    /// min).
    pub full_check: Duration,
    /// Use a file watcher for outside changes (default true; false checks
    /// every source on every call).
    pub watch: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { quiet: Duration::from_secs(2), max_delay: Duration::from_secs(30), full_check: Duration::from_secs(600), watch: true }
    }
}

impl Settings {
    /// Defaults, then this PC's local config `[idle]`, then the environment.
    pub fn for_workspace(root: &Path) -> Settings {
        let mut s = Settings::default();
        if let Ok(local) = crate::local::load(root)
            && let Some(i) = local.idle
        {
            if let Some(ms) = i.quiet_ms {
                s.quiet = Duration::from_millis(ms);
            }
            if let Some(ms) = i.max_delay_ms {
                s.max_delay = Duration::from_millis(ms);
            }
            if let Some(m) = i.full_check_minutes {
                s.full_check = Duration::from_secs(m.max(1) * 60);
            }
            if let Some(w) = i.watch {
                s.watch = w;
            }
        }
        let env_ms = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).map(Duration::from_millis);
        if let Some(d) = env_ms("SEOGO_IDLE_QUIET_MS") {
            s.quiet = d;
        }
        if let Some(d) = env_ms("SEOGO_IDLE_MAX_DELAY_MS") {
            s.max_delay = d;
        }
        if std::env::var("SEOGO_WATCH").is_ok_and(|v| v.eq_ignore_ascii_case("off") || v == "0") {
            s.watch = false;
        }
        s
    }
}

/// Work a job has waiting.
#[derive(Debug, Default, Clone, Copy)]
pub struct Waiting {
    /// Changes waiting (0: nothing to do).
    pub count: usize,
    /// When the oldest of them arrived.
    pub since: Option<Instant>,
    /// A call waits for it: run it now, busy or not.
    pub urgent: bool,
}

/// Why a job runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Work was waiting and the server was quiet.
    Idle,
    /// Work waited [`Settings::max_delay`] while the server stayed busy.
    MaxDelay,
    /// A call waits for the work ([`Waiting::urgent`]).
    Lookup,
    /// The periodic run while idle ([`Settings::full_check`]).
    Periodic,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Idle => "idle",
            Reason::MaxDelay => "max_delay",
            Reason::Lookup => "lookup",
            Reason::Periodic => "periodic",
        }
    }
}

/// Work done in the background when the server is idle.
pub trait IdleJob: Send + Sync {
    /// A short name (logs, status).
    fn name(&self) -> &'static str;
    /// What is waiting now.
    fn waiting(&self) -> Waiting;
    /// Do the work. Called on the scheduler thread, never concurrently.
    fn run(&self, reason: Reason);
    /// Called on every tick (about ten times a second, and at once when
    /// woken): cheap upkeep such as renewing a watch. `idle`: no call runs
    /// and none ran for [`Settings::quiet`].
    fn tick(&self, idle: bool) {
        let _ = idle;
    }
}

/// The idle scheduler of one workspace (see the module docs).
pub struct Scheduler {
    pub settings: Settings,
    active: AtomicUsize,
    last_call: Mutex<Instant>,
    wake: Condvar,
    jobs: Mutex<Vec<(Arc<dyn IdleJob>, Instant)>>,
    started: std::sync::Once,
}

/// A call in progress; the server is idle when none is.
pub struct CallGuard(Arc<Scheduler>);

impl Drop for CallGuard {
    fn drop(&mut self) {
        *self.0.last_call.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        self.0.active.fetch_sub(1, Ordering::SeqCst);
        self.0.wake.notify_all();
    }
}

impl Scheduler {
    pub fn new(settings: Settings) -> Arc<Scheduler> {
        Arc::new(Scheduler {
            settings,
            active: AtomicUsize::new(0),
            last_call: Mutex::new(Instant::now()),
            wake: Condvar::new(),
            jobs: Mutex::new(Vec::new()),
            started: std::sync::Once::new(),
        })
    }

    /// Mark a call in progress until the guard is dropped.
    pub fn call_guard(self: &Arc<Self>) -> CallGuard {
        self.active.fetch_add(1, Ordering::SeqCst);
        CallGuard(self.clone())
    }

    /// No call runs and none ran for [`Settings::quiet`].
    pub fn idle(&self) -> bool {
        self.active.load(Ordering::SeqCst) == 0 && self.last_call.lock().unwrap_or_else(|e| e.into_inner()).elapsed() >= self.settings.quiet
    }

    /// How long no call has run (None: one runs now).
    pub fn quiet_for(&self) -> Option<Duration> {
        let last = self.last_call.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
        (self.active.load(Ordering::SeqCst) == 0).then_some(last)
    }

    /// Add a job; the scheduler thread starts with the first one.
    pub fn register(self: &Arc<Self>, job: Arc<dyn IdleJob>) {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).push((job, Instant::now()));
        self.started.call_once(|| {
            let weak = Arc::downgrade(self);
            let _ = std::thread::Builder::new().name("seogo-idle".into()).spawn(move || run_loop(weak));
        });
        self.wake.notify_all();
    }

    /// Wake the thread now (new work arrived).
    pub fn notify(&self) {
        self.wake.notify_all();
    }

    /// One pass: tick every job and run those that are due. Returns whether
    /// any ran.
    fn pass(&self) -> bool {
        let idle = self.idle();
        let jobs: Vec<(Arc<dyn IdleJob>, Instant)> = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut ran = false;
        for (i, (job, last)) in jobs.iter().enumerate() {
            job.tick(idle);
            let w = job.waiting();
            let reason = if w.count > 0 && idle {
                Some(Reason::Idle)
            } else if w.count > 0 && w.since.is_some_and(|t| t.elapsed() >= self.settings.max_delay) {
                Some(Reason::MaxDelay)
            } else if w.count > 0 && w.urgent {
                Some(Reason::Lookup)
            } else if idle && last.elapsed() >= self.settings.full_check {
                Some(Reason::Periodic)
            } else {
                None
            };
            if let Some(r) = reason {
                job.run(r);
                ran = true;
                if let Some(slot) = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get_mut(i) {
                    slot.1 = Instant::now();
                }
            }
        }
        ran
    }
}

fn run_loop(s: Weak<Scheduler>) {
    loop {
        let Some(s) = s.upgrade() else { return };
        if !s.pass() {
            let g = s.last_call.lock().unwrap_or_else(|e| e.into_inner());
            let _ = s.wake.wait_timeout(g, Duration::from_millis(100));
        }
    }
}
