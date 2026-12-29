//! The snapshot the workspace shows: reads get it, reloads and this process's
//! own writes replace it.

use super::{Last, Snapshot, Workspace, lock};
use crate::accept_log::{Accept, FileOp};
use crate::config::Config;
use crate::inputs::{self, Changes};
use crate::memory::MemoryItem;
use crate::touched::{Touched, Watched};
use crate::waiting::Waiting;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, TryLockError};
use std::time::{Duration, Instant};

/// What a watcher saw since the last check: the paths, the folders it watches,
/// and room to say that everything was checked all the same.
type Seen<'a> = (&'a BTreeSet<PathBuf>, &'a [(PathBuf, bool)], &'a mut bool);

/// One write of this process: what the files hold now.
#[derive(Default)]
pub(crate) struct Written {
    /// (workspace-relative path, content; None = removed)
    pub files: Vec<(String, Option<Vec<u8>>)>,
    pub memories: Vec<MemoryItem>,
    /// Paths an accepted write changes; their content is what
    /// [`Workspace::read_file`] says when the snapshot is built.
    pub accepted: Vec<String>,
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
    /// Set while a read tool of a server runs.
    static GOING_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` for a reader: while the workspace cannot be loaded it gets what was
/// loaded before. Not inside [`fresh`], and never for a write.
pub(crate) fn going_on<T>(f: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            GOING_ON.with(|x| x.set(self.0));
        }
    }
    let _back = Back(GOING_ON.with(|x| x.replace(true)));
    f()
}

pub(super) fn goes_on() -> bool {
    GOING_ON.with(|x| x.get()) && !FRESH.with(|x| x.get())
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

/// The first and the longest pause between two tries to load files that could
/// not be loaded. A file that another program held looks the same afterwards,
/// and no event says that it is free.
const AGAIN: (Duration, Duration) = (Duration::from_secs(3), Duration::from_secs(60));

/// Files that could not be loaded.
#[derive(Clone, Copy)]
pub(crate) struct Failed {
    /// The last try ended then.
    pub at: Instant,
    pause: Duration,
}

impl Failed {
    /// After a try that took `took`: a slow disk gets at least as long a rest.
    fn after(before: Option<Failed>, took: Duration) -> Failed {
        let pause = before.map_or(AGAIN.0, |b| (b.pause * 2).min(AGAIN.1));
        Failed { at: Instant::now(), pause: pause.max(took) }
    }

    pub fn due(&self) -> bool {
        self.at.elapsed() >= self.pause
    }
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
        let r = self.checked();
        match &r {
            Err(_) if goes_on() => self.shown().map_or(r, Ok),
            _ => r,
        }
    }

    /// What reads see: the loaded snapshot, or while there is only an error the
    /// last good one.
    pub(crate) fn shown(&self) -> Option<Arc<Snapshot>> {
        self.loaded().and_then(Result::ok).or_else(|| lock(&self.good).clone())
    }

    /// The files could not be loaded.
    pub(crate) fn failed(&self) -> Option<Failed> {
        *lock(&self.failed)
    }

    /// Why reads get an older state than the files have, when they cannot be
    /// loaded as they are now.
    pub(crate) fn trouble(&self) -> Option<String> {
        let settings = || self.read_config().err();
        self.loaded().and_then(Result::err).or_else(settings).map(super::plain)
    }

    fn checked(&self) -> Result<Arc<Snapshot>, String> {
        self.show_accepted();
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
        self.refresh_locked(None)
    }

    /// [`Workspace::refresh`] when a watcher saw every change since the last
    /// one: `paths` in the folders `roots`. Only those are looked at. In doubt
    /// it checks everything, and says so in `all`.
    pub(crate) fn refresh_paths(
        &self,
        paths: &BTreeSet<PathBuf>,
        roots: &[(PathBuf, bool)],
        all: &mut bool,
    ) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        let _one = crate::calllog::phase("snapshot.wait", || lock(&self.reload));
        *all = true;
        self.refresh_locked(Some((paths, roots, all)))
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
            let r = self.refresh_locked(None);
            if inputs::expired() { None } else { Some(r.and_then(|(r, _)| r)) }
        })
    }

    fn refresh_locked(&self, seen: Option<Seen>) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        let before = self.saver().and_then(|_| self.loaded());
        // the check and the reload look at each file once
        let start = Instant::now();
        let (r, looked) = inputs::look_once(|| self.refresh_beside_others(seen));
        self.looked.store(looked, Ordering::SeqCst);
        match &r {
            Ok((Ok(_), _)) => *lock(&self.failed) = None,
            Ok((Err(_), false)) => {}
            Ok((Err(_), true)) | Err(_) => {
                let mut failed = lock(&self.failed);
                // (calls without a watcher may ask for it any time)
                if failed.is_none_or(|f| f.due()) {
                    *failed = Some(Failed::after(*failed, start.elapsed()));
                }
            }
        }
        if let (Ok((now, true)), Some(s)) = (&r, self.saver()) {
            // seogo's own writes were checked: they bring no new error
            let broken = match (now, &before) {
                (Ok(now), Some(Ok(before))) => now.graph.load_errors.iter().any(|e| !before.graph.load_errors.contains(e)),
                (Ok(now), _) => !now.graph.load_errors.is_empty(),
                (Err(_), _) => true,
            };
            s.look_outside(self, broken);
        }
        r
    }

    /// [`Workspace::refresh_looking`], once more when another process saved answered
    /// writes meanwhile: they were laid over files that have them by now.
    fn refresh_beside_others(&self, seen: Option<Seen>) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        let mut out = self.refresh_looking(seen);
        for _ in 0..5 {
            self.look_at_log();
            if inputs::expired() || self.log_turn.load(Ordering::SeqCst) == self.laid_turn.load(Ordering::SeqCst) {
                break;
            }
            inputs::look_again();
            let reloaded = matches!(out, Ok((_, true)));
            out = self.refresh_looking(None).map(|(r, again)| (r, again || reloaded));
        }
        out
    }

    /// What of the last reload still counts, when that can be told from what
    /// a watcher saw and this process wrote.
    fn touched(
        &self,
        last: Option<&Last>,
        cfg: &Arc<Config>,
        wrote: &BTreeSet<String>,
        paths: &BTreeSet<PathBuf>,
        roots: &[(PathBuf, bool)],
    ) -> Option<Touched> {
        let last = last.filter(|l| Arc::ptr_eq(&l.cfg, cfg))?;
        if wrote.contains("") || !matches!(lock(&self.cache).as_ref(), Some((_, Ok(_)))) {
            return None;
        }
        Touched::new(Watched::new(roots)?, &last.inputs, paths.iter(), wrote.iter().map(|p| self.root.join(p)))
    }

    fn refresh_looking(&self, seen: Option<Seen>) -> Result<(Result<Arc<Snapshot>, String>, bool), String> {
        /// The reload is over, also when it fails or panics.
        struct End<'a>(&'a Workspace);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                lock(&self.0.own).reload_from = None;
            }
        }
        self.look_at_log();
        // after seogo's own write, reload even when mtime and size look the
        // same; a write after this point sets the flag again
        let forced = self.self_dirty.swap(false, Ordering::SeqCst);
        let wrote = std::mem::take(&mut *lock(&self.wrote));
        // back in place only when this check ends well
        let last = lock(&self.last).take();
        let from = {
            let mut own = lock(&self.own);
            own.reload_from = Some(own.seq);
            own.seq
        };
        let _end = End(self);
        // from before the memory entries are read: one more by then only makes
        // the next reload read them again
        let waited = self.waiting_ops();
        let cfg = crate::calllog::phase("snapshot.config", || self.config())?;
        if let Some((paths, roots, all)) = seen
            // written, and nobody said what: look at everything
            && (!forced || !wrote.is_empty())
            && let Some(touched) = self.touched(last.as_ref(), &cfg, &wrote, paths, roots)
            && let Some(old) = &last
        {
            *all = false;
            let (changed, memory, reuse) = crate::calllog::phase("snapshot.paths", || self.look_at(old, touched, &waited));
            if !changed
                && !forced
                && let Some((_, r)) = lock(&self.cache).as_ref()
            {
                let r = r.clone();
                *lock(&self.last) = last;
                return Ok((r, false));
            }
            #[cfg(feature = "fault-injection")]
            self.test_delay(false);
            if let Ok(s) = crate::calllog::phase("snapshot.reload", || self.load(&cfg, Some(reuse))) {
                // of what the snapshot was made from: a change nobody
                // reported makes the next full check reload
                let sig = crate::calllog::phase("snapshot.signature", || self.signature_with(&cfg, &memory));
                #[cfg(feature = "fault-injection")]
                self.test_delay(true);
                *lock(&self.last) = Some(Last::of(&s, memory, waited));
                return Ok((self.publish_reload(&cfg, sig, Ok(s), from), true));
            }
            // whatever is wrong is said by a reload that looks at everything
            *all = true;
            inputs::look_again();
        }
        let (sig, memory) = crate::calllog::phase("snapshot.signature", || {
            let memory = self.memory_signature();
            (self.signature_with(&cfg, &memory), memory)
        });
        if !forced
            && !inputs::expired()
            && let Some((s, r)) = lock(&self.cache).as_ref()
            && *s == sig
            // what could not be read may be free by now, and looks the same
            && (r.is_ok() || lock(&self.failed).is_some_and(|f| !f.due()))
        {
            let r = r.clone();
            *lock(&self.last) = last;
            return Ok((r, false));
        }
        #[cfg(feature = "fault-injection")]
        self.test_delay(false);
        let r = crate::calllog::phase("snapshot.reload", || self.load(&cfg, None));
        if inputs::expired() {
            // cut short: what was read is not the workspace
            self.self_dirty.store(true, Ordering::SeqCst);
            return Err("the reload was cut short".into());
        }
        #[cfg(feature = "fault-injection")]
        self.test_delay(true);
        if let Ok(s) = &r {
            *lock(&self.last) = Some(Last::of(s, memory, waited));
        }
        Ok((self.publish_reload(&cfg, sig, r, from), true))
    }

    #[cfg(feature = "fault-injection")]
    fn test_delay(&self, end: bool) {
        if let Some(w) = self.watch.get() {
            w.test_delay(end);
        }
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
                // with what the last of them left there, where that is known
                let known = |w: &Written| -> Vec<(String, Option<Option<Vec<u8>>>)> {
                    let files = w.files.iter().map(|(p, now)| (p.clone(), Some(now.clone())));
                    files.chain(w.accepted.iter().map(|p| (p.clone(), None))).collect()
                };
                let files: BTreeMap<_, _> = late().flat_map(known).collect();
                (own.published, files, late().flat_map(|w| w.memories.clone()).collect::<Vec<_>>())
            };
            if upto > from {
                // read without holding up writes, but not forever
                if round < 3 {
                    publishing = None;
                }
                r = match &r {
                    Ok(s) => {
                        let now: Changes = files.iter().filter_map(|(p, known)| Some((self.root.join(p), self.now_or(p, known.as_ref())?))).collect();
                        self.view(s, cfg, now, &memories)
                    }
                    // it may have seen half of a write
                    Err(_) => {
                        inputs::look_again();
                        self.load(cfg, None)
                    }
                };
                from = upto;
            }
            if publishing.is_some() {
                r = r.map_err(super::unreadable);
                // a reader finds one of the two at any moment
                if r.is_err() {
                    self.keep_good(from);
                }
                *lock(&self.cache) = Some((sig, r.clone()));
                if r.is_ok() {
                    *lock(&self.good) = None;
                }
                let mut own = lock(&self.own);
                own.published = from;
                own.reload_from = None;
                own.trim();
                break;
            }
        }
        r
    }

    /// Before a failed reload is put in place that read the writes up to number
    /// `from`: keep the snapshot that is shown, with those writes.
    fn keep_good(&self, from: u64) {
        let good = self.shown().map(|s| {
            let (files, memories) = {
                let own = lock(&self.own);
                let new = || own.between(own.published, from);
                let files: Vec<String> = new().flat_map(|w| w.files.iter().map(|(p, _)| p).chain(&w.accepted)).cloned().collect();
                (files, new().flat_map(|w| w.memories.clone()).collect::<Vec<_>>())
            };
            if files.is_empty() && memories.is_empty() {
                return s;
            }
            let files = files.into_iter().filter_map(|p| Some((self.root.join(&p), self.read_file(&p).ok()?))).collect();
            self.view(&s, &s.cfg, files, &memories).unwrap_or(s)
        });
        *lock(&self.good) = good;
    }

    /// A file as it is now. One that cannot be read (another program has it open)
    /// is not gone: it is what this process wrote (`known`), or what the snapshot
    /// in place has of it. None: nobody knows, so the reload counts.
    fn now_or(&self, rel: &str, known: Option<&Option<Vec<u8>>>) -> Option<Option<Vec<u8>>> {
        self.read_file(rel).ok().or_else(|| {
            // the next check reads everything again
            self.self_dirty.store(true, Ordering::SeqCst);
            known.cloned().or_else(|| {
                let shown = self.shown()?;
                Some(Some(shown.inputs.text(&self.root.join(rel))?.as_bytes().to_vec()))
            })
        })
    }

    /// Have every write answered until now in the graph. It takes a moment only
    /// right after an answer, until the index thread has built the graph; what
    /// that thread cannot build in memory a reload brings.
    pub(crate) fn show_accepted(&self) {
        if self.saver().is_none() {
            return;
        }
        let (seq, published) = {
            let own = lock(&self.own);
            (own.seq, own.published)
        };
        if published < seq {
            crate::calllog::phase("snapshot.accepted", || self.publish_writes(seq, None));
        }
    }

    /// The snapshot a write plans on: (the loaded one, the same with the
    /// configuration as it is now). It does not wait for a reload another
    /// thread runs.
    pub(crate) fn write_base(&self) -> Result<Prepared, String> {
        let until = crate::accept::look_until(0.5);
        self.look_at_log();
        let loaded = match (self.loaded(), until) {
            // a watcher brings outside changes in
            (Some(r), _) if self.watch.get().is_some_and(|w| w.active()) => r?,
            // no watcher: look for changes, as every call does
            (Some(r), Some(t)) => self.refresh_until(t).unwrap_or(r)?,
            // the first load, or the command line: nothing to plan on without it
            _ => self.refresh()?.0?,
        };
        let base = self.with_settings(&loaded)?;
        Ok((loaded, base))
    }

    /// The same files with the settings as they are now.
    fn with_settings(&self, s: &Arc<Snapshot>) -> Result<Arc<Snapshot>, String> {
        let cfg = self.config()?;
        if Arc::ptr_eq(&cfg, &s.cfg) { Ok(s.clone()) } else { self.view(s, &cfg, Changes::new(), &[]).map_err(super::unreadable) }
    }

    /// The snapshot for what a write tool reads before its write begins. A read
    /// tool may answer with the settings from before a change that the watcher
    /// did not bring in yet; what is written may not leave out what they name now.
    pub(crate) fn before_write(&self) -> Result<Arc<Snapshot>, String> {
        let s = self.snapshot()?;
        if crate::accept::base().is_some() { Ok(s) } else { self.with_settings(&s) }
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
        // nor are pictures and videos, and a file of this size holds no text
        const MOST: u64 = 64 << 20;
        let no_text = |p: &str| crate::files::media(p).is_some() || std::fs::metadata(self.root.join(p)).is_ok_and(|m| m.len() > MOST);
        for p in seen.paths().filter(|p| !memory.as_ref().is_some_and(|m| crate::config::in_folder(p, m)) && !no_text(p)) {
            // a path that cannot be used is no reason to stop every write
            let Ok(now) = self.read_file(p) else { continue };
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
        {
            let mut wrote = lock(&self.wrote);
            wrote.extend(w.files.iter().map(|(p, _)| p.clone()));
            if !w.memories.is_empty()
                && let Ok(cfg) = self.config()
            {
                wrote.extend(cfg.memory.as_ref().map(|m| m.path.trim_end_matches('/').to_string()));
            }
        }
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
        let (upto, mut files, accepted, memories) = {
            let own = lock(&self.own);
            if own.published >= seq {
                // a write that came later took this one along
                return;
            }
            let new = || own.between(own.published, own.seq);
            let files: Changes = new().flat_map(|w| w.files.iter().map(|(p, c)| (self.root.join(p), c.clone()))).collect();
            let accepted: Vec<String> = new().flat_map(|w| w.accepted.clone()).collect();
            (own.seq, files, accepted, new().flat_map(|w| w.memories.clone()).collect::<Vec<_>>())
        };
        for p in accepted {
            // one that cannot be read now stays as it is shown; a reload reports it
            if let Ok(now) = self.read_file(&p) {
                files.insert(self.root.join(&p), now);
            }
        }
        let Some((sig, now)) = lock(&self.cache).clone() else { return };
        let alone = memories.is_empty() && lock(&self.own).published + 1 == upto;
        // (not in the condition: there it would stay locked for the whole block)
        let good = lock(&self.good).clone();
        if now.is_err()
            && let Some(s) = good
            && let Ok(s) = self.view(&s, &s.cfg, files.clone(), &memories)
        {
            // reads go on with the last good one: it has this write too
            *lock(&self.good) = Some(s);
            if prepared.is_none() {
                let mut own = lock(&self.own);
                own.published = upto;
                own.trim();
                return;
            }
        }
        let new = match (now, prepared) {
            (Ok(s), Some((from, new))) if alone && Arc::ptr_eq(&s, &from) => Ok(new),
            (Ok(s), prepared) => self.view(&s, &s.cfg, files, &memories).or_else(|e| prepared.map(|p| p.1).ok_or(e)),
            // a reload that saw half of this write
            (Err(e), prepared) => prepared.map(|p| p.1).ok_or(e),
        };
        if let Ok(s) = new {
            *lock(&self.cache) = Some((sig, Ok(s)));
            *lock(&self.good) = None;
            let mut own = lock(&self.own);
            own.published = upto;
            own.trim();
        }
    }

    /// A file as everybody must see it: with the writes that are answered but
    /// not saved yet.
    pub fn read_file(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        // the layer first: a write leaves it only when it is in the file
        let waiting = lock(&self.waiting).clone();
        if waiting.derived().any(|p| p == rel) {
            // made from all the others: it is what the loaded graph says
            let s = crate::accept::base().or_else(|| self.shown());
            if let Some(t) = s.and_then(|s| s.inputs.text(&self.root.join(rel))) {
                // with the line ends it will have
                return Ok(Some(crate::txn::as_text(crate::txn::Plan::read(&self.root, rel)?, &t)));
            }
        }
        self.with_waiting(waiting, rel)
    }

    /// A file with what waits for it on top.
    fn with_waiting(&self, mut waiting: Arc<crate::waiting::Waiting>, rel: &str) -> Result<Option<Vec<u8>>, String> {
        loop {
            let text = waiting.content(rel, || {
                crate::txn::fault::run("read_waiting");
                crate::txn::Plan::read(&self.root, rel)
            });
            if !waiting.is_list(rel) {
                return text;
            }
            // saved while the file was read, here or by the server: the lines could be there twice
            self.look_at_log();
            let now = lock(&self.waiting).clone();
            if Arc::ptr_eq(&now, &waiting) {
                return text;
            }
            waiting = now;
        }
    }

    /// The transaction about to run adds the lines of these writes to a list.
    /// `hash`: of the text it has then.
    pub(crate) fn saving_list(&self, path: &str, hash: String, ops: std::collections::HashSet<String>) {
        Arc::make_mut(&mut lock(&self.waiting)).saving(path, hash, ops);
    }

    /// [`crate::util::read_text`], as everybody must see it.
    pub(crate) fn read_text(&self, rel: &str) -> Result<String, String> {
        let path = self.root.join(rel);
        match self.waiting().has(rel).then(|| self.read_file(rel)).transpose()?.flatten() {
            Some(t) => inputs::decode(&path, t),
            None => crate::util::read_text(&path),
        }
    }

    /// Whether there is such a file, as everybody must see it.
    pub(crate) fn is_file(&self, rel: &str) -> bool {
        if self.waiting().has(rel) { self.read_file(rel).is_ok_and(|t| t.is_some()) } else { self.root.join(rel).is_file() }
    }

    /// Whether there is such a file or folder, as everybody must see it.
    pub(crate) fn exists(&self, rel: &str) -> bool {
        let waiting = lock(&self.waiting).clone();
        if waiting.paths().any(|p| p == rel) {
            return self.read_file(rel).is_ok_and(|t| t.is_some());
        }
        self.root.join(rel).exists() || waiting.paths().any(|p| p != rel && crate::config::in_folder(p, rel) && self.read_file(p).is_ok_and(|t| t.is_some()))
    }

    /// The writes that are answered and not in the files yet.
    pub(crate) fn waiting(&self) -> Arc<crate::waiting::Waiting> {
        lock(&self.waiting).clone()
    }

    /// The same for a tool that reads files by path and needs no graph. Ask for
    /// it before you look at the disk: a write leaves it only when it is there.
    pub(crate) fn unsaved(&self) -> Arc<crate::waiting::Waiting> {
        self.look_at_log();
        let waiting = self.waiting();
        if waiting.derived().next().is_some() {
            // made from the graph; whoever reads such a file sees that there is none
            let _ = self.snapshot();
        }
        waiting
    }

    /// What the waiting writes change, for a load.
    pub(super) fn waiting_changes(&self) -> Changes {
        let waiting = {
            let waiting = lock(&self.waiting);
            self.laid_turn.store(self.log_turn.load(Ordering::SeqCst), Ordering::SeqCst);
            waiting.clone()
        };
        let now = |p| self.with_waiting(waiting.clone(), p);
        // a file that cannot be read: the load comes upon it itself
        waiting.paths().filter_map(|p| Some((self.root.join(p), now(p).ok()?))).collect()
    }

    /// Take in a write that is in the accept log. From now on no reload and no
    /// other write misses it; the graph has it after [`Workspace::index`]. This
    /// waits for no snapshot being built and reads no file, so it can stand
    /// between the log and the answer. Returns its number.
    pub fn accepted(&self, write: Arc<Accept>) -> u64 {
        let paths = write.files.iter().map(|f| f.path().to_string()).collect();
        let memories = self.entries_in(&write);
        // held for both, so the layer has every write that has a number
        let mut waiting = lock(&self.waiting);
        Arc::make_mut(&mut waiting).add(write);
        let mut own = lock(&self.own);
        own.seq += 1;
        let seq = own.seq;
        own.writes.push((seq, Written { accepted: paths, memories, ..Default::default() }));
        seq
    }

    /// The memory entries a write makes or changes.
    fn entries_in(&self, write: &Accept) -> Vec<MemoryItem> {
        let Some(dir) = self.config().ok().and_then(|c| c.memory.as_ref().map(|m| m.path.trim_end_matches('/').to_string())) else { return Vec::new() };
        let entry = |f: &FileOp| match f {
            FileOp::Put { path, after, .. } if crate::config::in_folder(path, &dir) => crate::memory::markdown::parse_item(after).ok(),
            _ => None,
        };
        write.files.iter().filter_map(entry).collect()
    }

    /// Answered writes that another process has in its log, or left there, as
    /// this process must see the files: without those that are in the files already
    /// ([`crate::saver::not_in_files`]). One that has the log itself knows.
    pub(super) fn look_at_log(&self) {
        if self.own_log.load(Ordering::SeqCst) > 0 {
            return;
        }
        let read = match crate::accept_place::mark(&self.root) {
            Ok(None) if !self.borrowed.swap(false, Ordering::SeqCst) => return,
            Ok(None) => Ok(Waiting::default()),
            Ok(Some(m)) => {
                self.borrowed.store(true, Ordering::SeqCst);
                self.waits_in(&m.log)
            }
            Err(e) => Err(e),
        };
        let new = match read {
            Ok(w) => w,
            Err(e) => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| eprintln!("seogo: answered writes may wait that cannot be read: {e}"));
                return;
            }
        };
        let mut now = lock(&self.waiting);
        // taken over while it was read: what was read is old
        if self.own_log.load(Ordering::SeqCst) == 0 && !now.same(&new) {
            *now = Arc::new(new);
            self.log_turn.fetch_add(1, Ordering::SeqCst);
            self.self_dirty.store(true, Ordering::SeqCst);
        }
    }

    fn waits_in(&self, log: &std::path::Path) -> Result<Waiting, String> {
        let writes = crate::accept_log::read(log)?.writes.into_iter().filter(|w| w.done.is_none()).map(|w| w.write).collect();
        crate::saver::not_in_files(&self.root, &self.config()?.write.audit_log, &mut lock(&self.noted), writes)
    }

    /// The log is this process's from now on: it adds the writes itself.
    pub(crate) fn forget_waiting(&self) {
        let mut waiting = lock(&self.waiting);
        self.own_log.fetch_add(1, Ordering::SeqCst);
        *waiting = Default::default();
    }

    /// The log is not this process's any more.
    pub(crate) fn gave_log_back(&self) {
        self.own_log.fetch_sub(1, Ordering::SeqCst);
    }

    /// Bring the graph up to accepted write `seq` at least. It takes as long as
    /// building the graph: not on the way to an answer.
    pub fn index(&self, seq: u64) {
        self.publish_writes(seq, None);
        if lock(&self.own).published < seq {
            // it could not be built in memory: from the files, then
            self.recheck();
        }
    }

    /// These accepted writes are in the files now, on disk.
    pub fn saved(&self, ops: &[String]) {
        Arc::make_mut(&mut lock(&self.waiting)).done(ops);
        self.recheck();
    }

    /// These files are not what the snapshot says (an answered write that was
    /// kept aside, one merged with someone else's): the next read has them.
    pub(crate) fn look_again(&self, paths: Vec<String>) {
        self.note_write(Written { accepted: paths, ..Default::default() });
    }

    /// Have the files checked again soon (after a write that failed midway).
    pub(crate) fn recheck(&self) {
        self.wrote_somewhere();
        self.self_dirty.store(true, Ordering::SeqCst);
        self.check_files_soon();
    }

    /// Files changed and nobody says which: the next check looks at everything.
    fn wrote_somewhere(&self) {
        lock(&self.wrote).insert(String::new());
    }

    /// After a command changed files (sync, migrate): the next snapshot checks
    /// the sources. With a watcher the check runs now. Write tools use
    /// [`Workspace::wrote`] instead, which waits for no reload.
    pub fn invalidate(&self) {
        self.wrote_somewhere();
        self.self_dirty.store(true, std::sync::atomic::Ordering::SeqCst);
        if self.watch.get().is_some_and(|w| w.active()) {
            let _ = self.refresh();
        }
    }

    /// Drop the texts that can be made or read again and were not used for this
    /// long. Returns the bytes let go.
    pub fn let_go(&self, idle: Duration) -> usize {
        let last = lock(&self.inputs).clone();
        // a write made in memory may be ahead of the last load
        let shown = self.shown().map(|s| s.inputs.clone());
        last.let_go(idle) + shown.map_or(0, |i| i.let_go(idle))
    }

    /// The loaded snapshot, if any, without checking the sources.
    pub fn loaded(&self) -> Option<Result<Arc<Snapshot>, String>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, r)| r.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accept_log::FileOp;

    /// The graph is built after the answer, and that takes its time. The next
    /// write must not wait for it, neither to plan nor to be taken in.
    #[test]
    fn a_write_is_accepted_while_a_snapshot_is_built() {
        let d = tempfile::tempdir().unwrap();
        crate::local::isolate_state(std::env::temp_dir().join("seogo-unit-state"));
        std::fs::write(d.path().join("seogo.toml"), "schema_version = 1\n").unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        ws.snapshot().unwrap();
        let write = |op: &str, after: &str| Accept {
            op: op.into(),
            records: false,
            at: String::new(),
            date: String::new(),
            request: None,
            tool: String::new(),
            room: String::new(),
            actor: String::new(),
            targets: Vec::new(),
            confirm: None,
            files: vec![FileOp::Put { path: "a.md".into(), before: None, after: after.into() }],
            answer: serde_json::Value::Null,
        };
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::scope(|t| {
            let building = lock(&ws.publish);
            t.spawn(|| {
                ws.accepted(Arc::new(write("1", "one")));
                let last = ws.accepted(Arc::new(write("2", "two")));
                let seen = ws.read_file("a.md").unwrap();
                let base = ws.write_base().is_ok();
                done.send((last, seen, base)).unwrap();
            });
            let got = wait.recv_timeout(std::time::Duration::from_secs(20));
            drop(building);
            assert_eq!(got.expect("it waited for the snapshot"), (2, Some(b"two".to_vec()), true));
        });
        ws.index(2);
        let own = lock(&ws.own);
        assert_eq!((own.published, own.writes.len()), (2, 0));
    }
}
