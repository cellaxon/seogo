//! SQLite memory backend with `memory.sqlite_sync = "idle"` (the default;
//! servers only: `"immediate"` and every command-line tool use
//! [`super::sqlite::SqliteStore`] on the file). The database is copied into
//! memory when the server starts, every read and write (and the FTS5 index)
//! uses that copy, and changes reach the database file later.
//!
//! The file has other writers (`seogo memory add` on the command line, other
//! server processes), so the copy is never written back whole. Each sync:
//!
//! 1. reads, in one write transaction on the file, the rows other writers
//!    changed since the last sync (`PRAGMA data_version` tells whether there
//!    are any; a list of `id -> digest` as last agreed with the file tells
//!    which);
//! 2. writes the rows this server changed (by id), except where the file
//!    holds a later `updated` for the same row: then the file's row is kept.
//!    Both cases count as a conflict and are logged;
//! 3. copies the other writers' rows into memory.
//!
//! When: the store's [`IdleJob`] runs on the workspace's idle scheduler
//! ([`crate::idle`]): after the quiet time without calls, or when the first
//! unwritten change has waited the maximum delay. A refresh of the
//! workspace (the file watcher's, or a write call's) picks up other writers'
//! changes as soon as the file says it changed (a cheap check, skipped while a
//! sync runs so a read never waits for the file). Server shutdown and
//! dropping the store sync too.
//!
//! A server that is killed (or loses power) before a sync would lose the
//! changes since the last one, so every change is first appended to a small
//! per-process pending file (`.locks/<db>.pending-<pid>-<n>.jsonl`, flushed
//! to disk before the write call returns) and the file is emptied after a
//! sync that left nothing unwritten. The next server start writes the rows of a
//! pending file whose process is gone (later `updated` wins) and deletes it. A line in it that
//! is no entry goes to `.locks/<db>.damaged.jsonl`, for a person to look at.
//! Each server also keeps `.locks/<db>.sync-<pid>-<n>.json` up to date for `seogo doctor`.

use super::sqlite::{self as sq, e};
use super::{Backend, Change, MemoryItem};
use crate::fail::Fail;
use crate::idle::{IdleJob, Reason, Waiting};
use crate::txn::Locked;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// After a failed sync, the next try waits this long.
const RETRY: Duration = Duration::from_secs(5);

/// Counters shown in write answers, `workspace_check`, `/health` and doctor.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SyncStats {
    /// Last finished sync (RFC 3339), "" before the first.
    pub last_sync: String,
    /// Time the last sync took (ms).
    pub last_sync_ms: f64,
    pub syncs: u64,
    /// Rows both this server and another writer changed (later `updated` kept).
    pub conflicts: u64,
    /// Rows written to the file.
    pub written: u64,
    /// Rows other writers changed, copied into memory.
    pub imported: u64,
    /// Rows written at start from pending files of servers that ended without a sync.
    pub recovered: u64,
    /// Last failed sync (kept until a sync succeeds).
    pub last_error: Option<String>,
}

struct State {
    /// id -> sequence number of its latest unwritten change.
    dirty: HashMap<String, u64>,
    seq: u64,
    first_dirty: Option<Instant>,
    /// id -> digest of the row as last agreed with the file.
    base: HashMap<String, String>,
    /// `PRAGMA data_version` of the file at the last scan.
    file_version: i64,
    /// Rescan the file on the next sync even if data_version did not move.
    force_scan: bool,
    /// Changes when the memory copy changes (the store's signature).
    generation: u64,
    retry_at: Option<Instant>,
    stats: SyncStats,
}

struct Journal {
    file: Locked,
    path: PathBuf,
    /// How long it was before a write to it that failed, e.g. on a full disk: half a line may be
    /// behind that, and the next one would become a part of it.
    torn: Option<u64>,
}

impl Journal {
    fn add(&mut self, text: &str) -> std::io::Result<()> {
        if let Some(n) = self.torn {
            self.file.set_len(n)?;
            self.torn = None;
        }
        let end = self.file.seek(std::io::SeekFrom::End(0))?;
        let r = self.file.write_all(text.as_bytes()).and_then(|()| self.file.sync_data());
        if r.is_err() {
            self.torn = Some(end);
        }
        r
    }
}

struct Inner {
    path: PathBuf,
    /// Lock order: file, mem, st, journal.
    file: Mutex<Connection>,
    mem: Mutex<Connection>,
    st: Mutex<State>,
    journal: Mutex<Option<Journal>>,
    status_path: PathBuf,
}

pub struct MemSqliteStore {
    inner: Arc<Inner>,
}

/// The store's [`IdleJob`]: writes pending changes when the workspace's idle
/// scheduler says so. Does nothing once the store is gone.
struct SyncJob {
    inner: Weak<Inner>,
    log: Option<Arc<crate::calllog::CallLog>>,
}

impl IdleJob for SyncJob {
    fn name(&self) -> &'static str {
        "memory_sync"
    }

    fn waiting(&self) -> Waiting {
        let Some(i) = self.inner.upgrade() else { return Waiting::default() };
        let st = lock(&i.st);
        if st.dirty.is_empty() || st.retry_at.is_some_and(|r| Instant::now() < r) {
            return Waiting::default();
        }
        Waiting { count: st.dirty.len(), since: st.first_dirty, urgent: false }
    }

    fn run(&self, reason: Reason) {
        let Some(i) = self.inner.upgrade() else { return };
        let n = lock(&i.st).dirty.len();
        let ts = crate::util::now_rfc3339();
        crate::calllog::begin();
        let r = crate::calllog::phase("memory.sync", || i.sync(true));
        let steps = crate::calllog::finish();
        lock(&i.st).retry_at = r.is_err().then(|| Instant::now() + RETRY);
        if let Some(log) = &self.log {
            let s = lock(&i.st).stats.clone();
            let mut e = json!({"ts": ts, "event": "apply", "job": self.name(), "reason": reason.as_str(), "pending_changes": n, "ms": s.last_sync_ms,
                "pid": std::process::id(), "file": crate::util::display_path(&i.path), "conflicts": s.conflicts, "steps": steps});
            if let Err(x) = r {
                e["error"] = crate::calllog::error_entry("memory_sync", &x, &[]);
            }
            log.write(&e);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn data_version(c: &Connection) -> Result<i64, String> {
    c.query_row("PRAGMA data_version", [], |r| r.get(0)).map_err(e)
}

fn db_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "memory".into())
}

/// Folder of the pending and status files (git ignores it, see [`super::lock_dir`]).
pub fn state_dir(path: &Path) -> PathBuf {
    path.parent().unwrap_or(Path::new(".")).join(".locks")
}

/// Pending files of this database: (path, the part after `pending-`).
fn pending_files(path: &Path) -> Vec<(PathBuf, String)> {
    let prefix = format!("{}.pending-", db_name(path));
    let mut out = Vec::new();
    for ent in std::fs::read_dir(state_dir(path)).into_iter().flatten().flatten() {
        let n = ent.file_name().to_string_lossy().to_string();
        if let Some(rest) = n.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".jsonl")) {
            out.push((ent.path(), rest.to_string()));
        }
    }
    out.sort();
    out
}

/// The entries in a pending file, and the lines that are none, with their numbers. A last line
/// without an end was cut short by a crash: nobody was told about that write.
fn entries(bytes: &[u8]) -> (Vec<MemoryItem>, Vec<(usize, &[u8])>) {
    let (mut items, mut bad) = (Vec::new(), Vec::new());
    for (n, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.trim_ascii().is_empty()) {
        match serde_json::from_slice::<MemoryItem>(line) {
            Ok(m) => items.push(m),
            Err(_) if line.ends_with(b"\n") => bad.push((n + 1, line)),
            Err(_) => {}
        }
    }
    (items, bad)
}

fn all_of(mut f: &File) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Lines of ended servers that are no entries: writes that were answered, so a person decides.
pub(crate) const DAMAGED: &str = ".damaged.jsonl";

fn damaged_file(path: &Path) -> PathBuf {
    state_dir(path).join(format!("{}{DAMAGED}", db_name(path)))
}

/// Keep them, each once: whoever is stopped before the pending file is deleted comes again.
fn keep_damaged(path: &Path, lines: &[(usize, &[u8])]) -> Result<(), String> {
    let to = damaged_file(path);
    let err = |x: std::io::Error| format!("{}: {x}", crate::util::display_path(&to));
    super::lock_dir(&state_dir(path))?;
    let mut f = std::fs::OpenOptions::new().create(true).read(true).append(true).open(&to).map_err(err)?;
    let had = all_of(&f).map_err(err)?;
    let had: HashSet<&[u8]> = had.split_inclusive(|b| *b == b'\n').collect();
    let new: Vec<&[u8]> = lines.iter().map(|(_, l)| *l).filter(|l| !had.contains(l)).collect();
    f.write_all(&new.concat()).and_then(|()| f.sync_all()).map_err(err)
}

/// Lock a pending file for the life of its server. Others find out that the
/// server lives by trying to lock the whole file, and can still read it: on
/// Windows a lock keeps other processes from reading what it covers, so only
/// one byte far behind the content is locked.
#[cfg(windows)]
fn hold_alive(f: &File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx};
    use windows_sys::Win32::System::IO::OVERLAPPED;
    // SAFETY: an all-zero OVERLAPPED is valid (no event, offset 0); only the
    // high half of the offset is set. The handle stays open for the whole
    // call because `f` is borrowed, and the call returns before `o` goes.
    let ok = unsafe {
        let mut o: OVERLAPPED = std::mem::zeroed();
        o.Anonymous.Anonymous.OffsetHigh = 0x4000_0000;
        LockFileEx(f.as_raw_handle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut o)
    };
    if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(not(windows))]
fn hold_alive(f: &File) -> std::io::Result<()> {
    f.try_lock().map_err(std::io::Error::from)
}

/// The rows in the pending files of every server of this database, running
/// or ended, and a note for each file that could not be read.
fn unwritten(path: &Path) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
    let (mut items, mut notes): (Vec<MemoryItem>, Vec<String>) = (Vec::new(), Vec::new());
    let gone = crate::private::gone(&state_dir(path))?;
    for (p, tag) in pending_files(path) {
        let mut tries = 0;
        let bytes = loop {
            match std::fs::read(&p) {
                Ok(b) => break Some(b),
                // its server wrote everything and ended
                Err(x) if x.kind() == std::io::ErrorKind::NotFound => break Some(Vec::new()),
                // someone probes the lock for a moment
                Err(_) if tries < 10 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break None,
            }
        };
        match bytes {
            Some(b) => items.extend(entries(&b).0),
            // a server of an earlier version locks the whole file on Windows
            None => {
                let status: Value = std::fs::read_to_string(state_dir(path).join(format!("{}.sync-{tag}.json", db_name(path))))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(Value::Null);
                if status["pending"].as_u64() != Some(0) {
                    notes.push(format!(
                        "changes a server (pid {}) has not written to {} yet could not be read, so they are not included; try again in a minute, or restart that server with this seogo version",
                        status["pid"].as_u64().map(|p| p.to_string()).unwrap_or_else(|| "?".into()),
                        crate::util::display_path(path)
                    ));
                }
            }
        }
    }
    items.retain(|m| !gone.contains(&m.id));
    Ok((items, notes))
}

/// `read` (every row of the database) plus the rows servers accepted but have
/// not written yet (later `updated` wins). A server empties its pending file
/// only after its rows are in the database, so the pending files are read
/// first; if they changed meanwhile, both are read again.
pub(super) fn with_unwritten(path: &Path, read: impl Fn() -> Result<Vec<MemoryItem>, String>) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
    let mut before = unwritten(path)?;
    for _ in 0..50 {
        let mut rows = read()?;
        let after = unwritten(path)?;
        if after == before {
            let mut at: HashMap<String, usize> = rows.iter().enumerate().map(|(i, m)| (m.id.clone(), i)).collect();
            for m in before.0 {
                match at.get(&m.id) {
                    Some(&i) if rows[i].updated < m.updated => rows[i] = m,
                    Some(_) => {}
                    None => {
                        at.insert(m.id.clone(), rows.len());
                        rows.push(m);
                    }
                }
            }
            return Ok((rows, before.1));
        }
        before = after;
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(format!("{}: servers keep writing; try again", path.display()))
}

/// Write rows into the file unless the file holds the same or a later
/// `updated` for that id. Returns how many were written.
fn upsert_newer(c: &mut Connection, items: &[MemoryItem]) -> Result<u64, String> {
    // the latest version of each id
    let mut latest: HashMap<&str, &MemoryItem> = HashMap::new();
    for m in items {
        if latest.get(m.id.as_str()).is_none_or(|x| x.updated <= m.updated) {
            latest.insert(&m.id, m);
        }
    }
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
    let mut n = 0;
    for m in latest.values() {
        let cur = sq::get(&tx, &m.id)?;
        if cur.as_ref().is_none_or(|c| c.updated < m.updated) {
            sq::upsert(&tx, m)?;
            n += 1;
        }
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// Write the rows of pending files whose server is gone, then delete them.
fn recover_pending(path: &Path, file: &mut Connection) -> Result<u64, String> {
    let mut n = 0;
    for (p, _) in pending_files(path) {
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&p) else { continue };
        // a live server holds its pending file locked
        if f.try_lock().is_err() {
            continue;
        }
        let f = Locked::of(f);
        // (left as it is for the next start; doctor speaks of it)
        let leave = |x: &str| eprintln!("seogo: memory sync: pending memory changes of a server that ended early are left: {}: {x}", p.display());
        let bytes = match all_of(&f) {
            Ok(b) => b,
            Err(x) => {
                leave(&x.to_string());
                continue;
            }
        };
        let (mut items, bad) = entries(&bytes);
        let gone = crate::private::gone(&state_dir(path))?;
        items.retain(|m| !gone.contains(&m.id));
        let w = upsert_newer(file, &items)?;
        n += w;
        if !bad.is_empty()
            && let Err(x) = keep_damaged(path, &bad)
        {
            leave(&x);
            continue;
        }
        if w > 0 || !bad.is_empty() {
            eprintln!(
                "seogo: memory sync: wrote {w} pending memory change(s) left by a server that ended early ({}){}",
                p.display(),
                if bad.is_empty() { String::new() } else { format!(", {} unreadable line(s) put into {}", bad.len(), damaged_file(path).display()) }
            );
        }
        drop(f);
        let _ = std::fs::remove_file(&p);
        if let Some(rest) =
            p.file_name().and_then(|x| x.to_str()).and_then(|x| x.split_once(".pending-")).map(|(_, r)| r.trim_end_matches(".jsonl").to_string())
        {
            let _ = std::fs::remove_file(state_dir(path).join(format!("{}.sync-{rest}.json", db_name(path))));
        }
    }
    Ok(n)
}

/// Whether the pending files of a store that no server holds can be written to
/// it as they are. An error names the first that cannot.
pub(crate) fn check_left(path: &Path) -> Result<(), String> {
    for (p, _) in pending_files(path) {
        let bytes = std::fs::read(&p).map_err(|x| format!("{}: {x}", p.display()))?;
        if let Some((n, _)) = entries(&bytes).1.first() {
            return Err(format!("{}: line {n} could not be read", p.display()));
        }
    }
    Ok(())
}

/// Write what an ended server left into the file ([`check_left`] first).
pub(crate) fn write_left(path: &Path) -> Result<(), String> {
    if pending_files(path).is_empty() {
        return Ok(());
    }
    recover_pending(path, &mut sq::open_file(path)?)?;
    match pending_files(path).first() {
        Some((p, _)) => Err(format!("{} could not be written to the store", p.display())),
        None => Ok(()),
    }
}

static INSTANCE: AtomicU64 = AtomicU64::new(0);

impl MemSqliteStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = sq::open_file(path)?;
        let dir = state_dir(path);
        super::lock_dir(&dir)?;
        let recovered = recover_pending(path, &mut file)?;
        let mut mem = Connection::open_in_memory().map_err(e)?;
        // read the version first: a commit by someone else during the copy
        // then shows up as a changed version and is picked up by a rescan
        let version = data_version(&file)?;
        {
            let b = rusqlite::backup::Backup::new(&file, &mut mem).map_err(e)?;
            let mut busy = 0;
            loop {
                // all pages in one step: one consistent snapshot of the file
                match b.step(-1).map_err(e)? {
                    rusqlite::backup::StepResult::Done => break,
                    _ if busy < 50 => {
                        busy += 1;
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    _ => return Err(format!("{}: database busy while loading it into memory", path.display())),
                }
            }
        }
        mem.execute_batch(sq::SCHEMA).map_err(e)?;
        let base: HashMap<String, String> = sq::all(&mem)?.into_iter().map(|m| (m.id.clone(), m.digest())).collect();
        let tag = format!("{}-{}", std::process::id(), INSTANCE.fetch_add(1, Ordering::Relaxed));
        let jpath = dir.join(format!("{}.pending-{tag}.jsonl", db_name(path)));
        let jf =
            std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&jpath).map_err(|x| format!("{}: {x}", jpath.display()))?;
        hold_alive(&jf).map_err(|x| format!("{}: {x}", jpath.display()))?;
        // the names on the way too, or a power failure takes the file with all that is in it
        crate::txn::sync_folders(&dir, 3).map_err(|x| format!("{}: {x}", dir.display()))?;
        let inner = Arc::new(Inner {
            path: path.to_path_buf(),
            file: Mutex::new(file),
            mem: Mutex::new(mem),
            st: Mutex::new(State {
                dirty: HashMap::new(),
                seq: 0,
                first_dirty: None,
                base,
                file_version: version,
                force_scan: false,
                generation: 0,
                retry_at: None,
                stats: SyncStats { recovered, ..Default::default() },
            }),
            journal: Mutex::new(Some(Journal { file: Locked::of(jf), path: jpath, torn: None })),
            status_path: dir.join(format!("{}.sync-{tag}.json", db_name(path))),
        });
        inner.write_status();
        Ok(MemSqliteStore { inner })
    }

    /// The job that writes pending changes when idle; register it with the
    /// workspace's [`crate::idle::Scheduler`]. Its runs go to `log`.
    pub fn idle_job(&self, log: Option<Arc<crate::calllog::CallLog>>) -> Arc<dyn IdleJob> {
        Arc::new(SyncJob { inner: Arc::downgrade(&self.inner), log })
    }

    /// Write pending changes and pick up other writers' changes now.
    pub fn sync_now(&self) -> Result<(), String> {
        self.inner.sync(true)
    }

    pub fn stats(&self) -> SyncStats {
        lock(&self.inner.st).stats.clone()
    }

    /// Changes not yet written to the file.
    pub fn pending(&self) -> usize {
        lock(&self.inner.st).dirty.len()
    }

    /// For tests: end like a killed process (no sync; the pending file stays).
    #[doc(hidden)]
    pub fn abandon(self) {
        // unlock the pending file without emptying or deleting it
        *lock(&self.inner.journal) = None;
        let _ = std::fs::remove_file(&self.inner.status_path);
        // the idle job sees the store gone; nothing is synced
        lock(&self.inner.st).dirty.clear();
        // the file is let go, as the system does it for a process that ended:
        // on Windows nobody could delete its folder otherwise
        if let Ok(nothing) = Connection::open_in_memory() {
            *lock(&self.inner.file) = nothing;
        }
        std::mem::forget(self);
    }
}

impl Drop for MemSqliteStore {
    fn drop(&mut self) {
        match self.inner.sync(true) {
            Ok(()) if lock(&self.inner.st).dirty.is_empty() => {
                if let Some(j) = lock(&self.inner.journal).take() {
                    drop(j.file);
                    let _ = std::fs::remove_file(&j.path);
                }
                let _ = std::fs::remove_file(&self.inner.status_path);
            }
            // the pending file stays for the next server start
            Ok(()) => eprintln!(
                "seogo: memory sync: {} change(s) not written to {}; the next server start writes them",
                lock(&self.inner.st).dirty.len(),
                self.inner.path.display()
            ),
            Err(x) => eprintln!("seogo: memory sync: {x}; the next server start writes the pending changes"),
        }
    }
}

impl Inner {
    /// One sync (see the module doc). `write`: also write this server's
    /// changes (else only pick up other writers' changes).
    fn sync(&self, write: bool) -> Result<(), String> {
        let mut file = lock(&self.file);
        let r = self.sync_locked(&mut file, write);
        if let Err(x) = &r {
            lock(&self.st).stats.last_error = Some(x.clone());
            eprintln!("seogo: memory sync: {x}");
        }
        self.write_status();
        r
    }

    fn sync_locked(&self, file: &mut Connection, write: bool) -> Result<(), String> {
        let t0 = Instant::now();
        // the rows to write, read after taking their sequence numbers (a
        // newer row is fine to write; its newer number keeps it pending)
        let snap: HashMap<String, u64> = if write { lock(&self.st).dirty.clone() } else { HashMap::new() };
        let rows: Vec<MemoryItem> = {
            let mem = lock(&self.mem);
            let mut v = Vec::new();
            for id in snap.keys() {
                if let Some(m) = sq::get(&mem, id)? {
                    v.push(m);
                }
            }
            v
        };
        let (last_version, force) = {
            let st = lock(&self.st);
            (st.file_version, st.force_scan)
        };
        let tx = file.transaction_with_behavior(TransactionBehavior::Immediate).map_err(e)?;
        let version = data_version(&tx)?;
        // other writers' changes: id -> new row, or None when deleted
        let mut external: HashMap<String, Option<MemoryItem>> = HashMap::new();
        if version != last_version || force {
            // whole rows: an entry read from an edited export file can
            // change without a new `updated`
            let now_in_file = sq::all(&tx)?;
            let st = lock(&self.st);
            let present: HashSet<&str> = now_in_file.iter().map(|m| m.id.as_str()).collect();
            for id in st.base.keys().filter(|id| !present.contains(id.as_str())) {
                external.insert(id.clone(), None);
            }
            for m in now_in_file.iter().filter(|m| st.base.get(&m.id) != Some(&m.digest())) {
                external.insert(m.id.clone(), Some(m.clone()));
            }
        }
        let mut conflicts = 0u64;
        let mut written: Vec<MemoryItem> = Vec::new();
        // changed here, and deleted for good by another process
        let gone = if rows.is_empty() { HashSet::new() } else { crate::private::gone(&state_dir(&self.path))? };
        for r in rows {
            if gone.contains(&r.id) {
                external.insert(r.id.clone(), None);
                continue;
            }
            match external.get(&r.id) {
                // both changed the row: the later `updated` wins (the file on a tie)
                Some(Some(f)) => {
                    conflicts += 1;
                    if r.updated > f.updated {
                        sq::upsert(&tx, &r)?;
                        external.remove(&r.id);
                        written.push(r);
                    }
                }
                // deleted elsewhere, changed here: keep the row
                Some(None) => {
                    conflicts += 1;
                    sq::upsert(&tx, &r)?;
                    external.remove(&r.id);
                    written.push(r);
                }
                None => {
                    sq::upsert(&tx, &r)?;
                    written.push(r);
                }
            }
        }
        tx.commit().map_err(e)?;
        crate::txn::fault::run("memory_synced");
        // bring the memory copy up to date
        let mem = lock(&self.mem);
        let mut st = lock(&self.st);
        let mut imported = 0u64;
        let mut skipped = false;
        for (id, ext) in external {
            let now = st.dirty.get(&id).copied();
            let resolved = now.is_some() && snap.get(&id).copied() == now;
            if now.is_some() && !resolved {
                // changed here since (or not part of this sync): the next
                // sync settles it as a conflict
                skipped = true;
                continue;
            }
            match ext {
                Some(f) => {
                    sq::upsert(&mem, &f)?;
                    st.base.insert(id.clone(), f.digest());
                }
                None => {
                    mem.execute("DELETE FROM memories WHERE id=?1", [&id]).map_err(e)?;
                    st.base.remove(&id);
                }
            }
            if resolved {
                st.dirty.remove(&id);
            }
            imported += 1;
        }
        let n_written = written.len() as u64;
        for r in written {
            st.base.insert(r.id.clone(), r.digest());
            if st.dirty.get(&r.id) == snap.get(&r.id) {
                st.dirty.remove(&r.id);
            }
        }
        st.file_version = version;
        st.force_scan = skipped;
        if st.dirty.is_empty() {
            st.first_dirty = None;
        }
        if imported > 0 {
            st.generation += 1;
        }
        if conflicts > 0 {
            eprintln!("seogo: memory sync: {conflicts} row(s) changed both here and in {} since the last sync; kept the later `updated`", self.path.display());
        }
        let ms = (t0.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
        let s = &mut st.stats;
        s.conflicts += conflicts;
        s.imported += imported;
        if write {
            s.syncs += 1;
            s.written += n_written;
            s.last_sync = crate::util::now_rfc3339();
            s.last_sync_ms = ms;
            s.last_error = None;
        }
        // the pending file holds all that is still unwritten. A change that came
        // during this sync is only there: then it stays as it is, because a
        // server that is killed between emptying it and writing it anew would
        // lose that change (older rows in it do no harm, the later one counts)
        if write
            && st.dirty.is_empty()
            && let Some(j) = lock(&self.journal).as_mut()
        {
            empty_journal(j)?;
        }
        Ok(())
    }

    /// Pick up other writers' changes when the file changed, unless a sync
    /// is running (a read never waits for the file).
    fn pull(&self) {
        let Ok(mut file) = self.file.try_lock() else { return };
        let Ok(v) = data_version(&file) else { return };
        if v != lock(&self.st).file_version
            && let Err(x) = self.sync_locked(&mut file, false)
        {
            eprintln!("seogo: memory sync: {x}");
        }
    }

    fn status_value(&self) -> Value {
        let st = lock(&self.st);
        json!({
            "mode": "idle",
            "pending": st.dirty.len(),
            "last_sync": st.stats.last_sync,
            "last_sync_ms": st.stats.last_sync_ms,
            "syncs": st.stats.syncs,
            "conflicts": st.stats.conflicts,
            "written": st.stats.written,
            "imported": st.stats.imported,
            "recovered": st.stats.recovered,
            "last_error": st.stats.last_error,
        })
    }

    fn write_status(&self) {
        let mut v = self.status_value();
        v["pid"] = json!(std::process::id());
        v["file"] = json!(crate::util::display_path(&self.path));
        v["at"] = json!(crate::util::now_rfc3339());
        let tmp = self.status_path.with_extension("json.tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.status_path);
        }
    }
}

fn empty_journal(j: &mut Journal) -> Result<(), String> {
    let err = |x: std::io::Error| format!("{}: {x}", j.path.display());
    j.file.set_len(0).map_err(err)?;
    j.torn = None;
    j.file.seek(std::io::SeekFrom::Start(0)).map_err(err)?;
    j.file.sync_data().map_err(err)
}

impl Backend for MemSqliteStore {
    fn kind(&self) -> &'static str {
        "sqlite"
    }
    fn location(&self) -> &Path {
        &self.inner.path
    }
    fn all(&self) -> Result<Vec<MemoryItem>, String> {
        sq::all(&lock(&self.inner.mem))
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        sq::get(&lock(&self.inner.mem), id)
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), Fail> {
        let i = &self.inner;
        {
            let mut mem = lock(&i.mem);
            let written = sq::apply_on(&mut mem, owner, changes)?;
            let mut st = lock(&i.st);
            for m in &written {
                st.seq += 1;
                let s = st.seq;
                st.dirty.insert(m.id.clone(), s);
            }
            st.first_dirty.get_or_insert_with(Instant::now);
            st.generation += 1;
            drop(st);
            // on disk before the call returns, so a killed server loses nothing
            let journaled = crate::calllog::phase("memory.pending_file", || -> Result<(), String> {
                let mut j = lock(&i.journal);
                if let Some(j) = j.as_mut() {
                    let text: String = written.iter().map(|m| serde_json::to_string(m).unwrap_or_default() + "\n").collect();
                    j.add(&text).map_err(|x| format!("{}: {x}", j.path.display()))?;
                }
                Ok(())
            });
            if let Err(x) = journaled {
                // no pending file to fall back on: write to the database now
                eprintln!("seogo: memory sync: {x}; writing to the database file now");
                drop(mem);
                crate::calllog::phase("memory.sync", || i.sync(true))?;
            }
        }
        Ok(())
    }
    fn purge(&self, _owner: &str, ids: &[String]) -> Result<Vec<String>, String> {
        let i = &self.inner;
        // what waits is written first: then the pending file is empty
        i.sync(true)?;
        let mut file = lock(&i.file);
        let left = sq::purge_on(&mut file, ids)?;
        let version = data_version(&file)?;
        let mem = lock(&i.mem);
        let mut st = lock(&i.st);
        for id in ids {
            mem.execute("DELETE FROM memories WHERE id=?1", [id]).map_err(e)?;
            st.base.remove(id);
            st.dirty.remove(id);
        }
        st.file_version = version;
        st.generation += 1;
        Ok(left)
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        let i = &self.inner;
        let mut file = lock(&i.file);
        sq::replace_all_on(&mut file, items)?;
        let version = data_version(&file)?;
        let mut mem = lock(&i.mem);
        sq::replace_all_on(&mut mem, items)?;
        let mut st = lock(&i.st);
        st.base = items.iter().map(|m| (m.id.clone(), m.digest())).collect();
        st.dirty.clear();
        st.first_dirty = None;
        st.file_version = version;
        st.generation += 1;
        drop(st);
        if let Some(j) = lock(&i.journal).as_mut() {
            empty_journal(j)?;
        }
        Ok(())
    }
    fn signature(&self) -> String {
        crate::calllog::phase("memory.pull", || self.inner.pull());
        format!("mem:{}", lock(&self.inner.st).generation)
    }
    fn candidates(&self, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
        sq::candidates_on(&lock(&self.inner.mem), terms, owner)
    }
    fn sync_status(&self) -> Option<Value> {
        Some(self.inner.status_value())
    }
    fn flush(&self) -> Result<(), String> {
        self.inner.sync(true)
    }
    fn accepted(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        with_unwritten(&self.inner.path, || {
            self.flush()?;
            self.all()
        })
    }
}

/// For `seogo doctor`: the sync state of every server using this database
/// (from their status files) and pending changes left by servers that ended
/// before a sync. Items: (status, message).
pub fn doctor_items(path: &Path) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let name = db_name(path);
    let damaged = damaged_file(path);
    if let Ok(b) = std::fs::read(&damaged) {
        let n = b.split(|b| *b == b'\n').filter(|l| !l.trim_ascii().is_empty()).count();
        out.push((
            "warn",
            format!(
                "{n} memory change(s) that a server had answered could not be read after it ended, and are in no search: {}. Look at the file with the user, write again what is missing, then delete it",
                crate::util::display_path(&damaged)
            ),
        ));
    }
    for (p, tag) in pending_files(path) {
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&p) else { continue };
        if f.try_lock().is_ok() {
            let f = Locked::of(f);
            let bytes = match all_of(&f) {
                Ok(b) => b,
                Err(x) => {
                    out.push(("warn", format!("memory changes of a server that ended cannot be read: {}: {x}", crate::util::display_path(&p))));
                    continue;
                }
            };
            let (items, bad) = entries(&bytes);
            if items.is_empty() && bad.is_empty() {
                out.push(("info", format!("{}: empty pending file of a server that ended; the next server start removes it", crate::util::display_path(&p))));
            } else {
                out.push((
                    "warn",
                    format!(
                        "{} memory change(s) a server wrote to {} but not yet to {} (it ended before a sync); the next server start writes them",
                        items.len() + bad.len(),
                        crate::util::display_path(&p),
                        crate::util::display_path(path)
                    ),
                ));
            }
            continue;
        }
        let status: Value = std::fs::read_to_string(state_dir(path).join(format!("{name}.sync-{tag}.json")))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let last = status["last_sync"].as_str().filter(|s| !s.is_empty()).unwrap_or("not yet");
        let msg = format!(
            "server pid {}: {} change(s) waiting for the file, last written to the file {last}, {} conflict(s)",
            status["pid"].as_u64().map(|p| p.to_string()).unwrap_or_else(|| "?".into()),
            status["pending"].as_u64().unwrap_or(0),
            status["conflicts"].as_u64().unwrap_or(0),
        );
        match status["last_error"].as_str() {
            Some(x) => out.push(("warn", format!("{msg}; last sync failed: {x}"))),
            None => out.push(("ok", msg)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full disk took half a line. The next write that is answered starts a line of its own.
    #[test]
    fn a_line_after_half_a_line_can_be_read() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("p.jsonl");
        let f = std::fs::OpenOptions::new().create_new(true).read(true).write(true).open(&path).unwrap();
        let mut j = Journal { file: Locked::of(f), path: path.clone(), torn: None };
        j.add("one\n").unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        j.file.write_all(b"{\"id\": \"ha").unwrap();
        j.torn = Some(before);
        j.add("two\n").unwrap();
        j.add("three\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\n");
    }
}
