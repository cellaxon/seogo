//! Workspace: configuration, memory store + cached graph snapshot, refreshed by an mtime
//! check on every call or, in a server, by a file watcher ([`crate::watch`]).
//! `store/build.rs` makes a snapshot, `store/publish.rs` decides which one is shown.

use crate::config::{Config, SourceDef};
use crate::graph::Graph;
use crate::inputs::Inputs;
use crate::memory::{self, MemoryItem, MemoryService};
use crate::util;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

mod build;
mod publish;

use build::Last;
use publish::Own;
pub use publish::fresh;
pub(crate) use publish::{Prepared, Written, going_on};

pub struct Snapshot {
    pub cfg: Arc<Config>,
    pub graph: Graph,
    pub load_ms: u128,
    pub loaded_at: String,
    /// What it was built from, to build it again with some files changed.
    pub(crate) inputs: Arc<Inputs>,
    memories: Arc<Vec<MemoryItem>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What [`Workspace::save_waiting_writes`] did not save.
#[derive(Default)]
pub struct Flushed {
    /// About writes that are not in the files.
    pub notes: Vec<String>,
    /// The report of a flush that did not save everything: the files are not
    /// complete, so nothing is pulled or pushed.
    pub left: Option<serde_json::Value>,
}

/// How often, and after which time each, a file that is not there is looked for
/// again: who replaces a file may remove it first.
const AWAY: [std::time::Duration; 3] = [std::time::Duration::from_millis(50), std::time::Duration::from_millis(150), std::time::Duration::from_millis(300)];

/// Begins the error of a request that needs the workspace while it cannot be loaded.
pub(crate) const UNREADABLE: &str = "the workspace cannot be read: ";

pub(crate) fn unreadable(e: String) -> String {
    if e.starts_with(UNREADABLE) { e } else { format!("{UNREADABLE}{e}") }
}

/// The error itself: of a write that is checked, it is the write that is wrong.
pub(crate) fn plain(e: String) -> String {
    e.strip_prefix(UNREADABLE).map_or(e.clone(), String::from)
}

type Cached<K, V> = Mutex<Option<(K, V)>>;

pub struct Workspace {
    pub root: PathBuf,
    pub config_path: PathBuf,
    cache: Cached<u64, Result<Arc<Snapshot>, String>>,
    /// While `cache` holds an error: the last snapshot that was good, with
    /// what was written since. Reads go on with it ([`Workspace::going_on`]).
    good: Mutex<Option<Arc<Snapshot>>>,
    cfg_cache: Cached<(u128, u64), Arc<Config>>,
    memory: Cached<String, Arc<MemoryService>>,
    /// Hold the memory store presence lock (servers do, CLI tools do not).
    pub hold_memory: bool,
    /// One reload at a time.
    reload: Mutex<()>,
    /// What the last reload read.
    inputs: Mutex<Arc<Inputs>>,
    /// What the last good reload gave, for one that looks only at the paths
    /// that changed since. None: the next one checks everything.
    last: Mutex<Option<Last>>,
    own: Mutex<Own>,
    /// Files this process wrote since the last check, by relative path; the
    /// memory folder for memory entries, "" for nobody knows which.
    wrote: Mutex<std::collections::BTreeSet<String>>,
    /// Paths the last check looked at on disk.
    looked: std::sync::atomic::AtomicUsize,
    /// Writes that are answered but not in the files yet. Whatever looks at a
    /// file they change goes through [`Workspace::read_file`] or a load.
    waiting: crate::waiting::Shared,
    /// The layer was read from the log of another process.
    borrowed: std::sync::atomic::AtomicBool,
    /// How often this process has that log itself now: then the layer is not read
    /// from it, also not by a thread that began to before.
    own_log: std::sync::atomic::AtomicUsize,
    /// What the audit log says of the writes in that log.
    noted: Mutex<crate::saver::Known>,
    /// How often what waits there was found to be something else, and how often at the
    /// last load.
    log_turn: std::sync::atomic::AtomicUsize,
    laid_turn: std::sync::atomic::AtomicUsize,
    /// Why this server cannot take in writes yet, while it goes on trying.
    starts_later: Mutex<Option<String>>,
    /// Who takes in writes and saves them later, when this process does
    /// ([`crate::saver`]).
    saver: std::sync::OnceLock<Arc<crate::saver::Saver>>,
    /// Held while a new snapshot is put in place, by a reload or a write.
    /// Nobody waits for the files of the whole workspace while holding it.
    publish: Mutex<()>,
    /// seogo wrote since the last check.
    self_dirty: std::sync::atomic::AtomicBool,
    /// Since when the files cannot be loaded, and when they are tried again.
    failed: Mutex<Option<publish::Failed>>,
    /// The audit log up to here is in the snapshots of this process: writes
    /// other processes noted after it may be missing.
    audit_seen: Mutex<crate::audit::Seen>,
    /// The file watcher of a server ([`crate::watch`]).
    watch: std::sync::OnceLock<Arc<crate::watch::Watch>>,
    /// Background work that waits for idle time ([`crate::idle`]).
    scheduler: std::sync::OnceLock<Arc<crate::idle::Scheduler>>,
}

impl Workspace {
    pub fn open(root: &Path, config: Option<&Path>) -> Result<Workspace, String> {
        let root = root.canonicalize().map_err(|e| format!("workspace {}: {e}", root.display()))?;
        let config_path = match config {
            Some(c) if c.is_absolute() => c.to_path_buf(),
            Some(c) => std::env::current_dir().map_err(|e| e.to_string())?.join(c),
            None => root.join("seogo.toml"),
        };
        // resolved like the root, so a config file inside the workspace is
        // recognised (and protected) whatever spelling --config used
        let config_path = config_path.canonicalize().unwrap_or(config_path);
        let ws = Workspace {
            root,
            config_path,
            cache: Mutex::new(None),
            good: Mutex::new(None),
            cfg_cache: Mutex::new(None),
            memory: Mutex::new(None),
            hold_memory: false,
            reload: Mutex::new(()),
            inputs: Default::default(),
            last: Default::default(),
            own: Default::default(),
            wrote: Default::default(),
            looked: Default::default(),
            waiting: Default::default(),
            borrowed: Default::default(),
            own_log: Default::default(),
            noted: Default::default(),
            log_turn: Default::default(),
            laid_turn: Default::default(),
            starts_later: Default::default(),
            saver: Default::default(),
            publish: Mutex::new(()),
            self_dirty: std::sync::atomic::AtomicBool::new(false),
            failed: Mutex::new(None),
            audit_seen: Default::default(),
            watch: std::sync::OnceLock::new(),
            scheduler: std::sync::OnceLock::new(),
        };
        // before the first load, so nothing falls in between
        let cfg = ws.config()?;
        ws.seen_all(&cfg);
        Ok(ws)
    }

    pub fn config(&self) -> Result<Arc<Config>, String> {
        let mut r = self.read_config();
        if r.is_ok() {
            return r;
        }
        let Some(known) = lock(&self.cfg_cache).as_ref().map(|(_, cfg)| cfg.clone()) else { return r };
        if publish::goes_on() {
            return Ok(known);
        }
        // somebody may be replacing it
        for pause in AWAY {
            if r.is_ok() || self.config_path.is_file() {
                break;
            }
            std::thread::sleep(pause);
            r = self.read_config();
        }
        r
    }

    fn read_config(&self) -> Result<Arc<Config>, String> {
        let st = util::stamp(&self.config_path);
        let mut c = self.cfg_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((s, cfg)) = c.as_ref()
            && *s == st
        {
            return Ok(cfg.clone());
        }
        let mut cfg = Config::load_for(&self.root, &self.config_path)?;
        // token files default to files of this workspace only
        if cfg.server.token_file.trim().is_empty() {
            cfg.server.token_file = util::display_path(&crate::local::workspace_file(&self.root, "token"));
        }
        if cfg.permissions.room_tokens_file.is_none() {
            cfg.permissions.room_tokens_file = Some(util::display_path(&crate::local::workspace_file(&self.root, "rooms.toml")));
        }
        // the committed copy of a sqlite memory store is no source of nodes or
        // wiki pages
        if let Some(dir) = cfg.memory.as_ref().and_then(|m| m.export_dir()) {
            let name = dir.rsplit('/').next().unwrap_or(&dir).to_string();
            if !cfg.settings.exclude.contains(&name) {
                cfg.settings.exclude.push(name);
            }
        }
        // secrets live outside the workspace, so they are never committed
        for (key, f) in [("server.token_file", Some(&cfg.server.token_file)), ("permissions.room_tokens_file", cfg.permissions.room_tokens_file.as_ref())] {
            if let Some(f) = f
                && util::is_inside(&self.root, Path::new(&crate::perms::expand(f)))
            {
                return Err(format!("{key} ({f}) is inside the workspace; put it outside (the default is this computer's seogo config folder)"));
            }
        }
        let cfg = Arc::new(cfg);
        *c = Some((st, cfg.clone()));
        Ok(cfg)
    }

    /// Memory service for the configured store (None when not configured).
    pub fn memory(&self) -> Result<Option<Arc<MemoryService>>, String> {
        self.look_at_log();
        let cfg = self.config()?;
        let Some(m) = &cfg.memory else { return Ok(None) };
        // workspace-relative, no `..`, no symlinks on the way
        let path = crate::txn::safe_path(&self.root, m.path.trim_end_matches('/')).map_err(|e| format!("memory.path must be inside the workspace: {e}"))?;
        self.guard_memory_path(&cfg, &path)?;
        memory::guard_location(&path, &cfg.settings.protected_paths)?;
        // every setting the service is built from: a changed tag list, limit
        // or time zone must not keep serving the old rules
        let private = crate::private::owners(&cfg);
        let fence = crate::private::Fence::of(&self.root, &cfg);
        let key = format!("{}|{m:?}|{}|{private:?}", path.display(), cfg.settings.utc_offset_hours);
        let mut slot = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, svc)) = slot.as_ref()
            && *k == key
        {
            return Ok(Some(svc.clone()));
        }
        // a store being replaced writes what it still holds first
        if let Some((_, old)) = slot.take()
            && let Err(e) = old.backend.flush()
        {
            eprintln!("seogo: memory sync: {e}");
        }
        let owner_type = (m.owner_types.len() == 1).then(|| m.owner_types[0].clone());
        let mut svc = if m.backend == "sqlite" {
            // servers: the presence lock first (a migration must not run
            // meanwhile), and a copy in memory, written to the file when idle
            let presence = self.hold_memory.then(|| memory::hold_presence(&m.backend, &path)).transpose()?;
            let fresh = !path.exists();
            let backend: Box<dyn memory::Backend> = if m.sqlite_sync == "idle" && self.hold_memory {
                let b = memory::sqlite_mem::MemSqliteStore::open(&path)?;
                self.scheduler().register(b.idle_job(crate::calllog::CallLog::open_default().map(Arc::new)));
                Box::new(b)
            } else {
                memory::open(&m.backend, &path)?
            };
            // git carries a copy of the entries as files (`seogo commit`)
            let backend = memory::export::Exported::fenced(backend, &path, owner_type, fresh, fence)?;
            MemoryService::with_presence(Box::new(backend), m, cfg.settings.utc_offset_hours, presence)
        } else {
            memory::parse_spec(&format!("{}:{}", m.backend, path.display()))?;
            let store = memory::markdown::MarkdownStore::open_typed(&path, &m.active_heading, &m.archived_heading, owner_type)?;
            MemoryService::new(Box::new(store.over(&self.root, self.waiting.clone(), fence)), m, cfg.settings.utc_offset_hours, self.hold_memory)?
        };
        svc.private = private;
        let svc = Arc::new(svc);
        *slot = Some((key, svc.clone()));
        Ok(Some(svc))
    }

    /// Become the writer for a command, after every answered write is saved.
    pub fn write_lock(&self) -> Result<crate::writer::Held, String> {
        crate::accept::settled(self, crate::saver::PATIENCE).map_err(|e| format!("{e}; nothing was written"))?;
        crate::txn::write_lock(&self.root)
    }

    /// Save every accepted write that is still waiting, before the workspace's
    /// files are committed. This is the one place that knows where writes
    /// can wait: the accept log ([`crate::saver`], also of another process), the
    /// queue in `.seogo/local/pending/` and what a store of
    /// this process holds in memory. (What *other* processes hold for a store
    /// is read by [`memory::Backend::accepted`].)
    pub fn save_waiting_writes(&self) -> Result<Flushed, String> {
        let mut out = Flushed::default();
        match crate::saver::settle(self, crate::saver::PATIENCE) {
            Ok(None) => {}
            Ok(Some(r)) => {
                if let Some(n) = r["set_aside"].as_u64() {
                    out.notes.push(format!("{n} answered write(s) met a change of someone else and are kept in .seogo/local/conflicts/, not in the files"));
                }
                out.left = crate::saver::holds_back_push(&r).then_some(r);
            }
            Err(e) => out.left = Some(serde_json::json!({"ok": false, "error": e})),
        }
        out.notes.extend(crate::saver::damaged_note(&self.root));
        self.save_waiting_memory(&mut out.notes)?;
        Ok(out)
    }

    fn save_waiting_memory(&self, notes: &mut Vec<String>) -> Result<(), String> {
        let cfg = self.config()?;
        let Some(m) = cfg.memory.as_ref().filter(|m| m.backend == "sqlite") else { return Ok(()) };
        if !m.read_only && !crate::pending::files(&self.root).is_empty() {
            let r = crate::pending::apply(self);
            let left = r["left"].as_u64().unwrap_or(0);
            if left > 0 {
                notes.push(format!("{left} queued memory entr(ies) could not be written and are not in this commit; `seogo memory pending` shows why"));
            }
        }
        if let Some(svc) = self.memory()? {
            svc.backend.flush()?;
        }
        Ok(())
    }

    /// Server shutdown: write memory changes a server holds in memory to the
    /// store and close it (a later call opens it again). Does nothing for
    /// stores that write straight away.
    pub fn close_memory(&self) {
        let svc = self.memory.lock().unwrap_or_else(|e| e.into_inner()).take().map(|(_, s)| s);
        if let Some(svc) = svc {
            if let Err(e) = svc.backend.flush() {
                eprintln!("seogo: memory sync: {e}");
            }
            // the last holder closes the store: its pending and status files go
            drop(svc);
        }
    }

    /// Sync state of the memory store, when it writes to its file later.
    pub fn memory_sync_status(&self) -> Option<serde_json::Value> {
        self.memory.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|(_, s)| s.backend.sync_status())
    }

    /// The memory store must not live inside a source folder of the graph.
    fn guard_memory_path(&self, cfg: &Config, path: &Path) -> Result<(), String> {
        let rel = util::rel(&self.root, path);
        if rel.starts_with("..") || Path::new(&rel).is_absolute() {
            return Err("memory.path must be inside the workspace".into());
        }
        for t in &cfg.types {
            for s in &t.sources {
                let bases: Vec<String> = match s {
                    SourceDef::Files { pattern, .. } | SourceDef::Dirs { pattern, .. } => pattern.list().iter().map(|p| util::glob_base(p)).collect(),
                    SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => vec![path.clone()],
                    SourceDef::Events(e) => vec![e.path.clone()],
                    SourceDef::Inline { .. } => vec![],
                };
                for b in bases {
                    if b.is_empty() {
                        continue;
                    }
                    if rel == b || rel.starts_with(&format!("{b}/")) {
                        return Err(format!("memory.path {rel} is inside source folder {b}; choose a separate folder"));
                    }
                }
            }
        }
        Ok(())
    }

    /// The idle scheduler of this workspace (created on first use with this
    /// PC's `[idle]` settings). Background jobs register here; servers mark
    /// their calls with [`crate::idle::Scheduler::call_guard`].
    pub fn scheduler(&self) -> &Arc<crate::idle::Scheduler> {
        self.scheduler.get_or_init(|| crate::idle::Scheduler::new(crate::idle::Settings::for_workspace(&self.root)))
    }

    /// Use this scheduler instead of one with this PC's settings (before
    /// first use). False when the workspace already has one.
    pub fn set_scheduler(&self, s: Arc<crate::idle::Scheduler>) -> bool {
        self.scheduler.set(s).is_ok()
    }

    /// Who saves accepted writes in this process, if it accepts any.
    pub fn saver(&self) -> Option<&Arc<crate::saver::Saver>> {
        self.saver.get()
    }

    pub(crate) fn set_saver(&self, s: Arc<crate::saver::Saver>) -> bool {
        self.saver.set(s).is_ok()
    }

    pub(crate) fn starts_later(&self) -> Option<String> {
        self.starts_later.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn set_starts_later(&self, why: Option<String>) {
        *self.starts_later.lock().unwrap_or_else(|e| e.into_inner()) = why;
    }

    /// Another reason, unless it was told to stop trying.
    pub(crate) fn still_starts_later(&self, why: String) {
        let mut now = self.starts_later.lock().unwrap_or_else(|e| e.into_inner());
        *now = now.take().map(|_| why);
    }

    /// The watcher, when this workspace has one.
    pub fn watcher(&self) -> Option<&Arc<crate::watch::Watch>> {
        self.watch.get()
    }

    pub(crate) fn set_watcher(&self, w: Arc<crate::watch::Watch>) -> bool {
        self.watch.set(w).is_ok()
    }

    /// Paths whose time and size the last check asked the disk for.
    pub fn paths_looked_at(&self) -> usize {
        self.looked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Files the last reload read from disk (the others had not changed).
    pub fn files_read(&self) -> usize {
        lock(&self.inputs).read
    }
}
