//! Receive what other PCs pushed: `seogo sync --receive`, and every so many
//! minutes by the HTTP server when a person turned it on for this PC (`seogo setup
//! --receive 30`).
//!
//! It only fetches. It never pushes, asks nothing, and does nothing that a person
//! has to decide: their commits keep their ids, their changes stop it, and so does a
//! conflict or an error that `check` did not find before. Then the workspace is as it
//! was, and the reason is in `seogo doctor` and the summary. The new commit is made and checked in a copy
//! ([`crate::copy`]); how the workspace gets there is [`crate::swap`]. `seogo sync`
//! takes the same way ([`prepare`]).

use crate::copy::{Copy, Rebased};
use crate::fail::{Fail, Kind};
use crate::git::{self, git, git_input};
use crate::store::Workspace;
use crate::swap::{self, No, Ready, Tracking};
use crate::{commit, private, txn, util};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// All of it but the change of the folder itself.
const LIMIT: Duration = Duration::from_secs(600);
/// Nobody wrote or called a tool for so long (seconds), or it waits for the next time.
const QUIET: i64 = 120;
/// But not longer than this.
const AT_LAST: i64 = 24 * 3600;
/// Most files a note names.
const NAMED: usize = 10;
/// How long [`STATE`] knows what came (seconds), and how much of it.
const KNOWN: (i64, usize) = (40 * 24 * 3600, 200);

const STATE: &str = "receive-state.json";

// ------------------------------------------------------------ one at a time

const OTHER: &str = "another sync of this folder runs now";

/// One sync or receive of a folder at a time.
pub(crate) fn turn(root: &Path, wait: bool) -> Result<txn::Locked, String> {
    let file = txn::local_folder(root, &[], true)?.join("receive.lock");
    match txn::lock_file(&file, Duration::ZERO) {
        Err(e) if e.is(Kind::Locked) => {}
        r => return Ok(r?),
    }
    if !wait {
        return Err(OTHER.into());
    }
    eprintln!("seogo: another sync of this folder runs now; waiting for it");
    // (tests of a debug build may set less)
    let limit = if txn::command_wait() < txn::LOCK_TIMEOUT { txn::command_wait() } else { LIMIT + 2 * txn::LOCK_TIMEOUT };
    txn::lock_file(&file, limit)
        .map_err(|e| if e.is(Kind::Locked) { format!("another sync of this folder still runs; nothing was done ({e})") } else { e.text })
}

// ------------------------------------------------------------ the new commit

/// What became of the commits of both sides in the copy.
pub(crate) enum Got {
    Ready(Box<Next>),
    /// Files both sides changed (none: git did not say why), and what git said.
    Conflict(Vec<String>, String),
    /// Errors of `check` that were not there before, and whether they are about private
    /// memory, which no commit has.
    Errors(Vec<String>, bool),
    /// It cannot be done file by file.
    Unfit(swap::Unfit),
    /// Files that git does not have are where new ones go.
    InTheWay(Vec<String>),
}

pub(crate) struct Next {
    ready: Ready,
    pub commit: String,
    /// Paths of the repository that change.
    pub files: Vec<String>,
    /// (old, new) id of commits that are on top of the others now.
    moved: Vec<(String, String)>,
}

/// Make the commit that has both sides, `before` (HEAD) and `up`, in a copy, and check it there.
/// Nothing of the workspace is changed.
pub(crate) fn prepare(ws: &Workspace, before: &str, up: &str) -> Result<Got, String> {
    let root = &*ws.root;
    let top = swap::top(root)?;
    // what cannot be done is known before the files are copied
    let base = git::merge_base(root, before, up)?;
    if let Some(base) = &base {
        let theirs = swap::changes(&top, base, up)?;
        if let Some(why) = swap::unfit(root, &top, &theirs, up)? {
            return Ok(Got::Unfit(why));
        }
    }
    let ahead = base.as_deref() != Some(before);
    let copy = Copy::make(root, if ahead { before } else { up })?;
    txn::fault::run("sync_copy");
    let commit = if ahead {
        match copy.rebase(up)? {
            Rebased::To(c) => c,
            Rebased::No(files, e) => return Ok(Got::Conflict(files, e)),
        }
    } else {
        up.to_string()
    };
    let changes = swap::changes(&top, before, &commit)?;
    if let Some(why) = swap::unfit(root, &top, &changes, &commit)? {
        return Ok(Got::Unfit(why));
    }
    let way = swap::in_the_way(&top, &changes)?;
    if !way.is_empty() {
        return Ok(Got::InTheWay(way));
    }
    let cfg = ws.config()?;
    let mut sides = vec![(*cfg).clone()];
    sides.extend(crate::config::Config::load(&copy.workspace().join("seogo.toml")).ok());
    let stay = swap::stays(root, &copy.top, &changes, &format!("{before}..{up}"), &sides, &copy.kept_out(ws)?)?;
    let ready = swap::get_ready(root, &copy.top, &changes, stay, before, &commit)?;
    let private = same_as_private(ws, &changes)?;
    if !private.is_empty() {
        return Ok(Got::Errors(private, true));
    }
    let mut errors = copy.errors(ws)?;
    if !errors.is_empty() {
        // those this PC had already are nobody's fault. In the copy too: what git does
        // not have is missing on both sides then
        copy.go_to(before)?;
        let known = copy.errors(ws)?;
        errors.retain(|e| !known.contains(e));
    }
    if !errors.is_empty() {
        return Ok(Got::Errors(errors, false));
    }
    let moved = if ahead { renamed(root, (up, before), (up, &commit))? } else { Vec::new() };
    let files = changes.into_iter().map(|c| c.path).collect();
    Ok(Got::Ready(Box::new(Next { ready, commit, files, moved })))
}

/// The copy has no private memory, so `check` does not see there that an entry which
/// comes has the id of one of them.
fn same_as_private(ws: &Workspace, changes: &[swap::Change]) -> Result<Vec<String>, String> {
    let cfg = ws.config()?;
    let owners = private::owners(&cfg);
    let (false, Some(base)) = (owners.is_empty(), private::base(&cfg)) else { return Ok(Vec::new()) };
    let folder = format!("{}{base}/", git(&ws.root, &["rev-parse", "--show-prefix"])?);
    let new: Vec<&str> = changes.iter().filter(|c| c.old.is_none()).filter_map(|c| c.path.strip_prefix(&folder)?.strip_suffix(".md")).collect();
    let places = private::places(&cfg);
    let inside: Vec<String> = new.iter().map(|n| format!("{base}/{n}.md")).filter(|f| places.iter().any(|p| private::below(p, f))).collect();
    if !inside.is_empty() {
        return Ok(inside.into_iter().map(|f| format!("{f} comes from another PC, and that is a place of private memory here")).collect());
    }
    let (false, Some(svc)) = (new.is_empty(), ws.memory()?) else { return Ok(Vec::new()) };
    let all = svc.backend.all()?;
    let same = all.iter().filter(|m| private::is_owner(&owners, &m.owner)).filter(|m| new.iter().any(|n| n.rsplit('/').next() == Some(&m.id)));
    Ok(same.map(|m| format!("memory {} is an entry of {} on this PC, and another one comes with the same id", m.id, m.owner)).collect())
}

/// Which commit became which: the author, the time and the message stay. Two that are
/// the same in that are left out.
fn renamed(root: &Path, old: (&str, &str), new: (&str, &str)) -> Result<Vec<(String, String)>, String> {
    let list = |(from, to): (&str, &str)| -> Result<HashMap<String, Vec<String>>, String> {
        let log = git(root, &["log", "-z", "--format=%H%x1f%at%x1f%an%x1f%ae%x1f%B", &format!("{from}..{to}")])?;
        let mut all: HashMap<String, Vec<String>> = HashMap::new();
        for (id, what) in log.split('\0').filter_map(|r| r.split_once('\u{1f}')) {
            all.entry(what.trim_end().into()).or_default().push(id.trim().into());
        }
        Ok(all)
    };
    let (old, mut new) = (list(old)?, list(new)?);
    let one = |v: Vec<String>| <[String; 1]>::try_from(v).ok().map(|[id]| id);
    Ok(old.into_iter().filter_map(|(what, ids)| Some((one(ids)?, one(new.remove(&what)?)?))).collect())
}

/// Bring the workspace to a commit that [`prepare`] made. The caller has the writer lock.
/// `note` is written to the audit log first: a server that reads the folder
/// meanwhile looks at these files again.
pub(crate) fn bring(ws: &Workspace, next: Next, tool: &str, up: &str, tracking: Option<Tracking>) -> Result<swap::Done, No> {
    let root = &*ws.root;
    let here = in_workspace(root, &next.files)?;
    let entry = json!({"time": util::now_rfc3339(), "actor": "seogo", "room": "", "tool": tool, "targets": [up], "pulled": here});
    txn::append_audit(root, &ws.config()?.write.audit_log, &entry)?;
    let mut done = swap::begin(root, next.ready, tracking, next.moved);
    ws.invalidate();
    if let Ok(d) = &mut done {
        // files that git does not have go after a folder that got another name
        d.follow = match ws.config().and_then(|cfg| crate::moves::settle(root, &cfg)) {
            Ok(s) => {
                ws.invalidate();
                match crate::moves::follow(ws) {
                    Ok(_) => crate::moves::said(ws, &s),
                    Err(e) => Some(e),
                }
            }
            Err(e) => Some(e),
        };
        ws.invalidate();
    }
    done
}

/// Repository paths as those of the workspace; without files outside it.
pub(crate) fn in_workspace(root: &Path, paths: &[String]) -> Result<Vec<String>, String> {
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    Ok(paths.iter().filter_map(|p| p.strip_prefix(&prefix)).map(String::from).collect())
}

/// What a person can do about [`Got::Unfit`].
pub(crate) fn by_hand(u: &swap::Unfit) -> &'static str {
    if u.there { "" } else { "; `git pull --rebase` by hand does it" }
}

/// Said of files that stay although git has them no more.
pub(crate) fn left_note(left: &[String]) -> String {
    format!("{} file(s) are out of git now and stay in this folder: {}. When they were meant to be deleted, delete them here too", left.len(), some(left))
}

pub(crate) fn theirs_note(theirs: &[String]) -> String {
    format!("{} file(s) were changed here while newer ones came, and stay as they are: {}. `git diff` shows the difference", theirs.len(), some(theirs))
}

fn some(names: &[String]) -> String {
    let more = if names.len() > NAMED { format!(" and {} more", names.len() - NAMED) } else { String::new() };
    format!("{}{more}", names[..names.len().min(NAMED)].join(", "))
}

// ------------------------------------------------------------ what is remembered

fn state(root: &Path) -> Value {
    let t = std::fs::read(txn::local_dir(root).join(STATE)).ok();
    t.and_then(|t| serde_json::from_slice::<Value>(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn change_state(root: &Path, change: impl FnOnce(&mut Value)) {
    let old = state(root);
    let mut new = old.clone();
    change(&mut new);
    if new != old
        && let Err(e) = txn::local_folder(root, &[], true).and_then(|d| util::replace_file(&d.join(STATE), new.to_string().as_bytes()))
    {
        eprintln!("seogo: {e}");
    }
}

/// Said in the summary and by `doctor` until the files are as git has them.
pub(crate) fn left_to_a_person(root: &Path, files: &[String]) {
    change_state(root, |s| s["theirs"] = json!({"time": util::now_rfc3339(), "files": files}));
}

/// `seogo sync` had no trouble: what stood in the way is gone.
pub(crate) fn settled(root: &Path) {
    change_state(root, |s| {
        s["refused"] = Value::Null;
        s["failed"] = Value::Null;
    });
}

fn note_received(root: &Path, what: Value) {
    change_state(root, |s| {
        let after = util::now_secs() - KNOWN.0;
        let mut all: Vec<Value> = s["received"].as_array().cloned().unwrap_or_default();
        all.retain(|r| r["time"].as_str().and_then(util::rfc3339_secs).is_some_and(|t| t > after));
        all.push(what);
        all.drain(..all.len().saturating_sub(KNOWN.1));
        s["received"] = json!(all);
    });
}

// ------------------------------------------------------------ taken out on the remote

/// `there` of `up` was in this folder, or was pushed from it: kept, so that commits
/// which are taken out on the remote later are still known as pushed.
pub(crate) fn has_been(root: &Path, up: &str, there: &str) {
    change_state(root, |s| {
        if !s["pushed"].is_object() {
            s["pushed"] = json!({});
        }
        s["pushed"][up] = json!(there);
    });
}

/// What the remote-tracking branch is right before a fetch moves it: in a folder that
/// was only cloned so far nothing else tells it. An older note stays when `up` was
/// written anew since, as nobody has decided about that yet.
pub(crate) fn about_to_fetch(root: &Path, up: &str) {
    let Ok(now) = git(root, &["rev-parse", "--verify", "-q", &format!("refs/remotes/{up}")]) else { return };
    let noted = state(root)["pushed"][up].as_str().map(String::from);
    if noted.is_none_or(|c| git(root, &["merge-base", "--is-ancestor", &c, &now]).is_ok()) {
        has_been(root, up, &now);
    }
}

/// Commits of this branch that were on `up` once and are not in `there`, what it has
/// now; the newest first. Somebody took them out there (a push with force), maybe
/// because of a password in one of them. The remote-tracking branch alone does not
/// tell that: `git fetch` moves it.
pub(crate) fn taken_out(root: &Path, up: &str, there: &str) -> Result<Vec<String>, String> {
    let ahead = git(root, &["rev-list", "--topo-order", &format!("{there}..HEAD")])?;
    if ahead.is_empty() {
        return Ok(Vec::new());
    }
    // what was known of it here: noted by seogo, and by git (none without a reflog)
    let mut once: std::collections::BTreeSet<String> = state(root)["pushed"][up].as_str().map(String::from).into_iter().collect();
    let tracking = format!("refs/remotes/{up}");
    once.extend(git(root, &["rev-parse", "--verify", "-q", &tracking]).ok());
    let log = git(root, &["log", "-g", "--format=%H", &tracking, "--"]).unwrap_or_default();
    // (each line only says what it became: what it was before the first one is one further)
    let first = format!("{tracking}@{{{}}}", log.lines().count());
    once.extend(git(root, &["rev-parse", "--verify", "-q", &first]).ok());
    once.extend(log.lines().map(String::from));
    let input = format!("{}\n^{there}\n", once.into_iter().collect::<Vec<_>>().join("\n"));
    let gone = git_input(root, &["rev-list", "--ignore-missing", "--stdin"], &[], Some(input.as_bytes()))?;
    let gone = String::from_utf8_lossy(&gone).into_owned();
    let gone: std::collections::HashSet<&str> = gone.lines().collect();
    Ok(ahead.lines().filter(|c| gone.contains(c)).map(String::from).collect())
}

/// What a person can do about [`taken_out`].
pub(crate) fn taken_out_note(gone: &[String], up: &str, there: &str) -> String {
    let id = |c: &str| c[..c.len().min(12)].to_string();
    let (newest, there) = (id(&gone[0]), id(there));
    format!(
        "{up} was written anew on the remote: {} commit(s) that this folder has were there and are gone, the newest is {newest}. seogo does not put them back, as somebody may have taken them out on purpose. Look at them: `git log {there}..{newest}`. To take them out here too, and keep what was committed here after them: `git rebase --onto {there} {newest}`. To put them on the remote again: `git rebase --no-fork-point {there}`, then push",
        gone.len()
    )
}

// ------------------------------------------------------------ receiving

/// Why nothing was received.
struct Refused {
    why: String,
    /// It would end the same way until one side has another commit.
    lasts: Option<(String, String)>,
}

impl From<Fail> for Refused {
    fn from(e: Fail) -> Refused {
        Refused::from(e.text)
    }
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused { why, lasts: None }
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::from(why.into()))
}

/// Remember why nothing came, until something does.
fn note_refused(root: &Path, begun: &str, why: &str, lasts: Option<(String, String)>) {
    change_state(root, |s| {
        // since when it is the same reason
        let since = if s["refused"]["why"] == why { s["refused"]["since"].clone() } else { json!(begun) };
        s["refused"] = json!({"why": why, "since": since});
        if let Some((there, here)) = lasts {
            s["failed"] = json!({"there": there, "here": here, "seogo": util::version(), "why": why});
        }
    });
}

/// `seogo sync --receive`.
pub fn receive(ws: &Workspace) -> Result<Value, String> {
    let root = &*ws.root;
    let begun = util::now_rfc3339();
    let _turn = git(root, &["rev-parse", "--git-dir"])
        .map_err(|_| "the workspace is not in a git repository".to_string())
        .and_then(|_| turn(root, false))
        .inspect_err(|e| {
            // (the other one says itself how it went)
            if e != OTHER {
                note_refused(root, &begun, e, None);
            }
        })?;
    let r = match swap::go_on(root, txn::command_wait()) {
        Some(why) => refuse(why),
        // what one left that was stopped before it changed the folder
        None => swap::clear(root).map_err(Refused::from).and_then(|()| {
            crate::copy::clear_old(root);
            all(ws)
        }),
    };
    match r {
        Ok(v) => {
            settled(root);
            Ok(v)
        }
        Err(Refused { why, lasts }) => {
            let _ = swap::clear(root);
            let why = crate::runs::plain_addresses(&why);
            note_refused(root, &begun, &why, lasts);
            Ok(json!({"ok": false, "received": 0, "message": why}))
        }
    }
}

/// What is left of [`LIMIT`].
struct Clock(Instant);

impl Clock {
    fn within<T>(&self, work: impl FnOnce() -> T) -> T {
        git::within(LIMIT.saturating_sub(self.0.elapsed()), work)
    }
}

fn all(ws: &Workspace) -> Result<Value, Refused> {
    let root = &*ws.root;
    let clock = Clock(Instant::now());
    let (remote, branch, up) = crate::sync::upstream(root)?;
    let tracking = format!("refs/remotes/{up}");
    let there = clock.within(|| asked(root, &["ls-remote", "--exit-code", &remote, &format!("refs/heads/{branch}")]))?;
    let there = there.split_whitespace().next().unwrap_or_default().to_string();
    let nothing = json!({"ok": true, "received": 0, "message": format!("nothing new on {up}")});
    let has = |c: &str| git(root, &["merge-base", "--is-ancestor", c, "HEAD"]).is_ok();
    if there.len() < 40 || !there.bytes().all(|b| b.is_ascii_hexdigit()) {
        return refuse(format!("git ls-remote answered nothing seogo can read for {up}"));
    }
    if git(root, &["cat-file", "-e", &format!("{there}^{{commit}}")]).is_ok() {
        if has(&there) {
            // else what came last still looks like a change of a person that takes it back
            commit::catch_up(root)?;
            let gone = taken_out(root, &up, &there)?;
            if !gone.is_empty() {
                return refuse(taken_out_note(&gone, &up, &there));
            }
            has_been(root, &up, &there);
            return Ok(nothing);
        }
    } else {
        // only the commits: neither the remote-tracking branch, on which a person's
        // `git push --force-with-lease` relies, nor FETCH_HEAD
        let args = ["fetch", "-q", "--no-tags", "--no-prune", "--no-recurse-submodules", "--no-write-fetch-head", "--refmap=", &remote, &there];
        clock.within(|| asked(root, &args))?;
    }
    let known = git(root, &["rev-parse", &tracking])?;
    // read once: a person may commit meanwhile
    let failed = state(root)["failed"].clone();
    let head = git(root, &["rev-parse", "HEAD"])?;
    if failed["there"] == there.as_str() && failed["here"] == head.as_str() && failed["seogo"] == util::version() {
        return refuse(util::value_str(&failed["why"]));
    }
    let gone = taken_out(root, &up, &there)?;
    if !gone.is_empty() {
        return refuse(taken_out_note(&gone, &up, &there));
    }
    if let Some(other) = other_version(ws) {
        return refuse(format!("the server of this folder is seogo {other} and this one is {}; restart the server first", util::version()));
    }
    if crate::update::under_way() {
        return refuse("`seogo update` runs now");
    }
    let mut again = false;
    loop {
        clock.within(|| may(ws, &there))?;
        let c = commit::commit(ws, false)?;
        if c["ok"] == false {
            return refuse(format!("what seogo wrote could not be committed: {}", util::value_str(&c["error"])));
        }
        let here = git(root, &["rev-parse", "HEAD"])?;
        let lasts = |why: String| Refused { why, lasts: Some((there.clone(), here.clone())) };
        txn::fault::run("receive_copy");
        let next = match clock.within(|| prepare(ws, &here, &there))? {
            Got::Ready(n) => n,
            Got::Conflict(files, e) if files.is_empty() => return refuse(format!("git could not put the commits of this PC on top of those of {up} ({e})")),
            Got::Conflict(files, _) => {
                return Err(lasts(format!(
                    "commits of {up} and of this PC change the same lines of {}; `git pull --rebase` by hand, then settle them",
                    some(&files)
                )));
            }
            Got::Errors(errors, private) => {
                let why = format!("with what is on {up} the folder does not pass `seogo check`: {}", some(&errors));
                return if private { refuse(why) } else { Err(lasts(why)) };
            }
            Got::Unfit(u) => return refuse(format!("{}. seogo does not receive that by itself{}", u.why, by_hand(&u))),
            Got::InTheWay(files) => {
                return refuse(format!(
                    "new files of {up} would go where files are that git does not have here: {}; move them away or add them to git",
                    some(&files)
                ));
            }
        };
        let count = |range: String| git(root, &["rev-list", "--count", &range]).map(|n| n.parse::<u64>().unwrap_or(0));
        let commits = count(format!("{here}..{there}"))?;
        let (files, now) = (next.files.clone(), next.commit.clone());
        let restart = other_server_settings(root, &here, &now);
        let held = crate::writer::hold(root, txn::command_wait())?;
        let t = Tracking { name: tracking.clone(), before: known.clone(), after: there.clone() };
        let done = match bring(ws, *next, "receive", &up, Some(t)) {
            Ok(d) => d,
            // seogo wrote meanwhile
            Err(No::Moved | No::Changed(_)) if !again => {
                drop(held);
                swap::clear(root)?;
                again = true;
                continue;
            }
            Err(No::Moved) => return refuse("something was committed again and again meanwhile"),
            Err(No::Changed(files)) => return refuse(format!("files changed again and again meanwhile: {}", some(&files))),
            Err(No::InTheWay(files)) => return refuse(format!("new files of {up} would go where files are that git does not have here: {}", some(&files))),
            Err(No::Open(files)) => return refuse(format!("another program has files open that change: {}", some(&files))),
            Err(No::Failed(e)) => return refuse(e),
        };
        drop(held);
        has_been(root, &up, &there);
        let names: Vec<&String> = files.iter().take(NAMED).collect();
        let mut note = json!({"time": util::now_rfc3339(), "commits": commits, "files": files.len(), "first": names});
        let mut v = json!({"ok": true, "received": commits, "from": up, "head": now, "files": files, "notes": [
            "open these files again in an editor that has them open",
            "a room has the new rules and pages from the next time its bundle is read",
        ]});
        let mut tell = |s: String| v["notes"].as_array_mut().expect("a list").push(json!(s));
        if restart {
            note["restart"] = json!(true);
            tell("the [server] settings changed: they count after the server of this folder is started again".into());
        }
        if !done.left.is_empty() {
            note["left"] = json!(done.left);
            tell(left_note(&done.left));
        }
        done.follow.iter().for_each(|f| tell(f.clone()));
        if !done.theirs.is_empty() {
            tell(theirs_note(&done.theirs));
        }
        v["left"] = json!(done.left);
        v["changed_meanwhile"] = json!(done.theirs);
        note_received(root, note);
        return Ok(v);
    }
}

/// Whether nothing of a person is in the way. `there`: the newest commit of the other side.
fn may(ws: &Workspace, there: &str) -> Result<(), Refused> {
    let root = &*ws.root;
    if git(root, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        return refuse("no branch is checked out");
    }
    if let Some(what) = git::git_busy(root)? {
        return refuse(format!("a {what} is in progress"));
    }
    commit::catch_up(root)?;
    // no write in between, or it would look like a person's
    let held = crate::writer::hold(root, txn::command_wait())?;
    // what only seogo wrote is committed right after this
    let cfg = ws.config()?;
    let ours = commit::would_commit(ws, &cfg)?;
    let top = swap::top(root)?;
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let mut changed = git::changed_and_same(&top)?.0;
    let own: Vec<String> = ours["files"].as_array().into_iter().flatten().map(|f| format!("{prefix}{}", util::value_str(f))).collect();
    drop(held);
    changed.retain(|f| !own.contains(f));
    if !changed.is_empty() {
        return refuse(format!("uncommitted changes that seogo did not write: {}", some(&changed)));
    }
    let noted = crate::own::all(root);
    let log = git(root, &["log", "--format=%H %P", &format!("{there}..HEAD")])?;
    let ahead: Vec<Vec<&str>> = log.lines().map(|l| l.split_whitespace().collect()).collect();
    if let Some(c) = ahead.iter().find(|c| c.len() > 2) {
        return refuse(format!("commit {} is a merge and not pushed; push it, or run `seogo sync`", &c[0][..12]));
    }
    if let Some(c) = ahead.iter().find(|c| !noted.contains(c[0])) {
        return refuse(format!(
            "commit {} is of a person and not pushed; it would get another id. Push it, or run `seogo sync`, which puts it on top of the others",
            &c[0][..12]
        ));
    }
    // the program that signs may open a window, and leaving it out is not seogo's to decide
    let signs = git(root, &["config", "--type=bool", "--get", "commit.gpgsign"]).is_ok_and(|v| v == "true");
    if signs && !(ahead.is_empty() && own.is_empty()) {
        return refuse("commits of this PC are signed (`commit.gpgsign`), and those that are not pushed would have to be signed again; run `seogo sync`");
    }
    if let Some((c, what)) = crate::held::between(root, there, "HEAD")?.first() {
        return refuse(crate::held::advice(c, what));
    }
    Ok(())
}

/// git for the remote, without any window or question: nobody is there.
fn asked(root: &Path, args: &[&str]) -> Result<String, String> {
    let own_ssh = std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() || git(root, &["config", "core.sshCommand"]).is_ok();
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT", Path::new("0")),
        ("GCM_INTERACTIVE", Path::new("never")),
        // ends without an answer
        ("GIT_ASKPASS", Path::new("false")),
        ("SSH_ASKPASS", Path::new("false")),
        ("SSH_ASKPASS_REQUIRE", Path::new("never")),
    ];
    if !own_ssh {
        env.push(("GIT_SSH_COMMAND", Path::new("ssh -o BatchMode=yes")));
    }
    let args = [&["-c", "credential.interactive=false", "-c", "gc.auto=0", "-c", "maintenance.auto=false"], args].concat();
    Ok(String::from_utf8_lossy(&git_input(root, &args, &env, None)?).trim().to_string())
}

/// The version of the server that runs for this folder, when it is another one.
fn other_version(ws: &Workspace) -> Option<String> {
    let crate::server::Running::Port(port) = crate::server::running(ws) else { return None };
    let token = crate::client::read_token(&ws.config().ok()?.server.token_file)?;
    let (_, body) = crate::client::get(port, &format!("/health/{token}"), Duration::from_secs(2), Duration::from_secs(10)).ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    v["version"].as_str().filter(|v| *v != util::version()).map(String::from)
}

/// Whether `[server]` differs: it is read only when a server starts.
fn other_server_settings(root: &Path, from: &str, to: &str) -> bool {
    let of = |c: &str| {
        let text = git::file_in(root, c, "seogo.toml").ok().flatten()?;
        String::from_utf8(text).ok()?.parse::<toml::Table>().ok()?.remove("server")
    };
    of(from) != of(to)
}

// ------------------------------------------------------------ by itself

/// How often it can be done (minutes).
const EVERY: std::ops::RangeInclusive<u32> = 5..=1440;

/// In the config folder of this PC, not in the workspace: a pull must not turn it on.
fn setting(root: &Path) -> std::path::PathBuf {
    crate::local::workspace_file(root, "receive.toml")
}

/// Every how many minutes this PC receives by itself; None: it does not.
pub(crate) fn every(root: &Path) -> Result<Option<u32>, String> {
    let file = setting(root);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", util::display_path(&file))),
    };
    let n = text.parse::<toml::Table>().ok().and_then(|t| t.get("every_minutes")?.as_integer()).and_then(|n| u32::try_from(n).ok());
    match n.filter(|n| EVERY.contains(n)) {
        Some(n) => Ok(Some(n)),
        None => Err(format!("{}: every_minutes must be a number from {} to {}", util::display_path(&file), EVERY.start(), EVERY.end())),
    }
}

/// What `--receive` was given: minutes, or None for `off`.
fn wanted(value: &str) -> Result<Option<u32>, String> {
    if value == "off" {
        return Ok(None);
    }
    let n = value.parse().ok().filter(|n| EVERY.contains(n));
    n.map(Some).ok_or_else(|| format!("--receive takes the minutes between two looks ({} to {}), or off", EVERY.start(), EVERY.end()))
}

/// The step of `seogo setup --receive`: whether there is something to do, and what.
pub(crate) fn step(ws: &Workspace, value: &str) -> Result<(bool, String), String> {
    let want = wanted(value)?;
    // (a file that cannot be read is replaced)
    let now = every(&ws.root);
    let needed = now.as_ref() != Ok(&want);
    let Some(n) = want else {
        return Ok((needed, "this PC does not receive by itself; `seogo sync` still does it when it is run".into()));
    };
    let up = crate::sync::upstream(&ws.root)?.2;
    let mut text = format!(
        "every {n} minutes the server of this folder looks whether {up} has something new, and puts it into the folder without asking: also rules, rooms and settings that other PCs push. A person's changes and commits are never touched: then it only says why it did not"
    );
    if matches!(crate::server::running(ws), crate::server::Running::No) {
        text.push_str(". No HTTP server of this folder runs now, and without one nothing is received (`seogo doctor` says how it starts)");
    }
    text.push_str(". It does not push: what is written on this PC gets to the others only with `seogo sync --push`, by hand or by a daily job (`seogo setup --nightly push`)");
    Ok((needed, text))
}

pub(crate) fn set(root: &Path, value: &str) -> Result<String, String> {
    let file = setting(root);
    match wanted(value)? {
        None => match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", util::display_path(&file))),
            _ => Ok("off".into()),
        },
        Some(n) => {
            if let Some(d) = file.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
            }
            util::replace_file(&file, format!("# `seogo setup --receive` writes this file\nevery_minutes = {n}\n").as_bytes())?;
            Ok(format!("every {n} minutes, beginning within a minute; kept in {}", util::display_path(&file)))
        }
    }
}

static RUNS: AtomicBool = AtomicBool::new(false);

/// Asked every half minute by the HTTP server. The work is done by a seogo of its own,
/// which goes on when the server ends.
pub(crate) fn tick(ws: &Arc<Workspace>, now: i64) {
    let root = &*ws.root;
    // what a stopped one left, or one that had to wait for a file somebody has open
    if swap::pending(root) && !RUNS.load(Ordering::SeqCst) {
        let _ = swap::go_on(root, Duration::ZERO);
        return;
    }
    let _ = crate::moves::tidy(ws, Duration::ZERO);
    let Ok(Some(minutes)) = every(root) else { return };
    let s = state(root);
    // (a clock that was set back says nothing)
    if s["asked"].as_i64().is_some_and(|t| t <= now && now < t + i64::from(minutes) * 60) {
        return;
    }
    let since = s["waits_since"].as_i64().unwrap_or(now);
    let wait = !quiet(ws, now) && now - since < AT_LAST;
    change_state(root, |s| {
        s["asked"] = json!(now);
        s["waits_since"] = if wait { json!(since) } else { Value::Null };
    });
    if wait || RUNS.swap(true, Ordering::SeqCst) {
        return;
    }
    let ws = ws.clone();
    std::thread::spawn(move || {
        if let Err(e) = apart(&ws) {
            let why = format!("receiving did not begin: {e}");
            eprintln!("seogo: {why}");
            note_refused(&ws.root, &util::now_rfc3339(), &why, None);
        }
        RUNS.store(false, Ordering::SeqCst);
    });
}

fn quiet(ws: &Workspace, now: i64) -> bool {
    let long = txn::fault::number("SEOGO_TEST_QUIET").map_or(QUIET, |n| n as i64);
    let calls = ws.scheduler().quiet_for().is_some_and(|d| d.as_secs() as i64 >= long);
    // of other processes too
    let log = ws.config().map(|c| ws.root.join(&c.write.audit_log));
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let wrote = log.ok().and_then(|l| std::fs::metadata(l).ok()?.modified().ok()).map(secs);
    calls && wrote.is_none_or(|t| now - t >= long)
}

fn apart(ws: &Workspace) -> Result<(), String> {
    let mut c = std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    c.arg("--workspace").arg(util::display_path(&ws.root));
    if ws.config_path != ws.root.join("seogo.toml") {
        c.arg("--config").arg(util::display_path(&ws.config_path));
    }
    c.args(["sync", "--receive"]);
    // it has limits of its own, and none while the folder changes
    let begun = util::now_rfc3339();
    let out = crate::child::run(c, Duration::MAX, None).map_err(|e| e.to_string())?;
    if out.code != Some(0) && state(&ws.root)["refused"].is_null() {
        // it did not get as far as saying why
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let how = out.code.map_or("was ended".into(), |c| format!("ended with code {c}"));
        note_refused(&ws.root, &begun, &crate::runs::plain_addresses(&format!("`seogo sync --receive` {how}: {said}")), None);
    }
    Ok(())
}

// ------------------------------------------------------------ what is said

/// For `seogo doctor`: (name, status, text).
pub(crate) fn doctor(ws: &Workspace) -> Vec<(&'static str, &'static str, String)> {
    let root = &*ws.root;
    let mut out = Vec::new();
    let on = match every(root) {
        Ok(on) => on,
        Err(e) => {
            out.push(("receive", "error", e));
            None
        }
    };
    if let Some(w) = swap::waiting(root) {
        out.push(("receive stopped", "error", w));
    }
    let s = state(root);
    if let Some(files) = theirs(root, &s) {
        out.push(("receive theirs", "warn", theirs_note(&files)));
    }
    // (one that was only tried by hand said so then)
    let Some(n) = on else { return out };
    if let Some(why) = s["refused"]["why"].as_str() {
        out.push(("receive refused", "warn", format!("nothing is received since {}: {why}", util::value_str(&s["refused"]["since"]))));
    } else {
        let last =
            s["received"].as_array().and_then(|r| r.last()).map(|r| format!("; the last {} commit(s) came at {}", r["commits"], util::value_str(&r["time"])));
        let last = last.unwrap_or_default();
        // it looks every half minute, whether it then receives or waits for a quiet time
        let late = |t: &i64| util::now_secs() - t > 3 * i64::from(n) * 60;
        out.push(match s["asked"].as_i64() {
            _ if matches!(crate::server::running(ws), crate::server::Running::No) => (
                "receive",
                "warn",
                format!("nothing is received: it is on (every {n} minutes), but the HTTP server of this folder does it, and none runs{last}"),
            ),
            Some(t) if late(&t) => (
                "receive",
                "warn",
                format!("the server of this folder has not looked for new commits since {}, and should every {n} minutes{last}", util::rfc3339(t * 1000)),
            ),
            _ => ("receive", "ok", format!("what other PCs push comes by itself, every {n} minutes{last}")),
        });
    }
    out
}

/// Files that a person changed while newer ones came, as long as that is so.
fn theirs(root: &Path, s: &Value) -> Option<Vec<String>> {
    let mut files: Vec<String> = s["theirs"]["files"].as_array()?.iter().map(util::value_str).collect();
    let now = git::changed_and_same(&swap::top(root).ok()?).ok()?.0;
    files.retain(|f| now.contains(f));
    if files.is_empty() {
        change_state(root, |s| s["theirs"] = Value::Null);
    }
    (!files.is_empty()).then_some(files)
}

/// For the summary: what came in this time, and what is to be looked at.
pub(crate) fn summary(root: &Path, within: impl Fn(i64) -> bool) -> (Value, Vec<Value>) {
    let s = state(root);
    let all: Vec<&Value> =
        s["received"].as_array().into_iter().flatten().filter(|r| r["time"].as_str().and_then(util::rfc3339_secs).is_some_and(&within)).collect();
    let sum = |k: &str| all.iter().filter_map(|r| r[k].as_u64()).sum::<u64>();
    let list = |k: &str| {
        let mut v: Vec<String> = all.iter().flat_map(|r| r[k].as_array().into_iter().flatten()).map(util::value_str).collect();
        v.sort();
        v.dedup();
        v
    };
    let received = if all.is_empty() {
        Value::Null
    } else {
        json!({"commits": sum("commits"), "files": sum("files"), "first": list("first"), "left": list("left"), "restart": all.iter().any(|r| r["restart"] == true)})
    };
    let mut look = Vec::new();
    if let Some(w) = swap::waiting(root) {
        look.push(json!({"code": "receive_stopped", "detail": w}));
    }
    if let Some(files) = theirs(root, &s) {
        look.push(json!({"code": "receive_theirs", "count": files.len(), "paths": files, "time": s["theirs"]["time"]}));
    }
    if s["refused"]["why"].is_string() && matches!(every(root), Ok(Some(_))) {
        look.push(json!({"code": "receive_refused", "time": s["refused"]["since"], "detail": s["refused"]["why"]}));
    }
    (received, look)
}
