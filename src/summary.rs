//! `seogo summary`: what was written in a day or some days, and whether it is
//! committed and pushed, for a person to read.
//!
//! It only reads, without a lock, and asks a server only for the check of the folder: the audit log, the notes
//! about commits and syncs ([`crate::runs`]), the call log and git. The result
//! is JSON with codes and numbers; [`text`] makes the sentences.
//!
//! What cannot be read is `null` and named in `unknown`, so that it does not look
//! like nothing. What is known not to be there (no repository, no remote, no call log) is said
//! in its own place, not in `unknown`: that would be a warning every day.

mod before;
pub mod text;

use crate::accept_log::Accept;
use crate::config::Config;
use crate::store::Workspace;
use crate::util::{self, value_str};
use crate::{accept_log, accept_place, calllog, commit, git, runs, saver, txn};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

/// All git commands together may take this long: on a busy hard disk one alone
/// can take minutes, and a summary without git is better than none.
const GIT_LIMIT: Duration = Duration::from_secs(120);
const DAY: i64 = 86_400;
/// A run without an end that began longer ago was stopped; before that it may
/// still run.
const STILL_RUNS: i64 = 3600;
/// Most left out files that are compared by their line ends.
const MAX_COMPARED: usize = 20;

/// The time a summary is about, in seconds since 1970: from (included), to (not).
pub type Period = (i64, i64);

/// One day by the clock of the workspace, or the last `days` (1 when not given).
pub fn period(date: Option<&str>, days: Option<u32>, utc_offset_hours: i32, now: i64) -> Result<Period, String> {
    let Some(date) = date else {
        // also what is written in this second
        return Ok((now - i64::from(days.unwrap_or(1)) * DAY, now + 1));
    };
    let n = |r: std::ops::Range<usize>| date.get(r).and_then(|x| x.parse::<i64>().ok());
    let day = match (util::is_date(date), n(0..4), n(5..7), n(8..10)) {
        (true, Some(y), Some(m), Some(d)) => util::days_from_civil(y, m, d) * DAY - i64::from(utc_offset_hours) * 3600,
        _ => return Err(format!("--date must be YYYY-MM-DD, got {date:?}")),
    };
    if day > now { Err(format!("{date} has not begun yet")) } else { Ok((day, day + DAY)) }
}

/// Why there is no summary, when the settings `file` cannot be used. Its error shows a
/// line of the file, which may be about somebody private, and a daily job posts what it is told.
pub fn no_settings(root: &Path, file: &Path, error: String) -> String {
    if !file.is_file() {
        return error;
    }
    if let Some(why) = crate::setup::too_old(root) {
        return why;
    }
    let line = error.split_once("at line ").map(|(_, r)| r.chars().take_while(char::is_ascii_digit).collect::<String>()).unwrap_or_default();
    let at = if line.is_empty() { String::new() } else { format!(" (line {line})") };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    format!("{name} cannot be used{at}, so there is no summary; run `seogo check` on this computer to see what is wrong")
}

/// Only what somebody should look at (`--needs-look`): `attention` and `unknown` as in the summary,
/// without what a person chose, or what has worked again. `needs_look` is false when nothing is left
/// and all of it is known.
pub fn to_look_at(ws: &Workspace, period: Period) -> Result<Value, String> {
    Ok(only_to_look_at(&collect_with(ws, period, true)?))
}

fn only_to_look_at(v: &Value) -> Value {
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    // how this computer is set up is for `seogo doctor`: the same every week is no news
    const NOT_THESE: [&str; 6] = ["server_token", "room_token", "autostart", "server_off", "commit_running", "sync_running"];
    let all = list("attention").into_iter().filter(|a| !NOT_THESE.iter().any(|c| a["code"] == *c) && a["worked_later"].is_null());
    // warnings can be there on purpose: they are said beside something else, and are no reason alone
    let (warnings, mut look): (Vec<Value>, Vec<Value>) = all.partition(|a| a["code"] == "check_warnings");
    // neither the lists of what was written, nor that no run was noted yet
    const ABOUT_LOOK: [&str; 9] = ["audit", "waiting", "kept_aside", "memory", "runs", "skipped", "uncommitted", "push", "check"];
    let left_out = |u: &Value| u["why"] == "no_runs" || u["why"] == "noted_since";
    let unknown: Vec<Value> = list("unknown").into_iter().filter(|u| ABOUT_LOOK.iter().any(|w| u["what"] == *w) && !left_out(u)).collect();
    let needs = !look.is_empty() || !unknown.is_empty();
    if needs {
        look.extend(warnings);
    }
    let count = look.len();
    let mut out = json!({"needs_look": needs, "count": count, "attention": look, "unknown": unknown});
    for k in ["schema", "seogo", "workspace", "from", "to", "utc_offset_hours", "check"] {
        out[k] = v[k].clone();
    }
    out
}

/// The same when the folder cannot be read at all.
pub fn cannot_look(error: String) -> Value {
    json!({"schema": 1, "seogo": crate::util::version(), "needs_look": true, "count": 0, "attention": [], "unknown": [{"what": "folder", "why": "error", "detail": error}]})
}

/// Memories that somebody should tidy up: only how many, and none that is private.
fn to_tidy(ws: &Workspace) -> Result<Option<Value>, String> {
    if ws.memory()?.is_none() {
        return Ok(None);
    }
    let v = crate::migrate::review(ws, None, 7)?;
    let [expired, duplicates] = ["expired", "duplicates"].map(|k| v[k].as_array().map_or(0, Vec::len));
    Ok((expired + duplicates > 0).then(|| json!({"code": "memory_tidy", "count": expired + duplicates, "expired": expired, "duplicates": duplicates})))
}

/// The summary as JSON.
pub fn collect(ws: &Workspace, period: Period) -> Result<Value, String> {
    collect_with(ws, period, false)
}

/// `for_look`: for [`to_look_at`], which checks the folder itself when no server says how it is, and
/// looks at the memories too.
fn collect_with(ws: &Workspace, (from, to): Period, for_look: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    let root = &ws.root;
    let now = util::now_secs();
    let within = |t: i64| from <= t && t < to;
    let mut unknown = Unknown::default();
    let time = |t: i64| util::rfc3339(t * 1000);
    let mut out = json!({
        "schema": 1, "seogo": crate::util::version(), "workspace": util::display_path(root),
        "from": time(from), "to": time(to), "utc_offset_hours": cfg.settings.utc_offset_hours, "attention": [],
    });

    let log = &cfg.write.audit_log;
    // without a log nothing is known, but where nobody wrote yet there is nothing to know
    let no_log = !root.join(log).is_file();
    let never = no_log && !unknown.or("audit", before::wrote(ws, &cfg).map(Some)).unwrap_or(true);
    if no_log && !never && !unknown.has("audit") {
        unknown.add("audit", "no_audit_log", format!("there is no audit log ({log}) on this computer"));
    }
    // before the audit log: a write that is saved meanwhile is in one of them
    let (waiting, answered) = unknown.or("waiting", waiting(root, now));
    let entries = unknown.or("audit", entries(&root.join(log)));
    // it counts for the day it was answered on, also when it is saved after the
    // summary of that day
    let saved: HashSet<&str> = entries.iter().filter_map(|e| e["op"].as_str()).collect();
    let answered = answered.iter().filter(|e| e["op"].as_str().is_none_or(|op| !saved.contains(op)));
    let part: Vec<&Value> = entries.iter().chain(answered).filter(|e| at(e).is_some_and(within)).collect();
    let wrote: Vec<&str> = part.iter().filter(|e| !own(e)).filter_map(|e| e["tool"].as_str()).collect();
    if unknown.has("audit") {
        for k in ["writes", "pages", "memory", "other"] {
            out[k] = Value::Null;
        }
    } else {
        written(&part, &mut out);
    }
    if cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite") {
        // its entries are not in the audit log
        out["memory"] = unknown.or("memory", database(ws, within));
    }

    let repository = is_repository(root);
    let runs = all_runs(root, &entries, &mut unknown);
    if repository {
        noted_since(&cfg, &runs, &entries, from, &mut unknown);
    }
    let mut git = if repository {
        git::within(GIT_LIMIT, || in_git(ws, &entries, never, from, within, &mut unknown))
    } else {
        InGit { push: no_push("no_repository"), ..Default::default() }
    };
    if let Err(e) = local_json(root, "commit-failed.json") {
        unknown.add("runs", "error", e);
    }
    let state = local_json(root, "commit-state.json");
    let state_known = state.is_ok();
    let state = unknown.or("skipped", state);
    let left = git::within(GIT_LIMIT / 4, || left_out(root, &cfg, &state, &runs, git.uncommitted.as_ref(), within));
    // a note of a run names only the first files
    let cut = |r: &&Run| r.skipped_count > r.skipped.len() && r.skipped.iter().all(|s| s["why"] != commit::NOT_IN_PATHS);
    if let Some(most) = runs.iter().filter(|r| r.is_in(within)).filter(cut).map(|r| r.skipped_count).max().filter(|n| *n > left.len()) {
        let u = unknown.add("skipped", "only_first_named", format!("one run left out {most} files; its note names only the first of them"));
        u["count"] = json!(most);
    }
    // as they are now, whatever time this is about
    out["waiting"] = if unknown.has("waiting") { Value::Null } else { waiting };
    let kept = unknown.or("kept_aside", kept_aside(root));
    out["kept_aside"] = if unknown.has("kept_aside") { Value::Null } else { json!(kept) };
    let mut attention = failed(root, &runs, now, within);
    if out["waiting"]["late"] == true {
        attention.push(json!({"code": "waiting", "count": out["waiting"]["writes"], "time": out["waiting"]["oldest"]}));
    }
    if kept > 0 {
        attention.push(json!({"code": "kept_aside", "count": kept}));
    }
    attention.extend(look_at(&left, &git, now));
    attention.extend(mirror(root));
    let (received, look) = crate::receive::summary(root, within);
    out["received"] = received;
    attention.extend(look);
    if let Some((commands, rooms)) = crate::connect::to_tell(ws, None) {
        attention.push(json!({"code": "chats_old_name", "count": rooms.len(), "detail": commands.join(", ")}));
    }
    let mut check = check(ws);
    if for_look {
        if check["state"] != "now" {
            match crate::tools::check(ws) {
                Ok(v) => check = with(found(&v), "now"),
                Err(e) => drop(unknown.add("check", "error", e)),
            }
        }
        attention.extend(unknown.or("memory", to_tidy(ws)));
    }
    for (code, n, first, hidden) in
        [("check_errors", "errors", "first_errors", "private_errors"), ("check_warnings", "warnings", "first_warnings", "private_warnings")]
    {
        if check[n].as_u64().is_some_and(|n| n > 0) {
            attention.push(json!({"code": code, "count": check[n], "first": check[first], "private": check[hidden]}));
        }
    }
    let setup = crate::setup::load(root).ok().flatten();
    let can_fix = crate::mend::quick(ws, &cfg, setup.as_ref());
    attention.extend(can_fix.iter().map(|f| json!({"code": f["code"], "count": f["count"]})));
    // the two that git is asked for; as many as `seogo doctor --fix` shows
    let late = attention.iter().any(|a| a["code"] == "not_committed");
    let by_git = || crate::mend::by_git(ws, &cfg, setup.as_ref(), late, check["git_files"].as_array());
    let too_old = setup.as_ref().is_some_and(|s| s.needs_newer().is_some());
    out["fixable"] = json!(if too_old { 0 } else { can_fix.len() + git::within(GIT_LIMIT / 4, by_git) });
    out["check"] = check;
    out["attention"] = json!(attention);
    out["repository"] = json!(repository);
    out["commits"] = json!(git.commits.take());
    out["uncommitted"] = git.uncommitted.map_or(Value::Null, |u| json!({"files": u.files.len(), "writes": u.writes, "oldest": u.oldest.map(time)}));
    out["skipped"] = if state_known { json!(left) } else { Value::Null };
    out["push"] = git.push;
    for k in ["calls", "failures", "slow"] {
        out[k] = Value::Null;
    }
    match calllog::default_dir() {
        // someone chose that
        None => out["calls"] = json!({"why": "off"}),
        Some(_) if from < now - calllog::KEEP_DAYS * DAY => {
            let u = unknown.add("calls", "calls_since", format!("the call log goes back {} days", calllog::KEEP_DAYS));
            u["count"] = json!(calllog::KEEP_DAYS);
        }
        Some(dir) => match calls(&dir, root, from, to) {
            Err(e) => {
                unknown.add("calls", "error", e);
            }
            Ok(c) if !c.logged && wrote.iter().any(|t| is_logged(t)) => {
                unknown.add("calls", "no_calls", "there is no call log of this time".into());
            }
            Ok(c) if !c.logged && !wrote.is_empty() => out["calls"] = json!({"why": "not_logged"}),
            Ok(c) => {
                out["calls"] = json!({"why": null});
                (out["failures"], out["slow"]) = (c.failures, c.slow);
            }
        },
    }
    out["unknown"] = json!(unknown.0);
    // the summary is posted where others read it: whatever an error names, it is nothing private
    if let Some(names) = crate::private::Names::of(root, &cfg) {
        ["attention", "skipped", "unknown", "check", "received"].iter().for_each(|k| names.leave_out(&mut out[*k]));
    }
    Ok(out)
}

/// What could not be read: `{what, why, detail}`. `why` is a code, for which the
/// text has a sentence, or `error` when only `detail` says it.
#[derive(Default)]
struct Unknown(Vec<Value>);

impl Unknown {
    fn add(&mut self, what: &str, why: &str, detail: String) -> &mut Value {
        self.0.push(json!({"what": what, "why": why, "detail": detail}));
        let last = self.0.len() - 1;
        &mut self.0[last]
    }
    fn has(&self, what: &str) -> bool {
        self.0.iter().any(|u| u["what"] == what)
    }
    fn or<T: Default>(&mut self, what: &str, r: Result<T, String>) -> T {
        r.unwrap_or_else(|e| {
            self.add(what, "error", e);
            T::default()
        })
    }
}

// ------------------------------------------------------------------ audit log

/// The audit log without writes that were rolled back.
fn entries(log: &Path) -> Result<Vec<Value>, String> {
    let mut all: Vec<Value> = crate::audit::text(log)?.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let back: HashSet<String> = all.iter().filter(|e| e["rolled_back"] == true).filter_map(|e| e["txn"].as_str().map(String::from)).collect();
    all.retain(|e| e["rolled_back"] != true && !e["txn"].as_str().is_some_and(|t| back.contains(t)));
    Ok(all)
}

/// When a write was answered; its files may have come later.
fn at(e: &Value) -> Option<i64> {
    util::rfc3339_secs(e["accepted_at"].as_str().or(e["time"].as_str())?)
}

/// An entry that seogo made about its own work, not a write of a room.
fn own(e: &Value) -> bool {
    !e["pulled"].is_null() || matches!(e["tool"].as_str(), None | Some("scheduled_commit" | "sync" | "receive"))
}

/// Who wrote how much, and which pages and memory entries.
fn written(entries: &[&Value], out: &mut Value) {
    let mut rooms: BTreeMap<String, (usize, BTreeMap<String, usize>)> = BTreeMap::new();
    let (mut created, mut changed) = (Vec::new(), BTreeMap::<String, usize>::new());
    let (mut moved, mut archived) = (Vec::new(), Vec::new());
    let (mut added, mut updated, mut forgotten, mut owners) = (0, 0, 0, BTreeSet::new());
    let (mut nodes, mut resources, mut sources) = (0, 0, 0);
    let mut total = 0;
    for e in entries.iter().filter(|e| !own(e)) {
        let tool = value_str(&e["tool"]);
        let target = value_str(&e["targets"][0]);
        total += 1;
        let room = rooms.entry(value_str(&e["room"])).or_default();
        room.0 += 1;
        *room.1.entry(tool.clone()).or_default() += 1;
        match tool.as_str() {
            "wiki_page_create" => created.push(target),
            "wiki_page_update" => *changed.entry(target).or_default() += 1,
            "wiki_page_move" => moved.push(json!({"from": e["targets"][1], "to": target})),
            "wiki_page_archive" => archived.push(target),
            "wiki_ingest" => sources += 1,
            t if t.starts_with("memory_") => {
                match t {
                    "memory_add" => added += 1,
                    "memory_forget" => forgotten += 1,
                    _ => updated += 1,
                }
                owners.insert(target);
            }
            t if t.starts_with("node_") => nodes += 1,
            t if t.starts_with("resource_") => resources += 1,
            _ => {}
        }
    }
    // a new page is new, however often it was written after that
    changed.retain(|p, _| !created.contains(p));
    let mut changed: Vec<(String, usize)> = changed.into_iter().collect();
    changed.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let mut rooms: Vec<_> = rooms.into_iter().collect();
    rooms.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    let rooms: Vec<Value> = rooms.into_iter().map(|(room, (n, tools))| json!({"room": room, "count": n, "tools": tools})).collect();
    out["writes"] = json!({"total": total, "rooms": rooms});
    let changed: Vec<Value> = changed.into_iter().map(|(p, n)| json!({"path": p, "writes": n})).collect();
    out["pages"] = json!({"created": created, "changed": changed, "moved": moved, "archived": archived});
    out["memory"] = json!({"added": added, "updated": updated, "archived": forgotten, "owners": owners.len(), "in_rooms": true});
    out["other"] = json!({"nodes": nodes, "resources": resources, "sources": sources});
}

/// The same for the entries of a sqlite store, by their own times.
fn database(ws: &Workspace, within: impl Fn(i64) -> bool) -> Result<Value, String> {
    let (mut added, mut updated, mut archived, mut owners) = (0, 0, 0, BTreeSet::new());
    let items = ws.memory()?.map(|s| s.backend.all()).transpose()?.unwrap_or_default();
    let is_in = |t: &str| util::rfc3339_secs(t).is_some_and(&within);
    for m in items {
        match (is_in(&m.created), is_in(&m.updated)) {
            (true, _) => added += 1,
            (_, true) if m.status == crate::memory::ARCHIVED => archived += 1,
            (_, true) => updated += 1,
            _ => continue,
        }
        owners.insert(m.owner);
    }
    Ok(json!({"added": added, "updated": updated, "archived": archived, "owners": owners.len(), "in_rooms": false}))
}

// ------------------------------------------------------------------ answered writes

/// Writes that were answered and are not in the files yet. `late`: they should
/// be, or no server is there that will save them. Also what the audit log will
/// say of each.
fn waiting(root: &Path, now: i64) -> Result<(Value, Vec<Value>), String> {
    if let Some(damaged) = saver::damaged_note(root) {
        return Err(damaged);
    }
    let Some(mark) = accept_place::mark(root)? else { return Ok((json!({"writes": 0, "oldest": null, "late": false}), Vec::new())) };
    let log = accept_log::read(&mark.log)?;
    if let Some((file, n)) = log.damaged.first() {
        return Err(format!("{n} damaged line(s) in {}", util::display_path(file)));
    }
    let left = || log.writes.iter().filter(|w| w.done.is_none());
    let oldest = left().filter_map(|w| util::rfc3339_secs(&w.write.at)).min();
    let late = oldest.is_some_and(|t| !accept_place::owned(&mark) || now - t > saver::late_after(root));
    let entry = |w: &Accept| json!({"op": w.op, "accepted_at": w.at, "room": w.room, "tool": w.tool, "targets": w.targets});
    let entries = left().map(|w| entry(&w.write)).collect();
    Ok((json!({"writes": left().count(), "oldest": oldest.map(|t| util::rfc3339(t * 1000)), "late": late}), entries))
}

/// Answered writes that are not in the files because someone else changed the
/// same lines, until a person settles them.
fn kept_aside(root: &Path) -> Result<usize, String> {
    match std::fs::read_dir(saver::conflicts_dir(root)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("conflicts: {e}")),
        _ => Ok(saver::conflicts(root).len()),
    }
}

// ------------------------------------------------------------------ runs

/// A commit or a sync, of a person, of a nightly job or of the server.
struct Run {
    sync: bool,
    /// The daily commit of a server, which is in the audit log.
    daily: bool,
    at: i64,
    ended: Option<i64>,
    /// It was to push too.
    push: bool,
    /// When it ended, no commit was left that is only on this PC.
    all_pushed: bool,
    /// None: it did not end, or not yet.
    ok: Option<bool>,
    error: String,
    skipped: Vec<Value>,
    /// With those that are not named.
    skipped_count: usize,
}

impl Run {
    /// A run belongs to the time in which it began and to that in which it ended.
    /// One without an end has no other moment than when it is sure that it was
    /// stopped: the summary right after it says that it may still run, and the
    /// one of the next night, which begins after it, that it was stopped.
    fn is_in(&self, within: impl Fn(i64) -> bool) -> bool {
        within(self.at) || within(self.ended.unwrap_or(self.at + STILL_RUNS))
    }
}

fn all_runs(root: &Path, entries: &[Value], unknown: &mut Unknown) -> Vec<Run> {
    let noted = unknown.or("runs", runs::read(root));
    let mut all: Vec<Run> = noted.iter().filter_map(|r| run(r, r["cmd"] == "sync", &r["time"], &r["ended"])).collect();
    // the daily commit of a server
    let daily = entries.iter().filter(|e| e["tool"] == "scheduled_commit");
    all.extend(daily.filter_map(|e| run(&e["result"], false, &e["time"], &e["time"])));
    all.sort_by_key(|r| r.at);
    all
}

/// Versions before the notes left none, and old notes go away: a failure before
/// the first note is not known, when there was something to commit by then.
fn noted_since(cfg: &Config, runs: &[Run], entries: &[Value], from: i64, unknown: &mut Unknown) {
    let first = runs.iter().filter(|r| !r.daily).map(|r| r.at).min();
    // a server commits here, and nobody else: that is in the audit log
    let by_server = first.is_none() && cfg.commit.schedule.is_some() && runs.iter().any(|r| r.at >= from);
    if by_server || unknown.has("runs") || first.is_some_and(|t| t <= from) {
        return;
    }
    if entries.iter().filter_map(at).any(|t| first.is_none_or(|first| t < first)) {
        match first.map(|t| util::rfc3339(t * 1000)) {
            None => {
                unknown.add("runs", "no_runs", "no commit or sync was noted on this computer yet".into());
            }
            Some(t) => unknown.add("runs", "noted_since", format!("commits and syncs are noted since {t}"))["time"] = json!(t),
        }
    }
}

fn run(v: &Value, sync: bool, time: &Value, ended: &Value) -> Option<Run> {
    let skipped = v["skipped"].as_array().cloned().unwrap_or_default();
    let skipped_count = v["skipped_count"].as_u64().map_or(skipped.len(), |n| n as usize);
    let secs = |t: &Value| t.as_str().and_then(util::rfc3339_secs);
    Some(Run {
        sync,
        daily: time == ended && v["id"].is_null(),
        at: secs(time)?,
        ended: secs(ended),
        push: v["push"] == true,
        all_pushed: v["pushed"] == true || v["outgoing"] == 0,
        ok: v["ok"].as_bool(),
        error: value_str(&v["error"]),
        skipped,
        skipped_count,
    })
}

/// Runs that failed or did not end: the same error is said once.
fn failed(root: &Path, runs: &[Run], now: i64, within: impl Fn(i64) -> bool + Copy) -> Vec<Value> {
    struct Same<'a> {
        code: &'a str,
        push: bool,
        error: &'a str,
        first: i64,
        count: u64,
        last: i64,
        worked: Option<i64>,
    }
    let mut out: Vec<Same> = Vec::new();
    for r in runs.iter().filter(|r| r.ok != Some(true) && r.is_in(within)) {
        let code = match (r.ok, r.sync) {
            (None, true) if r.at >= now - STILL_RUNS => "sync_running",
            (None, false) if r.at >= now - STILL_RUNS => "commit_running",
            (None, true) => "sync_unfinished",
            (None, false) => "commit_unfinished",
            (_, true) => "sync_failed",
            (_, false) => "commit_failed",
        };
        // a sync commits too; one that does not push does not make up for a push that failed
        let makes_up = |x: &&Run| x.at > r.at && x.ok == Some(true) && (x.sync || !r.sync) && (x.all_pushed || !r.push);
        let worked = runs.iter().find(makes_up).map(|x| x.at);
        match out.iter_mut().find(|s| s.code == code && s.push == r.push && s.error == r.error) {
            Some(same) => {
                same.count += 1;
                same.last = r.at;
                same.worked = worked;
            }
            None => out.push(Same { code, push: r.push, error: &r.error, first: r.at, count: 1, last: r.at, worked }),
        }
    }
    let time = |t: i64| util::rfc3339(t * 1000);
    let mut out: Vec<Value> = out
        .into_iter()
        .map(|s| json!({"code": s.code, "push": s.push, "time": time(s.first), "detail": s.error, "count": s.count, "last": time(s.last), "worked_later": s.worked.map(time)}))
        .collect();
    // of a version that did not note its runs; the note is there until a commit works
    if let Some(f) = commit::last_failure(root) {
        let error = value_str(&f["error"]);
        let last = f["last"].as_str().and_then(util::rfc3339_secs);
        // (the server notes its commit a moment after it)
        let known = |last: i64| runs.iter().any(|r| r.ok == Some(false) && r.at <= last + 60 && r.ended.is_some_and(|e| last <= e + 60));
        if last.is_some_and(|t| within(t) && !known(t)) {
            out.push(json!({"code": "commit_failed", "time": f["first"], "detail": error, "count": f["count"], "last": f["last"], "worked_later": null}));
        }
    }
    out
}

// ------------------------------------------------------------------ git

#[derive(Default)]
struct InGit {
    /// None: not known, or no repository. The same for the others.
    commits: Option<Vec<Value>>,
    uncommitted: Option<Uncommitted>,
    push: Value,
}

struct Uncommitted {
    kept_out: Vec<String>,
    /// With when seogo first wrote each of them.
    files: BTreeMap<String, Option<i64>>,
    writes: usize,
    oldest: Option<i64>,
}

/// Whether the workspace is in a git repository. Asked without git, whose errors
/// are in the language of the person: that there is none is no error here.
fn is_repository(root: &Path) -> bool {
    let full = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    std::env::var_os("GIT_DIR").is_some() || full.ancestors().any(|p| p.join(".git").exists())
}

/// Nothing is pushed from here, and why: `no_repository`, `no_remote`,
/// `no_upstream` (there is a remote, but the branch is not connected to it) or
/// `detached` (no branch is checked out).
fn no_push(why: &str) -> Value {
    json!({"upstream": null, "why": why, "outgoing": null, "last": null})
}

/// Where the commits go; the error says that it is not known.
fn push(root: &Path) -> Result<Value, String> {
    let ask = |args: &[&str]| match git::git(root, args) {
        Err(e) if e.stopped() => Err(e),
        r => Ok(r.ok()),
    };
    if ask(&["symbolic-ref", "-q", "HEAD"])?.is_none() {
        return Ok(no_push("detached"));
    }
    let Some(up) = ask(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])? else {
        let remotes = git::git(root, &["remote"])?;
        return Ok(no_push(if remotes.is_empty() { "no_remote" } else { "no_upstream" }));
    };
    let (n, last) = pushes(root, &up)?;
    Ok(json!({"upstream": up, "why": null, "outgoing": n, "last": last}))
}

/// What git knows, the quick questions first.
/// `never`: seogo wrote nothing here yet, so a log that is not there is not missed.
fn in_git(ws: &Workspace, entries: &[Value], never: bool, from: i64, within: impl Fn(i64) -> bool, unknown: &mut Unknown) -> InGit {
    let mut out = InGit::default();
    let root = &ws.root;
    if let Err(e) = git::git(root, &["rev-parse", "--git-dir"]) {
        for what in ["commits", "push", "uncommitted"] {
            unknown.add(what, "error", e.text.clone());
        }
        return out;
    }
    out.commits = unknown.or("commits", commits(root, from, within).map(Some));
    out.push = unknown.or("push", push(root));
    match commit::uncommitted(ws) {
        Ok(u) => {
            if let Some(note) = u.note.filter(|_| !never) {
                // no log, or one that was replaced
                let why = if unknown.has("audit") { "no_audit_log" } else { "log_replaced" };
                unknown.add("uncommitted", why, note);
            }
            let secs = |t: &Option<String>| t.as_deref().and_then(util::rfc3339_secs);
            let of = |e: &Value| {
                let files = e["files"].as_array().into_iter().flatten();
                files.filter_map(|f| u.files.get(f["path"].as_str()?)).any(|first| e["time"].as_str().and_then(util::rfc3339_secs) >= secs(first))
            };
            let writes = entries.iter().filter(|e| !own(e) && of(e)).count();
            let files: BTreeMap<_, _> = u.files.iter().map(|(p, t)| (p.clone(), secs(t))).collect();
            let oldest = files.values().flatten().min().copied();
            out.uncommitted = Some(Uncommitted { files, kept_out: u.kept_out, writes, oldest });
        }
        Err(e) => {
            unknown.add("uncommitted", "error", e);
        }
    }
    out
}

/// The commits of `seogo commit`, also those pulled from other PCs, oldest first, by the author's time: a rebase
/// keeps it. From git alone: a rebase gives the commits that a note of a run
/// names new ids, so one that is not found is not lost.
fn commits(root: &Path, from: i64, within: impl Fn(i64) -> bool) -> Result<Vec<Value>, String> {
    let own = util::regex(r"^seogo: \S+ changes \(\d+ audit entries, (\d+) files\)").map_err(|e| e.to_string())?;
    let since = format!("--since={}", util::rfc3339(from * 1000));
    let text = git::git_names(root, &["log", "-z", &since, "--format=%h%x01%at%x01%s"])?;
    let mut out: Vec<(i64, Value)> = Vec::new();
    for c in &text {
        let c: Vec<&str> = c.splitn(3, '\x01').collect();
        let [id, t, subject] = c[..] else { continue };
        let Ok(t) = t.parse::<i64>() else { continue };
        if let Some(m) = own.captures(subject).filter(|_| within(t)) {
            out.push((t, json!({"commit": id, "time": util::rfc3339(t * 1000), "files": m[1].parse::<u64>().unwrap_or(0)})));
        }
    }
    out.sort_by_key(|(t, _)| *t);
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// How many commits are not on `up` (as it was at the last fetch or push), and
/// when this PC last pushed.
fn pushes(root: &Path, up: &str) -> Result<(usize, Option<String>), String> {
    let n = git::git(root, &["rev-list", "--count", "@{u}..HEAD"])?.parse().map_err(|e| format!("git rev-list: {e}"))?;
    let by_push = util::regex(r"(?m)@\{(\d+)\}\t.*\bby push$").map_err(|e| e.to_string())?;
    // the notes of git go back some weeks; there may be none
    let log = git::git(root, &["log", "-g", "-n", "200", "--date=unix", "--format=%gd%x09%gs", up, "--"]).unwrap_or_default();
    let last = by_push.captures(&log).and_then(|m| m[1].parse::<i64>().ok()).map(|t| util::rfc3339(t * 1000));
    Ok((n, last))
}

// ------------------------------------------------------------------ left out files

/// The reasons of `seogo commit` ([`crate::commit`]), as codes.
const WHY: &[(&str, &str)] = &[
    ("changed by someone else between two seogo writes", "changed_between"),
    ("changed by someone else after seogo wrote it", "changed_after"),
    ("had uncommitted changes before seogo wrote it", "changed_before"),
    ("other content is staged for it in the index", "staged"),
    (commit::KEPT_OUT, "kept_out"),
];

/// A file of `.seogo/local`; null when there is none.
fn local_json(root: &Path, name: &str) -> Result<Value, String> {
    match std::fs::read(txn::local_dir(root).join(name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(e) => Err(format!("{name}: {e}")),
        Ok(t) => serde_json::from_slice(&t).map_err(|e| format!("{name}: {e}")),
    }
}

/// Files that are left out now, and those the runs of this time left out.
fn left_out(root: &Path, cfg: &Config, state: &Value, runs: &[Run], uncommitted: Option<&Uncommitted>, within: impl Fn(i64) -> bool + Copy) -> Vec<Value> {
    let mut files: BTreeMap<String, Value> = BTreeMap::new();
    let mut add = |path: &str, why: &Value, first: &Value, now: bool| {
        let why = value_str(why);
        if why != commit::NOT_IN_PATHS {
            let code = WHY.iter().find(|(text, _)| *text == why).map_or("other", |(_, code)| code);
            files.insert(path.into(), json!({"path": path, "why": code, "text": why, "first": first, "now": now, "suspect": null}));
        }
    };
    for r in runs.iter().filter(|r| r.is_in(within)) {
        for s in &r.skipped {
            add(&value_str(&s["path"]), &s["why"], &json!(util::rfc3339(r.at * 1000)), false);
        }
    }
    for (path, s) in &commit::commit_skipped(root) {
        // someone may have committed it since
        let now = uncommitted.is_none_or(|u| u.files.contains_key(path) || u.kept_out.contains(path));
        add(path, &s["why"], &s["first"], now);
    }
    let mut files: Vec<Value> = files.into_values().collect();
    let made = |p: &str| cfg.wiki.as_ref().is_some_and(|w| [&w.index, &w.log].into_iter().flatten().any(|f| f == p));
    for f in files.iter_mut().filter(|f| f["now"] == true).take(MAX_COMPARED) {
        let path = value_str(&f["path"]);
        if made(&path) {
            f["suspect"] = json!("generated");
        } else if only_line_ends(root, &path, &state["pending"][&path]) {
            f["suspect"] = json!("line_ends");
        }
    }
    files
}

/// Whether a left out file is what seogo wrote but for its line ends, which git
/// writes anew in a checkout or a rebase. `noted`: what the commit remembered.
fn only_line_ends(root: &Path, path: &str, noted: &Value) -> bool {
    let (Ok(now), Some(after)) = (std::fs::read(root.join(path)), noted["after"].as_str()) else { return false };
    if txn::sha256(&now) != after {
        let text = String::from_utf8_lossy(&now).replace("\r\n", "\n");
        return [text.replace('\n', "\r\n"), text].iter().any(|t| txn::sha256(t.as_bytes()) == after);
    }
    // seogo's last text: is what was there before it from HEAD?
    let starts: Vec<Option<String>> = noted["starts"].as_array().into_iter().flatten().map(|v| v.as_str().map(String::from)).collect();
    let Ok(head) = git::tree_blobs(root, "HEAD", &[path]) else { return false };
    head.get(path).is_some_and(|(_, blob)| git::starts_with_head(root, path, &starts, &now, blob).unwrap_or(false))
}

/// How long the server may take for the check: a summary is not to wait for a
/// disk that has to be read whole.
const CHECK_LIMIT: Duration = Duration::from_secs(5);

/// What the check of the folder says, asked of the server that runs for it: it
/// has read the folder already. `state`: `now`; `last` (what it found before,
/// at `time`), when it does not answer in time; `none`, with `why` (`refused`: it has
/// another version or token than this command).
fn check(ws: &Workspace) -> Value {
    checked(crate::client::call(ws, "workspace_check", &serde_json::Map::new(), crate::client::Caller::Command, CHECK_LIMIT), last_check(&ws.root))
}

fn checked(answer: Result<crate::client::Reach, String>, last: Option<Value>) -> Value {
    use crate::client::Reach;
    let why = match answer {
        Ok(Reach::Answer { is_error: false, text, .. }) => match serde_json::from_str::<Value>(&text) {
            Ok(v) if v["errors"].is_array() => return with(found(&v), "now"),
            _ => "no_answer",
        },
        Ok(Reach::NoServer) => "no_server",
        Ok(Reach::Refused { .. }) => "refused",
        _ => "no_answer",
    };
    // without a server nobody has looked since
    match last.filter(|_| why == "no_answer") {
        Some(v) => with(v, "last"),
        None => json!({"state": "none", "why": why}),
    }
}

fn with(mut v: Value, state: &str) -> Value {
    v["state"] = json!(state);
    v
}

/// How many errors and warnings a check found, and the first of them. Of those about
/// private memory (`private` of the check) only the number: this is posted, and kept.
fn found(v: &Value) -> Value {
    const FIRST: usize = 3;
    let of = |k: &str| v[k].as_array().map(Vec::as_slice).unwrap_or_default();
    // (a check that does not tell them apart shows none)
    let shown = |k: &str| -> Vec<&Value> {
        let Some(private) = v["private"][k].as_array() else { return Vec::new() };
        of(k).iter().enumerate().filter(|(i, _)| !private.iter().any(|p| p.as_u64() == Some(*i as u64))).map(|(_, t)| t).collect()
    };
    let mut out = json!({"time": util::now_rfc3339(), "git_files": v["git_files"]});
    for k in ["errors", "warnings"] {
        let shown = shown(k);
        out[k] = json!(of(k).len());
        out[format!("private_{k}")] = json!(of(k).len() - shown.len());
        out[format!("first_{k}")] = json!(shown.into_iter().take(FIRST).collect::<Vec<_>>());
    }
    out
}

const LAST_CHECK: &str = "check-last.json";

/// The server keeps what its last check found, for a summary that cannot wait for a new one.
pub(crate) fn note_check(root: &Path, v: &Value) {
    let _ = txn::local_folder(root, &[], true).and_then(|d| util::replace_file(&d.join(LAST_CHECK), found(v).to_string().as_bytes()));
}

fn last_check(root: &Path) -> Option<Value> {
    local_json(root, LAST_CHECK).ok().filter(|v| v["private_errors"].is_u64() && v["private_warnings"].is_u64())
}

/// What the last run of the mirror left undone.
fn mirror(root: &Path) -> Vec<Value> {
    let Some(last) = crate::setup::last_mirror(root) else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(e) = last["error"].as_str() {
        out.push(json!({"code": "mirror_failed", "count": last["left"].as_u64().unwrap_or(0).max(1), "time": last["time"], "detail": e}));
    }
    if last["differ"].as_u64().is_some_and(|n| n > 0) {
        out.push(json!({"code": "mirror_differ", "count": last["differ"], "time": last["time"]}));
    }
    out
}

/// What a person should look at, besides the runs that failed. Each has a `count`.
fn look_at(left: &[Value], git: &InGit, now: i64) -> Vec<Value> {
    let mut out = Vec::new();
    let left: Vec<&Value> = left.iter().filter(|f| f["now"] == true).collect();
    for kind in ["generated", "line_ends"] {
        let paths: Vec<&Value> = left.iter().filter(|f| f["suspect"] == kind).map(|f| &f["path"]).collect();
        if !paths.is_empty() {
            out.push(json!({"code": "skipped_suspect", "suspect": kind, "count": paths.len(), "paths": paths}));
        }
    }
    // left out on purpose, or because somebody else changed them
    for code in ["skipped", "kept_out"] {
        let these = left.iter().filter(|f| f["suspect"].is_null() && (f["why"] == "kept_out") == (code == "kept_out"));
        let paths: Vec<&Value> = these.map(|f| &f["path"]).collect();
        if !paths.is_empty() {
            out.push(json!({"code": code, "count": paths.len(), "paths": paths}));
        }
    }
    // those that are left out are named above
    let files = git.uncommitted.iter().flat_map(|u| &u.files).filter(|(p, _)| !left.iter().any(|f| f["path"] == p.as_str()));
    let old: Vec<i64> = files.filter_map(|(_, t)| *t).filter(|t| *t < now - DAY).collect();
    if let Some(t) = old.iter().min() {
        out.push(json!({"code": "not_committed", "count": old.len(), "time": util::rfc3339(t * 1000)}));
    }
    match git.push["why"].as_str() {
        Some(why @ ("no_upstream" | "detached")) => out.push(json!({"code": why, "count": 1})),
        _ => match git.push["outgoing"].as_u64().unwrap_or(0) {
            0 => {}
            n => out.push(json!({"code": "not_pushed", "count": n})),
        },
    }
    out
}

// ------------------------------------------------------------------ call log

/// Whether a write with this tool is always in the call log. `seogo memory add`
/// does its work without a log when no server runs, and the audit log has it as
/// `memory_add`, like that of a server; every other write is a logged call.
fn is_logged(tool: &str) -> bool {
    ["wiki_", "node_", "resource_", "workspace_"].iter().any(|p| tool.starts_with(p)) || matches!(tool, "memory_update" | "memory_forget")
}

struct Calls {
    /// There is a write call of this workspace in this time, or shortly before
    /// it: a call begins before its write is in the audit log.
    logged: bool,
    failures: Value,
    slow: Value,
}

/// Writes through a server that failed, by tool and error, and slow ones.
fn calls(dir: &Path, root: &Path, from: i64, to: i64) -> Result<Calls, String> {
    let here = util::display_path(root);
    let same = |w: &str| if cfg!(windows) { w.eq_ignore_ascii_case(&here) } else { w == here };
    let before = from - 600;
    let mut logged = false;
    let days = util::rfc3339(before * 1000)[..10].to_string()..=util::rfc3339(to * 1000)[..10].to_string();
    let mut failed: BTreeMap<(String, String), usize> = BTreeMap::new();
    let (mut all, mut slow, mut max) = (0, 0, 0.0_f64);
    for (_, _, file, _) in calllog::files(dir).into_iter().filter(|f| days.contains(&f.0)) {
        let text = crate::audit::text(&file)?;
        // only a finished call of a write tool has `wrote`
        for l in text.lines().filter(|l| l.contains("\"wrote\"")) {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let Some(t) = v["ts"].as_str().and_then(util::rfc3339_secs).filter(|t| before <= *t && *t < to) else { continue };
            if !v["wrote"].is_boolean() || !v["workspace"].as_str().is_some_and(same) || v["args"]["dry_run"] == true {
                continue;
            }
            logged = true;
            if t < from {
                continue;
            }
            all += 1;
            let ms = v["ms"].as_f64().unwrap_or(0.0);
            max = max.max(ms);
            slow += usize::from(ms >= calllog::SLOW_MS as f64);
            if v["ok"] == false {
                *failed.entry((value_str(&v["tool"]), value_str(&v["error"]["code"]))).or_default() += 1;
            }
        }
    }
    let mut failed: Vec<_> = failed.into_iter().collect();
    failed.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let failed: Vec<Value> = failed.into_iter().map(|((tool, code), n)| json!({"tool": tool, "code": code, "count": n})).collect();
    Ok(Calls { logged, failures: json!(failed), slow: json!({"writes": slow, "of": all, "max_ms": max.round() as u64}) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check is asked of the server, and when that takes too long, what it found before is said with its time.
    #[test]
    fn a_check_that_takes_too_long_is_the_last_one() {
        use crate::client::Reach;
        let last = || Some(json!({"time": "2026-01-05T00:00:00.000Z", "errors": 1, "warnings": 0, "first_errors": ["x"], "first_warnings": []}));
        let answer = |text: &str| Ok(Reach::Answer { version: String::new(), is_error: false, text: text.into() });
        let silent = || Ok(Reach::Silent { sent: true, why: String::new() });
        let v = checked(answer(r#"{"errors": ["a", "b", "c", "d"], "warnings": ["w"], "private": {"errors": [], "warnings": []}}"#), last());
        assert_eq!((&v["state"], &v["errors"], v["first_errors"].as_array().unwrap().len(), &v["warnings"]), (&json!("now"), &json!(4), 3, &json!(1)), "{v}");
        let v = checked(silent(), last());
        assert_eq!((&v["state"], &v["time"], &v["errors"]), (&json!("last"), &json!("2026-01-05T00:00:00.000Z"), &json!(1)), "{v}");
        assert_eq!(checked(silent(), None), json!({"state": "none", "why": "no_answer"}));
        assert_eq!(checked(Ok(Reach::NoServer), last()), json!({"state": "none", "why": "no_server"}));
        assert_eq!(checked(answer("{}"), None)["why"], "no_answer");
        let refused = Reach::Refused { why: "another version".into(), hint: "", queue: true };
        assert_eq!(checked(Ok(refused), last()), json!({"state": "none", "why": "refused"}));
    }

    /// What is about private memory is a number. A check that does not say which that is shows no text.
    #[test]
    fn what_is_private_is_only_counted() {
        let v = found(&json!({"errors": ["p", "a", "p2"], "warnings": ["w"], "private": {"errors": [0, 2], "warnings": []}}));
        assert_eq!((&v["errors"], &v["private_errors"], &v["first_errors"], &v["first_warnings"]), (&json!(3), &json!(2), &json!(["a"]), &json!(["w"])), "{v}");
        let v = found(&json!({"errors": ["p"], "warnings": []}));
        assert_eq!((&v["errors"], &v["private_errors"], &v["first_errors"]), (&json!(1), &json!(1), &json!([])), "{v}");
    }

    /// One of each kind is enough to look; what a person set up so, and what is over, is not.
    #[test]
    fn a_week_has_something_to_look_at() {
        let look = |attention: Value, unknown: Value| {
            let v = only_to_look_at(&json!({"attention": attention, "unknown": unknown}));
            (v["needs_look"] == true, v["attention"].as_array().unwrap().len())
        };
        assert_eq!(look(json!([]), json!([])), (false, 0));
        for code in [
            "commit_failed",
            "sync_failed",
            "commit_unfinished",
            "sync_unfinished",
            "waiting",
            "kept_aside",
            "skipped_suspect",
            "skipped",
            "kept_out",
            "mirror_failed",
            "mirror_differ",
            "receive_refused",
            "receive_stopped",
            "receive_theirs",
            "chats_old_name",
            "not_committed",
            "not_pushed",
            "no_upstream",
            "detached",
            "check_errors",
            "pending_memory",
            "memory_tidy",
        ] {
            assert_eq!(look(json!([{"code": code, "count": 1}, {"code": "check_warnings", "count": 1}]), json!([])), (true, 2), "{code}");
        }
        for code in ["check_warnings", "server_token", "room_token", "autostart", "server_off", "commit_running", "sync_running"] {
            assert_eq!(look(json!([{"code": code, "count": 1}]), json!([])), (false, 0), "{code}");
        }
        assert_eq!(look(json!([{"code": "sync_failed", "count": 1, "worked_later": "2026-01-02T00:00:00Z"}]), json!([])), (false, 0));
        for what in ["audit", "waiting", "kept_aside", "memory", "runs", "skipped", "uncommitted", "push", "check"] {
            assert_eq!(look(json!([]), json!([{"what": what, "why": "error"}])), (true, 0), "{what}");
        }
        for (what, why) in [("runs", "no_runs"), ("runs", "noted_since"), ("calls", "error"), ("commits", "error")] {
            assert_eq!(look(json!([]), json!([{"what": what, "why": why}])), (false, 0), "{what} {why}");
        }
    }

    #[test]
    fn a_day_is_that_of_the_workspace() {
        let now = util::rfc3339_secs("2026-01-05T14:30:00.000Z").unwrap();
        let (a, b) = period(Some("2026-01-05"), None, 9, now).unwrap();
        assert_eq!((util::rfc3339(a * 1000).as_str(), b - a), ("2026-01-04T15:00:00.000Z", DAY));
        assert_eq!(period(None, None, 9, now).unwrap(), (now - DAY, now + 1));
        assert_eq!(period(None, Some(7), 9, now).unwrap().0, now - 7 * DAY);
        assert!(period(Some("2026-01-06"), None, 9, now).unwrap_err().contains("not begun"));
        assert!(period(Some("yesterday"), None, 9, now).is_err());
    }

    /// A reason that is changed there would no longer be translated here.
    #[test]
    fn the_reasons_are_those_of_the_commit() {
        let source = include_str!("commit.rs");
        for (text, _) in WHY {
            assert!(source.contains(&format!("\"{text}\"")), "{text}");
        }
    }
}
