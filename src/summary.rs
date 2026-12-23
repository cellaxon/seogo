//! `seogo summary`: what was written in a day or some days, and whether it is
//! committed and pushed, for a person to read.
//!
//! It only reads, without a server and without a lock: the audit log, the notes
//! about commits and syncs ([`crate::runs`]), the call log and git. The result
//! is JSON with codes and numbers; [`text`] makes the sentences.
//!
//! What cannot be read is named in `unknown`, so that it does not look like
//! nothing.

pub mod text;

use crate::config::Config;
use crate::store::Workspace;
use crate::util::{self, value_str};
use crate::{calllog, commit, git, runs, txn};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

/// All git commands together may take this long: on a busy hard disk one alone
/// can take minutes, and a summary without git is better than none.
const GIT_LIMIT: Duration = Duration::from_secs(120);
const DAY: i64 = 86_400;
/// A run without an end that began longer ago was stopped.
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

/// The summary as JSON.
pub fn collect(ws: &Workspace, (from, to): Period) -> Result<Value, String> {
    let cfg = ws.config()?;
    let root = &ws.root;
    let now = util::now_secs();
    let within = |t: i64| from <= t && t < to;
    let mut unknown = Unknown::default();
    let time = |t: i64| util::rfc3339(t * 1000);
    let mut out = json!({
        "schema": 1, "seogo": env!("CARGO_PKG_VERSION"), "workspace": util::display_path(root),
        "from": time(from), "to": time(to), "utc_offset_hours": cfg.settings.utc_offset_hours, "attention": [],
    });

    let log = &cfg.write.audit_log;
    if !root.join(log).is_file() {
        unknown.add("audit", format!("there is no audit log ({log}) on this PC"));
    }
    let entries = unknown.or("audit", entries(&root.join(log)));
    let part: Vec<&Value> = entries.iter().filter(|e| at(e).is_some_and(within)).collect();
    written(&part, &mut out);
    if cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite") {
        // its entries are not in the audit log
        out["memory"] = unknown.or("memory", database(ws, within));
    }

    let runs = all_runs(root, &entries, &mut unknown);
    let mut git = git::within(GIT_LIMIT, || in_git(ws, &cfg, &entries, from, within, &mut unknown));
    let left = git::within(GIT_LIMIT / 4, || left_out(root, &cfg, &runs, git.uncommitted.as_ref(), within));
    // a note of a run names only the first files
    let cut = |r: &&Run| r.skipped_count > r.skipped.len() && r.skipped.iter().all(|s| s["why"] != commit::NOT_IN_PATHS);
    if let Some(most) = runs.iter().filter(|r| within(r.at)).filter(cut).map(|r| r.skipped_count).max().filter(|n| *n > left.len()) {
        unknown.add("skipped", format!("one run left out {most} files; its note names only the first of them"));
    }
    let mut attention = failed(root, &runs, now, within);
    attention.extend(look_at(&left, &git, now));
    out["attention"] = json!(attention);
    out["commits"] = json!(std::mem::take(&mut git.commits));
    out["uncommitted"] = git.uncommitted.map_or(Value::Null, |u| json!({"files": u.files.len(), "writes": u.writes, "oldest": u.oldest.map(time)}));
    out["skipped"] = json!(left);
    out["push"] = git.push;
    let calls = match calllog::default_dir() {
        None => Err("the call log is off".to_string()),
        Some(_) if from < now - calllog::KEEP_DAYS * DAY => Err(format!("the call log goes back {} days", calllog::KEEP_DAYS)),
        Some(dir) => Ok(calls(&dir, root, from, to)),
    };
    let (failures, slow) = unknown.or("calls", calls);
    out["failures"] = failures;
    out["slow"] = slow;
    // writes that are answered and not in the files yet, and writes that were
    // kept aside: this version has neither
    out["waiting"] = Value::Null;
    out["kept_aside"] = Value::Null;
    out["unknown"] = json!(unknown.0);
    Ok(out)
}

/// What could not be read: `{what, detail}`.
#[derive(Default)]
struct Unknown(Vec<Value>);

impl Unknown {
    fn add(&mut self, what: &str, detail: String) {
        self.0.push(json!({"what": what, "detail": detail}));
    }
    fn or<T: Default>(&mut self, what: &str, r: Result<T, String>) -> T {
        r.unwrap_or_else(|e| {
            self.add(what, e);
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
    !e["pulled"].is_null() || matches!(e["tool"].as_str(), None | Some("scheduled_commit" | "sync"))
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

// ------------------------------------------------------------------ runs

/// A commit or a sync, of a person, of a nightly job or of the server.
struct Run {
    sync: bool,
    at: i64,
    /// None: it did not end, or not yet.
    ok: Option<bool>,
    error: String,
    skipped: Vec<Value>,
    /// With those that are not named.
    skipped_count: usize,
}

fn all_runs(root: &Path, entries: &[Value], unknown: &mut Unknown) -> Vec<Run> {
    let noted = unknown.or("runs", runs::read(root));
    let mut all: Vec<Run> = noted.iter().filter_map(|r| run(r, r["cmd"] == "sync", &r["time"])).collect();
    // the daily commit of a server
    let daily = entries.iter().filter(|e| e["tool"] == "scheduled_commit");
    all.extend(daily.filter_map(|e| run(&e["result"], false, &e["time"])));
    all.sort_by_key(|r| r.at);
    if noted.is_empty() && all.is_empty() && root.join(".git").exists() && !unknown.0.iter().any(|u| u["what"] == "runs") {
        unknown.add("runs", "no commit or sync was noted on this PC yet".into());
    }
    all
}

fn run(v: &Value, sync: bool, time: &Value) -> Option<Run> {
    let skipped = v["skipped"].as_array().cloned().unwrap_or_default();
    let skipped_count = v["skipped_count"].as_u64().map_or(skipped.len(), |n| n as usize);
    Some(Run { sync, at: util::rfc3339_secs(time.as_str()?)?, ok: v["ok"].as_bool(), error: value_str(&v["error"]), skipped, skipped_count })
}

/// Runs that failed or did not end: the same error is said once.
fn failed(root: &Path, runs: &[Run], now: i64, within: impl Fn(i64) -> bool) -> Vec<Value> {
    struct Same<'a> {
        code: &'a str,
        error: &'a str,
        first: i64,
        count: u64,
        last: i64,
        worked: Option<i64>,
    }
    let mut out: Vec<Same> = Vec::new();
    let part = runs.iter().filter(|r| within(r.at));
    for r in part.filter(|r| r.ok == Some(false) || r.ok.is_none() && r.at < now - STILL_RUNS) {
        let code = match (r.ok, r.sync) {
            (None, true) => "sync_unfinished",
            (None, false) => "commit_unfinished",
            (_, true) => "sync_failed",
            (_, false) => "commit_failed",
        };
        // a sync commits too
        let worked = runs.iter().find(|x| x.at > r.at && x.ok == Some(true) && (x.sync || !r.sync)).map(|x| x.at);
        match out.iter_mut().find(|s| s.code == code && s.error == r.error) {
            Some(same) => {
                same.count += 1;
                same.last = r.at;
                same.worked = worked;
            }
            None => out.push(Same { code, error: &r.error, first: r.at, count: 1, last: r.at, worked }),
        }
    }
    let time = |t: i64| util::rfc3339(t * 1000);
    let mut out: Vec<Value> = out
        .into_iter()
        .map(|s| json!({"code": s.code, "time": time(s.first), "detail": s.error, "count": s.count, "last": time(s.last), "worked_later": s.worked.map(time)}))
        .collect();
    // of a version that did not note its runs; the note is there until a commit works
    if let Some(f) = commit::last_failure(root) {
        let error = value_str(&f["error"]);
        let last = f["last"].as_str().and_then(util::rfc3339_secs);
        // (the server notes its commit a moment after it)
        let known = |last: i64| runs.iter().any(|r| r.ok == Some(false) && r.at <= last + 60);
        if last.is_some_and(|t| within(t) && !known(t)) {
            out.push(json!({"code": "commit_failed", "time": f["first"], "detail": error, "count": f["count"], "last": f["last"], "worked_later": null}));
        }
    }
    out
}

// ------------------------------------------------------------------ git

#[derive(Default)]
struct InGit {
    commits: Vec<Value>,
    uncommitted: Option<Uncommitted>,
    push: Value,
    /// Commits that are not pushed.
    outgoing: usize,
}

struct Uncommitted {
    files: BTreeSet<String>,
    writes: usize,
    oldest: Option<i64>,
}

/// What git knows, the quick questions first.
fn in_git(ws: &Workspace, cfg: &Config, entries: &[Value], from: i64, within: impl Fn(i64) -> bool, unknown: &mut Unknown) -> InGit {
    let mut out = InGit::default();
    let root = &ws.root;
    let ask = |args: &[&str]| git::git(root, args);
    if let Err(e) = ask(&["rev-parse", "--git-dir"]) {
        unknown.add("commits", e);
        return out;
    }
    out.commits = unknown.or("commits", commits(root, from, within));
    match ask(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]) {
        Ok(up) => match pushes(root, &up) {
            Ok((n, last)) => {
                out.outgoing = n;
                out.push = json!({"upstream": up, "outgoing": n, "last": last});
            }
            Err(e) => unknown.add("push", e),
        },
        // no upstream: nothing is ever pushed
        Err(e) if !e.contains(crate::child::STOPPED) => {}
        Err(e) => unknown.add("push", e),
    }
    match commit::uncommitted(ws) {
        Ok(u) => {
            if let Some(note) = u.note.filter(|_| root.join(&cfg.write.audit_log).is_file()) {
                unknown.add("uncommitted", note);
            }
            let secs = |t: &Option<String>| t.as_deref().and_then(util::rfc3339_secs);
            let of = |e: &Value| {
                let files = e["files"].as_array().into_iter().flatten();
                files.filter_map(|f| u.files.get(f["path"].as_str()?)).any(|first| e["time"].as_str().and_then(util::rfc3339_secs) >= secs(first))
            };
            let writes = entries.iter().filter(|e| !own(e) && of(e)).count();
            let oldest = u.files.values().filter_map(secs).min();
            out.uncommitted = Some(Uncommitted { files: u.files.into_keys().collect(), writes, oldest });
        }
        Err(e) => unknown.add("uncommitted", e),
    }
    out
}

/// The commits of `seogo commit`, oldest first, by the author's time: a rebase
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
];

/// Files that are left out now, and those the runs of this time left out.
fn left_out(root: &Path, cfg: &Config, runs: &[Run], uncommitted: Option<&Uncommitted>, within: impl Fn(i64) -> bool) -> Vec<Value> {
    let state = std::fs::read(txn::local_dir(root).join("commit-state.json")).ok();
    let state: Value = state.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    let mut files: BTreeMap<String, Value> = BTreeMap::new();
    let mut add = |path: &str, why: &Value, first: &Value, now: bool| {
        let why = value_str(why);
        if why != commit::NOT_IN_PATHS {
            let code = WHY.iter().find(|(text, _)| *text == why).map_or("other", |(_, code)| code);
            files.insert(path.into(), json!({"path": path, "why": code, "text": why, "first": first, "now": now, "suspect": null}));
        }
    };
    for r in runs.iter().filter(|r| within(r.at)) {
        for s in &r.skipped {
            add(&value_str(&s["path"]), &s["why"], &json!(util::rfc3339(r.at * 1000)), false);
        }
    }
    for (path, s) in &commit::commit_skipped(root) {
        // someone may have committed it since
        let now = uncommitted.is_none_or(|u| u.files.contains(path));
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

/// What a person should look at, besides the runs that failed.
fn look_at(left: &[Value], git: &InGit, now: i64) -> Vec<Value> {
    let mut out = Vec::new();
    let left: Vec<&Value> = left.iter().filter(|f| f["now"] == true).collect();
    for kind in ["generated", "line_ends"] {
        let paths: Vec<&Value> = left.iter().filter(|f| f["suspect"] == kind).map(|f| &f["path"]).collect();
        if !paths.is_empty() {
            out.push(json!({"code": "skipped_suspect", "suspect": kind, "paths": paths}));
        }
    }
    let others = left.iter().filter(|f| f["suspect"].is_null()).count();
    if others > 0 {
        out.push(json!({"code": "skipped", "count": others}));
    }
    if let Some(u) = &git.uncommitted
        && let Some(t) = u.oldest.filter(|t| *t < now - DAY)
    {
        out.push(json!({"code": "not_committed", "count": u.files.len(), "time": util::rfc3339(t * 1000)}));
    }
    if git.outgoing > 0 {
        out.push(json!({"code": "not_pushed", "count": git.outgoing}));
    }
    out
}

// ------------------------------------------------------------------ call log

/// Writes through a server that failed, by tool and error, and slow ones.
fn calls(dir: &Path, root: &Path, from: i64, to: i64) -> (Value, Value) {
    let here = util::display_path(root);
    let same = |w: &str| if cfg!(windows) { w.eq_ignore_ascii_case(&here) } else { w == here };
    let days = util::rfc3339(from * 1000)[..10].to_string()..=util::rfc3339(to * 1000)[..10].to_string();
    let mut failed: BTreeMap<(String, String), usize> = BTreeMap::new();
    let (mut all, mut slow, mut max) = (0, 0, 0.0_f64);
    for (_, _, file, _) in calllog::files(dir).into_iter().filter(|f| days.contains(&f.0)) {
        let Ok(text) = crate::audit::text(&file) else { continue };
        // only a finished call of a write tool has `wrote`
        for l in text.lines().filter(|l| l.contains("\"wrote\"")) {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let when = v["ts"].as_str().and_then(util::rfc3339_secs).is_some_and(|t| from <= t && t < to);
            if !when || !v["wrote"].is_boolean() || !v["workspace"].as_str().is_some_and(same) || v["args"]["dry_run"] == true {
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
    (json!(failed), json!({"writes": slow, "of": all, "max_ms": max.round() as u64}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
