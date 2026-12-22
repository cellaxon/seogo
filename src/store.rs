//! Workspace: configuration + cached graph snapshot, refreshed by an mtime
//! check on every call or, in a server, by a file watcher ([`crate::watch`]).

use crate::config::{Config, SourceDef};
use crate::graph::Graph;
use crate::memory::{self, MemoryService};
use crate::util;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct Snapshot {
    pub cfg: Arc<Config>,
    pub graph: Graph,
    pub load_ms: u128,
    pub loaded_at: String,
}

type Cached<K, V> = Mutex<Option<(K, V)>>;

pub struct Workspace {
    pub root: PathBuf,
    pub config_path: PathBuf,
    cache: Cached<u64, Result<Arc<Snapshot>, String>>,
    cfg_cache: Cached<(u128, u64), Arc<Config>>,
    memory: Cached<String, Arc<MemoryService>>,
    /// Hold the memory store presence lock (servers do, CLI tools do not).
    pub hold_memory: bool,
    /// One reload at a time.
    reload: Mutex<()>,
    /// Texts kept between reloads.
    texts: Arc<crate::textcache::TextCache>,
    /// seogo wrote since the last check.
    self_dirty: std::sync::atomic::AtomicBool,
    /// The file watcher of a server ([`crate::watch`]).
    watch: std::sync::OnceLock<Arc<crate::watch::Watch>>,
    /// Background work that waits for idle time ([`crate::idle`]).
    scheduler: std::sync::OnceLock<Arc<crate::idle::Scheduler>>,
}

thread_local! {
    /// Set while a write tool runs: its snapshots are always checked.
    static FRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with snapshots that are checked against the files first, even
/// when a watcher serves reads from memory (write tools and approval gates
/// must not plan on a snapshot that misses an outside change).
pub fn fresh<T>(f: impl FnOnce() -> T) -> T {
    let before = FRESH.with(|x| x.replace(true));
    let r = f();
    FRESH.with(|x| x.set(before));
    r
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
            cfg_cache: Mutex::new(None),
            memory: Mutex::new(None),
            hold_memory: false,
            reload: Mutex::new(()),
            texts: Default::default(),
            self_dirty: std::sync::atomic::AtomicBool::new(false),
            watch: std::sync::OnceLock::new(),
            scheduler: std::sync::OnceLock::new(),
        };
        ws.config()?;
        Ok(ws)
    }

    pub fn config(&self) -> Result<Arc<Config>, String> {
        let st = util::stamp(&self.config_path);
        let mut c = self.cfg_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((s, cfg)) = c.as_ref()
            && *s == st
        {
            return Ok(cfg.clone());
        }
        let mut cfg = Config::load(&self.config_path)?;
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
                return Err(format!("{key} ({f}) is inside the workspace; put it outside (the default is this PC's seogo config folder)"));
            }
        }
        let cfg = Arc::new(cfg);
        *c = Some((st, cfg.clone()));
        Ok(cfg)
    }

    /// Memory service for the configured store (None when not configured).
    pub fn memory(&self) -> Result<Option<Arc<MemoryService>>, String> {
        let cfg = self.config()?;
        let Some(m) = &cfg.memory else { return Ok(None) };
        // workspace-relative, no `..`, no symlinks on the way
        let path = crate::txn::safe_path(&self.root, m.path.trim_end_matches('/')).map_err(|e| format!("memory.path must be inside the workspace: {e}"))?;
        self.guard_memory_path(&cfg, &path)?;
        memory::guard_location(&path, &cfg.settings.protected_paths)?;
        // every setting the service is built from: a changed tag list, limit
        // or time zone must not keep serving the old rules
        let key = format!("{}|{m:?}|{}", path.display(), cfg.settings.utc_offset_hours);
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
        let svc = if m.backend == "sqlite" {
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
            let backend = memory::export::Exported::open(backend, &path, owner_type, fresh)?;
            MemoryService::with_presence(Box::new(backend), m, cfg.settings.utc_offset_hours, presence)
        } else {
            let backend = memory::open_typed(&m.backend, &path, &m.active_heading, &m.archived_heading, owner_type)?;
            MemoryService::new(backend, m, cfg.settings.utc_offset_hours, self.hold_memory)?
        };
        let svc = Arc::new(svc);
        *slot = Some((key, svc.clone()));
        Ok(Some(svc))
    }

    /// Save every accepted write that is still waiting, before the workspace's
    /// files are committed. This is the one place that knows where writes
    /// can wait: the queue in `.seogo/local/pending/` and what a store of
    /// this process holds in memory. (What *other* processes hold for a store
    /// is read by [`memory::Backend::accepted`].) A Markdown store writes
    /// straight away, so nothing happens for it. Returns notes about writes
    /// that still wait.
    pub fn save_waiting_writes(&self) -> Result<Vec<String>, String> {
        let cfg = self.config()?;
        let Some(m) = cfg.memory.as_ref().filter(|m| m.backend == "sqlite") else { return Ok(Vec::new()) };
        let mut notes = Vec::new();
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
        Ok(notes)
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

    /// Cheap signature of every source the graph depends on.
    pub fn signature(&self, cfg: &Config) -> u64 {
        let mut s = String::new();
        let st = |p: &Path, s: &mut String| {
            let (t, l) = util::stamp(p);
            s.push_str(&format!("{}:{t}:{l};", p.display()));
        };
        st(&self.config_path, &mut s);
        let ex = &cfg.settings.exclude;
        for t in &cfg.types {
            for src in &t.sources {
                match src {
                    SourceDef::Files { pattern, .. } => {
                        for p in pattern.list() {
                            for f in util::walk_glob(&self.root, &p, ex, false).unwrap_or_default() {
                                st(&f, &mut s);
                            }
                        }
                    }
                    SourceDef::Dirs { pattern, docs, detail, .. } => {
                        for p in pattern.list() {
                            for d in util::walk_glob(&self.root, &p, ex, true).unwrap_or_default() {
                                st(&d, &mut s);
                                for doc in docs {
                                    st(&d.join(doc), &mut s);
                                }
                                for g in detail {
                                    for f in util::walk_glob(&d, g, ex, false).unwrap_or_default() {
                                        st(&f, &mut s);
                                    }
                                    // folder listing for new detail files
                                    let base = util::glob_base(g);
                                    if !base.is_empty() {
                                        st(&d.join(base), &mut s);
                                    }
                                }
                            }
                        }
                    }
                    SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => st(&self.root.join(path), &mut s),
                    SourceDef::Events(e) => st(&self.root.join(&e.path), &mut s),
                    SourceDef::Inline { .. } => {}
                }
            }
        }
        for b in &cfg.bundles {
            for c in &b.cases {
                for p in &c.pick_docs {
                    st(&self.root.join(p), &mut s);
                }
            }
        }
        if let Some(r) = &cfg.resources {
            st(&self.root.join(&r.registry), &mut s);
        }
        // wiki pages (edited by people or other tools)
        if let Some(w) = &cfg.wiki {
            for p in w.pages.list() {
                for f in util::walk_glob(&self.root, &p, ex, false).unwrap_or_default() {
                    st(&f, &mut s);
                }
            }
        }
        if let Ok(Some(m)) = self.memory() {
            s.push_str(&m.backend.signature());
        }
        util::fnv64(s.as_bytes())
    }

    /// The current snapshot.
    ///
    /// Without a watcher (the CLI, or a server whose watcher could not start)
    /// every call checks the sources (path, mtime and size of every file) and
    /// reloads when anything changed. With a watcher ([`crate::watch`]) a read
    /// gets the last loaded snapshot at once; changes are applied in the
    /// background. Inside [`fresh`] (write tools) the check always runs.
    pub fn snapshot(&self) -> Result<Arc<Snapshot>, String> {
        if !FRESH.with(|f| f.get())
            && self.watch.get().is_some_and(|w| w.active())
            && let Some((_, r)) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        {
            return r.clone();
        }
        self.refresh().map(|(r, _)| r)?
    }

    /// Check the sources and reload when they changed. Returns the snapshot
    /// and whether it was reloaded. One reload runs at a time; with a watcher,
    /// reads do not wait for it.
    pub fn refresh(&self) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        let _one = crate::calllog::phase("snapshot.wait", || self.reload.lock().unwrap_or_else(|e| e.into_inner()));
        // after seogo's own write, reload even when mtime and size look the
        // same; a write after this point sets the flag again
        let forced = self.self_dirty.swap(false, std::sync::atomic::Ordering::SeqCst);
        let cfg = crate::calllog::phase("snapshot.config", || self.config())?;
        let sig = crate::calllog::phase("snapshot.signature", || self.signature(&cfg));
        if !forced
            && let Some((s, r)) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            && *s == sig
        {
            return Ok((r.clone(), false));
        }
        #[cfg(feature = "fault-injection")]
        if let Some(w) = self.watch.get() {
            w.test_delay();
        }
        let r = crate::calllog::phase("snapshot.reload", || self.texts.during(|| self.load(cfg)));
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((sig, r.clone()));
        Ok((r, true))
    }

    /// After seogo's own writes: the next snapshot checks the sources. With a
    /// watcher the check runs now, in the writing call, so the next read
    /// sees the write.
    pub fn invalidate(&self) {
        self.self_dirty.store(true, std::sync::atomic::Ordering::SeqCst);
        if self.watch.get().is_some_and(|w| w.active()) {
            let _ = self.refresh();
        }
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

    /// The watcher, when this workspace has one.
    pub fn watcher(&self) -> Option<&Arc<crate::watch::Watch>> {
        self.watch.get()
    }

    pub(crate) fn set_watcher(&self, w: Arc<crate::watch::Watch>) -> bool {
        self.watch.set(w).is_ok()
    }

    /// Files the last reload read from disk (the others had not changed).
    pub fn files_read(&self) -> usize {
        self.texts.last_read()
    }

    /// The loaded snapshot, if any, without checking the sources.
    pub fn loaded(&self) -> Option<Result<Arc<Snapshot>, String>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, r)| r.clone())
    }

    fn load(&self, cfg: Arc<Config>) -> Result<Arc<Snapshot>, String> {
        let start = Instant::now();
        let mems = crate::calllog::phase("load.memory", || -> Result<_, String> {
            Ok(match self.memory()? {
                Some(m) => m.backend.all()?,
                None => Vec::new(),
            })
        })?;
        let graph = crate::calllog::phase("load.graph", || Graph::build(&cfg, &self.root, &mems))?;
        Ok(Arc::new(Snapshot { cfg, graph, load_ms: start.elapsed().as_millis(), loaded_at: util::now_rfc3339() }))
    }
}
