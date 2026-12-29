//! `seogo update`: another version of the program, and the servers of this PC
//! started again with it, one at a time.
//!
//! The newer of the two versions does the work, from the folder it is kept in
//! ([`get::programs`]): so a version without this command is updated too, and
//! nothing overwrites itself. After the person agreed, a process that is apart from
//! the window goes on ([`apart`]), and the command only shows what it says.
//!
//! `<install folder>/.seogo-update/` has the lock (one update for an install
//! folder, whatever `SEOGO_STATE_DIR` says) and `run.json`: from where to where, and
//! the servers that ran. What is left to do is always seen from the files and
//! the servers themselves, so a run that was cut off goes on when it is called again.
//!
//! `--from <folder>`, `--into <folder>` and the exit codes are what an installer and
//! other versions rely on: they stay as they are.
pub mod apart;
pub mod get;
pub(crate) use get::patiently;
pub mod servers;

use crate::txn::fault;
use crate::{setup, txn, util, writer};
use get::Program;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use servers::{Health, Manager, NotEnded, Other, Server};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Exit codes: done or nothing to do, failed, and only shown.
pub const DONE: i32 = 0;
pub const FAILED: i32 = 1;
pub const SHOWN: i32 = 3;

/// What the person has to know where [`apart::bound`] says so.
const BOUND: &str = "this ends when the window or the program that runs it ends, and a server may then stay off: keep that open until it is done. \
    If it is cut off, call it again";

/// What the person has to know when servers are restarted.
const LONG: &str = "this can take some minutes: give it that long where a program runs it with a time limit";

/// Before the reason: what the person has to know, also with `--yes`.
const NOT_KEPT: &str = "the seogo that is installed now cannot be kept, so there is no going back";

/// How long a check of the plan counts.
const FRESH: i64 = 300;
/// A check reads the whole folder.
const CHECK: Duration = Duration::from_secs(1800);
/// The commands of the oldest version that serves the writes of a newer one.
const OLDEST_SERVER: &str = "0.3.0";

/// How long a write is waited for before a server is ended.
fn write_wait() -> Duration {
    Duration::from_secs(fault::number("SEOGO_TEST_UPDATE_WAIT").unwrap_or(60))
}

/// How long a new server may read its folder before the command stops waiting.
fn read_wait() -> Duration {
    Duration::from_secs(fault::number("SEOGO_TEST_UPDATE_READ").unwrap_or(1800))
}

/// The same for one that does not say that it reads (0.4.0 never says it).
fn word_wait() -> Duration {
    read_wait().min(Duration::from_secs(600))
}

/// How long the last look waits for a server that does not answer.
fn last_wait() -> Duration {
    read_wait().min(Duration::from_secs(60))
}

/// The options of the command.
#[derive(Debug, Clone, Default)]
pub struct Args {
    pub plan: Option<String>,
    pub to: Option<String>,
    pub from: Option<PathBuf>,
    pub into: Option<PathBuf>,
    pub back: bool,
    pub yes: bool,
    /// The process that does the work writes here what it does.
    pub log: Option<PathBuf>,
}

/// Asks the person at the terminal; None: there is none.
pub type Confirm<'a> = Option<&'a dyn Fn(&str) -> Result<bool, String>>;

// ------------------------------------------------------------------ what is written down

struct Place {
    bin: PathBuf,
    dir: PathBuf,
}

/// `run.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Run {
    from: Option<Program>,
    to: Program,
    /// The servers that ran when it began.
    servers: Vec<Server>,
    /// When the program was put into the install folder.
    placed: Option<String>,
    /// Why it went back by itself; `from` is then the version that failed.
    gave_up: Option<String>,
    done: bool,
}

/// `plan.json`: what was shown last, with the checks it needed.
#[derive(Debug, Serialize, Deserialize)]
struct Shown {
    code: String,
    /// What the code was made of.
    #[serde(default)]
    of: Value,
    at: i64,
    to: PathBuf,
    checks: BTreeMap<String, Check>,
}

/// What the version that comes says about a workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Check {
    error: Option<String>,
    millis: u64,
    /// The checks of `seogo doctor` that were not good before.
    before: Vec<String>,
}

impl Place {
    fn of(bin: &Path) -> Result<Place, String> {
        let dir = bin.join(".seogo-update");
        std::fs::create_dir_all(&dir).map_err(|e| format!("the install folder cannot be changed: {}: {e}", util::display_path(&dir)))?;
        Ok(Place { bin: bin.to_path_buf(), dir })
    }

    fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join(name)).ok()?).ok()
    }

    fn write(&self, name: &str, v: &impl Serialize) -> Result<(), String> {
        let p = self.dir.join(name);
        util::replace_file(&p, serde_json::to_string(v).expect("plain JSON").as_bytes())?;
        txn::sync_file(&p)
    }

    fn run(&self) -> Option<Run> {
        self.read("run.json")
    }

    fn write_run(&self, run: &Run) -> Result<(), String> {
        #[cfg(feature = "fault-injection")]
        if fault::after("SEOGO_TEST_UPDATE_RUNS") {
            return Err("run.json: the test lets it be written no more".into());
        }
        self.write("run.json", run)
    }

    /// Write down how far it is. The work is worth more than the note: without
    /// it, the next call looks at everything again.
    fn note(&self, run: &Run, log: &mut Log) {
        if let Err(e) = self.write_run(run) {
            log.say(format!("  How far this is could not be written down: {e}"));
        }
    }

    fn lock(&self, wait: Duration) -> Option<txn::Locked> {
        txn::lock_file(&self.dir.join("lock"), wait).ok()
    }
}

/// The lines a process that works writes: `{"say": text}`, and at last
/// `{"end": exit code, "report": ...}`. `{"there": true}` only says that it runs.
struct Log(std::fs::File);

impl Log {
    fn line(&mut self, v: &Value) {
        let _ = self.0.write_all(format!("{v}\n").as_bytes());
    }
    /// Write from now on that this process is there, also in a step that takes long.
    /// (Each step has a limit of its own.)
    fn beat(&self) {
        let Ok(f) = self.0.try_clone() else { return };
        std::thread::spawn(move || {
            let mut l = Log(f);
            loop {
                std::thread::sleep(BEAT);
                l.line(&json!({"there": true}));
            }
        });
    }
    fn say(&mut self, text: impl AsRef<str>) {
        self.line(&json!({"say": text.as_ref()}));
    }
}

// ------------------------------------------------------------------ the command

/// Whether an update of the program that runs here is at work now.
pub(crate) fn under_way() -> bool {
    let dir = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(".seogo-update")));
    // (a look must not make the folder)
    dir.is_some_and(|d| d.join("lock").exists() && txn::lock_file(&d.join("lock"), Duration::ZERO).is_err())
}

/// `seogo update`
pub fn command(a: &Args, confirm: Confirm) -> Result<i32, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let my_dir = me.parent().ok_or("no folder of this program")?.to_path_buf();
    let kept = Program::load(&my_dir);
    let bin = a.into.clone().or(kept.as_ref().map(|p| p.bin.clone())).unwrap_or_else(|| my_dir.clone());
    let bin = bin.canonicalize().map(|p| PathBuf::from(util::display_path(&p))).map_err(|e| format!("{}: {e}", util::display_path(&bin)))?;
    let place = Place::of(&bin)?;
    if let Some(log) = &a.log {
        return work(&place, a, log);
    }
    if place.lock(Duration::ZERO).is_none() {
        let now: Value = place.read("now.json").unwrap_or_default();
        eprintln!("Another update runs (process {}, since {}). This is what it does:", now["pid"], util::value_str(&now["since"]));
        let log = now["log"].as_str().ok_or("it does not say what it does")?;
        return follow(&place, Path::new(log), None, confirm.is_some());
    }
    if a.into.is_some() || kept.is_some() { plan(&place, a, confirm) } else { hand_over(&place, a) }
}

/// The installed program: get the version that is wanted, and let the newer of
/// both go on.
fn hand_over(place: &Place, a: &Args) -> Result<i32, String> {
    let mine = util::version();
    let run = place.run();
    let shown = a.plan.as_ref().and_then(|c| place.read::<Shown>("plan.json").filter(|s| s.code == *c));
    let to = if let Some(p) = shown.and_then(|s| Program::load(&s.to)) {
        p
    } else if a.back {
        way_back(run.as_ref())?
    } else if let Some(d) = &a.from {
        get::unpack(d, &place.bin, None)?
    } else if let Some(r) = run.as_ref().filter(|r| !r.done && a.to.is_none()) {
        eprintln!("An update to seogo {} was cut off; this goes on with it.", r.to.version);
        again(&r.to)?
    } else {
        let want = match &a.to {
            Some(v) => Some(get::tag(v)?),
            None => get::newest()?,
        };
        // never to an older one that nobody asked for
        if let Some(newest) = want.as_deref().and_then(|t| t.strip_prefix('v')).filter(|v| a.to.is_none() && setup::version_at_least(mine, v)) {
            eprintln!("seogo {mine} is here, and the newest release is {newest}.");
            get::keep(&place.bin, &place.bin)?
        } else {
            let tmp = get::Work::new()?;
            eprintln!("Downloading seogo {}", want.as_deref().unwrap_or("(the newest)"));
            let said = get::fetch(want.as_deref(), &tmp.0)?;
            eprintln!("  checksum ok; who built it: {said}");
            let p = get::unpack(&tmp.0, &place.bin, Some(said))?;
            if let Some(v) = want.as_deref().and_then(|t| t.strip_prefix('v')).filter(|v| *v != p.version) {
                return Err(format!("this is seogo {} and not {v}, so nothing was installed", p.version));
            }
            p
        }
    };
    let newer = if setup::version_at_least(&to.version, mine) { to.clone() } else { get::keep(&place.bin, &place.bin)? };
    go_on_with(&newer, place, &to, a)
}

/// Let another version do it, with the terminal of this one.
fn go_on_with(newer: &Program, place: &Place, to: &Program, a: &Args) -> Result<i32, String> {
    if !servers::can_update(&newer.version) {
        return Err(format!("seogo {} cannot update by itself; use the installer of the README", newer.version));
    }
    let mut c = Command::new(newer.exe());
    c.arg("update").arg("--into").arg(&place.bin).arg("--from").arg(&to.dir);
    if let Some(code) = &a.plan {
        c.args(["--plan", code]);
    }
    if a.yes {
        c.arg("--yes");
    }
    // it gets this output and no second handle of it: that one would go on to what
    // it starts, and who reads the output would wait for the servers to end
    crate::child::keep_own_output();
    let s = c.status().map_err(|e| format!("{}: {e}", util::display_path(&newer.exe())))?;
    Ok(s.code().unwrap_or(FAILED))
}

fn again(p: &Program) -> Result<Program, String> {
    Program::load(&p.dir).ok_or(format!("seogo {} is not in {} any more; run `seogo update` or the installer for it", p.version, util::display_path(&p.dir)))
}

/// The version `--back` goes to.
fn way_back(run: Option<&Run>) -> Result<Program, String> {
    let r = run.ok_or("there is no earlier version to go back to: `seogo update` has not changed the program here")?;
    if let Some(why) = &r.gave_up {
        return Err(format!("the last update has gone back to seogo {} already: {why}", r.to.version));
    }
    again(r.from.as_ref().ok_or("the version before the last update was not kept, because it did not run")?)
}

// ------------------------------------------------------------------ the plan

/// A server and what is to be done with it.
struct Item {
    server: Server,
    /// It ran when the update began and is not on the version yet.
    restart: bool,
    /// It runs with the version already.
    there: bool,
    check: Option<Check>,
}

struct Plan {
    code: String,
    /// What the code is made of.
    of: Value,
    /// What was there before; None: it does not run or is the same.
    had: Option<Program>,
    to: Program,
    /// The program that does the work.
    worker: Program,
    placed: Option<String>,
    items: Vec<Item>,
    others: Vec<Other>,
    /// Servers of the run that goes on, and those that run now.
    ran: Vec<Server>,
    /// Why nothing can be done.
    problems: Vec<String>,
    notes: Vec<String>,
}

fn key(s: &Server) -> String {
    format!("{}/{}", s.at, s.name)
}

/// `at`: when the program was put into place, for two builds with the same number.
fn on_it(h: &Health, to: &Program, had: Option<&Program>, at: Option<&str>) -> bool {
    let same_number = had.is_some_and(|p| p.version == to.version);
    (h.answers() || h.reading()) && h.version() == to.version && (!same_number || at.is_some_and(|t| h.started() >= t))
}

/// Whether seogo may go back to `p` once the other version has started a server.
fn reads_later_state(p: &Program) -> bool {
    setup::version_at_least(&p.version, setup::OLDEST_SEOGO)
}

/// Do something that may take long, and after a while say what it is, and again every now and then: who
/// waits for a plan has to know that it goes on. On stderr, for the plan of an agent is on stdout.
fn said<T>(what: &str, f: impl FnOnce() -> T) -> T {
    use std::io::Write as _;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let first = Duration::from_millis(fault::number("SEOGO_TEST_UPDATE_SAID").unwrap_or(5000));
    std::thread::scope(|t| {
        let (over, waits) = channel::<()>();
        t.spawn(move || {
            let begun = Instant::now();
            let mut next = first;
            while waits.recv_timeout(next) == Err(RecvTimeoutError::Timeout) {
                let _ = writeln!(std::io::stderr(), "  still {what} ({} s)", begun.elapsed().as_secs());
                next = Duration::from_secs(15);
            }
        });
        let out = f();
        drop(over);
        out
    })
}

/// Look at everything and decide. Changes nothing (but keeps the two versions).
/// `known`: checks that were made a moment ago.
fn prepare(place: &Place, m: &Manager, to: Program, known: &mut dyn FnMut(&str) -> Option<BTreeMap<String, Check>>) -> Result<Plan, String> {
    let run = place.run().filter(|r| !r.done);
    let mut notes = Vec::new();
    let had = match &run {
        Some(r) if r.to.files == to.files => r.from.clone(),
        Some(r) if r.from.as_ref().is_some_and(|p| p.files == to.files) => Some(r.to.clone()),
        _ => match get::installed(&place.bin)? {
            Some(kept) => kept.map_err(|e| notes.push(format!("{NOT_KEPT}: {e}"))).ok(),
            None => None,
        },
    };
    let had = had.filter(|p| p.files != to.files);
    if let Some(p) = had.as_ref().filter(|p| !setup::version_at_least(&p.version, OLDEST_SERVER)) {
        return Err(format!("seogo {} is too old for this: https://github.com/cellaxon/seogo/blob/main/docs/upgrade-0.2.md says how to upgrade it", p.version));
    }
    if !reads_later_state(&to) {
        return Err(format!(
            "seogo update does not go to a version before {}: https://github.com/cellaxon/seogo/blob/main/docs/release-checklist.md#3-go-back says how",
            setup::OLDEST_SEOGO
        ));
    }
    let newer = had.iter().rfind(|p| !setup::version_at_least(&to.version, &p.version)).unwrap_or(&to).clone();
    let worker = if newer.version == util::version() {
        newer
    } else {
        let mine = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).ok_or("no folder of this program")?;
        get::keep(&mine, &place.bin)?
    };
    let seen = said("looking which servers of seogo there are on this computer", || m.look(&place.bin))?;
    if let Some(pid) = seen.inside {
        return Err(format!("this runs inside a seogo server (process {pid}, e.g. from its [hooks]) and would end with it; run it in a terminal"));
    }
    let placed = run.as_ref().filter(|r| r.to.files == to.files).and_then(|r| r.placed.clone());
    let mut ran: Vec<Server> = run.as_ref().map(|r| r.servers.clone()).unwrap_or_default();
    // (one that was removed meanwhile, or that somebody turned off, is not started again)
    ran.retain(|s| seen.servers.iter().any(|n| key(n) == key(s) && !n.disabled));
    for s in seen.servers.iter().filter(|s| s.disabled && m.restarts()) {
        let what = if s.running { "it runs on with the version it has, because it could not be started again" } else { "it is not started" };
        notes.push(format!("the task of {} is turned off: {what}", s.title()));
    }
    for s in seen.servers.iter().filter(|s| !s.running && ran.iter().any(|r| key(r) == key(s))) {
        notes.push(format!("the server of {} is off since the update was cut off. This starts it, or: {}", s.title(), m.by_hand(s)));
    }
    ran.extend(seen.servers.iter().filter(|s| s.running && !s.disabled && !ran.iter().any(|r| key(r) == key(s))).cloned().collect::<Vec<_>>());
    let mut problems = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for server in seen.servers {
        let there = m.restarts() && on_it(&server.health(&worker.exe()), &to, had.as_ref(), placed.as_deref());
        let restart = m.restarts() && !there && ran.iter().any(|r| key(r) == key(&server));
        if restart && let Some(why) = &server.others {
            problems.push(format!("the server of {} cannot be stopped: {why}", server.title()));
        }
        items.push(Item { server, restart, there, check: None });
    }
    let restarts: Vec<Value> = items.iter().filter(|i| i.restart).map(|i| json!([key(&i.server), i.server.workspace, i.server.config])).collect();
    let of = json!([to.version, to.files, had.as_ref().map(|p| &p.files), util::display_path(&place.bin), restarts]);
    let code = txn::sha256(of.to_string().as_bytes())[..10].to_string();

    let known = known(&code).unwrap_or_default();
    let all = items.iter().filter(|i| !i.there).count();
    for (n, i) in items.iter_mut().filter(|i| !i.there).enumerate() {
        if !i.restart && !Path::new(&i.server.workspace).is_dir() {
            notes.push(format!("the folder of {} is not there: {}", i.server.name, i.server.workspace));
            continue;
        }
        let c = known.get(&key(&i.server)).cloned().unwrap_or_else(|| {
            let what = format!("reading {} with seogo {}, folder {} of {all}", i.server.title(), to.version, n + 1);
            said(&what, || look_into(&i.server, &to, &worker))
        });
        if let Some(e) = &c.error {
            if i.restart {
                let too = had.as_ref().is_some_and(|p| check(&i.server, p).is_err());
                let who = if too { "neither version reads it" } else { "that version cannot serve it" };
                problems.push(format!("{} has errors with seogo {} ({who}): {e}", i.server.title(), to.version));
            } else {
                notes.push(format!("{}, whose server does not run, has errors with seogo {}: {e}", i.server.title(), to.version));
            }
        }
        i.check = Some(c);
    }
    // the quick ones first: what goes wrong shows itself in a small folder
    items.sort_by_key(|i| (i.check.as_ref().map_or(u64::MAX, |c| c.millis), key(&i.server)));
    Ok(Plan { code, of, had, to, worker, placed, items, others: seen.others, ran, problems, notes })
}

/// What is different between two plans ([`Plan::of`]), for a person.
fn differs(before: &Value, now: &Value) -> String {
    let files = |v: &Value| match v.as_object() {
        Some(m) if !m.is_empty() => {
            m.iter().map(|(n, sha)| format!("{n} {}", sha.as_str().and_then(|s| s.get(..8)).unwrap_or("?"))).collect::<Vec<_>>().join(", ")
        }
        _ => "none that is another".into(),
    };
    let servers = |v: &Value| {
        let all: Vec<String> = v.as_array().into_iter().flatten().map(|s| util::value_str(&s[1])).collect();
        if all.is_empty() { "none".into() } else { all.join(", ") }
    };
    let mut out = Vec::new();
    if before[0] != now[0] || before[1] != now[1] {
        out.push(format!(
            "the new version was {} ({}) and is {} ({})",
            util::value_str(&before[0]),
            files(&before[1]),
            util::value_str(&now[0]),
            files(&now[1])
        ));
    }
    if before[2] != now[2] {
        out.push(format!("the installed files were: {}; now: {}", files(&before[2]), files(&now[2])));
    }
    if before[3] != now[3] {
        out.push(format!("the install folder was {} and is {}", util::value_str(&before[3]), util::value_str(&now[3])));
    }
    if before[4] != now[4] {
        let (b, n) = (servers(&before[4]), servers(&now[4]));
        let more = if b == n { " (with another task or config)" } else { "" };
        out.push(format!("the servers to restart were: {b}; now: {n}{more}"));
    }
    out.join(". ")
}

/// `seogo check` of one version for a workspace. An error says what is wrong, and
/// was there twice: a server that writes just now has its journal open for a moment.
fn check(s: &Server, p: &Program) -> Result<(), String> {
    check_once(s, p).or_else(|_| {
        std::thread::sleep(Duration::from_secs(1));
        check_once(s, p)
    })
}

fn check_once(s: &Server, p: &Program) -> Result<(), String> {
    let (code, out, err) = s.seogo(&p.exe(), &["check"], CHECK)?;
    if code == 0 {
        return Ok(());
    }
    let v: Value = serde_json::from_str(&out).unwrap_or_default();
    let first: Vec<String> = v["errors"].as_array().into_iter().flatten().take(3).map(util::value_str).collect();
    Err(if first.is_empty() { err } else { first.join("; ") })
}

/// The checks of `seogo doctor` that are not good, with what they say.
fn doctor(s: &Server, worker: &Program) -> BTreeMap<String, (String, String)> {
    let v: Value = s.seogo(&worker.exe(), &["doctor"], CHECK).ok().and_then(|(_, out, _)| serde_json::from_str(&out).ok()).unwrap_or_default();
    let bad = v["items"].as_array().into_iter().flatten().filter(|i| i["status"] == "error" || i["status"] == "warn");
    bad.map(|i| (util::value_str(&i["check"]), (util::value_str(&i["status"]), util::value_str(&i["detail"])))).collect()
}

fn look_into(s: &Server, to: &Program, worker: &Program) -> Check {
    let begun = Instant::now();
    let mut error = check(s, to).err();
    let millis = u64::try_from(begun.elapsed().as_millis()).unwrap_or(u64::MAX);
    let unfinished = |d: &BTreeMap<String, (String, String)>| d.get("writes").is_some_and(|(status, _)| status == "error");
    let mut before = doctor(s, worker);
    if unfinished(&before) {
        std::thread::sleep(Duration::from_secs(1));
        before = doctor(s, worker);
    }
    // a write that a person has to finish: no version may begin over it
    if unfinished(&before)
        && let Some((_, why)) = before.get("writes")
    {
        error.get_or_insert_with(|| why.clone());
    }
    Check { error, millis, before: before.into_keys().collect() }
}

impl Plan {
    fn restarts(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.restart)
    }

    /// Who built the program that comes, as far as it was checked.
    fn origin(&self) -> &str {
        self.to.origin.as_deref().unwrap_or("not known: it was on this computer already")
    }

    fn json(&self, place: &Place) -> Value {
        let servers: Vec<Value> = self
            .items
            .iter()
            .map(|i| json!({"name": i.server.name, "workspace": i.server.workspace, "running": i.server.running, "restart": i.restart, "check_ms": i.check.as_ref().map(|c| c.millis)}))
            .collect();
        json!({
            "ok": self.problems.is_empty(), "applied": false,
            "from": self.had.as_ref().map(|p| &p.version), "to": self.to.version, "into": util::display_path(&place.bin), "origin": self.origin(),
            "servers": servers, "left_alone": self.others, "notes": self.notes, "problems": self.problems,
            "goes_back": self.had.as_ref().is_some_and(reads_later_state),
        })
    }

    fn text(&self, place: &Place, m: &Manager) -> String {
        let mut t = match &self.had {
            Some(p) => format!("seogo {} -> {}\n", p.version, self.to.version),
            None => format!("seogo {}\n", self.to.version),
        };
        let mut line = |s: String| t.push_str(&format!("{s}\n"));
        let kept = self.had.as_ref().map(|p| format!(" ({} is kept)", p.version)).unwrap_or_default();
        line(format!("  program         {}{}", util::display_path(&place.bin), if self.to.is_in(&place.bin) { " (is there already)".into() } else { kept }));
        line(format!("  who built it    {}", self.origin()));
        if m.restarts() && self.restarts().count() > 0 {
            line("  servers to restart, one at a time".into());
            for (n, i) in self.restarts().enumerate() {
                let how = match &i.check {
                    Some(c) if c.error.is_none() => format!("checked with {}, reads in about {} s", self.to.version, c.millis.div_ceil(1000)),
                    _ => "has a problem, see below".into(),
                };
                line(format!("    {}. {:<14} {how}", n + 1, i.server.title()));
            }
        } else if m.restarts() {
            line("  servers         none to restart".into());
        } else {
            line("  servers         seogo does not restart them on macOS; it says the commands afterwards".into());
        }
        for i in self.items.iter().filter(|i| !i.server.running && !i.restart && !i.there) {
            line(format!("  not running     {}: it is not started", i.server.title()));
        }
        others_text(&self.others).into_iter().for_each(&mut line);
        line("  folders without a server on this computer are not in this list".into());
        if self.restarts().count() > 0 {
            line(match &self.had {
                Some(p) if reads_later_state(p) => {
                    format!("  going back      by itself when a server does not start, and later with `seogo update --back` (to {})", p.version)
                }
                Some(p) => format!("  going back      NOT possible once a server has started: {} cannot read what {} leaves", p.version, self.to.version),
                None => "  going back      not possible: there is no other version here".into(),
            });
        }
        self.notes.iter().for_each(|n| line(format!("  note            {n}")));
        self.problems.iter().for_each(|p| line(format!("  PROBLEM         {p}")));
        t
    }
}

fn others_text(all: &[Other]) -> Vec<String> {
    let mut out = Vec::new();
    for o in all.iter().filter(|o| o.kind == "http" && o.elsewhere.is_none()) {
        let folder = o.workspace.as_deref().unwrap_or("folder not known");
        out.push(format!("  left alone      a server started by hand (process {}, {folder}): end it in its window with Ctrl+C and start it again", o.pid));
    }
    let stdio = all.iter().filter(|o| o.kind == "stdio" && o.elsewhere.is_none()).count();
    if stdio > 0 {
        out.push(format!("  left alone      {stdio} stdio server(s): reconnect in the programs that use them"));
    }
    for o in all.iter().filter(|o| o.kind == "http" && o.elsewhere.is_some()) {
        out.push(format!("  left alone      a server of another seogo, {} (process {})", o.elsewhere.as_deref().unwrap_or_default(), o.pid));
    }
    out
}

/// `args` as a command to paste.
fn paste(exe: &Path, args: &str) -> String {
    format!("{}\"{}\" {args}", if cfg!(windows) { "& " } else { "" }, util::display_path(exe))
}

/// Show the plan, and after a yes have it carried out.
fn plan(place: &Place, a: &Args, confirm: Confirm) -> Result<i32, String> {
    let run = place.run();
    let to = if a.back {
        way_back(run.as_ref())?
    } else if let Some(d) = &a.from {
        get::unpack(d, &place.bin, None)?
    } else if a.to.is_some() {
        return Err("`--to` is for the installed seogo".into());
    } else {
        let r = run.as_ref().ok_or("no update was cut off here. `seogo update` looks for a new version")?;
        if r.done {
            let back = r.gave_up.as_ref().map(|why| format!(": it went back to seogo {}, because {why}", r.to.version)).unwrap_or_default();
            let note = format!("the last update has ended already{back}. Nothing to do");
            if confirm.is_some() {
                println!("{note}.");
            } else {
                println!("{}", pretty(&json!({"ok": true, "applied": false, "to": r.to.version, "note": note})));
            }
            return Ok(DONE);
        }
        again(&r.to)?
    };
    // the newer version knows what both need
    let installed = get::installed(&place.bin)?.and_then(Result::ok);
    let newer = installed.iter().chain([&to]).rfind(|p| servers::can_update(&p.version) && !setup::version_at_least(util::version(), &p.version));
    if let Some(p) = newer {
        return go_on_with(p, place, &to, a);
    }
    if let Some(r) = run.as_ref().filter(|r| !r.done) {
        let from = r.from.as_ref().map_or("?", |p| p.version.as_str());
        eprintln!("The update from seogo {from} to {} was cut off. This is what is left:", r.to.version);
    } else if confirm.is_some() {
        eprintln!("Looking at the servers and folders of this computer");
    }
    let m = Manager::here();
    let last = place.read::<Shown>("plan.json");
    let mut p = prepare(place, &m, to, &mut |code| {
        last.as_ref().filter(|s| s.code == code && util::now_secs() - s.at < FRESH && a.plan.is_some()).map(|s| s.checks.clone())
    })?;
    if p.problems.is_empty() && p.to.is_in(&place.bin) && p.restarts().count() == 0 {
        if let Some(mut r) = run.filter(|r| !r.done) {
            r.done = true;
            place.write("run.json", &r)?;
        }
        if confirm.is_some() {
            println!("seogo {} is installed, and the servers have it. Nothing to do.", p.to.version);
            others_text(&p.others).iter().for_each(|l| println!("{l}"));
            p.notes.iter().for_each(|n| println!("  note            {n}"));
        } else {
            println!(
                "{}",
                pretty(&json!({"ok": true, "applied": false, "to": p.to.version, "left_alone": p.others, "notes": p.notes, "note": "nothing to do"}))
            );
        }
        return Ok(DONE);
    }
    let bound = apart::bound();
    if bound {
        p.notes.push(BOUND.into());
    }
    if p.restarts().count() > 0 {
        p.notes.push(LONG.into());
    }
    let checks = p.items.iter().filter_map(|i| Some((key(&i.server), i.check.clone()?))).collect();
    place.write("plan.json", &Shown { code: p.code.clone(), of: p.of.clone(), at: util::now_secs(), to: p.to.dir.clone(), checks })?;
    let wrong = a.plan.as_ref().is_some_and(|c| *c != p.code);
    if !p.problems.is_empty() || wrong || (a.plan.is_none() && !a.yes) {
        let mut v = p.json(place);
        if !p.problems.is_empty() {
            v["error"] = json!("nothing was changed: see `problems`");
        } else {
            v["plan"] = json!(p.code);
            let args = format!("update --from \"{}\" --into \"{}\" --plan {}", util::display_path(&p.to.dir), util::display_path(&place.bin), p.code);
            v["next"] = json!(format!("show this to the person who owns this computer. After a yes: {}", paste(&p.worker.exe(), &args)));
        }
        if wrong {
            v["ok"] = json!(false);
            let what = last.as_ref().filter(|s| Some(&s.code) == a.plan.as_ref() && s.of.is_array()).map(|s| differs(&s.of, &p.of));
            let what = what.map_or("something changed since, or the code is wrong".into(), |w| format!("something changed since: {w}"));
            v["error"] = json!(format!("this is not the plan of that code: {what}. Nothing has run; show the new plan"));
        }
        match confirm {
            Some(ask) => {
                print!("{}", p.text(place, &m));
                if let Some(e) = v["error"].as_str() {
                    println!("{e}");
                    return Ok(FAILED);
                }
                let stop = if p.restarts().count() > 0 { "Each server does not answer for about that long. " } else { "" };
                if !ask(&format!("{stop}Go on?"))? {
                    println!("Nothing was changed.");
                    return Ok(SHOWN);
                }
            }
            None => {
                println!("{}", pretty(&v));
                return Ok(if v["error"].is_null() { SHOWN } else { FAILED });
            }
        }
    }
    if a.yes {
        // nobody saw the plan
        eprintln!("Who built seogo {}: {}", p.to.version, p.origin());
        p.notes.iter().filter(|n| n.starts_with(NOT_KEPT)).for_each(|n| eprintln!("Note: {n}"));
    }
    p.notes.iter().filter(|n| *n == BOUND || *n == LONG).for_each(|n| eprintln!("Note: {n}"));
    let again = paste(&p.worker.exe(), "update");
    if bound {
        eprintln!("If this is cut off, it goes on with: {again}");
    } else {
        eprintln!("If this is cut off, the work goes on without it. This shows it, or goes on with it: {again}");
    }
    let log = place.dir.join(format!("log-{}.jsonl", util::random_hex()));
    std::fs::write(&log, "").map_err(|e| format!("{}: {e}", util::display_path(&log)))?;
    let mut c = Command::new(p.worker.exe());
    c.arg("update").arg("--into").arg(&place.bin).arg("--from").arg(&p.to.dir).args(["--plan", &p.code]).arg("--log").arg(&log).arg(apart::BETWEEN);
    let s = apart::spawn(c).and_then(|mut b| apart::wait(&mut b)).map_err(|e| format!("{}: {e}", util::display_path(&p.worker.exe())))?;
    let Some(s) = s else {
        return Err(format!(
            "{} did not start the work in time, and it is not known whether it began. This shows it, or goes on with it: {again}",
            util::display_path(&p.worker.exe())
        ));
    };
    if s.code() == Some(apart::UNSEEN) {
        return Err(format!(
            "the update has begun and goes on, but how far it is cannot be shown: {} could not be written (is the disk full?). This shows it, or goes on with it: {again}",
            util::display_path(&log)
        ));
    }
    if !s.success() {
        return Err(format!("{} could not be started for the work, so nothing was changed", util::display_path(&p.worker.exe())));
    }
    follow(place, &log, Some(&p.worker), confirm.is_some())
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// How often the process that works writes that it is there ([`Log::beat`]).
const BEAT: Duration = Duration::from_secs(5);

/// So long it may write nothing: then it hangs, or something holds it.
fn silence() -> Duration {
    Duration::from_secs(fault::number("SEOGO_TEST_UPDATE_SILENCE").unwrap_or(120))
}

/// Between two looks at what it wrote.
const LOOK: Duration = Duration::from_millis(150);

/// Show what the process that works writes, until it ends or writes nothing for
/// [`silence`]. `begins`: it was just started and may not have the lock yet; its
/// number is in the log.
fn follow(place: &Place, log: &Path, begins: Option<&Program>, person: bool) -> Result<i32, String> {
    let mut shown = 0;
    // looks without a new line, not the time: a PC that slept did not wait
    let mut without = 0;
    let (mut pid, mut has_lock) = (None, begins.is_none());
    loop {
        // first whether it ended, then what it wrote: nothing is missed
        let ended = if has_lock { place.lock(Duration::ZERO).is_some() } else { pid.is_some_and(|p| !servers::alive(p)) };
        let text = std::fs::read(log).unwrap_or_default();
        without += 1;
        while let Some(n) = text[shown..].iter().position(|b| *b == b'\n') {
            let v: Value = serde_json::from_slice(&text[shown..shown + n]).unwrap_or_default();
            shown += n + 1;
            without = 0;
            pid = pid.or(v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()));
            has_lock |= v["begun"] == true;
            if let Some(s) = v["say"].as_str() {
                eprintln!("{s}");
            }
            if let Some(code) = v["end"].as_i64() {
                if person {
                    print!("{}", report_text(&v["report"]))
                } else {
                    println!("{}", pretty(&v["report"]))
                }
                return Ok(i32::try_from(code).unwrap_or(FAILED));
            }
        }
        let silent = LOOK * without >= silence();
        if ended || silent {
            let how =
                begins.map(Program::exe).or_else(|| place.run().map(|r| r.to.exe())).map(|e| paste(&e, "update")).unwrap_or_else(|| "seogo update".into());
            if !ended {
                let pid = pid.map(u64::from).or_else(|| place.read::<Value>("now.json")?["pid"].as_u64());
                let (who, end) = match pid {
                    Some(p) if cfg!(windows) => (format!("process {p}"), format!("End it (taskkill /F /PID {p}), and")),
                    Some(p) => (format!("process {p}"), format!("End it (kill -9 {p}), and")),
                    None => ("its process".into(), "End it, and".into()),
                };
                return Err(format!(
                    "the update hangs: {who} has written nothing for {} s and has not ended, and a server may be off until it goes on. {end} go on with: {how}",
                    silence().as_secs()
                ));
            }
            return Err(format!("the update stopped before its end, and a server may be off until it goes on. That is done with: {how}"));
        }
        std::thread::sleep(LOOK);
    }
}

// ------------------------------------------------------------------ the work

/// The process that does it: `--plan` has the code the person agreed to.
fn work(place: &Place, a: &Args, log: &Path) -> Result<i32, String> {
    let file = std::fs::OpenOptions::new().append(true).open(log).map_err(|e| format!("{}: {e}", util::display_path(log)))?;
    let mut log_ = Log(file);
    writer::set_role("seogo update");
    // until the last line is written: who follows takes a free lock for the end
    let lock = place.lock(Duration::from_secs(5));
    let r = (|| {
        lock.as_ref().ok_or("another update has just begun; run `seogo update` to see what it does")?;
        for e in std::fs::read_dir(&place.dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("log-") && e.file_name() != log.file_name().unwrap_or_default() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        place.write("now.json", &json!({"pid": std::process::id(), "since": util::now_rfc3339(), "log": log.to_string_lossy()}))?;
        log_.line(&json!({"begun": true}));
        #[cfg(feature = "fault-injection")]
        while fault::number("SEOGO_TEST_UPDATE_HANGS").is_some() {
            std::thread::sleep(BEAT);
        }
        log_.beat();
        let to = get::unpack(a.from.as_deref().ok_or("--from is missing")?, &place.bin, None)?;
        let m = Manager::here();
        let shown = place.read::<Shown>("plan.json");
        let p = prepare(place, &m, to, &mut |code| shown.as_ref().filter(|s| s.code == code && util::now_secs() - s.at < FRESH).map(|s| s.checks.clone()))?;
        if a.plan.as_deref() != Some(p.code.as_str()) {
            let what = shown.filter(|s| Some(&s.code) == a.plan.as_ref() && s.of.is_array()).map(|s| format!(" ({})", differs(&s.of, &p.of)));
            return Err(format!("the servers or the programs changed meanwhile, so nothing was done{}; run it again", what.unwrap_or_default()));
        }
        if !p.problems.is_empty() {
            return Err(p.problems.join("; "));
        }
        carry_out(place, &m, &p, &mut log_)
    })();
    let (code, report) = match r {
        Ok((code, report)) => (code, report),
        Err(e) => (FAILED, json!({"ok": false, "error": e})),
    };
    log_.line(&json!({"end": code, "report": report}));
    Ok(code)
}

/// Why a server is not on the version it is to have.
enum Trouble {
    /// Nothing was done to it.
    Kept(String),
    /// It was told to end, and it is not known that it did.
    Unsure(String),
    /// It was started and does not work.
    Down(String),
    /// It still reads.
    Slow(String),
}

struct Job<'a> {
    m: &'a Manager,
    to: &'a Program,
    had: Option<&'a Program>,
    worker: &'a Program,
    placed: String,
    told: &'a Told,
}

/// The servers that were told to end and are not known to have ended, and when.
type Told = RefCell<BTreeMap<String, String>>;

/// Do it, and whatever way that ends, no server that ran is left off without a
/// word: one that does not answer is started, and what is said is what was seen.
fn carry_out(place: &Place, m: &Manager, p: &Plan, log: &mut Log) -> Result<(i32, Value), String> {
    let told = Told::default();
    let (code, mut v) = steps(place, m, p, &told, log).unwrap_or_else(|e| (FAILED, json!({"ok": false, "error": e})));
    // (then every server has answered already)
    if code == DONE || v["went_back"] == true {
        return Ok((code, v));
    }
    let off: Vec<String> = p.restarts().filter_map(|i| last_look(m, p, &i.server, &told.borrow(), log)).collect();
    if !off.is_empty() {
        v["may_be_off"] = json!(off);
    }
    Ok((code, v))
}

/// Between two starts of the last look.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// See that a server answers, and start it when it does not run. Some: it may be
/// off, why, and the command that starts it.
fn last_look(m: &Manager, p: &Plan, s: &Server, told: &BTreeMap<String, String>, log: &mut Log) -> Option<String> {
    // one that may still end is well only when it was started after that
    let since = told.get(&key(s)).map_or("", String::as_str);
    let begun = Instant::now();
    let (mut started, mut why) = (None::<String>, None);
    let mut next = begun;
    let why = loop {
        let h = s.health(&p.worker.exe());
        if h.answers() && h.started() >= since {
            return None;
        }
        // what is in the way may go away, e.g. the port of the one before
        if let Some(e) = started.as_deref().and_then(|t| h.failure(t)) {
            why = Some(format!("it started and ended: {e}"));
            started = None;
        }
        if started.is_none() && Instant::now() >= next && !h.answers() && !h.reading() && !matches!(m.running(s), Ok(true)) {
            log.say(format!("{}: does not answer, starting it", s.title()));
            let now = util::now_rfc3339();
            match m.start(s) {
                Ok(()) => started = Some(now),
                Err(e) => why = Some(e),
            }
            next = Instant::now() + LOOK_AGAIN;
        }
        if begun.elapsed() > last_wait() {
            break match why.filter(|_| started.is_none()) {
                Some(e) => e,
                None if h.answers() => "it was told to end and still answers, so it may end later".into(),
                None if h.reading() => "it still reads the folder and answers when that is done".into(),
                None => "it does not answer".into(),
            };
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    let t = format!("the server of {} may be off: {why}. Look with `seogo status`; this starts it: {}", s.title(), m.by_hand(s));
    log.say(format!("  {t}"));
    Some(t)
}

fn steps(place: &Place, m: &Manager, p: &Plan, told: &Told, log: &mut Log) -> Result<(i32, Value), String> {
    let mut run = Run { from: p.had.clone(), to: p.to.clone(), servers: p.ran.clone(), placed: p.placed.clone(), gave_up: None, done: false };
    // it goes on with going back
    run.gave_up = place.run().filter(|r| !r.done && r.to.files == run.to.files).and_then(|r| r.gave_up);
    place.write_run(&run)?;
    fault::run("update:begun");
    if !p.to.is_in(&place.bin) || run.placed.is_none() {
        put(place, &mut run, log).inspect_err(|e| {
            // nothing else was done yet, unless this goes on with an earlier run
            if p.placed.is_none() && run.from.as_ref().is_some_and(|old| old.is_in(&place.bin)) {
                run.done = true;
                run.gave_up = Some(e.clone());
                std::mem::swap(run.from.get_or_insert(p.to.clone()), &mut run.to);
                place.note(&run, log);
            }
        })?;
    }
    fault::run("update:placed");
    let mut left: Vec<String> = Vec::new();
    let mut good: Vec<(&Item, Health)> = Vec::new();
    for i in p.restarts() {
        let job = Job { m, to: &p.to, had: p.had.as_ref(), worker: &p.worker, placed: run.placed.clone().unwrap_or_default(), told };
        let title = i.server.title();
        match job.switch(i, true, log) {
            Ok(h) => good.push((i, h)),
            Err(Trouble::Kept(e)) => {
                let runs = i.server.health(&p.worker.exe()).answers();
                left.push(format!("the server of {title} {}: {e}", if runs { "still runs with the version it had" } else { "was left as it is" }));
                break;
            }
            Err(Trouble::Unsure(e)) => {
                left.push(format!("{title}: {e}"));
                break;
            }
            Err(Trouble::Slow(e)) => {
                left.push(format!("{title}: {e}"));
                break;
            }
            Err(Trouble::Down(e)) => {
                log.say(format!("  {title}: {e}"));
                if let Err(NotEnded::Untouched(e) | NotEnded::Told(e)) = job.stop(&i.server, log) {
                    log.say(format!("  {e}"));
                }
                if run.gave_up.is_some() {
                    left.push(format!("the server of {title} does not start with seogo {} either: {e}", p.to.version));
                    continue;
                }
                let old = p.had.as_ref().filter(|p| reads_later_state(p));
                match old.map(|o| (o, check(&i.server, o))) {
                    Some((_, Ok(()))) => return go_back(place, m, p, run, &format!("{title}: {e}"), told, log),
                    Some((o, Err(why))) => {
                        left.push(format!(
                            "the server of {title} does not start with seogo {} ({e}) and would not with {} either ({why}). Correct the folder",
                            p.to.version, o.version
                        ));
                    }
                    None => left.push(format!(
                        "the server of {title} does not start: {e}. There is no going back to {}",
                        p.had.as_ref().map_or("another version", |p| p.version.as_str())
                    )),
                }
            }
        }
    }
    finish(place, m, p, run, good, left, log)
}

/// Put the program into place and write down when. An error says which program is
/// there now, as it was seen.
fn put(place: &Place, run: &mut Run, log: &mut Log) -> Result<(), String> {
    log.say(format!("The program: seogo {}", run.to.version));
    let e = match get::place(&run.to, &place.bin) {
        Ok(()) => {
            run.placed = Some(util::now_rfc3339());
            // (on the way back the servers wait for this program)
            match place.write_run(run) {
                Err(e) if run.gave_up.is_none() => e,
                Err(e) => {
                    log.say(format!("  How far this is could not be written down: {e}"));
                    return Ok(());
                }
                Ok(()) => return Ok(()),
            }
        }
        Err(e) => e,
    };
    run.placed = None;
    // one of the two files may be the new one already
    let back = run.from.as_ref().map(|old| get::place(old, &place.bin));
    Err(match &run.from {
        Some(old) if old.is_in(&place.bin) => format!("the program could not be replaced, and seogo {} was kept: {e}", old.version),
        _ if run.to.is_in(&place.bin) => {
            format!("seogo {} is installed, but no server was restarted with it, because that could not be written down: {e}", run.to.version)
        }
        old => {
            let copies: Vec<String> = old.iter().chain([&run.to]).map(|p| util::display_path(&p.dir)).collect();
            let back = back.and_then(Result::err).map(|e| format!("; and the old one could not be put back: {e}")).unwrap_or_default();
            format!("the program in {} is not whole: {e}{back}. Whole ones are in {}", util::display_path(&place.bin), copies.join(" and "))
        }
    })
}

impl Job<'_> {
    fn there(&self, h: &Health) -> bool {
        on_it(h, self.to, self.had, Some(&self.placed))
    }

    /// Have the server of an item run with the version. `careful`: look into the
    /// folder first when that is a while ago.
    fn switch(&self, i: &Item, careful: bool, log: &mut Log) -> Result<Health, Trouble> {
        let (s, title) = (&i.server, i.server.title());
        let h = s.health(&self.worker.exe());
        let mut since = self.placed.clone();
        if !self.there(&h) {
            let runs = self.m.running(s).map_err(Trouble::Kept)?;
            if runs {
                if careful {
                    log.say(format!("{title}: looking into the folder with seogo {}", self.to.version));
                    check(s, self.to).map_err(Trouble::Kept)?;
                }
                self.stop(s, log).map_err(|e| match e {
                    NotEnded::Untouched(e) => Trouble::Kept(e),
                    NotEnded::Told(e) => Trouble::Unsure(e),
                })?;
            }
            fault::run("update:stopped");
            log.say(format!("{title}: starting"));
            since = util::now_rfc3339();
            self.m.start(s).map_err(Trouble::Down)?;
            fault::run("update:started");
        }
        let h = self.wait(s, &since)?;
        log.say(format!("{title}: answers with seogo {}", h.version()));
        fault::run("update:one-done");
        Ok(h)
    }

    /// End a server while nobody writes: what it answered is saved or in its log.
    fn stop(&self, s: &Server, log: &mut Log) -> Result<(), NotEnded> {
        let held = match self.quiet(s, log).map_err(NotEnded::Untouched)? {
            Some(h) => h,
            None => return Ok(()),
        };
        fault::run("update:locked");
        let now = util::now_rfc3339();
        let r = self.m.end(s);
        drop(held);
        if let Err(NotEnded::Told(_)) = &r {
            self.told.borrow_mut().insert(key(s), now);
        }
        r
    }

    /// The writer lock of a server that runs, with what it answered saved.
    fn quiet(&self, s: &Server, log: &mut Log) -> Result<Option<writer::Held>, String> {
        let title = s.title();
        if !self.m.running(s)? {
            return Ok(None);
        }
        // answers that are not in the files yet (`[accept]`); what comes in after
        // this is in the log, and the next server saves it
        if crate::accept_place::mark(&s.root())?.is_some() && s.health(&self.worker.exe()).answers() {
            log.say(format!("{title}: saving what it answered"));
            let (code, out, err) = s.seogo(&self.worker.exe(), &["flush"], CHECK)?;
            if code != 0 {
                return Err(format!("not every answered write could be saved: {}", if err.is_empty() { out } else { err }));
            }
        }
        log.say(format!("{title}: stopping"));
        Ok(Some(writer::hold(&s.root(), write_wait())?))
    }

    /// Until the server that was started at `since` or later answers as it should.
    fn wait(&self, s: &Server, since: &str) -> Result<Health, Trouble> {
        let begun = Instant::now();
        let (mut first, mut looked, mut gone) = (None, Instant::now(), 0);
        loop {
            let h = s.health(&self.worker.exe());
            if h.answers() {
                return self.proof(s, h).map_err(Trouble::Down);
            }
            if let Some(why) = h.failure(since) {
                return Err(Trouble::Down(format!("it started and ended: {why}")));
            }
            if h.reading() {
                let pid = h.0["last_start"]["pid"].as_u64();
                if *first.get_or_insert(pid) != pid {
                    return Err(Trouble::Down("it ended while it read the folder, and was started again".into()));
                }
            } else if looked.elapsed() > Duration::from_secs(3) {
                // 0.4.0 does not say that it reads: then only what started it knows
                gone = if self.m.running(s).unwrap_or(true) { 0 } else { gone + 1 };
                looked = Instant::now();
                if gone >= 2 {
                    return Err(Trouble::Down("it ended and did not say why".into()));
                }
            }
            if !h.reading() && begun.elapsed() > word_wait() {
                return Err(Trouble::Slow(format!(
                    "it runs, but says nothing and does not answer after {} s; `seogo update` looks again",
                    word_wait().as_secs()
                )));
            }
            if begun.elapsed() > read_wait() {
                return Err(Trouble::Slow(format!(
                    "it still reads the folder after {} s and answers when that is done; `seogo update` looks again",
                    read_wait().as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn proof(&self, s: &Server, h: Health) -> Result<Health, String> {
        if !self.there(&h) {
            return Err(format!("it answers as seogo {} of {}, not as {}", h.version(), h.started(), self.to.version));
        }
        if h.0["ok"] != true {
            return Err(format!("it answers, but says that it does not work: {}", util::value_str(&h.0["graph"]["error"])));
        }
        match s.seogo(&self.worker.exe(), &["call", "workspace_ping"], Duration::from_secs(120))? {
            (0, ..) => Ok(h),
            (_, out, err) => Err(format!("it does not answer workspace_ping: {out} {err}")),
        }
    }
}

/// A server does not start with the new version, and the old one can serve its
/// folder: everything goes back.
fn go_back(place: &Place, m: &Manager, p: &Plan, run: Run, why: &str, told: &Told, log: &mut Log) -> Result<(i32, Value), String> {
    let old = p.had.as_ref().ok_or("there is no version to go back to")?;
    log.say(format!("Going back to seogo {}", old.version));
    let mut run = Run { from: Some(run.to), to: old.clone(), placed: None, gave_up: Some(why.to_string()), ..run };
    place.note(&run, log);
    fault::run("update:gives-up");
    let place_it = put(place, &mut run, log);
    fault::run("update:back-placed");
    let mut off: Vec<String> = place_it.err().into_iter().collect();
    if off.is_empty() {
        let job = Job { m, to: old, had: Some(&p.to), worker: &p.worker, placed: run.placed.clone().unwrap_or_default(), told };
        for i in p.restarts() {
            if let Err(Trouble::Kept(e) | Trouble::Unsure(e) | Trouble::Down(e) | Trouble::Slow(e)) = job.switch(i, false, log) {
                off.push(format!("{}: {e}", i.server.title()));
            }
        }
    }
    run.done = off.is_empty();
    place.note(&run, log);
    let mut v = json!({"ok": false, "applied": false, "from": old.version, "to": p.to.version, "error": format!("seogo {} was not kept: {why}", p.to.version), "went_back": run.done});
    if !run.done {
        v["not_right"] = json!(off);
        v["kept_programs"] = json!([util::display_path(&old.dir), util::display_path(&p.to.dir)]);
        v["next"] = json!(format!("correct what `not_right` says, then: {}", paste(&p.worker.exe(), "update")));
    }
    Ok((FAILED, v))
}

fn finish(place: &Place, m: &Manager, p: &Plan, mut run: Run, good: Vec<(&Item, Health)>, left: Vec<String>, log: &mut Log) -> Result<(i32, Value), String> {
    let mut servers = Vec::new();
    for (i, h) in &good {
        let s = &i.server;
        log.say(format!("{}: seogo doctor", s.title()));
        let before = i.check.as_ref().map(|c| &c.before[..]).unwrap_or_default();
        let new: Vec<String> = doctor(s, &p.worker).into_iter().filter(|(k, _)| !before.contains(k)).map(|(k, (_, d))| format!("{k}: {d}")).collect();
        let hook = crate::local::load(&s.root()).is_ok_and(|l| !l.hooks.on_commit.is_empty());
        servers.push(json!({"name": s.title(), "workspace": s.workspace, "version": h.version(), "clients": clients(&s.root()), "new_problems": new, "look_at_on_commit": hook}));
    }
    run.done = left.is_empty();
    place.note(&run, log);
    if run.done {
        get::sweep(&place.bin, &run.from.iter().chain([&run.to]).collect::<Vec<_>>());
    }
    let mut v = json!({"ok": run.done, "applied": true, "from": run.from.as_ref().map(|p| &p.version), "to": run.to.version, "servers": servers, "left_alone": p.others});
    if !left.is_empty() {
        v["error"] = json!(left.join("; "));
        v["next"] = json!(format!("then it goes on with: {}", paste(&p.worker.exe(), "update")));
    }
    if !m.restarts() && !p.items.is_empty() {
        v["restart_by_hand"] = json!(p.items.iter().map(|i| m.by_hand(&i.server)).collect::<Vec<_>>());
    }
    if !good.is_empty() {
        let lang = std::env::var("SEOGO_LANG").ok();
        v["for_the_rooms"] = json!(crate::summary::text::sentence(lang.as_deref(), "update.rooms", &[("version", run.to.version.clone())]));
    }
    Ok((if run.done { DONE } else { FAILED }, v))
}

/// The agent programs of this PC that answer from a workspace.
fn clients(root: &Path) -> Vec<String> {
    let all = crate::connect::record(root).ok().flatten().map(|r| r.connections).unwrap_or_default();
    let title = |c: &str| crate::connect::adapters().iter().find(|a| a.client == c).map_or_else(|| c.to_string(), |a| a.title.clone());
    all.iter().map(|c| format!("{} {}", title(&c.client), c.target)).collect()
}

/// The report for a person.
fn report_text(v: &Value) -> String {
    let list = |k: &str| v[k].as_array().into_iter().flatten().map(util::value_str).collect::<Vec<_>>();
    let mut t = String::from("\n");
    let mut line = |s: String| t.push_str(&format!("{s}\n"));
    if let Some(e) = v["error"].as_str() {
        line(format!("Not everything worked. {e}"));
    } else {
        line(format!("Done: seogo {}", util::value_str(&v["to"])));
    }
    if v["went_back"] == true {
        line(format!("The servers run with seogo {} as before.", util::value_str(&v["from"])));
    }
    list("not_right").into_iter().for_each(|s| line(format!("  {s}")));
    list("may_be_off").into_iter().for_each(|s| line(format!("  {s}")));
    list("kept_programs").into_iter().for_each(|s| line(format!("  kept: {s}")));
    for s in v["servers"].as_array().into_iter().flatten() {
        line(format!("  {}: runs with seogo {}", util::value_str(&s["name"]), util::value_str(&s["version"])));
        s["clients"].as_array().into_iter().flatten().for_each(|c| line(format!("    {}: open a new chat", util::value_str(c))));
        s["new_problems"].as_array().into_iter().flatten().for_each(|c| line(format!("    seogo doctor says now: {}", util::value_str(c))));
        if s["look_at_on_commit"] == true {
            line("    the command of `on_commit` may have been cut off if it ran just then; look at what it does".into());
        }
    }
    let others: Vec<Other> = v["left_alone"].as_array().into_iter().flatten().filter_map(other).collect();
    if !others.is_empty() {
        line("Still with the version they were started with:".into());
        others_text(&others).into_iter().for_each(&mut line);
    }
    if !v["restart_by_hand"].is_null() {
        line("The servers still run with the old version. Restart them:".into());
        list("restart_by_hand").into_iter().for_each(|s| line(format!("  {s}")));
    }
    if let Some(n) = v["next"].as_str() {
        line(n.into());
    }
    if let Some(r) = v["for_the_rooms"].as_str() {
        line(format!("\nFor every room that uses it:\n\n{r}"));
    }
    t
}

fn other(v: &Value) -> Option<Other> {
    let text = |k: &str| v[k].as_str().map(String::from);
    let kind = if v["kind"] == "http" { "http" } else { "stdio" };
    Some(Other { pid: u32::try_from(v["pid"].as_u64()?).ok()?, kind, workspace: text("workspace"), elsewhere: text("elsewhere") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_plans_say_what_is_different() {
        let of = |had: Value, servers: Value| json!(["0.5.0", {"seogo": "aaaaaaaaaaaa"}, had, "/bin", servers]);
        let one = of(json!({"seogo": "bbbbbbbbbbbb"}), json!([["t/one", "/w/one", null], ["t/two", "/w/two", null]]));
        assert_eq!(differs(&one, &one), "");
        let less = of(json!({"seogo": "bbbbbbbbbbbb"}), json!([["t/one", "/w/one", null]]));
        assert_eq!(differs(&one, &less), "the servers to restart were: /w/one, /w/two; now: /w/one");
        let other = of(Value::Null, json!([["t/one", "/w/one", "c"]]));
        assert_eq!(
            differs(&less, &other),
            "the installed files were: seogo bbbbbbbb; now: none that is another. the servers to restart were: /w/one; now: /w/one (with another task or config)"
        );
    }
}
