//! From a write request to the moment it is accepted.
//!
//! A write tool plans on the snapshot the server has ([`op`]), never on a
//! reload it waits for. The files it is about to change are read directly: if
//! one of them says something else than the snapshot (someone edited it, or
//! another write came first), the snapshot is brought up to date with those
//! files in memory and the write is planned again. So an outside change of a
//! target is never overwritten with old content, and a reload of the whole
//! workspace, however slow, holds up no write.
//!
//! Everything before the first change to a file is the *wait*. It is limited
//! to [`LIMIT`]: [`begin`] is the one step from waiting to writing, and a
//! request is on one side of it or the other. [`Gate::refuse`] ends the wait;
//! after that `begin` fails, so a request answered with `not_accepted` is never
//! written later.

use crate::fail::{Fail, Kind};
use crate::store::{Snapshot, Workspace};
use crate::{saver, txn, writer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Longest a write waits before it is accepted.
pub const LIMIT: Duration = Duration::from_secs(5);

/// Most times a write is planned again because its files changed meanwhile.
const ROUNDS: usize = 5;

/// How every error of a request that was not accepted starts.
pub const NOT_ACCEPTED: &str = "not_accepted: ";

const WAITING: u8 = 0;
const ACCEPTED: u8 = 1;
const REFUSED: u8 = 2;

/// One request's way from waiting to accepted or refused.
pub struct Gate {
    state: AtomicU8,
    limit: Duration,
    until: Mutex<Instant>,
    /// The request has a number, and it is not known (yet) whether an earlier try
    /// with it counts.
    repeats: AtomicBool,
}

impl Gate {
    pub fn new(limit: Duration) -> Arc<Gate> {
        Arc::new(Gate { state: AtomicU8::new(WAITING), limit, until: Mutex::new(Instant::now() + limit), repeats: AtomicBool::new(false) })
    }

    /// When the wait ends. [`reading`] can move it.
    pub fn until(&self) -> Instant {
        *self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_until(&self, t: Instant) {
        *self.until.lock().unwrap_or_else(PoisonError::into_inner) = t;
    }

    /// See [`Gate::repeats`].
    pub(crate) fn may_repeat(&self, may: bool) {
        self.repeats.store(may, Ordering::SeqCst);
    }

    fn step(&self, to: u8) -> bool {
        match self.state.compare_exchange(WAITING, to, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => true,
            Err(now) => now == to,
        }
    }

    /// End the wait. False when the request was accepted before.
    pub fn refuse(&self) -> bool {
        self.step(REFUSED)
    }

    /// Accept the request, unless its time is up or its wait was ended.
    pub(crate) fn accept(&self) -> Result<(), String> {
        if self.state.load(Ordering::SeqCst) != ACCEPTED && (Instant::now() >= self.until() || !self.step(ACCEPTED)) {
            self.refuse();
            return Err(self.error());
        }
        Ok(())
    }

    /// The answer to a request refused by the time limit.
    pub fn error(&self) -> String {
        let why = format!("the write could not start within {:.1}s (files, a lock or the first load are slow)", self.limit.as_secs_f64());
        if self.repeats.load(Ordering::SeqCst) { not_started(&why) } else { not_accepted(&why) }
    }
}

pub(crate) fn not_accepted(why: &str) -> String {
    format!("{NOT_ACCEPTED}{why}{NOT_LATER}")
}

const NOT_LATER: &str = "; nothing was written, and this request will not be written later";

/// The same before anybody could look whether an earlier try with this number
/// counts: about that one it says nothing.
pub(crate) fn not_started(why: &str) -> String {
    let why = why.strip_prefix(NOT_ACCEPTED).unwrap_or(why);
    let why = why.strip_suffix(NOT_LATER).unwrap_or(why);
    format!(
        "{NOT_ACCEPTED}{why}; this request was not started. If it was sent before with the same request_id, that try may count and be saved later: send it again with the same request_id, not with a new one"
    )
}

/// (workspace-relative path, content now; None = no file)
pub(crate) type Files = Vec<(String, Option<Vec<u8>>)>;

/// Why a write is planned again.
enum Again {
    /// These files are not what the snapshot has: (path, content now).
    Files(Files),
    /// Another write was published before this one had the write lock.
    Newer,
    /// The error may only be due to outside changes that are not loaded yet.
    CatchUp,
}

struct Op {
    /// The loaded snapshot this write started from.
    loaded: Arc<Snapshot>,
    /// `loaded`, up to date with the files this write looked at.
    base: Arc<Snapshot>,
    /// Every write answered up to this one was there when the plan began
    /// ([`saver::Saver::number`]).
    from: u64,
    again: Option<Again>,
    /// What other processes wrote before this write had the lock, once it was
    /// looked up; `base` has it.
    others: Option<Files>,
    /// The workspace write lock, kept while the write is planned again.
    lock: Option<writer::Held>,
    /// The files this write has read ([`read`]).
    read: HashMap<String, Option<Vec<u8>>>,
}

thread_local! {
    static GATE: RefCell<Option<Arc<Gate>>> = const { RefCell::new(None) };
    static OP: RefCell<Option<Op>> = const { RefCell::new(None) };
}

/// Run a write tool behind `gate`.
pub fn within<T>(gate: Arc<Gate>, f: impl FnOnce() -> T) -> T {
    struct Back(Option<Arc<Gate>>);
    impl Drop for Back {
        fn drop(&mut self) {
            GATE.with(|g| *g.borrow_mut() = self.0.take());
        }
    }
    let _back = Back(GATE.with(|g| g.borrow_mut().replace(gate)));
    f()
}

/// Run `f` as work of its own, not as part of the request on this thread: a
/// store that takes in files someone else changed (`git pull`) neither accepts
/// the request that happened to look, nor is cut short by its time limit.
pub(crate) fn aside<T>(f: impl FnOnce() -> T) -> T {
    struct Back(Option<Arc<Gate>>);
    impl Drop for Back {
        fn drop(&mut self) {
            GATE.with(|g| *g.borrow_mut() = self.0.take());
        }
    }
    let _back = Back(GATE.with(|g| g.borrow_mut().take()));
    crate::inputs::until(None, f)
}

/// Read files that a write is about, before it is planned and without any lock,
/// for at most `most`: many of them take longer than a write may wait. `f` gets
/// the time to stop at; None on the command line, where nobody waits for an
/// answer. The time limit of the write counts from its end.
pub(crate) fn reading<T>(most: Duration, f: impl FnOnce(Option<Instant>) -> T) -> T {
    let g = gate();
    let stop = Instant::now() + most;
    if let Some(g) = &g {
        g.set_until(stop + g.limit);
    }
    let r = crate::calllog::phase("read.files", || f(g.is_some().then_some(stop)));
    if let Some(g) = &g {
        g.set_until(Instant::now() + g.limit);
    }
    r
}

pub(crate) fn gate() -> Option<Arc<Gate>> {
    GATE.with(|g| g.borrow().clone())
}

/// When a server's write gives up looking for newer state and goes on with
/// what it has: a part of the limit is left for the write itself. None on the
/// command line, which loads the workspace itself first.
pub(crate) fn look_until(part: f64) -> Option<Instant> {
    gate().map(|g| g.until() - g.limit.mul_f64(1.0 - part))
}

/// A lock a write needs before it is accepted. Outside a server's request
/// (the command line, the queue of waiting memory entries, which is tried
/// again) it waits as long as other commands do.
pub(crate) fn lock_file(path: &Path) -> Result<txn::Locked, String> {
    let Some(g) = gate() else { return Ok(txn::lock_file(path, txn::LOCK_TIMEOUT)?) };
    Ok(txn::lock_file(path, g.until().saturating_duration_since(Instant::now())).map_err(refused)?)
}

/// Of a request that waited for a lock in vain nothing is written.
fn refused(e: Fail) -> Fail {
    if e.is(Kind::Locked) { Kind::NotAccepted.with(not_accepted(&e.text)) } else { e }
}

/// Become the writer of the workspace for a plan, once no other program has its
/// files open. A server's request stops waiting a moment before its time limit,
/// so that its error says which file is open.
pub(crate) fn writer_for(ws: &Workspace, plan: &txn::Plan, alone: bool) -> Result<writer::Held, String> {
    txn::lock_when_free(&ws.root, plan, look_until(0.95), || Ok(writer(ws, alone)?))
}

/// Whether no writes are answered first here: asked before a write looks for those
/// that are, and told to [`writer`].
pub(crate) fn alone(ws: &Workspace) -> bool {
    ws.saver().is_none()
}

/// Become the writer of the workspace. A server's request stops waiting a
/// moment before its time limit, so that its error says who has the lock.
pub(crate) fn writer(ws: &Workspace, alone: bool) -> Result<writer::Held, Fail> {
    let not = |why: &str| Kind::NotAccepted.with(not_accepted(why));
    let left = || look_until(0.95).map(|u| u.saturating_duration_since(Instant::now()));
    settled(ws, left().unwrap_or(saver::PATIENCE)).map_err(|e| not(&e))?;
    txn::fault::run("writer_lock");
    let held = match left() {
        None => txn::write_lock(&ws.root)?,
        Some(left) => {
            let held = writer::hold(&ws.root, left).map_err(refused)?;
            crate::accept_place::nobody_left(&ws.root).map_err(|e| not(&e))?;
            held
        }
    };
    if alone && ws.saver().is_some() {
        // planned without the writes that were answered since
        return Err(not("the server took over answered writes just now"));
    }
    Ok(held)
}

/// [`writer`] for an entry of a memory store that is a database: no answered write is
/// about it, so it does not wait while those of this server are put into the files.
pub(crate) fn writer_beside(ws: &Workspace, alone: bool) -> Result<writer::Beside, String> {
    match look_until(0.95).filter(|_| !alone && ws.saver().is_some_and(|s| s.accepting())) {
        Some(until) => Ok(writer::beside(&ws.root, until.saturating_duration_since(Instant::now())).map_err(refused)?),
        None => Ok(writer::Beside::Writer { _held: writer(ws, alone)? }),
    }
}

/// Have the answered writes that wait saved first, because this process is about
/// to change files itself. Asked before the writer lock is taken; whoever has
/// it on this thread has asked already.
pub fn settled(ws: &Workspace, wait: Duration) -> Result<(), String> {
    // what this process accepts itself is in the layer it plans on
    if ws.saver().is_some_and(|s| s.accepting()) || writer::mine(&ws.root) {
        return Ok(());
    }
    match saver::settle(ws, wait)? {
        Some(r) if r["ok"] == false => Err(crate::util::value_str(&r["error"])),
        _ => Ok(()),
    }
}

/// What a file says to the write that is planned on this thread. It is read once:
/// a plan says what its new text was made from, and that has to be the text it was
/// made from, not what somebody left there a moment later.
pub(crate) fn read(ws: &Workspace, rel: &str) -> Result<Option<Vec<u8>>, String> {
    if let Some(text) = with_op(|o| o.read.get(rel).cloned()).flatten() {
        return Ok(text);
    }
    let text = ws.read_file(rel)?;
    with_op(|o| o.read.insert(rel.into(), text.clone()));
    txn::fault::run("read_once");
    Ok(text)
}

/// The write is made: what comes next on this thread reads again.
pub(crate) fn made() {
    with_op(|o| o.read.clear());
}

/// Accept the request: called with every lock held and every check passed,
/// right before the first file changes.
pub(crate) fn begin() -> Result<(), String> {
    made();
    txn::fault::run("accept");
    gate().map_or(Ok(()), |g| g.accept())
}

fn with_op<T>(f: impl FnOnce(&mut Op) -> T) -> Option<T> {
    OP.with(|o| o.borrow_mut().as_mut().map(f))
}

/// The snapshot the write on this thread plans on.
pub(crate) fn base() -> Option<Arc<Snapshot>> {
    with_op(|o| o.base.clone())
}

/// What to hand to [`saver::Saver::accept`] for the write on this thread.
pub(crate) fn planned_after() -> u64 {
    with_op(|o| o.from).unwrap_or_default()
}

/// The loaded snapshot that write started from.
pub(crate) fn loaded() -> Option<Arc<Snapshot>> {
    with_op(|o| o.loaded.clone())
}

pub(crate) fn has_lock() -> bool {
    with_op(|o| o.lock.is_some()).unwrap_or(false)
}

/// Let go of that lock: the write is planned again.
pub(crate) fn release() {
    with_op(|o| o.lock = None);
}

/// What other processes wrote since the snapshot this write plans on, looked
/// up once, with the lock held. When there is something, the write has to be
/// planned again with it.
pub(crate) fn others(ws: &Workspace) -> Result<Files, String> {
    let Some(Some(base)) = with_op(|o| o.others.is_none().then(|| o.base.clone())) else { return Ok(Vec::new()) };
    let files = ws.others_wrote(&base)?;
    with_op(|o| o.others = Some(files.clone()));
    Ok(files)
}

/// What [`others`] found for this write.
pub(crate) fn others_found() -> Files {
    with_op(|o| o.others.clone()).flatten().unwrap_or_default()
}

/// Keep the workspace write lock until this write is done.
pub(crate) fn hold(lock: writer::Held) {
    with_op(|o| o.lock = Some(lock));
}

fn again(a: Again) -> String {
    with_op(|o| o.again = Some(a));
    "conflict: the workspace changed while the write was planned; nothing written".into()
}

/// Stop here and plan again: these files changed.
pub(crate) fn changed(files: Vec<(String, Option<Vec<u8>>)>) -> String {
    again(Again::Files(files))
}

/// Stop here and plan again on what is loaded now.
pub(crate) fn newer() -> String {
    again(Again::Newer)
}

/// `error`, after another try once waiting outside changes are loaded.
pub(crate) fn or_catch_up(error: String) -> String {
    again(Again::CatchUp);
    error
}

/// `error`, or plan again when another write was answered since the plan began:
/// the files read for it may have that one, and what it was planned on not.
pub(crate) fn unless_newer(ws: &Workspace, error: String) -> String {
    if answered_since(ws) { newer() } else { error }
}

/// Whether another write was answered since the plan of this one began.
pub(crate) fn answered_since(ws: &Workspace) -> bool {
    let from = with_op(|o| o.from);
    ws.saver().is_some_and(|s| s.accepting() && from.is_some_and(|from| s.number() > from))
}

/// Compare files this write depends on with the snapshot; stop and plan again
/// when one differs.
pub(crate) fn current<'a>(ws: &Workspace, files: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut read = Vec::new();
    for rel in files {
        read.push((rel.to_string(), self::read(ws, rel)?));
    }
    current_as(ws, read)
}

/// [`current`] for files that were just read.
pub(crate) fn current_as(ws: &Workspace, mut files: Vec<(String, Option<Vec<u8>>)>) -> Result<(), String> {
    let Some(base) = base() else { return Ok(()) };
    files.retain(|(rel, now)| !base.inputs.same(&ws.root.join(rel), now.as_deref()));
    if files.is_empty() { Ok(()) } else { Err(changed(files)) }
}

/// Run the planning (and, inside it, the writing) of one write tool. `f` runs
/// again when the state it planned on was out of date; nothing is written
/// before it stops doing so. An `op` inside another is part of it.
pub fn op<T>(ws: &Workspace, f: impl Fn() -> Result<T, String>) -> Result<T, String> {
    run(ws, false, f)
}

/// [`op`] for a write that looks for its target in the graph and may be answered
/// before it is saved: the graph has every write answered before it. (It takes
/// longer right after another write; memory entries do without.)
pub fn op_on_all<T>(ws: &Workspace, f: impl Fn() -> Result<T, String>) -> Result<T, String> {
    run(ws, true, f)
}

fn run<T>(ws: &Workspace, all: bool, f: impl Fn() -> Result<T, String>) -> Result<T, String> {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            OP.with(|o| *o.borrow_mut() = None);
        }
    }
    if base().is_some() {
        return f();
    }
    // (a server may begin to accept while this runs)
    let all = || all && ws.saver().is_some();
    let mut from = 0;
    let mut write_base = || {
        if all() {
            // in this order: what comes in between is planned again
            from = ws.saver().map_or(0, |s| s.number());
            ws.show_accepted();
        }
        ws.write_base().map(|(loaded, base)| (loaded, base, from))
    };
    let mut caught_up = false;
    let mut start = || match write_base() {
        Err(_) if !std::mem::replace(&mut caught_up, true) && ws.catch_up() => write_base(),
        r => r,
    };
    let (mut loaded, mut base, mut from) = start()?;
    let (mut lock, mut others) = (None, None);
    // a write that is answered first keeps nobody out while it is planned again;
    // each round is short, and the time limit ends them too
    for _ in 0..if all() { 4 * ROUNDS } else { ROUNDS } {
        OP.with(|o| {
            *o.borrow_mut() =
                Some(Op { loaded: loaded.clone(), base: base.clone(), from, again: None, others: others.take(), lock: lock.take(), read: HashMap::new() })
        });
        let end = End;
        let r = f();
        let op = OP.with(|o| o.borrow_mut().take());
        drop(end);
        let Some(op) = op else { return r };
        lock = op.lock;
        let not_found = || matches!(&r, Err(e) if matches!(crate::server::error_code(e), "not_found" | "ambiguous"));
        match op.again {
            Some(Again::Files(mut files)) => {
                if all() {
                    // the change may be an answered write: then the graph has it by now
                    (loaded, base, from) = write_base()?;
                    files = files.into_iter().map(|(p, _)| ws.read_file(&p).map(|now| (p, now))).collect::<Result<_, _>>()?;
                }
                match ws.with_files(&base, files) {
                    Ok(b) => (base, others) = (b, op.others),
                    // the changed files do not load without other outside changes
                    Err(e) => {
                        lock = None;
                        if caught_up || !ws.catch_up() {
                            return Err(e);
                        }
                        caught_up = true;
                        (loaded, base, from) = write_base()?;
                    }
                }
            }
            Some(Again::Newer) => (loaded, base, from) = write_base()?,
            None if !not_found() => return r,
            // nothing was written yet: load what waits, then look again
            _ => {
                lock = None;
                if caught_up || !ws.catch_up() {
                    return r;
                }
                caught_up = true;
                (loaded, base, from) = write_base()?;
            }
        }
    }
    Err("conflict: the files of this write keep changing; nothing written".into())
}
