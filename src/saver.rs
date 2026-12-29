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

mod draft;
mod flush;
mod lost;
mod saving;
mod switch;

use crate::accept::{self, Gate};
use crate::accept_log::{self, Accept, Contents, Entry, FileOp, Log, Refused};
use crate::accept_place::{self, Mark};
use crate::idle::Scheduler;
use crate::store::Workspace;
use crate::txn::{self, fault};
use crate::{requests, util, writer};
use draft::{Text, lists_of};
pub use flush::{FLUSH, conflicts, conflicts_dir, doctor_items, flush_command, holds_back_push, settle};
pub(crate) use flush::{Further, damaged_note, flush_here, for_agent, health, kept_targets, late_after, log_folder};
use flush::{UNSURE, in_parts, part};
use lost::lost_by_power_failure;
pub(crate) use lost::{Known, not_in_files};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
pub(crate) use switch::{set, step};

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

/// The longest pause while somebody waits for the write ([`Saver::save_first`]).
const SOON: Duration = Duration::from_secs(5);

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
/// How the error of a panic in one of the threads begins ([`caught`]).
const BROKEN: &str = "internal error in seogo";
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
    /// Try now to read the log again, if that has to be done.
    Look,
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

    /// It does not look as if it passed by itself.
    fn often(&self) -> bool {
        !self.git && (self.tries >= 3 || self.error.starts_with(BROKEN))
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
    /// Files somebody waits for: what waits for them is saved before all else.
    asked: BTreeSet<String>,
    /// The log may have writes this process does not know, until it is read again.
    unsure: bool,
    /// How often it was read again.
    reread: u64,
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
                    ws.saving_list(&path, txn::sha256(&text), ops);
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
                        let _ = caught(|| ws.index(n));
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
        let old = s.trouble.values().any(|t| t.long() || t.often());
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
        // until this thread ends nobody else takes the log, also not while it is read again
        let owner = log.owner();
        let mut log = Some(log);
        // how often reading it again failed, and when it did last
        let (mut fails, mut last) = (0, Instant::now());
        loop {
            let wait = match log {
                Some(_) => Duration::from_secs(3600),
                None => pause(fails).saturating_sub(last.elapsed()),
            };
            let first = match inbox.recv_timeout(wait) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let mut stop = matches!(first, Some(Msg::Stop));
            // the first time at once when somebody writes; then each try writes what it found once more
            let again = log.is_none() && (fails == 0 || matches!(first, Some(Msg::Look)) || last.elapsed() >= pause(fails));
            let r = caught(|| {
                if again {
                    log = self.reopen(ws, &owner);
                }
                self.turn(ws, &mut log, first, inbox, &mut stop);
            });
            if let Err(e) = r {
                // whoever sent one of these hears that the outcome is not known. The log is
                // read again, which finds out
                self.failed(&mut log, Refused::Unknown(e));
                let mut s = self.state();
                s.shown = s.given;
            }
            match log {
                Some(_) => fails = 0,
                None if again => (fails, last) = (fails + 1, Instant::now()),
                None if fails == 0 => last = Instant::now(),
                None => {}
            }
            if stop {
                return;
            }
        }
    }

    /// What came in, in one go.
    fn turn(&self, ws: &Workspace, log: &mut Option<Log>, first: Option<Msg>, inbox: &Receiver<Msg>, stop: &mut bool) {
        let mut writes = Vec::new();
        for m in first.into_iter().chain(inbox.try_iter()) {
            match m {
                Msg::Accept { from, write, rest, gate, reply } => match self.order(from, &write, rest, gate, log.is_some()) {
                    Ok(n) => writes.push((n, write, reply)),
                    Err(no) => _ = reply.send(Err(no)),
                },
                Msg::Note { entry, reply } => {
                    // it speaks of writes answered long ago: those of this turn are not among them
                    let r = append(log, &[entry]);
                    let _ = reply.send(r.map_err(|e| self.failed(log, e)));
                }
                Msg::Sweep => {
                    if let Some(Err(e)) = log.as_mut().map(Log::sweep) {
                        eprintln!("seogo: accept log: {e}");
                    }
                }
                Msg::Look => {}
                Msg::Stop => *stop = true,
            }
        }
        self.put(ws, log, writes);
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
        let mut s = self.state();
        if matches!(e, Refused::Unknown(_)) {
            *log = None;
            s.unsure = true;
        } else if s.unsure && s.log_error.is_some() {
            // it is closed, and why is known already
            return text.clone();
        }
        s.log_error = Some(text.clone());
        text.clone()
    }

    fn reopen(&self, ws: &Workspace, owner: &Arc<txn::Locked>) -> Option<Log> {
        let (mut log, contents) = Log::open_again(&self.mark.log, &ws.root, owner).map_err(|e| self.state().log_error = Some(e)).ok()?;
        let known: HashSet<String> = self.state().queue.values().map(|i| i.write.op.clone()).collect();
        let new: Vec<Accept> = contents.writes.into_iter().filter(|w| w.done.is_none() && !known.contains(&w.write.op)).map(|w| w.write).collect();
        if let Err(Refused::Clean(e) | Refused::Unknown(e)) = log.again(&new) {
            self.state().log_error = Some(e);
            return None;
        }
        fault::run("log_again");
        let mut s = self.state();
        // whoever sent these was told that the outcome is not known: it is now
        for w in new {
            s.given += 1;
            let n = s.given;
            let seq = add(&mut s, n, Arc::new(w), ws);
            let _ = self.index.send(seq);
        }
        (s.log_error, s.unsure, s.reread) = (None, false, s.reread + 1);
        drop(s);
        self.changed.notify_all();
        Some(log)
    }
}

impl Saver {
    /// Save every write accepted until now and wait for it. Ends early when
    /// nothing got to disk for `patience`, or when only a person can help.
    pub fn flush(&self, ws: &Workspace, patience: Duration) -> Value {
        let Ok(r) = in_parts(|further| Ok::<_, std::convert::Infallible>(self.flush_part(ws, patience, None, Some(part()), further)));
        r
    }

    /// Have the writes of these files saved, before all others that wait, and wait for it.
    /// The error says why they still wait at `until`.
    pub(crate) fn save_first(&self, ws: &Workspace, is: impl Fn(&str) -> bool, until: Instant) -> Result<(), String> {
        loop {
            let waiting = ws.waiting();
            let mine: Vec<&str> = waiting.paths().filter(|p| is(p)).collect();
            if mine.is_empty() {
                return Ok(());
            }
            let mut s = self.state();
            let ops: Vec<&String> = waiting.writes().iter().filter(|w| w.files.iter().any(|f| mine.contains(&f.path()))).map(|w| &w.op).collect();
            let of = |op: &str| op.is_empty() || ops.iter().any(|o| *o == op);
            if s.stopping || s.over || Instant::now() >= until {
                let why = s.trouble.iter().filter(|(op, _)| of(op)).map(|(_, t)| t.error.replace(UNLOCK, "").replace(txn::UNBLOCK, "")).next();
                return Err(why.unwrap_or_else(|| "the disk is slow".into()));
            }
            s.asked.extend(mine.iter().map(|p| p.to_string()));
            // what went wrong before may be over: the pause after it can be longer than this waits
            let soon = Instant::now() + SOON;
            s.trouble.iter_mut().filter(|(op, _)| of(op)).for_each(|(_, t)| t.next = t.next.min(soon));
            self.changed.notify_all();
            drop(self.changed.wait_timeout(s, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()));
        }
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
        // while the log has to be read again nobody knows which writes wait: then all that it has
        let mut upto = goes_on.map(|f| f.upto).filter(|n| *n != UNSURE).unwrap_or(s.given);
        let (mut unsure, reread) = (s.unsure, s.reread);
        s.now = s.now.max(upto.min(s.given));
        if goes_on.is_none() {
            // whoever asks may have removed the reason of a failure: it is tried now.
            // What failed before does not count for this one, but still for the others
            s.trouble.values_mut().for_each(|t| (t.tries, t.next) = (0, begun));
            if unsure {
                let _ = self.to.send(Msg::Look);
            }
        }
        self.changed.notify_all();
        // also one that has its place and is just on its way into the log
        // (while the log has to be read again it is not known of those whether they count)
        let on_way = |s: &State, upto: u64| if s.unsure { 0 } else { upto.min(s.given).saturating_sub(s.shown) as usize };
        let left = |s: &State, upto: u64| s.queue.range(..=upto).count() + on_way(s, upto);
        let mut all = left(&s, upto);
        let mut now = all;
        // whether every write that this is about is in the queue or done. Once it is, also for the parts
        // that go on, `upto` stays: what others write later would have no end
        let mut known = goes_on.is_some_and(|f| f.upto != UNSURE) || !unsure && on_way(&s, upto) == 0;
        let mut going = false;
        let before = goes_on.map_or(s.aside, |f| f.aside.min(s.aside));
        // how long something is in the way for this flush, not for one before it
        let lasts = |t: &Trouble| t.since.max(begun).elapsed();
        // what is in the way of all writes, or of one that this is about
        let mine = |s: &State, upto: u64, op: &str| op.is_empty() || s.queue.range(..=upto).any(|(_, i)| i.write.op == op);
        let still = |s: &State, wrote: Instant| {
            // files do not count when saving fails again and again, or this would never end
            let fails = s.trouble.get("").is_some_and(|t| t.failures(begun) >= FAILURES);
            let last = if fails { wrote } else { wrote.max(*lock(&self.synced)) };
            last.max(begun).elapsed() < patience
        };
        while (now > 0 || !known) && !s.stopping && !s.over && still(&s, wrote) && until.is_none_or(|u| Instant::now() < u) {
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
                let mut of = s.trouble.iter().filter(|(op, _)| mine(&s, upto, op)).peekable();
                if of.peek().is_some() && of.all(|(_, t)| lasts(t) > Duration::from_secs(7) && (t.open || t.failures(begun) >= 4)) {
                    break;
                }
            }
            let coming = on_way(&s, upto);
            s = self.changed.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
            if !known {
                if !unsure && (s.unsure || s.reread != reread) {
                    (all, now) = (all.saturating_sub(coming), now.saturating_sub(coming));
                }
                // (it can be over before this looks)
                if s.reread != reread {
                    upto = s.given;
                    s.now = s.now.max(upto);
                    let n = left(&s, upto);
                    (all, now, wrote, known) = (all - now + n, n, Instant::now(), true);
                    self.changed.notify_all();
                }
                unsure = s.unsure;
                known |= !unsure && on_way(&s, upto) == 0;
            }
            let n = left(&s, upto);
            if n < now {
                (now, wrote) = (n, Instant::now());
            }
        }
        going &= now > 0 || !known;
        let failed: Vec<Value> =
            s.trouble.iter().filter(|(op, _)| mine(&s, upto, op)).map(|(op, t)| json!({"op": op, "path": t.path, "error": t.error})).collect();
        let (aside, kept) = (s.aside, s.aside - before);
        let unknown = (!known).then(|| s.log_error.clone().unwrap_or_default());
        drop(s);
        let mut out = json!({"ok": now == 0 && known, "saved": all - now, "left": now});
        if kept > 0 {
            // they are done, but not in the files
            out["saved"] = json!((all - now).saturating_sub(kept));
            out["set_aside"] = json!(kept);
        }
        if going {
            (out["going"], out["upto"], out["wrote_ms"], out["aside"]) =
                (json!(true), json!(if known { upto } else { UNSURE }), json!(wrote.elapsed().as_millis() as u64), json!(aside));
            return out;
        }
        out["conflicts"] = json!(conflicts(&ws.root).len());
        if now > 0 {
            let why = failed.first().map_or("it takes too long".into(), |f| util::value_str(&f["error"]));
            out["failed"] = json!(failed);
            out["error"] = json!(format!("{now} answered write(s) are not in the files yet: {why}. They are safe in {}", util::display_path(&self.mark.log)));
        } else if let Some(why) = unknown {
            let log = util::display_path(&self.mark.log);
            out["error"] = json!(format!("it is not known whether an answered write waits in {log}, which has to be read again after an error: {why}"));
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

    /// Take the mark away when nothing is accepted any more and nothing waits. False: it stays.
    fn unmark(&self, ws: &Workspace) -> Result<bool, String> {
        let held = writer::hold(&ws.root, LOCK_WAIT)?;
        let s = self.state();
        // one that is on its way into the log has a number and is not shown yet
        if s.accepting || !s.queue.is_empty() || s.given != s.shown || s.unsure {
            return Ok(false);
        }
        accept_place::clear_mark(&ws.root, &held).map(|_| true)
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
        } else if long(failing, 60) || s.trouble.values().any(Trouble::often) || s.log_error.is_some() {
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

/// How long to wait before the log is read again after an error; `fails`: how often that failed.
fn pause(fails: u32) -> Duration {
    Duration::from_secs((1 << fails.saturating_sub(1).min(6)).min(60))
}

/// A panic is a bug, but the threads go on after it: nobody else saves what was answered. Its text is
/// on stderr by then, and in no answer: it may have some of what was written in it.
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|_| format!("{BROKEN}. Restart the server when this does not pass"))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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

    /// Whoever waits for a write has it tried again within seconds, however long the pause got; not all
    /// the time while the trouble lasts, and the pause of other writes stays.
    #[test]
    fn a_write_that_is_waited_for_is_tried_every_few_seconds() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("w");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("seogo.toml"), "schema_version = 1\n").unwrap();
        crate::git::git(&root, &["init", "-q"]).unwrap();
        let merge = root.join(".git/MERGE_HEAD");
        std::fs::write(&merge, "0000000000000000000000000000000000000000\n").unwrap();
        let ws = Arc::new(Workspace::open(&root, None).unwrap());
        let long = Duration::from_secs(3600);
        let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: Some(d.path().join("log")) }, true).unwrap();
        for op in ["1", "2"] {
            let files = vec![FileOp::Put { path: format!("{op}.md"), before: None, after: op.into() }];
            s.accept(s.number(), Accept { op: op.into(), at: util::now_rfc3339(), files, ..Default::default() }).unwrap();
        }
        let other = ws.waiting().writes().iter().find(|w| w.op == "2").unwrap().clone();
        s.trouble(&[other], "of its own".into(), false);
        (0..7).for_each(|_| _ = s.trouble(&[], "long ago".into(), true));
        let far = {
            let mut state = s.state();
            state.trouble.values_mut().for_each(|t| t.next += long);
            state.trouble["2"].next
        };
        let first = |secs| s.save_first(&ws, |p| p == "1.md", Instant::now() + Duration::from_secs(secs));
        let e = first(12).unwrap_err();
        assert!(e.contains("a merge is in progress"), "{e}");
        let tries = s.state().trouble[""].tries - 7;
        assert!((1..=3).contains(&tries), "{tries} tries in 12 s");
        assert_eq!(s.state().trouble["2"].next, far);
        std::fs::remove_file(&merge).unwrap();
        first(60).unwrap();
        assert!(root.join("1.md").exists() && !root.join("2.md").exists());
        s.state().trouble.clear();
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
