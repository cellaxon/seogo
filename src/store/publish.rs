//! The snapshot the workspace shows: reads get it, reloads and this process's
//! own writes replace it.

use super::{Snapshot, Workspace, lock};
use crate::config::Config;
use crate::inputs::{self, Changes};
use crate::memory::MemoryItem;
use std::sync::atomic::Ordering;
use std::sync::{Arc, TryLockError};
use std::time::Instant;

/// One write of this process: what the files hold now.
#[derive(Default)]
pub(crate) struct Written {
    /// (workspace-relative path, content; None = removed)
    pub files: Vec<(String, Option<Vec<u8>>)>,
    pub memories: Vec<MemoryItem>,
}

/// This process's writes that a snapshot may not have yet.
#[derive(Default)]
pub(super) struct Own {
    /// Number of the latest write.
    seq: u64,
    /// The published snapshot has every write up to this one.
    published: u64,
    /// The running reload started after this write.
    reload_from: Option<u64>,
    writes: Vec<(u64, Written)>,
}

impl Own {
    /// Forget writes that the published snapshot has and that no running
    /// reload can miss.
    fn trim(&mut self) {
        let keep = self.published.min(self.reload_from.unwrap_or(u64::MAX));
        self.writes.retain(|(n, _)| *n > keep);
    }

    /// The writes after number `from`, up to number `upto`.
    fn between(&self, from: u64, upto: u64) -> impl Iterator<Item = &Written> {
        self.writes.iter().filter(move |(n, _)| *n > from && *n <= upto).map(|(_, w)| w)
    }
}

/// A snapshot built for a write before it was made ([`crate::write::check_plan`]):
/// (the snapshot it started from, the result).
pub(crate) type Prepared = (Arc<Snapshot>, Arc<Snapshot>);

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

    /// The snapshot that is already loaded, without looking at any file.
    pub fn loaded(&self) -> Option<Arc<Snapshot>> {
        lock(&self.cache).as_ref().and_then(|(_, r)| r.clone().ok())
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
                let late = || own.between(from, own.published);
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

    /// Files that other processes wrote and `base` does not have, as they are
    /// now. Asked with the writer lock held: a file made from the whole
    /// workspace (the page index) would otherwise leave out their new pages.
    /// A request that runs out of time over a log that grew by very much is
    /// not accepted; the next one goes on where it stopped.
    pub(crate) fn others_wrote(&self, base: &Snapshot) -> Result<crate::accept::Files, String> {
        let rel = &base.cfg.write.audit_log;
        let until = crate::accept::look_until(0.8);
        let mut seen = lock(&self.audit_seen);
        let slow = || {
            crate::accept::not_accepted("other processes wrote so much that reading it takes longer than one request may wait; trying again goes on from here")
        };
        if !seen.read_on(&self.root.join(rel), until).map_err(|e| format!("{rel}: {e}"))? {
            return Err(slow());
        }
        // memory entries are not part of any file made from the whole workspace
        let memory = base.cfg.memory.as_ref().map(|m| m.path.trim_end_matches('/').to_string());
        let mut files = Vec::new();
        for p in seen.paths().filter(|p| !memory.as_ref().is_some_and(|m| crate::config::in_folder(p, m))) {
            // a path that cannot be used is no reason to stop every write
            let Ok(now) = crate::txn::Plan::read(&self.root, p) else { continue };
            if !base.inputs.has(&self.root.join(p), now.as_deref()) {
                files.push((p.clone(), now));
            }
        }
        Ok(files)
    }

    /// The published snapshot has every write noted so far. Called with the
    /// writer lock held.
    pub(crate) fn seen_all(&self, cfg: &Config) {
        *lock(&self.audit_seen) = crate::audit::Seen::all_of(&self.root.join(&cfg.write.audit_log));
    }

    /// Show a write of this process to the next read, whatever a reload is
    /// doing: note it ([`Workspace::note_write`]), build the snapshot with it
    /// ([`Workspace::publish_writes`]), and have the files read again in the
    /// background. `prepared` saves building the snapshot when nothing else
    /// changed since it was built.
    pub(crate) fn wrote(&self, w: Written, prepared: Option<Prepared>) {
        let seq = self.note_write(w);
        // the command line and tests without a server read again anyway
        if self.watch.get().is_some() || prepared.is_some() {
            self.publish_writes(seq, prepared);
        }
        self.check_files_soon();
    }

    /// Keep a write of this process in memory, so that no reload that misses it
    /// takes it away. Reads do not have it yet. Returns its number.
    pub(crate) fn note_write(&self, w: Written) -> u64 {
        let seq = {
            let mut own = lock(&self.own);
            own.seq += 1;
            let seq = own.seq;
            own.writes.push((seq, w));
            seq
        };
        self.self_dirty.store(true, Ordering::SeqCst);
        seq
    }

    /// Have the watcher, if there is one, look at the files after this write.
    fn check_files_soon(&self) {
        if let Some(w) = self.watch.get() {
            w.own_write();
        }
    }

    /// Build the snapshot with every write noted so far and put it in place,
    /// unless one with write `seq` is in place already.
    pub(crate) fn publish_writes(&self, seq: u64, prepared: Option<Prepared>) {
        let _publishing = crate::calllog::phase("publish.wait", || lock(&self.publish));
        let (upto, files, memories) = {
            let own = lock(&self.own);
            if own.published >= seq {
                // a write that came later took this one along
                return;
            }
            let new = || own.between(own.published, own.seq);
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
        self.check_files_soon();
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

    /// The loaded snapshot, if any, without checking the sources.
    pub fn loaded(&self) -> Option<Result<Arc<Snapshot>, String>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, r)| r.clone())
    }
}
