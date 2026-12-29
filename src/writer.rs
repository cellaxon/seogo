//! Who may write in a workspace.
//!
//! One lock per workspace, `.seogo/local/write.lock`, decides which process
//! writes: every way to change its files (tools of a server, the command line,
//! the queue of waiting memory entries, `memory upgrade`, `commit`, `sync`)
//! takes it first with [`hold`] and lets it go when the change is in place.
//! Threads of one process take turns the same way, and a thread that has the
//! lock may take it again.
//!
//! A process that has accepted changes it has not written to the files yet
//! stays the writer with [`Held::keep`]: its own threads go on writing, and
//! every other process is refused until the last [`Keep`] is gone.
//!
//! It is a lock of the operating system on an open file. When the process
//! ends, however it ends, the next one gets it; nobody has to delete a file.
//! `.seogo/local/writer.json` only says who took it last, for the error of a
//! process that waited in vain.
//!
//! Whoever takes it first does what a stopped seogo left half done in the folder
//! ([`crate::swap`]); until that is done nobody gets it.
//!
//! While the thread that saves answered writes ([`crate::saver`]) has it, another thread of
//! this process may write what those files have nothing to do with ([`beside`]).
//!
//! Lock order: request number, writer, then the locks of the memory store.

use crate::fail::{Fail, Kind};
use crate::{txn, util};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    /// The thread that writes now, and how often it took the lock.
    owner: Option<(ThreadId, usize)>,
    /// The owner puts answered writes into the files.
    saving: bool,
    /// The thread that writes beside it.
    beside: Option<ThreadId>,
    /// Threads that wait for their turn, and how many had one.
    waiting: usize,
    turns: u64,
    /// Reasons to stay the writer between two writes.
    keeps: usize,
    /// The locked file, while this process is the writer.
    file: Option<txn::Locked>,
}

#[derive(Default)]
pub(crate) struct Slot {
    state: Mutex<State>,
    free: Condvar,
}

impl Slot {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Let other processes write once nothing here needs the lock.
    fn settle(&self, s: &mut State) {
        if s.owner.is_none() && s.keeps == 0 {
            s.file = None;
        }
    }
}

/// The lock files this process uses.
static SLOTS: LazyLock<Mutex<HashMap<PathBuf, Arc<Slot>>>> = LazyLock::new(Default::default);
static ROLE: OnceLock<&'static str> = OnceLock::new();

/// The role of `seogo sync`. It has the lock for a while where a folder is large, and whoever
/// waited in vain hears that this ends.
pub const SYNC: &str = "seogo sync";

/// What this process is, for the error other processes show ("HTTP server").
pub fn set_role(role: &'static str) {
    let _ = ROLE.set(role);
}

/// The right to write, for the thread that took it.
pub struct Held {
    slot: Arc<Slot>,
    /// Belongs to its thread.
    _thread: PhantomData<*const ()>,
}

impl Held {
    /// Stay the writer after this write, until the returned value is dropped.
    pub fn keep(&self) -> Keep {
        self.slot.state().keeps += 1;
        Keep(self.slot.clone())
    }
}

impl Held {
    /// What this thread writes until it lets go are answered writes.
    pub(crate) fn saves(&self) {
        self.slot.state().saving = true;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut s = self.slot.state();
        s.owner = s.owner.take().and_then(|(t, n)| (n > 1).then_some((t, n - 1)));
        s.saving &= s.owner.is_some();
        self.slot.settle(&mut s);
        drop(s);
        self.slot.free.notify_all();
    }
}

/// This process stays the writer; see [`Held::keep`].
pub struct Keep(Arc<Slot>);

impl Drop for Keep {
    fn drop(&mut self) {
        let mut s = self.0.state();
        s.keeps -= 1;
        self.0.settle(&mut s);
    }
}

/// The turn of a thread that writes something of its own while this process saves
/// answered writes, or the lock itself.
pub(crate) enum Beside {
    Writer { _held: Held },
    Saver { slot: Arc<Slot>, _keep: Keep },
}

impl Drop for Beside {
    fn drop(&mut self) {
        if let Beside::Saver { slot, .. } = self {
            slot.state().beside = None;
            slot.free.notify_all();
        }
    }
}

/// [`hold`] for a write that touches no file which an answered write may be about: it does
/// not wait for the thread that saves those. All others still take turns with it.
pub(crate) fn beside(root: &Path, wait: Duration) -> Result<Beside, Fail> {
    let until = Instant::now() + wait;
    let path = lock_path(root)?;
    let slot = slot_of(&path);
    let me = std::thread::current().id();
    {
        let mut s = slot.state();
        while s.saving && s.owner.is_some_and(|(t, _)| t != me) {
            // (with the file: it may only be on its way to it)
            if s.beside.is_none() && s.file.is_some() {
                s.beside = Some(me);
                s.keeps += 1;
                return Ok(Beside::Saver { slot: slot.clone(), _keep: Keep(slot.clone()) });
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(in_vain(&path, wait, "another write of this process"));
            }
            s = slot.free.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    Ok(Beside::Writer { _held: hold(root, until.saturating_duration_since(Instant::now()))? })
}

/// Between two transactions of one thread: whoever waits gets a turn first. Without this
/// the thread that lets go takes the lock again before another one has woken up.
pub(crate) fn let_others(root: &Path) {
    let Ok(slot) = lock_path(root).map(|p| slot_of(&p)) else { return };
    let end = Instant::now() + Duration::from_millis(200);
    let before = slot.state().turns;
    while Instant::now() < end && matches!(&*slot.state(), s if s.waiting > 0 && s.turns == before) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn slot_of(lock: &Path) -> Arc<Slot> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner()).entry(lock.into()).or_default().clone()
}

/// Become the writer of the workspace, waiting at most `wait`. The error of a
/// wait in vain names the lock file and who has it.
pub fn hold(root: &Path, wait: Duration) -> Result<Held, Fail> {
    let (held, first) = take(root, wait)?;
    if first && crate::swap::pending(root) {
        crate::swap::finish(root)?;
    }
    Ok(held)
}

/// Also whether this thread did not have it yet.
fn take(root: &Path, wait: Duration) -> Result<(Held, bool), Fail> {
    let until = Instant::now() + wait;
    let path = lock_path(root)?;
    let slot = slot_of(&path);
    let me = std::thread::current().id();
    let held = || Held { slot: slot.clone(), _thread: PhantomData };
    let mut s = slot.state();
    loop {
        let beside = s.beside;
        match &mut s.owner {
            Some((t, n)) if *t == me => {
                *n += 1;
                return Ok((held(), false));
            }
            None if beside.is_none_or(|t| t == me) => break,
            _ => {}
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(in_vain(&path, wait, "another write of this process"));
        }
        s.waiting += 1;
        s = slot.free.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        s.waiting -= 1;
    }
    s.turns += 1;
    // from here on an error drops `held`, which gives the turn to the next thread
    s.owner = Some((me, 1));
    let held = held();
    if s.file.is_some() {
        return Ok((held, true));
    }
    drop(s);
    let file = txn::lock_file(&path, until.saturating_duration_since(Instant::now()))
        .map_err(|e| if e.is(Kind::Locked) { in_vain(&path, wait, &holder(&path)) } else { e })?;
    let info = json!({"pid": std::process::id(), "what": ROLE.get().unwrap_or(&"seogo"), "since": util::now_rfc3339()});
    let _ = std::fs::write(info_path(&path), info.to_string());
    slot.state().file = Some(file);
    Ok((held, true))
}

/// Whether this thread is the writer now.
pub(crate) fn mine(root: &Path) -> bool {
    let slot = lock_path(root).ok().and_then(|p| SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(&p).cloned());
    slot.is_some_and(|s| s.state().owner.is_some_and(|(t, _)| t == std::thread::current().id()))
}

fn in_vain(path: &Path, wait: Duration, who: &str) -> Fail {
    Kind::Locked.with(format!("timed out after {}s waiting for lock {}, held by {who}", (wait.as_secs_f64() * 10.0).round() / 10.0, util::display_path(path)))
}

fn lock_path(root: &Path) -> Result<PathBuf, String> {
    txn::check_local_chain(root)?;
    Ok(txn::local_folder(root, &[], true)?.join("write.lock"))
}

fn info_path(lock: &Path) -> PathBuf {
    lock.with_file_name("writer.json")
}

fn holder(lock: &Path) -> String {
    let v: Value = std::fs::read_to_string(info_path(lock)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    match (v["what"].as_str(), v["pid"].as_u64(), v["since"].as_str()) {
        (Some(what), Some(pid), Some(since)) => {
            let ends = if what == SYNC { ". A sync is running; try again in a moment" } else { "" };
            format!("{what} (pid {pid}, since {since}){ends}")
        }
        _ => "another seogo".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(60);

    /// What another process would get.
    fn others(root: &Path) -> bool {
        txn::lock_file(&lock_path(root).unwrap(), Duration::ZERO).is_ok()
    }

    #[test]
    fn a_thread_may_take_it_again_and_others_wait() {
        let d = tempfile::tempdir().unwrap();
        let a = hold(d.path(), SHORT).unwrap();
        let b = hold(d.path(), SHORT).unwrap();
        let elsewhere = || std::thread::scope(|t| t.spawn(|| hold(d.path(), SHORT).map(drop)).join().unwrap());
        drop(a);
        let e = elsewhere().unwrap_err().text;
        assert!(e.contains("timed out") && e.contains("write.lock"), "{e}");
        assert!(!others(d.path()));
        drop(b);
        elsewhere().unwrap();
        assert!(others(d.path()));
    }

    #[test]
    fn keeping_it_shuts_out_other_processes_but_not_this_one() {
        let d = tempfile::tempdir().unwrap();
        let first = hold(d.path(), SHORT).unwrap().keep();
        assert!(!others(d.path()));
        let second = std::thread::scope(|t| t.spawn(|| hold(d.path(), SHORT).unwrap().keep()).join().unwrap());
        drop(first);
        assert!(!others(d.path()));
        drop(second);
        assert!(others(d.path()));
    }

    #[test]
    fn beside_the_one_that_saves_one_more_writes() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let elsewhere = |f: &(dyn Fn() -> bool + Sync)| std::thread::scope(|t| t.spawn(f).join().unwrap());
        let saves = hold(root, SHORT).unwrap();
        assert!(!elsewhere(&|| beside(root, SHORT).is_ok()), "any other write is waited for");
        saves.saves();
        let (tell, told) = std::sync::mpsc::channel::<()>();
        let (up, there) = std::sync::mpsc::channel();
        std::thread::scope(|t| {
            t.spawn(move || {
                let b = beside(root, SHORT).unwrap();
                up.send(matches!(b, Beside::Saver { .. })).unwrap();
                told.recv().unwrap();
            });
            assert!(there.recv().unwrap());
            // one at a time, and nobody else gets the lock when the saver is done
            assert!(!elsewhere(&|| beside(root, SHORT).is_ok()) && !elsewhere(&|| hold(root, SHORT).is_ok()));
            // (how long it waited, not what was left of that)
            assert!(elsewhere(&|| beside(root, SHORT).is_err_and(|e| e.is(Kind::Locked) && e.text.contains("after 0.1s"))));
            drop(saves);
            assert!(!others(root) && hold(root, SHORT).is_err() && !elsewhere(&|| beside(root, SHORT).is_ok()));
            tell.send(()).unwrap();
            hold(root, Duration::from_secs(20)).unwrap();
            assert!(others(root));
        });
    }

    #[test]
    fn a_lock_held_by_another_process_is_named_and_not_taken() {
        let d = tempfile::tempdir().unwrap();
        drop(hold(d.path(), SHORT).unwrap());
        let other = txn::lock_file(&lock_path(d.path()).unwrap(), Duration::ZERO).unwrap();
        let e = hold(d.path(), SHORT).err().unwrap().text;
        assert!(e.contains("timed out") && e.contains(&format!("pid {}", std::process::id())), "{e}");
        drop(other);
        hold(d.path(), SHORT).unwrap();
    }
}
