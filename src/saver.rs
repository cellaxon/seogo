//! Writes that are answered at once and put into the workspace files later.
//!
//! One [`Saver`] per workspace, in the process that has its accept log
//! ([`crate::accept_log`]). It has two threads:
//!
//! - **accept** puts writes in order: it checks that no other write came in
//!   between, puts them in the log (one flush for all that are there), adds
//!   them to the layer everybody reads through ([`crate::waiting`]) and
//!   answers. It never waits for a file of the workspace.
//! - **save** puts them into the files when nobody has called for a while, when
//!   the oldest has waited long enough, or when somebody asks ([`Saver::flush`]).
//!   Those of a file that someone else changed meanwhile do not wait for that
//!   ([`Saver::look_outside`]): nobody sees the change before.
//!
//! The order of saving makes sure that a process killed anywhere neither loses
//! an answered write nor saves it twice:
//!
//! 1. the audit entries, which name the write (`op`), then the files, in one
//!    transaction ([`crate::txn`]), all on disk;
//! 2. the answer, for the request number ([`crate::requests`]);
//! 3. the line in the log that it is done;
//! 4. only then the write leaves the layer, and later its line the log.
//!
//! A write whose `op` is in the audit log (and not taken back) is in the files:
//! after a restart only steps 2 to 4 are left. A file that is not what the first
//! waiting write started from was changed by someone else: that stays, and what
//! was accepted for it goes to `.seogo/local/conflicts/`.

use crate::accept::Gate;
use crate::accept_log::{self, Accept, Contents, Entry, FileOp, Log, Loss, Refused};
use crate::accept_place::{self, Mark};
use crate::client::{self, Reach};
use crate::idle::Scheduler;
use crate::store::Workspace;
use crate::txn::fault;
use crate::waiting::{Waiting, add_line};
use crate::{accept, git, requests, txn, util, writer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// More than this waiting is saved without waiting for a quiet time; if saving
/// fails, nothing more is accepted.
const MOST_WRITES: usize = 5000;
const MOST_BYTES: usize = 256 << 20;

/// Files in one transaction (writes that belong together are not split).
const BATCH: usize = 50;

/// How long a [`Saver::flush`] goes on without anything getting to disk.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// How long a round of saving waits for another process that writes.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// How long a server that ends waits for the transaction that is on its way.
const LAST_BATCH: Duration = Duration::from_secs(30);

/// Failures are tried again after 1, 2, 4 ... seconds, at most this.
const MOST_PAUSE: Duration = Duration::from_secs(60);

/// How often a file that another program has open is looked at.
const LOOK: Duration = Duration::from_secs(1);
/// How long a flush without a limit of its own waits for git's lock to go away.
const INDEX_WAIT: Duration = Duration::from_secs(30);
/// Begins the error while that lock is there.
const INDEX_LOCKED: &str = "a git is at work or was ended before it was done";
/// How a person puts that right. Not for the answer of a write: an agent might do
/// it while the git of a person is at work.
const UNLOCK: &str = "; seogo saves when that file is gone. If no git runs any more, look at `git status`. If it shows changes that nobody made: stop the seogo servers of this workspace, delete that file, put those files back, start the servers again. If not: delete that file";
/// What an answer says instead.
const TELL: &str = "tell a person: `seogo flush` says what to do";
/// So many failures one after another, and files no longer count as getting on.
const FAILURES: usize = 5;
/// Saving that is held up for longer than this is reported.
const SAID_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Settings {
    /// Save after this long without a call.
    pub quiet: Duration,
    /// Save at the latest this long after the oldest write, calls or not.
    pub max_delay: Duration,
    /// Folder of the log (None: in the state folder of this PC).
    pub dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { quiet: Duration::from_secs(600), max_delay: Duration::from_secs(1800), dir: None }
    }
}

impl Settings {
    /// What this PC's local config and the environment say; None: writes are
    /// answered when they are in the files.
    pub fn for_workspace(root: &Path) -> Result<Option<Settings>, String> {
        let c = crate::local::load(root)?.accept.unwrap_or_default();
        let mode = std::env::var("SEOGO_ACCEPT_MODE").ok().or(c.mode);
        match mode.as_deref() {
            None | Some("sync") => return Ok(None),
            Some("async") => {}
            Some(m) => return Err(format!("[accept] mode {m:?}: \"sync\" or \"async\" ({})", util::display_path(&crate::local::path(root)))),
        }
        let d = Settings::default();
        let time = |var: &str, minutes: Option<u64>, default: Duration| {
            let ms = std::env::var(var).ok().and_then(|v| v.parse().ok()).map(Duration::from_millis);
            ms.or(minutes.map(|m| Duration::from_secs(m * 60))).unwrap_or(default)
        };
        let dir = c.dir.filter(|d| !d.trim().is_empty()).map(|d| PathBuf::from(crate::perms::expand(&d)));
        if let Some(d) = dir.as_ref().filter(|d| !d.is_absolute() || util::is_inside(root, d)) {
            return Err(format!("[accept] dir {}: an absolute path outside the workspace", util::display_path(d)));
        }
        Ok(Some(Settings {
            quiet: time("SEOGO_ACCEPT_QUIET_MS", c.quiet_minutes, d.quiet),
            max_delay: time("SEOGO_ACCEPT_MAX_DELAY_MS", c.max_delay_minutes, d.max_delay),
            dir,
        }))
    }
}

/// Why a write was not accepted.
#[derive(Debug, PartialEq)]
pub enum No {
    /// Another write to one of its files came first: plan it again.
    Again,
    /// Nothing is accepted now; the write can be made directly.
    Closed(String),
    /// It is not accepted and will not be written later.
    Refused(String),
    /// It may be in the log.
    Unknown(String),
}

type Reply<T> = Sender<T>;

/// A write with its place, on its way into the log.
type Ordered = (u64, Box<Accept>, Reply<Result<u64, No>>);

/// Files on which a write also depends: one that changes any of them must not
/// come in between.
pub type Rest = Box<dyn Fn(&str) -> bool + Send>;

type Work = Box<dyn FnOnce(&Workspace, &Saver) + Send>;

enum Msg {
    Accept {
        from: u64,
        write: Box<Accept>,
        rest: Option<Rest>,
        gate: Option<Arc<Gate>>,
        reply: Reply<Result<u64, No>>,
    },
    /// Lines about writes that are done.
    Note {
        entry: Entry,
        reply: Reply<Result<(), String>>,
    },
    /// A round of saving is over.
    Sweep,
    Stop,
}

/// A write that waits.
struct Item {
    write: Arc<Accept>,
    since: Instant,
    bytes: usize,
}

/// Saving did not work.
#[derive(Debug, Clone)]
struct Trouble {
    tries: u32,
    since: Instant,
    next: Instant,
    at: Instant,
    /// When it failed, the last times.
    failed: VecDeque<Instant>,
    error: String,
    /// The first file concerned, or the one that is open.
    path: String,
    /// Another program has `path` open: tried again as soon as it is closed.
    open: bool,
    /// Git is in the middle of something: this is waiting, not failing, until it
    /// takes too long.
    git: bool,
}

impl Trouble {
    /// How often it failed since then ([`FAILURES`] at most).
    fn failures(&self, begun: Instant) -> usize {
        self.failed.iter().filter(|t| **t >= begun).count()
    }

    fn long(&self) -> bool {
        self.since.elapsed() > SAID_AFTER
    }

    fn failing(&self) -> bool {
        !self.git || self.long()
    }
}

/// A change someone else made to a file that waits.
struct Outside {
    first: Instant,
    last: Instant,
    /// What the file said.
    now: Text,
}

#[derive(Default)]
struct State {
    accepting: bool,
    stopping: bool,
    /// The threads are gone.
    over: bool,
    /// By number.
    queue: BTreeMap<u64, Item>,
    bytes: usize,
    /// What to do when a write is saved.
    then: HashMap<String, Box<dyn FnOnce() + Send>>,
    /// How many writes were kept aside until now.
    aside: usize,
    /// Number of the last write that was put in order, and of the last one that
    /// everybody can see.
    given: u64,
    shown: u64,
    /// The last write of each file.
    last: HashMap<String, u64>,
    /// Save everything up to this number now.
    now: u64,
    /// A round has tried everything up to this number: what is left of it has
    /// its trouble.
    tried: u64,
    /// Saved writes that a power failure undid, or a person: the audit log has
    /// them, the files do not. They are kept aside.
    again: HashSet<String>,
    /// Failures by the first write concerned, and those that concern all ("").
    trouble: BTreeMap<String, Trouble>,
    /// Files someone else changed: what waits for them is saved soon.
    outside: BTreeMap<String, Outside>,
    /// The log may have writes this process does not know, until it is read again.
    unsure: bool,
    /// The last error of the log, until it works again.
    log_error: Option<String>,
}

pub struct Saver {
    pub settings: Settings,
    pub mark: Mark,
    to: Sender<Msg>,
    index: Sender<u64>,
    state: Mutex<State>,
    /// Something changed: for the save thread and for those who wait for it.
    changed: Condvar,
    calls: Arc<Scheduler>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// When the thread that saves last brought a file to disk: on a hard disk many
    /// writes in one transaction take longer than [`PATIENCE`]. Whoever waits counts
    /// from its own beginning, and does not begin again when another one comes.
    synced: Arc<Mutex<Instant>>,
}

/// What the threads work with.
struct Hands {
    log: Log,
    inbox: Receiver<Msg>,
    to_index: Receiver<u64>,
}

fn size(w: &Accept) -> usize {
    let len = |f: &FileOp| match f {
        FileOp::Put { before, after, .. } => before.as_ref().map_or(0, String::len) + after.len(),
        FileOp::Remove { before, .. } => before.len(),
        FileOp::Line { line, .. } => line.len(),
        FileOp::Derive { .. } => 0,
    };
    w.files.iter().map(len).sum::<usize>() + 500
}

/// The folder of writes that could not be merged with someone else's.
pub fn conflicts_dir(root: &Path) -> PathBuf {
    txn::local_dir(root).join("conflicts")
}

/// The kept writes nobody has dealt with yet.
pub fn conflicts(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(conflicts_dir(root))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("info.json").is_file() && !p.join(crate::resolve::DONE).exists())
        .collect();
    v.sort();
    v
}

/// What the writes that were kept aside changed, settled ones too.
pub(crate) fn kept_targets(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for d in std::fs::read_dir(conflicts_dir(root)).into_iter().flatten().flatten() {
        let info = std::fs::read_to_string(d.path().join("info.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
        let writes = info["writes"].as_array().into_iter().flatten();
        out.extend(writes.flat_map(|w| w["targets"].as_array().into_iter().flatten()).map(util::value_str));
    }
    out
}

/// Whether what a flush left keeps `seogo sync` from pushing. A write that
/// could not be saved does. One that was kept aside in a conflict does not: the
/// files are whole, and the push is the backup of all the others.
pub fn holds_back_push(flushed: &Value) -> bool {
    flushed["ok"] == false
}

/// The tool that saves what waits, also for commands (`POST /call`).
pub const FLUSH: &str = "workspace_flush";

/// How long to wait for one part of a flush by a server ([`in_parts`]); one of an
/// earlier version answers when all is saved or nothing moves for [`PATIENCE`].
const FLUSH_WAIT: Duration = Duration::from_secs(1800);

/// How long one part of a flush takes.
fn part() -> Duration {
    #[cfg(feature = "fault-injection")]
    if let Some(ms) = std::env::var("SEOGO_TEST_PART_MS").ok().and_then(|s| s.parse().ok()) {
        return Duration::from_millis(ms);
    }
    SAID_AFTER
}

/// A flush that goes on after its first part, which does not begin to count again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Further {
    /// The last write it is about.
    upto: u64,
    /// How long ago it began.
    begun: Duration,
    /// How long ago one of its writes was done, or it began.
    wrote: Duration,
    /// How many writes were kept aside until then, by whoever saves.
    aside: usize,
}

impl Further {
    /// After a part that ended with `going`.
    fn after(part: &Value, begun: Instant) -> Option<Further> {
        let wrote = Duration::from_millis(part["wrote_ms"].as_u64().unwrap_or(0));
        Some(Further { upto: part["upto"].as_u64()?, begun: begun.elapsed(), wrote, aside: part["aside"].as_u64()? as usize })
    }

    /// In a request to the server.
    fn put(self, args: &mut serde_json::Map<String, Value>) {
        let ms = |d: Duration| json!(d.as_millis() as u64);
        args.extend([
            ("upto".into(), json!(self.upto)),
            ("begun_ms".into(), ms(self.begun)),
            ("wrote_ms".into(), ms(self.wrote)),
            ("aside".into(), json!(self.aside)),
        ]);
    }

    pub fn of(args: &serde_json::Map<String, Value>) -> Option<Further> {
        let n = |k: &str| args.get(k).and_then(Value::as_u64);
        let ms = |k: &str| Duration::from_millis(n(k).unwrap_or(0));
        Some(Further { upto: n("upto")?, begun: ms("begun_ms"), wrote: ms("wrote_ms"), aside: n("aside")? as usize })
    }
}

/// A flush has no limit as long as it gets on. `one` does a part of it, up to the
/// write that the part before says (None: the first); in between it is said how
/// much is left, so that nobody takes it for stuck.
fn in_parts<E>(mut one: impl FnMut(Option<Further>) -> Result<Value, E>) -> Result<Value, E> {
    let begun = Instant::now();
    let (mut further, mut saved, mut aside, mut left) = (None, 0, 0, None);
    loop {
        let mut r = one(further)?;
        let n = |k: &str| r[k].as_u64();
        let kept = n("set_aside").unwrap_or(0);
        aside += kept;
        saved += match (left, n("left")) {
            // also what was saved between the two parts, when nobody counted
            (Some(before), Some(now)) => u64::saturating_sub(before, now).saturating_sub(kept),
            _ => n("saved").unwrap_or(0),
        };
        left = n("left");
        if r["going"] != true {
            if further.is_some() {
                r["saved"] = json!(saved);
                if aside > 0 {
                    r["set_aside"] = json!(aside);
                }
            }
            return Ok(r);
        }
        further = Further::after(&r, begun);
        eprintln!("seogo: {} answered write(s) are not in the files yet; saving goes on", r["left"]);
    }
}

/// Have the server that runs save everything.
fn ask(ws: &Workspace, args: &serde_json::Map<String, Value>, wait: Duration) -> Result<Reach, String> {
    if wait < FLUSH_WAIT {
        return client::call(ws, FLUSH, args, client::Caller::Command, wait);
    }
    let mut by = String::new();
    let r = in_parts(|further| {
        let mut args = args.clone();
        args.insert("part".into(), json!(true));
        if let Some(f) = further {
            f.put(&mut args);
        }
        match client::call(ws, FLUSH, &args, client::Caller::Command, wait) {
            Ok(Reach::Answer { is_error: false, text, version }) => match serde_json::from_str(&text) {
                Ok(v) => {
                    by = version;
                    Ok(v)
                }
                Err(_) => Err(Ok(Reach::Answer { is_error: false, text, version })),
            },
            r => Err(r),
        }
    });
    r.map_or_else(|r| r, |v| Ok(Reach::Answer { is_error: false, text: v.to_string(), version: by }))
}

/// Have every answered write saved, by whoever has it: this process, the server
/// that runs, or this process for one that is gone. None: nothing waited.
/// Goes on as long as something is saved within `patience`. Not for a thread
/// that has the writer lock: saving takes it.
pub fn settle(ws: &Workspace, patience: Duration) -> Result<Option<Value>, String> {
    settle_with(ws, patience, false)
}

fn settle_with(ws: &Workspace, patience: Duration, stop: bool) -> Result<Option<Value>, String> {
    if let Some(s) = ws.saver() {
        return Ok((stop || !s.state().queue.is_empty()).then(|| flush_here(ws, stop, None)));
    }
    let args = if stop { serde_json::Map::from_iter([("stop".to_string(), json!(true))]) } else { Default::default() };
    let wait = if patience < PATIENCE { patience } else { FLUSH_WAIT };
    if stop {
        // also a server that does not have the log yet has to hear it, or it would
        // take it when this is over
        let deaf =
            |why: &str| format!("the server cannot be told to stop answering writes before they are saved ({why}). Stop the server, then run this again");
        let until = Instant::now() + txn::command_wait();
        let reach = loop {
            match ask(ws, &args, wait)? {
                // one that starts does not listen yet, and has to hear it too
                Reach::NoServer if !matches!(crate::server::running(ws), crate::server::Running::No) => {
                    if Instant::now() >= until {
                        return Err(deaf("it is starting or stopping"));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                r => break r,
            }
        };
        match reach {
            Reach::NoServer => {}
            Reach::Answer { is_error: false, text, .. } => match serde_json::from_str::<Value>(&text).map_err(|e| deaf(&e.to_string()))? {
                v if v["elsewhere"] == true => {}
                v => return Ok(Some(v)),
            },
            Reach::Answer { text: why, .. } | Reach::Refused { why, .. } | Reach::Silent { why, .. } => return Err(deaf(&why)),
        }
    }
    let until = Instant::now() + patience;
    loop {
        if ws.saver().is_some() {
            // this server took them over meanwhile
            return settle_with(ws, until.saturating_duration_since(Instant::now()), stop);
        }
        let Some(mark) = accept_place::mark(&ws.root)? else { return Ok(None) };
        if !accept_place::owned(&mark) {
            // a log that is not there does not come back by waiting
            accept_log::read(&mark.log)?;
        }
        let waits = |why: &str| format!("answered writes may wait in {} ({why})", util::display_path(&mark.log));
        let why = if accept_place::owned(&mark) {
            match ask(ws, &args, wait)? {
                Reach::Answer { is_error: false, text, .. } => match serde_json::from_str::<Value>(&text).map_err(|e| waits(&e.to_string()))? {
                    // a command has them, and that server waits for it too
                    v if v["elsewhere"] == true => util::value_str(&v["error"]),
                    v => return Ok(Some(v)),
                },
                Reach::Answer { text, .. } => return Err(waits(&text)),
                Reach::Refused { why, .. } | Reach::Silent { why, .. } => return Err(waits(&why)),
                // it starts or stops, or a command saves them right now
                Reach::NoServer => "another seogo has them and does not answer".to_string(),
            }
        } else {
            match Saver::absorb(ws, patience) {
                Ok(r) => return Ok(r),
                Err(e) => e,
            }
        };
        if Instant::now() >= until {
            return Err(waits(&why));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Save what waits in this process. `part_of`: at most one part ([`in_parts`]) of it.
pub(crate) fn flush_here(ws: &Workspace, stop: bool, part_of: Option<Option<Further>>) -> Value {
    if stop && ws.saver().is_none() && ws.starts_later().is_some() {
        // with the lock no try is on its way
        match writer::hold(&ws.root, txn::command_wait()) {
            Ok(_held) => ws.set_starts_later(None),
            Err(e) => return json!({"ok": false, "saved": 0, "error": e.text}),
        }
    }
    let Some(s) = ws.saver() else {
        // whoever asks has to look for itself: nothing is left only without the mark
        let marked = || !matches!(accept_place::mark(&ws.root), Ok(None));
        if let Some(why) = ws.starts_later().or_else(|| marked().then(|| "answered writes may wait in it".into())) {
            return json!({"ok": false, "elsewhere": true, "saved": 0, "error": format!("this server does not have the log of answered writes: {why}")});
        }
        return json!({"ok": true, "saved": 0, "left": 0, "conflicts": conflicts(&ws.root).len()});
    };
    if stop {
        s.close();
    }
    let mut r = match part_of {
        None => s.flush(ws, PATIENCE),
        Some(upto) => s.flush_part(ws, PATIENCE, None, Some(part()), upto),
    };
    if r["going"] == true {
        return r;
    }
    // a sqlite store answers from its own log
    if let Err(e) = ws.memory().and_then(|m| m.map_or(Ok(()), |m| m.backend.flush())) {
        (r["ok"], r["error"]) = (json!(false), json!(e));
    }
    if stop
        && r["ok"] == true
        && let Err(e) = s.unmark(ws)
    {
        (r["ok"], r["error"]) = (json!(false), json!(e));
    }
    r
}

/// An answer for an agent: what is in the way, but not how to remove it, which it
/// might do while a person's git is at work.
pub(crate) fn for_agent(mut v: Value) -> Value {
    fn plain(v: &mut Value) {
        match v {
            Value::String(s) if s.contains(UNLOCK) || s.contains(txn::UNBLOCK) => {
                *s = [UNLOCK, txn::UNBLOCK].iter().fold(s.clone(), |s, long| s.replace(long, &format!("; {TELL}")));
            }
            Value::Array(a) => a.iter_mut().for_each(plain),
            Value::Object(o) => o.values_mut().for_each(plain),
            _ => {}
        }
    }
    plain(&mut v);
    v
}

/// The state of answered writes for `/health`: of this process, or of what an
/// earlier one left and this one could not take.
pub(crate) fn health(ws: &Workspace) -> Option<Value> {
    if let Some(s) = ws.saver() {
        return Some(s.status(&ws.root));
    }
    let error = match accept_place::mark(&ws.root) {
        Ok(None) => None,
        Ok(Some(m)) if accept_place::owned(&m) => None,
        Ok(Some(m)) => accept_log::read(&m.log).err(),
        Err(e) => Some(e),
    };
    if let Some(error) = error.or_else(|| damaged_note(&ws.root)) {
        return Some(json!({"state": "damaged", "accepting": false, "last_error": error}));
    }
    Some(json!({"state": "starting", "accepting": false, "last_error": ws.starts_later()?}))
}

/// Damaged lines of the accept log that nobody has looked at yet.
pub(crate) fn damaged_note(root: &Path) -> Option<String> {
    let dir = Settings::for_workspace(root).ok().flatten().and_then(|s| s.dir);
    let found = accept_log::damaged(&accept_place::log_of(root, dir.as_deref())?);
    let first = found.first()?;
    Some(format!(
        "{} file(s) of the accept log had damaged lines, which may have been answered writes that were not saved. Look at the copies in {} and remove them: until then seogo goes on saying this",
        found.len(),
        util::display_path(first.parent()?)
    ))
}

/// After so many seconds an answered write should be in the files.
pub(crate) fn late_after(root: &Path) -> i64 {
    Settings::for_workspace(root).ok().flatten().unwrap_or_default().max_delay.as_secs() as i64 + 300
}

/// What `seogo doctor` says: (status, detail). Nothing where writes are
/// answered when they are in the files and none is left from another time.
pub fn doctor_items(root: &Path) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let settings = Settings::for_workspace(root).unwrap_or_else(|e| {
        out.push(("error", e));
        None
    });
    let mark = accept_place::mark(root).unwrap_or_else(|e| {
        out.push(("error", e));
        None
    });
    if let Some(m) = &mark {
        let place = util::display_path(&m.log);
        match accept_log::read(&m.log) {
            Ok(c) => {
                let mut left: Vec<&str> = c.writes.iter().filter(|w| w.done.is_none()).map(|w| w.write.at.as_str()).collect();
                left.sort();
                let owner = accept_place::owned(m);
                out.push(match left.first() {
                    None => ("ok", format!("no answered write waits (log: {place})")),
                    Some(at) => {
                        let old = util::rfc3339_secs(at).is_some_and(|t| util::now_secs() - t > late_after(root));
                        let what = format!("{} answered write(s) wait in {place}, the oldest since {at}", left.len());
                        match owner {
                            true if !old => ("ok", what),
                            true => ("warn", format!("{what}; they should be in the files by now: `seogo flush` shows why not")),
                            false => ("warn", format!("{what}; no server has them: `seogo flush` or the next server start saves them")),
                        }
                    }
                });
                let mut open: BTreeMap<String, usize> = BTreeMap::new();
                for w in c.writes.iter().filter(|w| w.done.is_none()) {
                    if let Some(p) = open_file(root, w.write.files.iter()) {
                        *open.entry(p).or_default() += 1;
                    }
                }
                out.extend(open.iter().map(|(p, n)| ("warn", format!("{n} answered write(s) wait for {p}: it {}. Close it there", txn::HELD))));
                if let Some((p, n)) = c.damaged.first() {
                    out.push(("error", format!("{n} damaged line(s) in {}, in the log of answered writes", util::display_path(p))));
                }
            }
            Err(e) => out.push(("error", format!("the log of answered writes cannot be read: {e}"))),
        }
    }
    out.extend(damaged_note(root).map(|n| ("error", n)));
    match conflicts(root).len() {
        0 => {}
        n => out.push((
            "error",
            format!("{n} conflict(s) of answered writes with someone else's changes in .seogo/local/conflicts/: `seogo call write_resolve` lists, shows and settles them"),
        )),
    }
    if let Some(s) = settings {
        let lost = out.iter().any(|(_, t)| t.contains(accept_log::LOST));
        if lost {
            // nothing is made where the log should be
            return out;
        }
        let dir = mark.map(|m| m.log).or(s.dir).unwrap_or_else(|| crate::server::state_dir().join("accepted"));
        out.push(match accept_log::time_appends(&dir) {
            Ok((middle, most)) => {
                let t = format!("a line is on disk after {middle:.1} ms (median of 20, at most {most:.1} ms) in {}", util::display_path(&dir));
                match middle {
                    50.0.. => ("warn", format!("{t}: a write cannot be answered within 50 ms; put [accept] dir on an SSD")),
                    20.0.. => ("warn", format!("{t}: slow; an SSD needs about 2 ms")),
                    _ => ("ok", t),
                }
            }
            Err(e) => ("error", format!("nothing can be written to the log of answered writes: {e}")),
        });
    }
    out
}

/// `seogo flush`. `accept_loss`: a person says that what is missing of the log is
/// gone for good.
pub fn flush_command(ws: &Workspace, stop: bool, accept_loss: bool) -> Result<Value, String> {
    let mut said = None;
    if accept_loss && let Some(m) = accept_place::mark(&ws.root)?.filter(|m| !accept_place::owned(m)) {
        let held = writer::hold(&ws.root, txn::command_wait())?;
        said = match accept_log::accept_loss(&m.log, &ws.root)? {
            Loss::Nothing => None,
            Loss::Meta(what) => Some(("note", what)),
            Loss::Some(what) => Some(("accepted_loss", what)),
            Loss::All(what) => {
                accept_place::clear_mark(&ws.root, &held)?;
                Some(("accepted_loss", what))
            }
        };
    }
    let mut r = settle_with(ws, PATIENCE, stop)?.unwrap_or_else(|| flush_here(ws, false, None));
    if let Some((name, what)) = said {
        r[name] = json!(what);
    }
    Ok(r)
}

/// A tool's write on its way to [`answer_first`].
pub(crate) struct Later<'a> {
    pub tool: &'a str,
    /// It is about nodes or resources.
    pub records: bool,
    pub caller: Option<&'a crate::perms::Caller>,
    pub targets: Vec<String>,
    pub files: Vec<FileOp>,
    pub date: String,
    /// The approval code it uses up.
    pub confirm: Option<&'a str>,
    /// What the tool says about it.
    pub answer: Value,
}

/// Have a planned write accepted; the answer when it is. What is not accepted
/// says why ([`No`]).
pub(crate) fn answer_first(saver: &Saver, from: u64, rest: Option<Rest>, w: Later) -> Result<Value, No> {
    let op = util::ulid();
    let mut answer = w.answer;
    let request = requests::current().map(|(id, hash)| accept_log::Request { id, hash });
    (answer["status"], answer["op"], answer["saved"]) = (json!("accepted"), json!(op), json!(false));
    if let Some(r) = &request {
        answer["request_id"] = json!(r.id);
    }
    let write = Accept {
        op,
        records: w.records,
        at: util::now_rfc3339(),
        date: w.date,
        request,
        tool: w.tool.into(),
        room: w.caller.map(|c| c.room.clone()).unwrap_or_default(),
        actor: w.caller.map(|c| c.actor.clone()).unwrap_or_default(),
        targets: w.targets,
        confirm: w.confirm.map(crate::approval::used),
        files: w.files,
        answer: answer.clone(),
    };
    crate::calllog::phase("accept", || saver.accept_with(from, write, rest))?;
    if let Some(w) = saver.warning() {
        answer["storage_warning"] = json!(w);
    }
    Ok(answer)
}

impl No {
    /// The error for the caller, when the write is neither planned again nor
    /// made at once.
    pub(crate) fn text(self) -> String {
        match self {
            No::Again => "conflict: another write came first; nothing written".into(),
            No::Closed(e) | No::Refused(e) => e,
            No::Unknown(e) => {
                format!("outcome unknown: it is not known whether this write counts ({e}); send the same request with the same request_id later to find out")
            }
        }
    }
}

impl Saver {
    /// Take the log of this workspace and everything it still holds. The writer lock comes with it: until everybody can see that
    /// this process has the log, nobody may write as if it had not.
    fn open(ws: &Workspace, settings: Settings, accepting: bool) -> Result<(Saver, Hands, writer::Held), String> {
        let held = writer::hold(&ws.root, txn::command_wait())?;
        let (mark, log, mut contents) = {
            let id = accept_place::workspace_id(&ws.root, &held)?;
            // what waits is where the mark says, whatever the settings say now
            let old = accept_place::mark(&ws.root)?;
            if let Some(m) = old.as_ref().filter(|m| m.id != id) {
                return Err(format!("the mark of the accept log speaks of another workspace; answered writes may wait in {}", util::display_path(&m.log)));
            }
            let wanted = Mark { log: settings.dir.as_ref().map_or_else(|| accept_place::default_log(&id), |d| d.join(&id)), id };
            let here = old.clone().unwrap_or_else(|| wanted.clone());
            let (mut log, mut contents) = Log::open(&here.log, &ws.root, old.is_some(), LOCK_WAIT)?;
            let mut mark = here;
            if accepting && mark != wanted && contents.writes.iter().all(|w| w.done.is_some()) {
                drop(log);
                (log, contents) = Log::open(&wanted.log, &ws.root, false, LOCK_WAIT)?;
                mark = wanted;
            }
            if (accepting && old.is_none()) || old.is_some_and(|o| o != mark) {
                accept_place::set_mark(&ws.root, &mark, &held)?;
            }
            (mark, log, contents)
        };
        fault::run("log_taken");
        let ((to, inbox), (index, to_index)) = (mpsc::channel(), mpsc::channel());
        let saver = Saver {
            settings,
            mark,
            to,
            index,
            state: Mutex::new(State { accepting, ..Default::default() }),
            changed: Condvar::new(),
            calls: ws.scheduler().clone(),
            threads: Default::default(),
            synced: Arc::new(Mutex::new(Instant::now())),
        };
        let mut hands = Hands { log, inbox, to_index };
        // the files of a transaction that a kill left half way say nothing yet: it is taken back first
        let whole = contents.writes.iter().all(|w| w.done.is_none()) || saver.enter(ws, false).is_ok();
        let audit = ws.config().and_then(|c| txn::safe_path(&ws.root, &c.write.audit_log)).and_then(|p| crate::audit::text(&p)).unwrap_or_default();
        saver.state().again = lost_by_power_failure(&ws.root, &mut contents, util::booted().filter(|_| whole), &audit);
        hands.log.unfinished(&saver.state().again);
        ws.forget_waiting();
        saver.take_in(ws, contents);
        if !saver.state().queue.is_empty() {
            // lines that a killed process got into the files are not shown twice
            let waiting = ws.waiting();
            for (path, ops) in saver.in_place(ws, &waiting, false).map(|s| lists_of(&waiting, &s)).unwrap_or_default() {
                if let Ok(Some(text)) = txn::Plan::read(&ws.root, &path) {
                    ws.saving_list(&path, text, ops);
                }
            }
            ws.recheck();
        }
        Ok((saver, hands, held))
    }

    /// Accept writes for this workspace from now on; what an earlier process
    /// left is visible when this returns, and is saved in the background.
    /// Without `accepting` only that is done.
    pub fn start(ws: &Arc<Workspace>, settings: Settings, accepting: bool) -> Result<Arc<Saver>, String> {
        let (saver, Hands { log, inbox, to_index }, held) = Saver::open(ws, settings, accepting)?;
        let saver = Arc::new(saver);
        if !ws.set_saver(saver.clone()) {
            return Err("this process saves writes for the workspace already".into());
        }
        drop(held);
        let thread = |name: &str, f: Work| {
            let (ws, s) = (ws.clone(), saver.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || f(&ws, &s)).map_err(|e| format!("{name}: {e}"))
        };
        let threads = [
            thread("seogo-accept", Box::new(move |ws, s| s.accept_loop(ws, log, &inbox)))?,
            thread("seogo-save", Box::new(|ws, s| s.save_loop(ws)))?,
            thread(
                "seogo-index",
                Box::new(move |ws, s| {
                    while let Ok(n) = to_index.recv() {
                        // the last of those that are there has them all
                        let n = to_index.try_iter().last().unwrap_or(n);
                        if n == 0 {
                            return;
                        }
                        ws.index(n);
                        s.changed.notify_all();
                    }
                }),
            )?,
        ];
        lock(&saver.threads).extend(threads);
        Ok(saver)
    }

    /// After [`Saver::start`] failed (`why`): try again until it works, then call
    /// `then`. The server goes on meanwhile, and answers writes when they are in
    /// the files. `seogo flush --stop` ends it, and then `then` comes too.
    pub fn start_later(ws: &Arc<Workspace>, settings: Settings, accepting: bool, why: String, then: impl FnOnce(&Workspace) + Send + 'static) {
        ws.set_starts_later(Some(why));
        let ws = ws.clone();
        let work = move || {
            let first = Duration::from_secs(1);
            let mut pause = first;
            loop {
                std::thread::sleep(pause);
                // a command that saves them needs the writer lock, and a try would
                // keep that from it while it waits for the log
                if accept_place::mark(&ws.root).is_ok_and(|m| m.is_some_and(|m| accept_place::owned(&m))) {
                    pause = first;
                    continue;
                }
                let held = writer::hold(&ws.root, txn::command_wait());
                if ws.starts_later().is_none() {
                    // `seogo flush --stop`
                    drop(held);
                    return then(&ws);
                }
                match held.map_err(String::from).and_then(|_held| Saver::start(&ws, settings.clone(), accepting)) {
                    Ok(s) => {
                        ws.set_starts_later(None);
                        eprintln!("seogo: the log of answered writes is this server's now: {}", util::display_path(&s.mark.log));
                        return then(&ws);
                    }
                    Err(e) => ws.still_starts_later(e),
                }
                pause = (pause * 2).min(MOST_PAUSE);
            }
        };
        if let Err(e) = std::thread::Builder::new().name("seogo-start".into()).spawn(work) {
            eprintln!("seogo: it is not tried again: {e}");
        }
    }

    /// Save what a process that is gone left in the log, in this process and
    /// now. None: there was nothing. Not for a thread that has the writer lock.
    pub fn absorb(ws: &Workspace, patience: Duration) -> Result<Option<Value>, String> {
        if accept_place::mark(&ws.root)?.is_none() {
            return Ok(None);
        }
        let (saver, Hands { log, inbox, .. }, held) = Saver::open(ws, Settings::default(), false)?;
        // the thread that saves needs it
        drop(held);
        let saver = &saver;
        let r = std::thread::scope(|t| {
            t.spawn(move || saver.accept_loop(ws, log, &inbox));
            t.spawn(|| saver.save_loop(ws));
            let r = saver.flush(ws, patience);
            saver.stop(ws, Duration::ZERO);
            r
        });
        ws.gave_log_back();
        Ok(Some(r))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Take in what the log has and this process does not know.
    fn take_in(&self, ws: &Workspace, c: Contents) {
        let mut s = self.state();
        c.writes.iter().filter_map(|w| w.write.confirm.as_ref()).for_each(|c| crate::approval::forget_used(&ws.root, c));
        for w in c.writes.into_iter().filter(|w| w.done.is_none()) {
            s.given += 1;
            let n = s.given;
            add(&mut s, n, Arc::new(w.write), ws);
        }
        // there is no reason to wait with these
        s.now = s.given;
    }

    /// What a write is planned on: hand it to [`Saver::accept`]. Asked before the
    /// first file is read.
    pub fn number(&self) -> u64 {
        self.state().shown
    }

    pub fn accepting(&self) -> bool {
        self.state().accepting
    }

    /// Have the segments of the log go whose writes are all saved. (Those that were
    /// finished at the last call go at this one.)
    pub(crate) fn sweep_log(&self) {
        for _ in 0..2 {
            let _ = self.to.send(Msg::Sweep);
        }
    }

    /// Run `f` when this accepted write is in the files; now, if it is there.
    /// Not when it was kept aside, and not after a restart.
    pub fn when_saved(&self, op: &str, f: impl FnOnce() + Send + 'static) {
        let mut s = self.state();
        if s.queue.values().any(|i| i.write.op == op) {
            s.then.insert(op.into(), Box::new(f));
        } else {
            drop(s);
            f();
        }
    }

    /// Whether saving fails, for the answer of a write.
    pub fn warning(&self) -> Option<String> {
        let s = self.state();
        let old = s.trouble.values().any(|t| t.long() || !t.git && t.tries >= 3);
        old.then(|| format!("{} answered write(s) cannot be put into the files yet: {}. They are safe; {TELL}", s.queue.len(), s.reason()))
    }

    /// Accept a write that was planned after [`Saver::number`] said `from`. When
    /// this returns Ok it is on disk in the log and everybody sees it.
    pub fn accept(&self, from: u64, write: Accept) -> Result<u64, No> {
        self.accept_with(from, write, None)
    }

    pub fn accept_with(&self, from: u64, write: Accept, rest: Option<Rest>) -> Result<u64, No> {
        let (reply, answer) = mpsc::channel();
        let gone = || No::Closed("this seogo is stopping".into());
        self.to.send(Msg::Accept { from, write: Box::new(write), rest, gate: accept::gate(), reply }).map_err(|_| gone())?;
        // no answer: the thread ended with this write in hand
        answer.recv().unwrap_or_else(|_| if self.state().over { Err(gone()) } else { Err(No::Unknown("the accepting thread ended".into())) })
    }

    /// The accepted write with this request number, while it waits.
    pub(crate) fn answered(&self, request: &str) -> Option<Arc<Accept>> {
        self.state().queue.values().find(|i| i.write.request.as_ref().is_some_and(|r| r.id == request)).map(|i| i.write.clone())
    }

    fn accept_loop(&self, ws: &Workspace, log: Log, inbox: &Receiver<Msg>) {
        let mut log = Some(log);
        loop {
            let first = match inbox.recv_timeout(if log.is_none() { Duration::from_secs(1) } else { Duration::from_secs(3600) }) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if log.is_none() {
                log = self.reopen(ws);
            }
            let (mut writes, mut stop) = (Vec::new(), false);
            for m in first.into_iter().chain(inbox.try_iter()) {
                match m {
                    Msg::Accept { from, write, rest, gate, reply } => match self.order(from, &write, rest, gate, log.is_some()) {
                        Ok(n) => writes.push((n, write, reply)),
                        Err(no) => _ = reply.send(Err(no)),
                    },
                    Msg::Note { entry, reply } => {
                        // it speaks of writes answered long ago: those of this turn are not among them
                        let r = append(&mut log, &[entry]);
                        let _ = reply.send(r.map_err(|e| self.failed(&mut log, e)));
                    }
                    Msg::Sweep => {
                        if let Some(Err(e)) = log.as_mut().map(Log::sweep) {
                            eprintln!("seogo: accept log: {e}");
                        }
                    }
                    Msg::Stop => stop = true,
                }
            }
            self.put(ws, &mut log, writes);
            if stop {
                return;
            }
        }
    }

    /// Give a write its place, if it can be accepted.
    fn order(&self, from: u64, w: &Accept, rest: Option<Rest>, gate: Option<Arc<Gate>>, open: bool) -> Result<u64, No> {
        let mut s = self.state();
        if s.unsure {
            // nobody writes past an answer that is not known
            return Err(No::Refused(accept::not_accepted("the log of answered writes is being read again after an error")));
        }
        if !s.accepting || !open {
            return Err(No::Closed(s.log_error.clone().unwrap_or_else(|| "writes are not accepted for later now".into())));
        }
        if w.files.iter().any(|f| !matches!(f, FileOp::Line { .. } | FileOp::Derive { .. }) && s.last.get(f.path()).is_some_and(|n| *n > from)) {
            return Err(No::Again);
        }
        if rest.is_some_and(|rest| s.last.iter().any(|(p, n)| *n > from && rest(p))) {
            return Err(No::Again);
        }
        if s.full() && !s.trouble.is_empty() {
            let why = s.reason();
            return Err(No::Refused(accept::not_accepted(&format!(
                "storage_full: {} writes wait and cannot be put into the files ({why}); {TELL}",
                s.queue.len()
            ))));
        }
        if let Some(g) = gate {
            g.accept().map_err(No::Refused)?;
        }
        s.given += 1;
        let n = s.given;
        for f in &w.files {
            s.last.insert(f.path().into(), n);
        }
        Ok(n)
    }

    /// Put writes in the log, show them, answer.
    fn put(&self, ws: &Workspace, log: &mut Option<Log>, writes: Vec<Ordered>) {
        let entries: Vec<Entry> = writes.iter().map(|(_, w, _)| Entry::Accept(w.clone())).collect();
        if entries.is_empty() {
            return;
        }
        match append(log, &entries) {
            Ok(()) => {}
            // on a full disk a small one may still have room
            Err(Refused::Clean(_)) if writes.len() > 1 => return writes.into_iter().for_each(|w| self.put(ws, log, vec![w])),
            Err(e) => {
                let clean = matches!(e, Refused::Clean(_));
                let e = self.failed(log, e);
                for (n, _, reply) in writes {
                    // nothing of it is there to wait for
                    self.state().shown = n;
                    let no = if clean {
                        No::Refused(accept::not_accepted(&format!("accept_log_full: the write could not be recorded ({e})")))
                    } else {
                        No::Unknown(e.clone())
                    };
                    let _ = reply.send(Err(no));
                }
                return;
            }
        }
        fault::run("log_synced");
        let mut s = self.state();
        s.log_error = None;
        for (n, w, reply) in writes {
            let seq = add(&mut s, n, Arc::new(*w), ws);
            fault::run("accepted");
            let _ = reply.send(Ok(n));
            let _ = self.index.send(seq);
        }
        drop(s);
        self.changed.notify_all();
    }

    /// Note an error of the log. After one whose outcome is unknown it is
    /// opened again, which finds out.
    fn failed(&self, log: &mut Option<Log>, e: Refused) -> String {
        let (Refused::Clean(text) | Refused::Unknown(text)) = &e;
        if matches!(e, Refused::Unknown(_)) {
            *log = None;
            self.state().unsure = true;
        }
        self.state().log_error = Some(text.clone());
        text.clone()
    }

    fn reopen(&self, ws: &Workspace) -> Option<Log> {
        let (mut log, contents) = Log::open(&self.mark.log, &ws.root, true, Duration::ZERO).map_err(|e| self.state().log_error = Some(e)).ok()?;
        let known: HashSet<String> = self.state().queue.values().map(|i| i.write.op.clone()).collect();
        let new: Vec<Accept> = contents.writes.into_iter().filter(|w| w.done.is_none() && !known.contains(&w.write.op)).map(|w| w.write).collect();
        if let Err(Refused::Clean(e) | Refused::Unknown(e)) = log.again(&new) {
            self.state().log_error = Some(e);
            return None;
        }
        let mut s = self.state();
        // whoever sent these was told that the outcome is not known: it is now
        for w in new {
            s.given += 1;
            let n = s.given;
            let seq = add(&mut s, n, Arc::new(w), ws);
            let _ = self.index.send(seq);
        }
        (s.log_error, s.unsure) = (None, false);
        Some(log)
    }

    fn save_loop(&self, ws: &Workspace) {
        let synced = self.synced.clone();
        crate::calllog::after_sync(move || *lock(&synced) = Instant::now());
        let mut s = self.state();
        while !s.stopping {
            match self.due(&s) {
                None => s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(wait) if !wait.is_zero() => s = self.changed.wait_timeout(s, wait).unwrap_or_else(|e| e.into_inner()).0,
                Some(_) => {
                    drop(s);
                    self.round(ws);
                    // a server that accepts nothing leaves no mark behind
                    if !self.accepting()
                        && let Err(e) = self.unmark(ws)
                    {
                        eprintln!("seogo: {e}");
                    }
                    self.changed.notify_all();
                    s = self.state();
                }
            }
        }
    }

    /// How long until something has to be saved (None: until something changes).
    fn due(&self, s: &State) -> Option<Duration> {
        s.queue.first_key_value()?;
        let now = Instant::now();
        let ready = |t: &Trouble| t.next.saturating_duration_since(now);
        // what concerns all writes holds up all
        let pause = s.trouble.get("").map(ready).unwrap_or_default();
        let retry = s.trouble.iter().filter(|(k, _)| !k.is_empty()).map(|(_, t)| ready(t)).min();
        let outside = s.outside.values().map(|o| self.settling(o)).min();
        let wait = retry.into_iter().chain(self.fresh(s)).chain(outside).min().unwrap_or_default().max(pause);
        // calls come and go without a word to this thread
        Some(if wait.is_zero() { wait } else { wait.clamp(Duration::from_millis(5), Duration::from_secs(1)) })
    }

    /// How long until the writes that no round has tried yet have to be saved.
    fn fresh(&self, s: &State) -> Option<Duration> {
        let (n, item) = s.queue.range(s.tried + 1..).next()?;
        if *n <= s.now || s.full() {
            return Some(Duration::ZERO);
        }
        let calm = self.calls.quiet_for().map_or(self.settings.quiet, |q| self.settings.quiet.saturating_sub(q));
        Some(calm.min(self.settings.max_delay.saturating_sub(item.since.elapsed())))
    }

    /// How long until someone who changes a file is likely done with it: the
    /// quiet time and the longest delay of outside changes.
    fn settling(&self, o: &Outside) -> Duration {
        let t = &self.calls.settings;
        t.quiet.saturating_sub(o.last.elapsed()).min(t.max_delay.saturating_sub(o.first.elapsed()))
    }

    /// The files were looked at because something changed outside: what waits
    /// for one that somebody else changed is saved as soon as they leave it alone
    /// for a moment. Putting the two together, or keeping one aside, is left to
    /// that. `broken`: the workspace has an error it did not have. Then an event of
    /// a write that waits may not go with what somebody added to its list.
    pub(crate) fn look_outside(&self, ws: &Workspace, broken: bool) {
        let waiting = ws.waiting();
        let mut theirs = Vec::new();
        for path in waiting.paths().filter(|p| waiting.base(p).is_some()) {
            // one that cannot be read now: saving says so
            let Ok(now) = txn::Plan::read(&ws.root, path) else { continue };
            if waiting.is_theirs(path, now.as_deref()) {
                theirs.push((path.to_string(), now));
            }
        }
        let lists: BTreeSet<&str> =
            waiting.writes().iter().filter(|w| is_record(w)).flat_map(|w| &w.files).filter(|f| whole(f).is_none()).map(FileOp::path).collect();
        let mut s = self.state();
        for path in lists.into_iter().filter(|p| broken || s.outside.contains_key(*p)) {
            theirs.extend(txn::Plan::read(&ws.root, path).ok().map(|now| (path.to_string(), now)));
        }
        if theirs.is_empty() && s.outside.is_empty() {
            return;
        }
        let at = Instant::now();
        let mut before = std::mem::take(&mut s.outside);
        for (path, now) in theirs {
            let o = match before.remove(&path) {
                Some(o) if o.now == now => o,
                o => Outside { first: o.map_or(at, |o| o.first), last: at, now },
            };
            s.outside.insert(path, o);
        }
        self.changed.notify_all();
    }

    /// Save what has to be saved now: everything that may be tried, or only
    /// what someone else's changes cannot wait for.
    fn round(&self, ws: &Workspace) {
        if !self.state().outside.is_empty() {
            // they may have gone on, or it was seogo's own save half way
            self.look_outside(ws, false);
        }
        self.look_at_open(&ws.root);
        let (outside, all) = {
            let mut s = self.state();
            let now = Instant::now();
            let all = self.fresh(&s).is_some_and(|w| w.is_zero()) || s.trouble.iter().any(|(k, t)| !k.is_empty() && t.next <= now);
            let (due, later) = std::mem::take(&mut s.outside).into_iter().partition(|(_, o)| all || self.settling(o).is_zero());
            s.outside = later;
            (due, all)
        };
        if !all && outside.is_empty() {
            return;
        }
        if !self.save_all(ws, (!all).then_some(&outside)) {
            // tried again after the pause
            let mut s = self.state();
            for (path, o) in outside {
                s.outside.entry(path).or_insert(o);
            }
        }
    }

    /// Save what waits and may be tried now, or only what belongs to files that
    /// someone else changed (`only`). False: nothing can be saved now.
    fn save_all(&self, ws: &Workspace, only: Option<&BTreeMap<String, Outside>>) -> bool {
        let upto = self.state().shown;
        let waiting = ws.waiting();
        let groups = {
            let mut s = self.state();
            let now = Instant::now();
            let groups = groups(&waiting);
            // a later write can make one group of two: what was noted about the second is
            // about nobody any more, and would be due for ever
            s.trouble.retain(|k, _| k.is_empty() || groups.iter().any(|g| g[0].op == *k));
            let (records, mut others): (Vec<Group>, Vec<Group>) = groups.into_iter().partition(|g| g.iter().any(|w| is_record(w)));
            let due = |g: &Group| {
                s.trouble.get(&g[0].op).is_none_or(|t| t.next <= now)
                    && only.is_none_or(|only| g.iter().flat_map(|w| &w.files).any(|f| only.contains_key(f.path())))
            };
            // a rule may be about several nodes (a team has one lead): what
            // was right with all of them need not be with some
            let first = if records.iter().any(due) { records } else { Vec::new() };
            others.retain(due);
            (first, others)
        };
        let (mut records, mut groups) = groups;
        self.without_open(ws, &mut records);
        self.without_open(ws, &mut groups);
        if only.is_some() && groups.is_empty() && records.is_empty() {
            return true;
        }
        // after a kill, or when the log could not take the note: these are in the files
        let saved = match self.in_place(ws, &waiting, true) {
            Ok(s) => s,
            Err(Failed::Git(e)) => return self.trouble(&[], e, true),
            Err(Failed::All(e) | Failed::These(e)) => return self.trouble(&[], e, false),
        };
        let mut batches = vec![records];
        let mut files = BATCH;
        for g in groups {
            if files >= BATCH {
                batches.push(Vec::new());
                files = 0;
            }
            files += g.iter().map(|w| w.files.len()).sum::<usize>();
            batches.last_mut().expect("there is one").push(g);
        }
        for batch in batches.into_iter().filter(|b| !b.is_empty()) {
            let r = match self.save(ws, &batch, &saved) {
                // find out which one it is, and save the others. Some may be in
                // the files by now: they are not looked at again
                Err(Failed::These(_)) if batch.len() > 1 => self.in_place(ws, &waiting, true).and_then(|saved| {
                    let left: HashSet<String> = self.state().queue.values().map(|i| i.write.op.clone()).collect();
                    let groups = batch.iter().map(|g| g.iter().filter(|w| left.contains(&w.op)).cloned().collect::<Group>());
                    groups.filter(|g| !g.is_empty()).try_for_each(|g| match self.save(ws, std::slice::from_ref(&g), &saved) {
                        Err(Failed::These(e)) => {
                            self.trouble(&g, e, false);
                            Ok(())
                        }
                        r => r,
                    })
                }),
                Err(Failed::These(e)) => {
                    self.trouble(&batch[0], e, false);
                    Ok(())
                }
                r => r,
            };
            match r {
                Err(Failed::All(e)) => return self.trouble(&[], e, false),
                Err(Failed::Git(e)) => return self.trouble(&[], e, true),
                _ => {}
            }
            if self.state().stopping {
                break;
            }
        }
        {
            let mut s = self.state();
            s.trouble.remove("");
            if only.is_none() {
                s.tried = upto;
            }
        }
        fault::run("save_noted");
        let _ = self.to.send(Msg::Sweep);
        true
    }

    /// Note a failure of these writes (none: of all). Returns false.
    fn trouble(&self, group: &[Arc<Accept>], error: String, git: bool) -> bool {
        let path = group.first().and_then(|w| w.files.first()).map(|f| f.path().to_string()).unwrap_or_default();
        self.troubled(group, path, error, git, false)
    }

    fn troubled(&self, group: &[Arc<Accept>], path: String, error: String, git: bool, open: bool) -> bool {
        let now = Instant::now();
        let mut s = self.state();
        let key = group.first().map(|w| w.op.clone()).unwrap_or_default();
        let t = s.trouble.entry(key).or_insert(Trouble {
            tries: 0,
            failed: VecDeque::new(),
            since: now,
            next: now,
            at: now,
            error: String::new(),
            path: String::new(),
            open: false,
            git,
        });
        if t.git != git {
            (t.tries, t.since) = (0, now);
            t.failed.clear();
        }
        t.tries += 1;
        t.failed.push_back(now);
        if t.failed.len() > FAILURES {
            t.failed.pop_front();
        }
        (t.at, t.error, t.git, t.path, t.open) = (now, error, git, path, open);
        t.next = now + if open { LOOK } else { Duration::from_secs(1 << (t.tries - 1).min(6)).min(MOST_PAUSE) };
        false
    }

    /// Leave out the writes whose files another program has open, before anything
    /// is locked: nobody else waits for them.
    fn without_open(&self, ws: &Workspace, groups: &mut Vec<Group>) {
        groups.retain(|g| {
            let Some(path) = open_file(&ws.root, g.iter().flat_map(|w| &w.files)) else { return true };
            let error = format!("{path} {}; it is saved within seconds after it is closed", txn::HELD);
            self.troubled(g, path, error, false, true)
        });
    }

    /// Look at the files that were open: that takes no lock and no try. The ones
    /// that are closed can be saved now.
    fn look_at_open(&self, root: &Path) {
        let now = Instant::now();
        let open: Vec<(String, String)> =
            self.state().trouble.iter().filter(|(_, t)| t.open && t.next <= now).map(|(k, t)| (k.clone(), t.path.clone())).collect();
        for (key, path) in open.into_iter().filter(|(_, p)| is_open(root, p)) {
            if let Some(t) = self.state().trouble.get_mut(&key).filter(|t| t.path == path) {
                t.next = now + LOOK;
            }
        }
    }

    /// The writer lock, when the files are nobody's now and no transaction is
    /// left half done. `save`: to put writes into the files, not only to look.
    fn enter(&self, ws: &Workspace, save: bool) -> Result<(writer::Held, Arc<crate::config::Config>), Failed> {
        let cfg = ws.config().map_err(Failed::All)?;
        let held = writer::hold(&ws.root, LOCK_WAIT).map_err(|e| Failed::All(e.text))?;
        // a git that was ended while it changed the files leaves only this: what is
        // saved now would be gone when a person takes that back. Most are there
        // for a moment
        let lock = if save { crate::sync::index_lock_path(&ws.root) } else { None };
        let there = || lock.as_ref().filter(|p| p.exists());
        let until = Instant::now() + LOOK;
        while there().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        // files belong to git until this is over (no repository: no matter). Looked
        // at after the lock, which a rebase takes before it says that it is one
        if let Ok(Some(what)) = git::git_busy(&ws.root) {
            return Err(Failed::Git(format!("a {what} is in progress in git; seogo saves when it is over")));
        }
        if let Some(lock) = there() {
            return Err(Failed::Git(format!("{INDEX_LOCKED} ({} is there){UNLOCK}", util::display_path(lock))));
        }
        txn::recover_locked(&ws.root, &cfg.write.audit_log, &crate::write::protected_paths(ws, &cfg)).map_err(Failed::All)?;
        Ok((held, cfg))
    }

    /// Which waiting writes the audit log has: they are in the files. What a kill
    /// left half done is taken back first: its entries are in the audit log too.
    fn in_place(&self, ws: &Workspace, waiting: &Waiting, save: bool) -> Result<HashSet<String>, Failed> {
        fault::run("save_look");
        let (_held, cfg) = self.enter(ws, save)?;
        let again = self.state().again.clone();
        let ops: HashSet<&str> = waiting.writes().iter().map(|w| w.op.as_str()).filter(|o| !again.contains(*o)).collect();
        let text = txn::safe_path(&ws.root, &cfg.write.audit_log).and_then(|p| crate::audit::text(&p)).map_err(Failed::All)?;
        Ok(audited(&text, &ops))
    }

    /// Save these writes in one transaction; `saved` are in the files already.
    fn save(&self, ws: &Workspace, batch: &[Group], saved: &HashSet<String>) -> Result<(), Failed> {
        let root = &ws.root;
        fault::run("save_begin");
        let (_held, cfg) = self.enter(ws, true)?;
        // its text is that of a write that was not finished
        let back = txn::not_undone(root);
        if let Some(p) = batch.iter().flatten().flat_map(|w| &w.files).map(FileOp::path).find(|p| back.iter().any(|b| b == p)) {
            return Err(Failed::These(format!("{p} {}, so an earlier write to it is not undone yet", txn::HELD)));
        }
        let protected = crate::write::protected_paths(ws, &cfg);
        let mut done: Vec<Arc<Accept>> = Vec::new();
        let mut plan = Draft::new(root, &cfg);
        let (mut fits, mut apart) = (Vec::new(), Vec::new());
        let again = self.state().again.clone();
        for g in batch {
            let (old, new): (Vec<_>, Vec<_>) = g.iter().cloned().partition(|w| saved.contains(&w.op));
            if !old.is_empty() {
                // it is not known whether the process that did this got to the end
                let audit = txn::safe_path(root, &cfg.write.audit_log).map_err(Failed::All)?;
                txn::sync_file(&audit).map_err(Failed::All)?;
                for f in old.iter().flat_map(|w| &w.files) {
                    let p = txn::safe_path(root, f.path()).map_err(Failed::These)?;
                    if p.exists() {
                        txn::sync_file(&p).map_err(Failed::These)?;
                    }
                }
                done.extend(old);
            }
            // whether the power took it or a person put the old file back cannot
            // be told: the file stays
            match !new.iter().any(|w| again.contains(&w.op)) && plan.fits(&new).map_err(Failed::These)? {
                true => fits.push(new),
                false => apart.push(new),
            }
        }
        if fits.iter().flatten().any(|w| is_record(w)) {
            let known = batch.iter().flatten().map(|w| &w.op).chain(saved).cloned().collect();
            apart.extend(self.unsound(ws, &cfg, &mut fits, &known)?);
        }
        let fit = in_order(ws, &fits);
        plan.add(&fit).map_err(Failed::These)?;
        done.extend(fit);
        if plan.index_of.is_some() {
            self.make_index(ws, &cfg, &mut plan).map_err(Failed::These)?;
        }
        let merged: Vec<String> = plan.merged.iter().cloned().collect();
        plan.entries.retain(|e| e["files"].as_array().is_some_and(|f| !f.is_empty()));
        if !plan.entries.is_empty() {
            let ctx = txn::Context { root, audit_log: &cfg.write.audit_log, actor: "", room: "", tool: "", targets: Vec::new(), protected: &protected };
            let mut all = std::mem::take(&mut plan.entries);
            let entries = |stamp: &str, _: &[Value]| {
                all.iter_mut().for_each(|e| e["txn"] = json!(stamp));
                all
            };
            for (path, of) in lists_of(&ws.waiting(), &done.iter().map(|w| w.op.clone()).collect()) {
                if let Some((_, Some(t))) = plan.files.get(&path) {
                    ws.saving_list(&path, t.clone(), of);
                }
            }
            plan.plan().apply_noted(&ctx, true, entries, || Ok(())).map_err(Failed::These)?;
        }
        self.finish(ws, &done, None)?;
        if !merged.is_empty() {
            ws.look_again(merged);
        }
        for g in apart {
            let archive = Draft::keep(root, &g).map_err(Failed::These)?;
            self.finish(ws, &g, Some(archive))?;
        }
        Ok(())
    }

    /// Take out the writes with which the workspace, as its files are now, would
    /// have a new error: somebody added the same id, or changed what a rule is about.
    /// `known`: the writes this round tries, and those that are in the files.
    fn unsound(&self, ws: &Workspace, cfg: &Arc<crate::config::Config>, fits: &mut Vec<Group>, known: &HashSet<String>) -> Result<Vec<Group>, Failed> {
        // files that do not load do not say whether this goes with them
        let now = ws.as_saved(cfg).map_err(|e| Failed::These(format!("nodes and resources wait until the workspace can be loaded: {e}")))?;
        let sound = |groups: &[Group]| -> Result<bool, Failed> {
            let mut d = Draft::new(&ws.root, cfg);
            groups.iter().try_for_each(|g| d.fits(g).map(drop)).map_err(Failed::These)?;
            d.add(&in_order(ws, groups)).map_err(Failed::These)?;
            let files = d.files.into_iter().map(|(p, (_, after))| (p, after)).collect();
            Ok(ws.with_files(&now, files).is_ok_and(|s| s.graph.load_errors.iter().all(|e| now.graph.load_errors.contains(e))))
        };
        if sound(fits)? {
            return Ok(Vec::new());
        }
        let waiting = ws.waiting();
        let mut others = waiting.writes().iter().filter(|w| is_record(w) && !known.contains(&w.op)).peekable();
        if others.peek().is_some() {
            // the flush that asks may be about this write and not about those
            let open = open_file(&ws.root, others.flat_map(|w| &w.files)).map(|p| format!(": {p} {}", txn::HELD));
            return Err(Failed::These(format!("it depends on other answered writes that are not in the files yet{}", open.unwrap_or_default())));
        }
        // one may need another that comes later: try again as long as it helps
        let (mut good, mut left) = (Vec::new(), std::mem::take(fits));
        loop {
            let before = left.len();
            let mut parts = vec![std::mem::take(&mut left)];
            while let Some(mut part) = parts.pop() {
                let n = good.len();
                good.extend(part.iter().cloned());
                if sound(&good)? {
                    continue;
                }
                good.truncate(n);
                if part.len() == 1 {
                    left.append(&mut part);
                } else {
                    let second = part.split_off(part.len() / 2);
                    parts.extend([second, part]);
                }
            }
            if left.is_empty() || left.len() == before {
                break;
            }
        }
        *fits = good;
        Ok(left)
    }

    /// The wiki index as the pages are when this transaction is over: those of
    /// the graph, except that writes which stay waiting or are kept aside are
    /// not in it, and that pages another process wrote are.
    fn make_index(&self, ws: &Workspace, cfg: &crate::config::Config, plan: &mut Draft) -> Result<(), String> {
        let (Some(w), Some(of)) = (&cfg.wiki, plan.index_of) else { return Ok(()) };
        ws.show_accepted();
        let s = ws.snapshot()?;
        let others = ws.others_wrote(&s)?;
        let mut pages: BTreeMap<String, Text> = others.iter().cloned().collect();
        for p in ws.waiting().paths().filter(|p| crate::wiki::is_page(cfg, p)).map(String::from).collect::<Vec<_>>() {
            pages.insert(p.clone(), txn::Plan::read(&ws.root, &p)?);
        }
        pages.extend(plan.files.iter().map(|(p, (_, after))| (p.clone(), after.clone())));
        let Some((index, text)) = crate::wiki::index_with(&s, w, &pages)? else { return Ok(()) };
        let now = plan.file(&index)?.clone();
        // a person may have put a page there since the write was answered
        if !crate::wiki::not_made(&index, now.clone()) {
            plan.change(of, &index, Some(txn::as_text(now, &text)))?;
        }
        if !others.is_empty() {
            // the graph has them from now on, and need not be told again
            ws.note_write(crate::store::Written { files: others, ..Default::default() });
            ws.show_accepted();
            ws.seen_all(cfg);
        }
        Ok(())
    }

    /// Everything after the files: the answers, the note in the log, the layer.
    fn finish(&self, ws: &Workspace, done: &[Arc<Accept>], archive: Option<String>) -> Result<(), Failed> {
        if done.is_empty() {
            return Ok(());
        }
        fault::run("save_files");
        requests::remember(ws, done).map_err(Failed::All)?;
        fault::run("save_answers");
        let ops: Vec<String> = done.iter().map(|w| w.op.clone()).collect();
        let at = util::now_rfc3339();
        let aside = archive.is_some();
        let entry = match archive {
            None => Entry::Saved { at, ops: ops.clone() },
            Some(archive) => Entry::Conflict { at, ops: ops.clone(), archive },
        };
        let (reply, answer) = mpsc::channel();
        let gone = || Failed::All("the accepting thread ended".into());
        self.to.send(Msg::Note { entry, reply }).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())?.map_err(Failed::All)?;
        ws.saved(&ops);
        if aside {
            ws.look_again(done.iter().flat_map(|w| &w.files).map(|f| f.path().to_string()).collect());
            tell(ws, done);
        }
        let mut s = self.state();
        s.aside += if aside { ops.len() } else { 0 };
        let ops: HashSet<&String> = ops.iter().collect();
        s.trouble.retain(|k, _| !ops.contains(k));
        s.again.retain(|o| !ops.contains(o));
        let mut gone = 0;
        s.queue.retain(|_, i| {
            let keep = !ops.contains(&i.write.op);
            gone += if keep { 0 } else { i.bytes };
            keep
        });
        s.bytes -= gone;
        let then: Vec<_> = ops.iter().filter_map(|o| s.then.remove(*o)).filter(|_| !aside).collect();
        drop(s);
        then.into_iter().for_each(|f| f());
        self.changed.notify_all();
        Ok(())
    }

    /// Save every write accepted until now and wait for it. Ends early when
    /// nothing got to disk for `patience`, or when only a person can help.
    pub fn flush(&self, ws: &Workspace, patience: Duration) -> Value {
        let Ok(r) = in_parts(|further| Ok::<_, std::convert::Infallible>(self.flush_part(ws, patience, None, Some(part()), further)));
        r
    }

    pub(crate) fn flush_until(&self, ws: &Workspace, patience: Duration, until: Option<Instant>) -> Value {
        self.flush_part(ws, patience, until, None, None)
    }

    /// [`Saver::flush`], at most until `until`. After `most` it ends with `going`,
    /// to be asked again with `goes_on`.
    fn flush_part(&self, ws: &Workspace, patience: Duration, until: Option<Instant>, most: Option<Duration>, goes_on: Option<Further>) -> Value {
        let part = Instant::now();
        let ago = |d: Option<Duration>| d.and_then(|d| part.checked_sub(d)).unwrap_or(part);
        let (begun, mut wrote) = (ago(goes_on.map(|f| f.begun)), ago(goes_on.map(|f| f.wrote)));
        let mut s = self.state();
        let upto = goes_on.map_or(s.given, |f| f.upto);
        s.now = s.now.max(upto.min(s.given));
        if goes_on.is_none() {
            // whoever asks may have removed the reason of a failure: it is tried now.
            // What failed before does not count for this one, but still for the others
            s.trouble.values_mut().for_each(|t| (t.tries, t.next) = (0, begun));
        }
        self.changed.notify_all();
        let left = |s: &State| s.queue.range(..=upto).count();
        let all = left(&s);
        let mut now = all;
        let mut going = false;
        let before = goes_on.map_or(s.aside, |f| f.aside.min(s.aside));
        // how long something is in the way for this flush, not for one before it
        let lasts = |t: &Trouble| t.since.max(begun).elapsed();
        // what is in the way of all writes, or of one that this is about
        let mine = |s: &State, op: &str| op.is_empty() || s.queue.range(..=upto).any(|(_, i)| i.write.op == op);
        let still = |s: &State, wrote: Instant| {
            // files do not count when saving fails again and again, or this would never end
            let fails = s.trouble.get("").is_some_and(|t| t.failures(begun) >= FAILURES);
            let last = if fails { wrote } else { wrote.max(*lock(&self.synced)) };
            last.max(begun).elapsed() < patience
        };
        while now > 0 && !s.stopping && !s.over && still(&s, wrote) && until.is_none_or(|u| Instant::now() < u) {
            if most.is_some_and(|m| part.elapsed() >= m) {
                going = true;
                break;
            }
            if let Some(t) = s.trouble.get_mut("").filter(|t| t.at >= begun && (t.git || t.error.contains(txn::BLOCKED))) {
                if until.is_some() || !t.error.starts_with(INDEX_LOCKED) || lasts(t) > INDEX_WAIT {
                    break;
                }
                // most of these are gone soon
                let soon = Instant::now() + LOOK;
                if t.next > soon {
                    t.next = soon;
                    self.changed.notify_all();
                }
            } else if s.tried >= upto {
                // everything left of this flush has failed again and again, for 7 s at
                // least: others that begin have it tried more often
                let mut of = s.trouble.iter().filter(|(op, _)| mine(&s, op)).peekable();
                if of.peek().is_some() && of.all(|(_, t)| lasts(t) > Duration::from_secs(7) && (t.open || t.failures(begun) >= 4)) {
                    break;
                }
            }
            s = self.changed.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
            let n = left(&s);
            if n < now {
                (now, wrote) = (n, Instant::now());
            }
        }
        going &= now > 0;
        let failed: Vec<Value> = s.trouble.iter().filter(|(op, _)| mine(&s, op)).map(|(op, t)| json!({"op": op, "path": t.path, "error": t.error})).collect();
        let (aside, kept) = (s.aside, s.aside - before);
        drop(s);
        let mut out = json!({"ok": now == 0, "saved": all - now, "left": now});
        if kept > 0 {
            // they are done, but not in the files
            out["saved"] = json!((all - now).saturating_sub(kept));
            out["set_aside"] = json!(kept);
        }
        if going {
            (out["going"], out["upto"], out["wrote_ms"], out["aside"]) = (json!(true), json!(upto), json!(wrote.elapsed().as_millis() as u64), json!(aside));
            return out;
        }
        out["conflicts"] = json!(conflicts(&ws.root).len());
        if now > 0 {
            let why = failed.first().map_or("it takes too long".into(), |f| util::value_str(&f["error"]));
            out["failed"] = json!(failed);
            out["error"] = json!(format!("{now} answered write(s) are not in the files yet: {why}. They are safe in {}", util::display_path(&self.mark.log)));
        }
        out
    }

    /// Accept nothing more, save what waits for up to `limit`, and end. What is
    /// left stays in the log for the next process.
    pub fn stop(&self, ws: &Workspace, limit: Duration) {
        self.stop_within(ws, limit, LAST_BATCH);
    }

    /// `last`: how long the transaction that is on its way then may still take.
    /// After that this returns without it, and the process has to end.
    pub fn stop_within(&self, ws: &Workspace, limit: Duration, last: Duration) {
        self.close();
        if !limit.is_zero() {
            self.flush_until(ws, limit, Some(Instant::now() + limit));
        }
        self.state().stopping = true;
        self.changed.notify_all();
        let mut threads = std::mem::take(&mut *lock(&self.threads)).into_iter();
        // the save thread needs the other until it is done
        let accept = threads.next();
        let save = threads.next();
        let until = Instant::now() + last;
        while save.as_ref().is_some_and(|t| !t.is_finished()) {
            if Instant::now() >= until {
                // whoever waits for this process would end it. As after a kill: the
                // next one takes back what is half done and saves it again
                eprintln!("seogo: the disk is slow; the answered writes that are left are saved after the next start");
                self.state().over = true;
                self.changed.notify_all();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = save.map(JoinHandle::join);
        if let Err(e) = self.unmark(ws) {
            eprintln!("seogo: {e}");
        }
        let _ = self.to.send(Msg::Stop);
        let _ = self.index.send(0);
        let _ = accept.map(JoinHandle::join);
        let _ = threads.next().map(JoinHandle::join);
        self.state().over = true;
        self.changed.notify_all();
    }

    /// Take the mark away when nothing is accepted any more and nothing waits.
    fn unmark(&self, ws: &Workspace) -> Result<(), String> {
        let held = writer::hold(&ws.root, LOCK_WAIT)?;
        let s = self.state();
        // one that is on its way into the log has a number and is not shown yet
        if s.accepting || !s.queue.is_empty() || s.given != s.shown || s.unsure {
            return Ok(());
        }
        accept_place::clear_mark(&ws.root, &held)
    }

    /// Accept nothing more; the writes that wait are still saved.
    pub fn close(&self) {
        self.state().accepting = false;
    }

    /// For `/health` and `seogo doctor`.
    pub fn status(&self, root: &Path) -> Value {
        let s = self.state();
        let oldest = s.queue.first_key_value().map(|(_, i)| i.since.elapsed());
        let conflicts = conflicts(root).len();
        let failing = s.trouble.values().filter(|t| t.failing()).map(|t| t.since.elapsed()).max();
        let long = |d: Option<Duration>, most: u64| d.is_some_and(|d| d > Duration::from_secs(most));
        let damaged = accept_log::damaged(&self.mark.log);
        let state = if !damaged.is_empty() || s.error().is_some_and(|e| e.contains(txn::BLOCKED)) {
            "damaged"
        } else if long(failing, 3600) || (s.full() && !s.trouble.is_empty()) {
            "stuck"
        } else if long(failing, 60) || s.trouble.values().any(|t| !t.git && t.tries >= 3) || s.log_error.is_some() {
            "failing"
        } else if conflicts > 0 {
            "conflict"
        } else if long(oldest, self.settings.max_delay.as_secs() + 300) {
            "late"
        } else if oldest.is_some() {
            "waiting"
        } else {
            "ok"
        };
        json!({
            "state": state,
            "accepting": s.accepting,
            "waiting": s.queue.len(),
            "bytes": s.bytes,
            "oldest_s": oldest.map(|d| d.as_secs()),
            "failing_s": failing.map(|d| d.as_secs()),
            "last_error": s.error().or(s.log_error.clone()).or_else(|| (!damaged.is_empty()).then(|| damaged_note(root)).flatten()),
            "conflicts": conflicts,
            "log": util::display_path(&self.mark.log),
        })
    }
}

impl State {
    fn full(&self) -> bool {
        self.queue.len() > MOST_WRITES || self.bytes > MOST_BYTES
    }

    fn error(&self) -> Option<String> {
        self.trouble.values().max_by_key(|t| t.at).map(|t| t.error.clone())
    }

    /// The same for the answer of a write: only what is in the way.
    fn reason(&self) -> String {
        self.error().unwrap_or_default().replace(UNLOCK, "").replace(txn::UNBLOCK, "")
    }
}

fn append(log: &mut Option<Log>, entries: &[Entry]) -> Result<(), Refused> {
    log.as_mut().map_or_else(|| Err(Refused::Clean("the log of accepted writes is closed".into())), |l| l.append(entries))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Which of these writes the audit log has, and were not taken back.
fn audited(audit: &str, ops: &HashSet<&str>) -> HashSet<String> {
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    for l in audit.lines().filter(|l| l.contains("\"op\":") || l.contains("rolled_back")) {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let txn = util::value_str(&v["txn"]);
        if v["rolled_back"] == true {
            found.remove(&txn);
        } else if let Some(op) = v["op"].as_str().filter(|o| ops.contains(o)) {
            found.entry(txn).or_default().push(op.into());
        }
    }
    found.into_values().flatten().collect()
}

/// Write number `n` is in the log: everybody sees it from now on. The state is
/// locked meanwhile, so [`Saver::number`] never names a write that is not there.
fn add(s: &mut State, n: u64, w: Arc<Accept>, ws: &Workspace) -> u64 {
    let bytes = size(&w);
    s.bytes += bytes;
    for f in &w.files {
        s.last.insert(f.path().into(), n);
    }
    let seq = ws.accepted(w.clone());
    s.queue.insert(n, Item { write: w, since: Instant::now(), bytes });
    s.shown = n;
    seq
}

/// Why a batch was not saved.
enum Failed {
    /// Something about these writes.
    These(String),
    /// Nothing can be saved now.
    All(String),
    Git(String),
}

fn is_open(root: &Path, rel: &str) -> bool {
    txn::safe_path(root, rel).is_ok_and(|p| txn::held(&p))
}

/// The first of these files that another program has open so that it cannot be
/// replaced.
fn open_file<'a>(root: &Path, files: impl Iterator<Item = &'a FileOp>) -> Option<String> {
    files.map(FileOp::path).find(|p| is_open(root, p)).map(String::from)
}

/// A write of a node or a resource: what it may do rests on rules about all of
/// them. An undo is one when what it undoes was.
fn is_record(w: &Accept) -> bool {
    w.records || w.tool.starts_with("node_") || w.tool.starts_with("resource_")
}

/// These writes in the order they were answered: so are the lines they add to a
/// list.
fn in_order(ws: &Workspace, groups: &[Group]) -> Vec<Arc<Accept>> {
    let ops: HashSet<&str> = groups.iter().flatten().map(|w| w.op.as_str()).collect();
    ws.waiting().writes().iter().filter(|w| ops.contains(w.op.as_str())).cloned().collect()
}

/// Writes that change the same files, oldest first: saved together or not.
type Group = Vec<Arc<Accept>>;

/// What a write does to one file: (its place among the writes, before, after).
type Step<'a> = (usize, Option<&'a str>, Option<&'a str>);

fn whole(f: &FileOp) -> Option<(&str, Option<&str>, Option<&str>)> {
    match f {
        FileOp::Put { path, before, after } => Some((path, before.as_deref(), Some(after))),
        FileOp::Remove { path, before } => Some((path, Some(before), None)),
        FileOp::Line { .. } | FileOp::Derive { .. } => None,
    }
}

/// Lines added to a common list do not tie writes together: each can be added
/// without the others.
fn groups(waiting: &Waiting) -> Vec<Group> {
    let mut groups: Vec<Option<Group>> = Vec::new();
    let mut of: HashMap<&str, usize> = HashMap::new();
    for w in waiting.writes() {
        let paths: Vec<&str> = w.files.iter().filter_map(whole).map(|(p, ..)| p).collect();
        let mut mine: Vec<usize> = paths.iter().filter_map(|p| of.get(p).copied()).collect();
        mine.sort_unstable();
        mine.dedup();
        let to = match mine.split_first() {
            None => {
                groups.push(Some(Vec::new()));
                groups.len() - 1
            }
            Some((to, others)) => {
                for o in others {
                    let moved = groups[*o].take().unwrap_or_default();
                    groups[*to].get_or_insert_default().extend(moved);
                    of.values_mut().filter(|g| *g == o).for_each(|g| *g = *to);
                }
                *to
            }
        };
        groups[to].get_or_insert_default().push(w.clone());
        paths.iter().for_each(|p| _ = of.insert(p, to));
    }
    // two groups that became one have to be in the order of the writes again
    let at: HashMap<&str, usize> = waiting.writes().iter().enumerate().map(|(i, w)| (w.op.as_str(), i)).collect();
    let mut out: Vec<Group> = groups.into_iter().flatten().collect();
    out.iter_mut().for_each(|g| g.sort_by_key(|w| at[w.op.as_str()]));
    out
}

/// The lists that some of these writes add lines to: (path, those writes).
fn lists_of(waiting: &Waiting, ops: &HashSet<String>) -> BTreeMap<String, HashSet<String>> {
    let mut out: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for w in waiting.writes().iter().filter(|w| ops.contains(&w.op)) {
        for f in w.files.iter().filter(|f| matches!(f, FileOp::Line { .. })) {
            out.entry(f.path().into()).or_default().insert(w.op.clone());
        }
    }
    out
}

type Text = Option<Vec<u8>>;

/// Run this PC's `on_conflict` hook.
fn tell(ws: &Workspace, writes: &[Arc<Accept>]) {
    let hook = crate::local::load(&ws.root).map(|l| l.hooks.on_conflict).unwrap_or_default();
    if let Some(w) = writes.last() {
        let files: BTreeSet<&str> = writes.iter().flat_map(|w| &w.files).map(|f| f.path()).collect();
        let v = json!({"op": w.op, "tool": w.tool, "room": w.room, "actor": w.actor, "at": w.at, "writes": writes.len(), "files": files});
        crate::schedule::spawn_hook(&ws.root, hook, "SEOGO_CONFLICT", v.to_string());
    }
}

/// One transaction being put together.
struct Draft<'a> {
    root: &'a Path,
    cfg: &'a crate::config::Config,
    /// Each file as it was read, once, and as it will be.
    files: BTreeMap<String, (Text, Text)>,
    /// One audit entry per write.
    entries: Vec<Value>,
    /// The last write (its entry) that wants the wiki index made anew.
    index_of: Option<usize>,
    /// Files that say already what they should: they are left alone.
    same: HashSet<String>,
    /// Files that someone else changed in other lines.
    merged: BTreeSet<String>,
}

impl<'a> Draft<'a> {
    fn new(root: &'a Path, cfg: &'a crate::config::Config) -> Self {
        Draft { root, cfg, files: Default::default(), entries: Vec::new(), index_of: None, same: Default::default(), merged: Default::default() }
    }

    /// Change a file for the write with this audit entry, which names each file
    /// once: from what it was to what this write leaves ([`lost_lines`]).
    fn change(&mut self, entry: usize, rel: &str, after: Text) -> Result<(), String> {
        let now = self.file(rel)?;
        if *now != after {
            let file = txn::audit_file(rel, now.as_deref(), after.as_deref());
            *now = after;
            if let Some(files) = self.entries[entry]["files"].as_array_mut() {
                match files.iter_mut().find(|f| f["path"] == rel) {
                    Some(f) => f["after"] = file["after"].clone(),
                    None => files.push(file),
                }
            }
        }
        Ok(())
    }

    fn file(&mut self, rel: &str) -> Result<&mut Text, String> {
        if !self.files.contains_key(rel) {
            let now = txn::Plan::read(self.root, rel)?;
            self.files.insert(rel.into(), (now.clone(), now));
        }
        Ok(&mut self.files.get_mut(rel).expect("it was just added").1)
    }

    fn plan(self) -> txn::Plan {
        let files = self.files.into_iter().map(|(rel, (before, after))| txn::FileChange { rel, before, after }).collect();
        txn::Plan { files, ..Default::default() }
    }

    /// Whether writes that belong together can be added. Not when a file they
    /// start from was changed by someone else.
    fn fits(&mut self, group: &[Arc<Accept>]) -> Result<bool, String> {
        let (mut same, mut merged) = (Vec::new(), Vec::new());
        let mut ends: BTreeMap<&str, (Option<&str>, Option<&str>)> = BTreeMap::new();
        for (path, before, after) in group.iter().flat_map(|w| &w.files).filter_map(whole) {
            ends.entry(path).or_insert((before, after)).1 = after;
        }
        let (mut gone, mut changes) = (false, false);
        for (path, (before, after)) in ends {
            let now = self.file(path)?;
            if now.as_deref() == before.map(str::as_bytes) {
                changes |= before != after;
                continue;
            }
            if !txn::same_text(now.as_deref(), after.map(str::as_bytes)) {
                let mut now = now.clone();
                let steps = group.iter().flat_map(|w| w.files.iter().filter_map(whole).map(move |f| (w, f)));
                for (w, (_, before, after)) in steps.filter(|(_, (p, ..))| *p == path) {
                    let Some(new) = self.put_together(w, path, before, after, now) else { return Ok(false) };
                    now = new;
                }
                merged.push(path.to_string());
                changes = true;
                continue;
            }
            gone |= after.is_none();
            same.push(path.to_string());
        }
        // a page to be moved that is not there: somebody removed it, or the write
        // that made it was kept aside. It must not come back somewhere else
        if gone && changes {
            return Ok(false);
        }
        self.same.extend(same);
        self.merged.extend(merged);
        Ok(true)
    }

    /// One step from `before` to `after`, on a file that says `now`. None: only
    /// a person can tell what it should be.
    fn put_together(&self, w: &Accept, path: &str, before: Option<&str>, after: Option<&str>, now: Text) -> Option<Text> {
        if now.as_deref() == before.map(str::as_bytes) {
            return Some(after.map(|t| t.as_bytes().to_vec()));
        }
        // the registry says the hash of a registered file: it is that one or none
        let exact = after.is_some_and(|t| {
            let hash = txn::sha256(t.as_bytes());
            w.files.iter().any(|f| matches!(f, FileOp::Line { line, .. } if line.contains(&hash)))
        });
        // nobody changed the text, only git its line ends
        if txn::same_text(now.as_deref(), before.map(str::as_bytes)) {
            if exact {
                return Some(after.map(|t| t.as_bytes().to_vec()));
            }
            return Some(after.map(|t| txn::as_text(now, t)));
        }
        // a file that is gone, new or to be removed has no lines to compare
        let (before, after, now) = (before?, after?, String::from_utf8(now?).ok()?);
        let text = crate::merge::merge(before, after, &now).filter(|_| !exact && crate::wiki::is_text(self.cfg, path))?;
        crate::tools::refuse_secrets(&text, &self.cfg.settings).ok()?;
        Some(Some(text.into_bytes()))
    }

    fn add(&mut self, writes: &[Arc<Accept>]) -> Result<(), String> {
        for w in writes {
            let mut e = json!({"time": util::now_rfc3339(), "txn": null, "op": w.op, "accepted_at": w.at, "actor": w.actor, "room": w.room, "tool": w.tool, "targets": w.targets, "files": []});
            if let Some(r) = &w.request {
                e["request_id"] = json!(r.id);
                if !r.hash.is_empty() {
                    e["request_hash"] = json!(r.hash);
                }
            }
            let entry = self.entries.len();
            self.entries.push(e);
            let mut files = w.files.iter().peekable();
            while let Some(f) = files.next() {
                let rel = f.path();
                if self.same.contains(rel) {
                    continue;
                }
                let after: Text = match f {
                    FileOp::Put { before, after, .. } if self.merged.contains(rel) => {
                        let now = self.file(rel)?.clone();
                        if !txn::same_text(now.as_deref(), before.as_deref().map(str::as_bytes)) {
                            self.entries[entry]["merged"] = json!(true);
                        }
                        self.put_together(w, rel, before.as_deref(), Some(after), now).ok_or_else(|| format!("{rel}: it changed while it was merged"))?
                    }
                    FileOp::Put { after, .. } => Some(after.clone().into_bytes()),
                    FileOp::Remove { .. } => None,
                    FileOp::Line { line, replace, .. } => {
                        let mut t = self.file(rel)?.clone().unwrap_or_default();
                        add_line(&mut t, line, replace);
                        // the lines of many files at once are one change of the list
                        while let Some(FileOp::Line { line, replace, .. }) = files.next_if(|f| matches!(f, FileOp::Line { path, .. } if path == rel)) {
                            add_line(&mut t, line, replace);
                        }
                        Some(t)
                    }
                    FileOp::Derive { path } => {
                        // no index any more, if the config changed meanwhile
                        if self.cfg.wiki.as_ref().is_some_and(|w| w.index.as_ref() == Some(path)) {
                            self.index_of = Some(entry);
                        }
                        continue;
                    }
                };
                self.change(entry, rel, after)?;
            }
        }
        Ok(())
    }

    /// Keep writes that cannot be saved: what they started from, what they
    /// wanted, and what the file says. Returns the folder.
    fn keep(root: &Path, group: &[Arc<Accept>]) -> Result<String, String> {
        let last = group.last().ok_or("no writes")?;
        let dir = txn::local_folder(root, &["conflicts", &last.op], true)?;
        let mut files = Vec::new();
        let mut layer = Waiting::default();
        group.iter().for_each(|w| layer.add(w.clone()));
        let made: HashSet<&str> = layer.derived().collect();
        for (i, path) in layer.paths().filter(|p| !made.contains(p)).enumerate() {
            let person = txn::Plan::read(root, path)?;
            let seogo = layer.content(path, || Ok::<_, String>(person.clone()))?;
            let base = layer.base(path).map(|b| b.map(|t| t.as_bytes().to_vec()));
            let mut names = json!({"path": path});
            for (kind, text) in [("base", base.flatten()), ("seogo", seogo), ("person", person)] {
                let Some(t) = text else { continue };
                let name = format!("{i}.{kind}");
                util::replace_file(&dir.join(&name), &t)?;
                names[kind] = json!(name);
            }
            files.push(names);
        }
        let writes: Vec<Value> = group
            .iter()
            .map(|w| json!({"op": w.op, "at": w.at, "tool": w.tool, "room": w.room, "actor": w.actor, "targets": w.targets, "request": w.request.as_ref().map(|r| &r.id)}))
            .collect();
        // last: without it the folder is not finished
        let info = json!({"at": util::now_rfc3339(), "writes": writes, "files": files});
        util::replace_file(&dir.join("info.json"), serde_json::to_string_pretty(&info).unwrap_or_default().as_bytes())?;
        txn::sync_file(&dir.join("info.json"))?;
        dir.parent().map_or(Ok(()), |d| txn::sync_folders(d, 3)).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        Ok(format!(".seogo/local/conflicts/{}", last.op))
    }
}

/// Writes the log calls saved whose files are what they were before. Either the
/// power failed (Windows does not promise that a renamed file stays renamed),
/// or a person brought back an old copy, which keeps its old time: nothing tells
/// the two apart, so they are kept aside and the files stay. Only when the PC
/// started after they were saved and nobody wrote the file since.
/// `booted`: when the PC started, in seconds since 1970 (None: such a thing
/// does not happen here).
/// They are taken up again, without the lines they added to lists, unless the list too
/// is what it was: `audit` says what each write found and left there.
fn lost_by_power_failure(root: &Path, c: &mut Contents, booted: Option<i64>, audit: &str) -> HashSet<String> {
    let Some(booted) = booted else { return HashSet::new() };
    let mut steps: BTreeMap<&str, Vec<Step>> = BTreeMap::new();
    for (i, w) in c.writes.iter().enumerate() {
        for (path, before, after) in w.write.files.iter().filter_map(whole) {
            steps.entry(path).or_default().push((i, before, after));
        }
    }
    // not since: it was put back when the power came again
    let undone = |path: &str, saved: i64| {
        let p = root.join(path);
        // of a file that is not there, its folder tells
        let changed = std::fs::metadata(&p).or_else(|_| p.parent().map_or(Err(std::io::ErrorKind::NotFound.into()), std::fs::metadata));
        let changed = changed.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        booted > saved && changed.is_some_and(|c| c <= saved)
    };
    let mut lost = HashSet::new();
    let mut lines = lost_lines(root, c, audit, undone);
    // in the files, but the log had not heard of it yet: its files say nothing about earlier writes
    let open: HashSet<&str> = c.writes.iter().filter(|w| w.done.is_none()).map(|w| w.write.op.as_str()).collect();
    let newer = audited(audit, &open);
    for (path, steps) in steps {
        if steps.iter().any(|(i, ..)| newer.contains(&c.writes[*i].write.op)) {
            continue;
        }
        let done = |i: &usize| c.writes[*i].done.as_ref().filter(|d| d.archive.is_none()).and_then(|d| util::rfc3339_secs(&d.at));
        let Some((_, _, after)) = steps.iter().rfind(|(i, ..)| done(i).is_some()) else { continue };
        let Ok(now) = txn::Plan::read(root, path) else { continue };
        if now.as_deref() == after.map(str::as_bytes) {
            continue;
        }
        let Some(k) = steps.iter().rposition(|(i, before, _)| done(i).is_some() && now.as_deref() == before.map(str::as_bytes)) else { continue };
        let saved = done(&steps[k].0).unwrap_or_default();
        if undone(path, saved) {
            lost.extend(steps[k..].iter().map(|(i, ..)| *i).filter(|i| done(i).is_some()));
        }
    }
    let mut ops = HashSet::new();
    for i in lost.iter().copied().chain(lines.keys().copied().filter(|i| !lost.contains(i)).collect::<Vec<_>>()) {
        let its = lines.remove(&i).unwrap_or_default();
        let w = &mut c.writes[i];
        w.done = None;
        w.write.files.retain(|f| if matches!(f, FileOp::Line { .. }) { its.contains(f.path()) } else { lost.contains(&i) });
        ops.insert(w.write.op.clone());
    }
    ops
}

/// The same for lines added to lists: (write, lists that lost its line).
fn lost_lines(root: &Path, c: &Contents, audit: &str, undone: impl Fn(&str, i64) -> bool) -> HashMap<usize, HashSet<String>> {
    let mut lists: BTreeMap<&str, Vec<(usize, i64)>> = BTreeMap::new();
    for (i, w) in c.writes.iter().enumerate() {
        let Some(at) = w.done.as_ref().filter(|d| d.archive.is_none()).and_then(|d| util::rfc3339_secs(&d.at)) else { continue };
        for f in w.write.files.iter().filter(|f| matches!(f, FileOp::Line { .. })) {
            lists.entry(f.path()).or_default().push((i, at));
        }
    }
    let mut lost: HashMap<usize, HashSet<String>> = HashMap::new();
    if lists.is_empty() {
        return lost;
    }
    let entries: Vec<Value> = audit.lines().filter(|l| l.contains("\"op\":")).filter_map(|l| serde_json::from_str(l).ok()).collect();
    let of: HashMap<&str, &Value> = entries.iter().filter_map(|e| Some((e["op"].as_str()?, e))).collect();
    for (path, writes) in lists {
        let Ok(now) = txn::Plan::read(root, path) else { continue };
        let now = json!(now.map(|t| txn::sha256(&t)));
        let hash = |i: usize, when: &str| {
            let files = of.get(c.writes[i].write.op.as_str()).and_then(|e| e["files"].as_array());
            files.into_iter().flatten().find(|f| f["path"] == path).map(|f| f[when].clone())
        };
        if writes.last().and_then(|(i, _)| hash(*i, "after")).is_none_or(|h| h == now) {
            continue;
        }
        if let Some(k) = writes.iter().rposition(|(i, _)| hash(*i, "before").is_some_and(|h| h == now))
            && undone(path, writes[k].1)
        {
            writes[k..].iter().for_each(|(i, _)| _ = lost.entry(*i).or_default().insert(path.into()));
        }
    }
    lost
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accept_log::{Done, Logged};

    /// Two saved writes, each with a line for a list and a file. `path`: what
    /// that says now; the list says what it did after `n` of them.
    fn after(file: &str, n: usize) -> (HashSet<String>, Vec<Accept>) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"), file).unwrap();
        let list = |n: usize| "x\n".to_string() + &"y\n".repeat(n);
        std::fs::write(root.join("list"), list(n)).unwrap();
        let now = util::now_secs();
        let at = |s: i64| util::rfc3339((now + s) * 1000);
        let mut c = Contents::default();
        let mut audit = String::new();
        for i in 0..2 {
            let files = vec![
                FileOp::Put { path: "a.md".into(), before: Some(i.to_string()), after: (i + 1).to_string() },
                FileOp::Line { path: "list".into(), line: "y".into(), replace: Vec::new() },
            ];
            let hash = |n| txn::sha256(list(n).as_bytes());
            let entry = json!({"op": i.to_string(), "files": [{"path": "list", "before": hash(i), "after": hash(i + 1)}]});
            audit += &format!("{entry}\n");
            let write = Accept { op: i.to_string(), files, ..Default::default() };
            c.writes.push(Logged { write, done: Some(Done { at: at(5), archive: None }) });
        }
        assert!(lost_by_power_failure(root, &mut c, Some(now + 1), &audit).is_empty(), "it did not start since");
        let ops = lost_by_power_failure(root, &mut c, Some(now + 9), &audit);
        (ops, c.writes.into_iter().filter(|w| w.done.is_none()).map(|w| w.write).collect())
    }

    #[test]
    fn a_line_that_a_power_failure_took_waits_again() {
        let paths = |w: &Accept| w.files.iter().map(|f| f.path().to_string()).collect::<Vec<_>>();
        assert!(after("2", 2).0.is_empty());
        // identical lines: how many there are tells nothing, what the list was does
        let (ops, left) = after("2", 1);
        assert_eq!((ops.len(), left.len(), paths(&left[0])), (1, 1, vec!["list".into()]));
        assert_eq!(left[0].op, "1");
        let (ops, left) = after("2", 0);
        assert_eq!((ops.len(), left.len()), (2, 2));
        // the file is gone back, the list is not: no second line
        let (_, left) = after("1", 2);
        assert_eq!((left.len(), paths(&left[0])), (1, vec!["a.md".into()]));
        let (_, left) = after("0", 1);
        assert_eq!((paths(&left[0]), paths(&left[1])), (vec!["a.md".into()], vec!["a.md".into(), "list".into()]));
        // somebody else wrote it since
        assert!(after("2", 7).0.is_empty());
    }

    /// Git holds saving up. That is waiting for a minute; then the answers and
    /// `/health` say why, and what waits does not grow without end.
    #[test]
    fn waiting_for_git_is_said_after_a_minute_and_has_a_limit() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("w");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("seogo.toml"), "schema_version = 1\n").unwrap();
        let ws = Arc::new(Workspace::open(&root, None).unwrap());
        let long = Duration::from_secs(3600);
        let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: Some(d.path().join("log")) }, true).unwrap();
        let accept = |op: &str| {
            let files = vec![FileOp::Put { path: format!("{op}.md"), before: None, after: op.into() }];
            s.accept(s.number(), Accept { op: op.into(), at: util::now_rfc3339(), files, ..Default::default() })
        };
        accept("1").unwrap();
        (0..5).for_each(|_| _ = s.trouble(&[], format!("{INDEX_LOCKED} (index.lock is there){UNLOCK}"), true));
        s.state().trouble.get_mut("").unwrap().next += long;
        assert_eq!((s.warning(), &s.status(&root)["state"], &s.status(&root)["failing_s"]), (None, &json!("waiting"), &Value::Null));
        accept("2").unwrap();
        // the limit counts at once
        let bytes = std::mem::replace(&mut s.state().bytes, MOST_BYTES + 1);
        assert!(
            matches!(accept("3"), Err(No::Refused(e)) if e.contains("storage_full") && e.contains("index.lock") && e.contains("tell a person") && !e.contains("delete"))
        );
        s.state().bytes = bytes;
        // a person hears how to remove it, an agent does not
        let flushed =
            s.flush_part(&ws, PATIENCE, Some(Instant::now()), None, Some(Further { upto: 1, begun: Duration::ZERO, wrote: Duration::ZERO, aside: 0 }));
        assert!(flushed["error"].as_str().unwrap().contains("delete that file"), "{flushed}");
        let said = for_agent(flushed);
        assert!(said["error"].as_str().unwrap().contains("index.lock") && said["failed"][0]["error"].as_str().unwrap().ends_with(TELL), "{said}");
        assert!(!said.to_string().contains("delete") && !for_agent(s.status(&root)).to_string().contains("delete"), "{said}");
        s.state().trouble.get_mut("").unwrap().since -= SAID_AFTER + Duration::from_secs(1);
        assert!(s.warning().is_some_and(|w| w.starts_with("2 answered") && w.contains("index.lock") && w.contains("tell a person") && !w.contains("delete")));
        let h = s.status(&root);
        assert!(h["state"] == "failing" && h["failing_s"].as_u64() > Some(60) && h["last_error"].as_str().unwrap().contains("start the servers again"), "{h}");
        accept("3").unwrap();
        s.state().trouble.clear();
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        s.stop(&ws, PATIENCE);
    }

    /// What is saved after one part of a flush and before the next is counted.
    #[test]
    fn nothing_saved_between_two_parts_is_forgotten() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("w");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("seogo.toml"), "schema_version = 1\n").unwrap();
        let ws = Arc::new(Workspace::open(&root, None).unwrap());
        let long = Duration::from_secs(3600);
        let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: Some(d.path().join("log")) }, true).unwrap();
        // the second one is kept aside: somebody made that file
        for (op, path) in [("1", "a.md"), ("2", "b.md")] {
            let files = vec![FileOp::Put { path: path.into(), before: None, after: "ours".into() }];
            s.accept(s.number(), Accept { op: op.into(), at: util::now_rfc3339(), files, ..Default::default() }).unwrap();
        }
        std::fs::write(root.join("b.md"), "theirs").unwrap();
        let mut parts = 0;
        let r = in_parts(|further| {
            parts += 1;
            if parts == 2 {
                s.flush_until(&ws, PATIENCE, None);
            }
            Ok::<_, ()>(s.flush_part(&ws, PATIENCE, None, Some(if parts == 1 { Duration::ZERO } else { long }), further))
        })
        .unwrap();
        assert_eq!((parts, &r["ok"], &r["saved"], &r["set_aside"], &r["left"]), (2, &json!(true), &json!(1), &json!(1), &json!(0)), "{r}");
        s.stop(&ws, PATIENCE);
    }

    /// A flush in parts, also in one by a server for a command, does not begin to
    /// count again with each part.
    #[test]
    fn the_parts_of_a_flush_count_from_its_beginning() {
        let secs = Duration::from_secs;
        let further = Further { upto: 1, begun: secs(60), wrote: secs(50), aside: 0 };
        let mut args = serde_json::Map::new();
        assert_eq!(Further::of(&args), None);
        further.put(&mut args);
        assert_eq!(Further::of(&args), Some(further));

        // 9 writes: 1 saved in the first part, 2 between it and the second, 1 in that one, which
        // also keeps 1 aside; the others after it, and the third finds nothing left
        let mut seen = Vec::new();
        let r = in_parts(|f| {
            seen.push(f);
            std::thread::sleep(Duration::from_millis(20));
            Ok::<_, ()>(match seen.len() {
                1 => json!({"going": true, "upto": 7, "wrote_ms": 5, "aside": 2, "saved": 1, "left": 8}),
                2 => json!({"going": true, "upto": 7, "wrote_ms": 5, "aside": 3, "saved": 1, "set_aside": 1, "left": 4}),
                _ => json!({"ok": true, "saved": 0, "left": 0}),
            })
        })
        .unwrap();
        assert_eq!((&r["saved"], &r["set_aside"]), (&json!(8), &json!(1)), "{r}");
        let [None, Some(a), Some(b)] = seen[..] else { panic!("{seen:?}") };
        assert!(a.begun >= Duration::from_millis(20) && b.begun >= Duration::from_millis(40), "{a:?} {b:?}");
        assert_eq!((a.upto, b.upto, a.wrote, a.aside, b.aside), (7, 7, Duration::from_millis(5), 2, 3));

        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("w");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("seogo.toml"), "schema_version = 1\n").unwrap();
        let ws = Arc::new(Workspace::open(&root, None).unwrap());
        let long = secs(3600);
        let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: Some(d.path().join("log")) }, true).unwrap();
        let files = vec![FileOp::Put { path: "a.md".into(), before: None, after: "a".into() }];
        s.accept(s.number(), Accept { op: "1".into(), at: util::now_rfc3339(), files, ..Default::default() }).unwrap();
        (0..FAILURES).for_each(|_| _ = s.trouble(&[], "no".into(), false));
        s.state().trouble.get_mut("").unwrap().next += long;
        let part = |further| s.flush_part(&ws, secs(10), None, Some(Duration::from_millis(300)), Some(further));
        // nothing was done for longer than anybody waits: over, else this part is
        let r = part(further);
        assert!(r["ok"] == false && r["going"].is_null(), "{r}");
        for f in [Further { begun: secs(1), wrote: secs(1), ..further }, Further { wrote: secs(1), ..further }] {
            let r = part(f);
            let wrote = r["wrote_ms"].as_u64().unwrap_or(0);
            assert!(r["going"] == true && r["upto"] == 1 && (1300..5000).contains(&wrote), "{r}");
        }
        // the saver kept one aside between two parts: it was not saved
        s.state().aside = 3;
        let r = part(Further { begun: secs(1), wrote: secs(1), aside: 2, ..further });
        assert!(r["set_aside"] == 1 && r["aside"] == 3, "{r}");
        // a lock of git is waited for from when saving met it, not from the beginning
        let locked = |before: Duration| {
            s.state().trouble.clear();
            s.trouble(&[], INDEX_LOCKED.into(), true);
            let mut state = s.state();
            let t = state.trouble.get_mut("").unwrap();
            (t.since, t.next) = (t.since - before, t.next + long);
        };
        locked(secs(31));
        let r = part(Further { wrote: secs(1), ..further });
        assert!(r["ok"] == false && r["going"].is_null(), "{r}");
        locked(secs(0));
        // it was gone at the next look
        let r = s.flush_part(&ws, secs(10), None, None, Some(Further { wrote: secs(1), ..further }));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        s.stop(&ws, PATIENCE);
    }
}
