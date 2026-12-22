//! Workspace: configuration + cached graph snapshot, refreshed by an mtime
//! check on every call or, in a server, by a file watcher ([`crate::watch`]).

use crate::config::{Config, SourceDef};
use crate::graph::Graph;
use crate::inputs::{self, Changes, Inputs};
use crate::memory::{self, MemoryItem, MemoryService};
use crate::util;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Instant;

pub struct Snapshot {
    pub cfg: Arc<Config>,
    pub graph: Graph,
    pub load_ms: u128,
    pub loaded_at: String,
    /// What it was built from, to build it again with some files changed.
    pub(crate) inputs: Arc<Inputs>,
    memories: Arc<Vec<MemoryItem>>,
}

/// One write of this process: what the files hold now.
#[derive(Default)]
pub(crate) struct Written {
    /// (workspace-relative path, content; None = removed)
    pub files: Vec<(String, Option<Vec<u8>>)>,
    pub memories: Vec<MemoryItem>,
}

/// This process's writes that a snapshot may not have yet.
#[derive(Default)]
struct Own {
    /// Number of the latest write.
    seq: u64,
    /// The published snapshot has every write up to this one.
    published: u64,
    /// The running reload started after this write.
    reload_from: Option<u64>,
    writes: Vec<(u64, Written)>,
}

/// A snapshot built for a write before it was made ([`crate::write::check_plan`]):
/// (the snapshot it started from, the result).
pub(crate) type Prepared = (Arc<Snapshot>, Arc<Snapshot>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
    /// What the last reload read.
    inputs: Mutex<Arc<Inputs>>,
    own: Mutex<Own>,
    /// Held while a new snapshot is put in place, by a reload or a write.
    /// Nobody waits for the files of the whole workspace while holding it.
    publish: Mutex<()>,
    /// seogo wrote since the last check.
    self_dirty: std::sync::atomic::AtomicBool,
    /// The audit log up to here (bytes) is in the snapshots of this process:
    /// writes other processes noted after it may be missing.
    audit_seen: std::sync::atomic::AtomicU64,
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
/// when a watcher serves reads from memory (`workspace_check`). Write tools
/// do not wait for that: they check the files they change ([`crate::accept`]).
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
            inputs: Default::default(),
            own: Default::default(),
            publish: Mutex::new(()),
            self_dirty: std::sync::atomic::AtomicBool::new(false),
            audit_seen: Default::default(),
            watch: std::sync::OnceLock::new(),
            scheduler: std::sync::OnceLock::new(),
        };
        // before the first load, so nothing falls in between
        let cfg = ws.config()?;
        ws.audit_seen.store(ws.audit_len(&cfg), Ordering::SeqCst);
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
    /// background. Inside [`fresh`] the check always runs. A write tool gets
    /// the snapshot it plans on ([`crate::accept::op`]).
    pub fn snapshot(&self) -> Result<Arc<Snapshot>, String> {
        if let Some(s) = crate::accept::base() {
            return Ok(s);
        }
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
        let _one = crate::calllog::phase("snapshot.wait", || lock(&self.reload));
        self.refresh_locked()
    }

    /// [`Workspace::refresh`] for a write: None when another reload runs or
    /// `until` passed first.
    fn refresh_until(&self, until: Instant) -> Option<Result<Arc<Snapshot>, String>> {
        let _one = match self.reload.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        inputs::until(Some(until), || {
            let r = self.refresh_locked();
            if inputs::expired() { None } else { Some(r.and_then(|(r, _)| r)) }
        })
    }

    fn refresh_locked(&self) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        /// The reload is over, also when it fails or panics.
        struct End<'a>(&'a Workspace);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                lock(&self.0.own).reload_from = None;
            }
        }
        // after seogo's own write, reload even when mtime and size look the
        // same; a write after this point sets the flag again
        let forced = self.self_dirty.swap(false, Ordering::SeqCst);
        let from = {
            let mut own = lock(&self.own);
            own.reload_from = Some(own.seq);
            own.seq
        };
        let _end = End(self);
        let cfg = crate::calllog::phase("snapshot.config", || self.config())?;
        let sig = crate::calllog::phase("snapshot.signature", || self.signature(&cfg));
        if !forced
            && !inputs::expired()
            && let Some((s, r)) = lock(&self.cache).as_ref()
            && *s == sig
        {
            return Ok((r.clone(), false));
        }
        #[cfg(feature = "fault-injection")]
        if let Some(w) = self.watch.get() {
            w.test_delay(false);
        }
        let r = crate::calllog::phase("snapshot.reload", || self.load(&cfg));
        if inputs::expired() {
            // cut short: what was read is not the workspace
            self.self_dirty.store(true, Ordering::SeqCst);
            return Err("the reload was cut short".into());
        }
        #[cfg(feature = "fault-injection")]
        if let Some(w) = self.watch.get() {
            w.test_delay(true);
        }
        Ok((self.publish_reload(&cfg, sig, r, from), true))
    }

    /// Put a reload in place. Writes this process made while it ran (after
    /// number `from`) are already in the published snapshot and may be missing
    /// from the reload: their files are read again first, so a write that was
    /// answered never disappears.
    fn publish_reload(&self, cfg: &Arc<Config>, sig: u64, mut r: Result<Arc<Snapshot>, String>, mut from: u64) -> Result<Arc<Snapshot>, String> {
        for round in 0.. {
            let mut publishing = Some(lock(&self.publish));
            let (upto, files, memories) = {
                let own = lock(&self.own);
                let late = || own.writes.iter().filter(|(n, _)| *n > from && *n <= own.published).map(|(_, w)| w);
                let files: std::collections::BTreeSet<String> = late().flat_map(|w| w.files.iter().map(|(p, _)| p.clone())).collect();
                (own.published, files, late().flat_map(|w| w.memories.clone()).collect::<Vec<_>>())
            };
            if upto > from {
                // read without holding up writes, but not forever
                if round < 3 {
                    publishing = None;
                }
                r = match &r {
                    Ok(s) => {
                        let now: Changes = files
                            .iter()
                            .map(|p| self.root.join(p))
                            .map(|p| {
                                let now = std::fs::read(&p).ok();
                                (p, now)
                            })
                            .collect();
                        self.view(s, cfg, now, &memories)
                    }
                    // it may have seen half of a write
                    Err(_) => self.load(cfg),
                };
                from = upto;
            }
            if publishing.is_some() {
                *lock(&self.cache) = Some((sig, r.clone()));
                let mut own = lock(&self.own);
                own.published = from;
                own.reload_from = None;
                own.trim();
                break;
            }
        }
        r
    }

    /// The snapshot a write plans on: (the loaded one, the same with the
    /// configuration as it is now). It does not wait for a reload another
    /// thread runs.
    pub(crate) fn write_base(&self) -> Result<Prepared, String> {
        let until = crate::accept::look_until(0.5);
        let loaded = match (self.loaded(), until) {
            // a watcher brings outside changes in
            (Some(r), _) if self.watch.get().is_some_and(|w| w.active()) => r?,
            // no watcher: look for changes, as every call does
            (Some(r), Some(t)) => self.refresh_until(t).unwrap_or(r)?,
            // the first load, or the command line: nothing to plan on without it
            _ => self.refresh()?.0?,
        };
        let cfg = self.config()?;
        let base = if Arc::ptr_eq(&cfg, &loaded.cfg) { loaded.clone() } else { self.view(&loaded, &cfg, Changes::new(), &[])? };
        Ok((loaded, base))
    }

    /// Have outside changes that wait loaded, within a write's time limit.
    /// False when nothing waits or it takes too long.
    pub(crate) fn catch_up(&self) -> bool {
        let Some(until) = crate::accept::look_until(0.9) else { return false };
        let left = || until.saturating_duration_since(Instant::now());
        crate::calllog::phase("write.catch_up", || match self.watch.get().filter(|w| w.active()) {
            Some(w) => w.pending() > 0 && w.catch_up(left()),
            None => {
                // another thread's reload may be the one to wait for
                while !left().is_zero() {
                    if self.refresh_until(until).is_some() {
                        return true;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                false
            }
        })
    }

    fn audit_len(&self, cfg: &Config) -> u64 {
        std::fs::metadata(self.root.join(&cfg.write.audit_log)).map_or(0, |m| m.len())
    }

    /// Files that other processes wrote and `base` does not have, as they are
    /// now. Asked with the writer lock held: a file made from the whole
    /// workspace (the page index) would otherwise leave out their new pages.
    pub(crate) fn others_wrote(&self, base: &Snapshot) -> Result<crate::accept::Files, String> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let rel = &base.cfg.write.audit_log;
        let (len, seen) = (self.audit_len(&base.cfg), self.audit_seen.load(Ordering::SeqCst));
        if len == seen {
            return Ok(Vec::new());
        }
        // shorter: another log, or one that was replaced
        let from = if len < seen { 0 } else { seen };
        let mut text = Vec::new();
        std::fs::File::open(self.root.join(rel))
            .and_then(|mut f| {
                f.seek(SeekFrom::Start(from))?;
                f.read_to_end(&mut text)
            })
            // moved away: this process starts a new one
            .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(0) } else { Err(e) })
            .map_err(|e| format!("{rel}: {e}"))?;
        let mut paths = std::collections::BTreeSet::new();
        // memory entries are not part of any file made from the whole workspace
        let memory = base.cfg.memory.as_ref().map(|m| m.path.trim_end_matches('/').to_string());
        for line in String::from_utf8_lossy(&text).lines() {
            let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            paths.extend(
                entry["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f["path"].as_str())
                    .filter(|p| !memory.as_ref().is_some_and(|m| crate::config::in_folder(p, m)))
                    .map(String::from),
            );
        }
        let mut files = Vec::new();
        for p in paths {
            // a path that cannot be used is no reason to stop every write
            let Ok(now) = crate::txn::Plan::read(&self.root, &p) else { continue };
            if !base.inputs.has(&self.root.join(&p), now.as_deref()) {
                files.push((p, now));
            }
        }
        Ok(files)
    }

    /// The published snapshot has every write noted so far. Called with the
    /// writer lock held.
    pub(crate) fn seen_all(&self, cfg: &Config) {
        self.audit_seen.store(self.audit_len(cfg), Ordering::SeqCst);
    }

    /// `base` with these files as they are now.
    pub(crate) fn with_files(&self, base: &Arc<Snapshot>, files: Vec<(String, Option<Vec<u8>>)>) -> Result<Arc<Snapshot>, String> {
        self.view(base, &base.cfg, files.into_iter().map(|(p, c)| (self.root.join(p), c)).collect(), &[])
    }

    /// Build `base` again with changed files and memory entries, from memory.
    fn view(&self, base: &Snapshot, cfg: &Arc<Config>, files: Changes, items: &[MemoryItem]) -> Result<Arc<Snapshot>, String> {
        let memories = match (items.is_empty(), self.memory()?) {
            // a database answers from its own memory or index
            (false, Some(m)) if m.backend.kind() != "markdown" => Arc::new(m.backend.all()?),
            (false, _) => {
                let mut all = base.memories.to_vec();
                items.iter().for_each(|m| memory::markdown::put_in_order(&mut all, m));
                Arc::new(all)
            }
            (true, _) => base.memories.clone(),
        };
        crate::calllog::phase("snapshot.in_memory", || self.build(cfg, inputs::From::Memory(base.inputs.clone(), files), || Ok(memories)).0)
    }

    /// Show a write of this process to the next read, whatever a reload is
    /// doing. `prepared` saves building the snapshot when nothing else changed
    /// since it was built. The files are read again in the background.
    pub(crate) fn wrote(&self, w: Written, prepared: Option<Prepared>) {
        let seq = {
            let mut own = lock(&self.own);
            own.seq += 1;
            let seq = own.seq;
            own.writes.push((seq, w));
            seq
        };
        self.self_dirty.store(true, Ordering::SeqCst);
        // the command line and tests without a server read again anyway
        if self.watch.get().is_some() || prepared.is_some() {
            self.publish_writes(seq, prepared);
        }
        if let Some(w) = self.watch.get() {
            w.own_write();
        }
    }

    fn publish_writes(&self, seq: u64, prepared: Option<Prepared>) {
        let _publishing = crate::calllog::phase("publish.wait", || lock(&self.publish));
        let (upto, files, memories) = {
            let own = lock(&self.own);
            if own.published >= seq {
                // a write that came later took this one along
                return;
            }
            let new = || own.writes.iter().filter(|(n, _)| *n > own.published).map(|(_, w)| w);
            let files: Changes = new().flat_map(|w| w.files.iter().map(|(p, c)| (self.root.join(p), c.clone()))).collect();
            (own.seq, files, new().flat_map(|w| w.memories.clone()).collect::<Vec<_>>())
        };
        let Some((sig, now)) = lock(&self.cache).clone() else { return };
        let alone = memories.is_empty() && lock(&self.own).published + 1 == upto;
        let new = match (now, prepared) {
            (Ok(s), Some((from, new))) if alone && Arc::ptr_eq(&s, &from) => Ok(new),
            (Ok(s), prepared) => self.view(&s, &s.cfg, files, &memories).or_else(|e| prepared.map(|p| p.1).ok_or(e)),
            // a reload that saw half of this write
            (Err(e), prepared) => prepared.map(|p| p.1).ok_or(e),
        };
        if let Ok(s) = new {
            *lock(&self.cache) = Some((sig, Ok(s)));
            let mut own = lock(&self.own);
            own.published = upto;
            own.trim();
        }
    }

    /// Have the files checked again soon (after a write that failed midway).
    pub(crate) fn recheck(&self) {
        self.self_dirty.store(true, Ordering::SeqCst);
        if let Some(w) = self.watch.get() {
            w.own_write();
        }
    }

    /// After a command changed files (sync, migrate): the next snapshot checks
    /// the sources. With a watcher the check runs now. Write tools use
    /// [`Workspace::wrote`] instead, which waits for no reload.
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
        lock(&self.inputs).read
    }

    /// The loaded snapshot, if any, without checking the sources.
    pub fn loaded(&self) -> Option<Result<Arc<Snapshot>, String>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, r)| r.clone())
    }

    /// Load everything from disk (unchanged files from the last load).
    fn load(&self, cfg: &Arc<Config>) -> Result<Arc<Snapshot>, String> {
        let last = lock(&self.inputs).clone();
        let (r, read) = self.build(cfg, inputs::From::Disk(last), || {
            crate::calllog::phase("load.memory", || {
                Ok(Arc::new(match self.memory()? {
                    Some(m) => m.backend.all()?,
                    None => Vec::new(),
                }))
            })
        });
        if !inputs::expired() {
            *lock(&self.inputs) = read;
        }
        r
    }

    fn build(
        &self,
        cfg: &Arc<Config>,
        from: inputs::From,
        memories: impl FnOnce() -> Result<Arc<Vec<MemoryItem>>, String>,
    ) -> (Result<Arc<Snapshot>, String>, Arc<Inputs>) {
        let start = Instant::now();
        let (r, read) = inputs::record(from, || {
            let memories = memories()?;
            let graph = crate::calllog::phase("load.graph", || Graph::build(cfg, &self.root, &memories))?;
            Ok((graph, memories))
        });
        let inputs = Arc::new(read);
        let r = r.map(|(graph, memories)| {
            let (load_ms, loaded_at) = (start.elapsed().as_millis(), util::now_rfc3339());
            Arc::new(Snapshot { cfg: cfg.clone(), graph, load_ms, loaded_at, inputs: inputs.clone(), memories })
        });
        (r, inputs)
    }
}

impl Own {
    /// Forget writes that the published snapshot has and that no running
    /// reload can miss.
    fn trim(&mut self) {
        let keep = self.published.min(self.reload_from.unwrap_or(u64::MAX));
        self.writes.retain(|(n, _)| *n > keep);
    }
}
