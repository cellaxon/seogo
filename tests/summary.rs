//! `seogo summary`: what was written, whether it is committed and pushed, and
//! what a person should look at.

mod common;
#[path = "common/repository.rs"]
mod repository;

use repository::{git, repository};
use seogo::{summary, tools, txn, util};
use serde_json::{Value, json};
use std::path::Path;

const LOG: &str = ".seogo/local/audit.jsonl";

fn audit(root: &Path, e: Value) {
    txn::append_audit(root, LOG, &e).unwrap();
}

fn write(root: &Path, time: &str, room: &str, tool: &str, targets: &[&str]) {
    audit(root, json!({"time": time, "txn": format!("t-{time}"), "actor": "Ada", "room": room, "tool": tool, "targets": targets, "files": []}));
}

fn day(fx: &common::Fx, date: &str) -> Value {
    summary::collect(&fx.ws, summary::period(Some(date), None, 0, util::now_secs()).unwrap()).unwrap()
}

/// The last `days` days, as they are now.
fn last(fx: &common::Fx, days: u32) -> Value {
    summary::collect(&fx.ws, summary::period(None, Some(days), 0, util::now_secs()).unwrap()).unwrap()
}

fn ago(secs: u64) -> String {
    util::rfc3339_of(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
}

/// A commit that began then; without an end it was stopped, or still runs.
fn began(fx: &common::Fx, secs_ago: u64, ended: bool) {
    let (id, time) = (format!("r{secs_ago}"), ago(secs_ago));
    let note = |state: &str| json!({"id": id, "time": time, "cmd": "commit", "state": state, "ok": if ended { json!(true) } else { Value::Null }});
    txn::append_audit(fx.root(), ".seogo/local/runs.jsonl", &note("start")).unwrap();
    if ended {
        txn::append_audit(fx.root(), ".seogo/local/runs.jsonl", &note("end")).unwrap();
    }
}

/// A PC on which seogo has worked for some days: its logs are there.
fn known_for_days(fx: &common::Fx) {
    began(fx, 3 * 86_400, true);
    std::fs::create_dir_all(fx.dir.path().join("logs")).unwrap();
    std::fs::write(fx.dir.path().join("logs").join(format!("calls-{}.jsonl", &util::now_rfc3339()[..10])), "").unwrap();
}

fn remember(fx: &common::Fx) {
    let m = tools::memory_add(&fx.ws, tools::NewMemory { owner: "0001", text: "Worth a backup.", source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0001", &[m["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
}

/// Why each thing of `what` is not known.
fn why_unknown<'a>(v: &'a Value, what: &str) -> Vec<&'a str> {
    v["unknown"].as_array().unwrap().iter().filter(|u| u["what"] == what).map(|u| u["why"].as_str().unwrap()).collect()
}

fn codes(v: &Value) -> Vec<&str> {
    v["attention"].as_array().unwrap().iter().map(|a| a["code"].as_str().unwrap()).collect()
}

/// A command as a nightly job runs it, with its own state folders.
fn seogo(fx: &common::Fx, args: &[&str]) -> (bool, String) {
    seogo_with(fx, args, &[])
}

fn seogo_with(fx: &common::Fx, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
    for (k, d) in [("SEOGO_CONFIG_DIR", "config"), ("SEOGO_STATE_DIR", "state"), ("SEOGO_LOG_DIR", "logs")] {
        c.env(k, fx.dir.path().join(d));
    }
    c.env_remove("SEOGO_LANG").envs(env.iter().copied()).arg("--workspace").arg(fx.root()).args(args).stdin(std::process::Stdio::null());
    let o = c.output().unwrap();
    (o.status.success(), String::from_utf8(o.stdout).unwrap() + &String::from_utf8_lossy(&o.stderr))
}

#[test]
fn the_text_in_each_language() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/summary");
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap().replace("\r\n", "\n");
    let v: Value = serde_json::from_str(&read("summary.json")).unwrap();
    for l in summary::text::languages() {
        pretty(&summary::text::markdown(&v, l), &read(&format!("{l}.md")));
    }
}

/// Many read only the first lines. "Nothing" is there only when all is known.
#[test]
fn nothing_to_look_at_is_said_only_when_everything_is_known() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/summary/summary.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    v["attention"] = json!([]);
    let bold = |v: &Value| -> String {
        let text = summary::text::markdown(v, "en");
        text.lines().filter(|l| l.starts_with("**")).nth(1).unwrap().to_string()
    };
    let all = v["unknown"].take();
    for u in all.as_array().unwrap() {
        v["unknown"] = json!([u]);
        let part = if u["what"] == "runs" { "failed commits and syncs" } else { "memory" };
        assert_eq!(bold(&v), format!("**No problem was found, but this is not known: {part}.**"));
    }
    v["unknown"] = json!([]);
    assert_eq!(bold(&v), "**Nothing to look at.**");
}

/// Writes that a server answered: those that wait as they should are only counted,
/// and whoever reads "nothing" can rely on it.
#[test]
fn answered_writes_that_are_not_in_the_files_are_said() {
    use seogo::saver::{self, PATIENCE, Saver, Settings};
    let fx = repository();
    known_for_days(&fx);
    remember(&fx);
    let long = std::time::Duration::from_secs(3600);
    let start = || {
        let ws = std::sync::Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
        let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: None }, true).unwrap();
        (ws, s)
    };
    let (ws, s) = start();
    // (what it says on stderr comes after the summary)
    let json = || -> Value {
        let out = seogo(&fx, &["summary", "--format", "json"]).1;
        serde_json::Deserializer::from_str(&out).into_iter().next().unwrap().unwrap()
    };
    let v = json();
    assert_eq!((&v["waiting"]["writes"], &v["kept_aside"], codes(&v)), (&json!(0), &json!(0), vec![]), "{v}");
    let c = common::hr();
    seogo::wiki::page_update(&ws, "Beta", "# Beta\n\nOne.\n", &seogo::wiki::WriteOpts { caller: &c, dry_run: false, confirm: None }).unwrap();
    // (a server notes the call)
    let now = util::now_rfc3339();
    let call = json!({"ts": now, "tool": "wiki_page_update", "ms": 1.0, "ok": true, "wrote": true, "workspace": util::display_path(fx.root())});
    std::fs::write(fx.dir.path().join("logs").join(format!("calls-{}.jsonl", &now[..10])), call.to_string() + "\n").unwrap();
    let v = json();
    assert_eq!((&v["waiting"]["writes"], &v["waiting"]["late"], codes(&v)), (&json!(1), &json!(false), vec![]), "{v}");
    let text = seogo(&fx, &["summary"]).1;
    assert!(text.contains("**Nothing to look at.**") && text.contains("saved into the files soon: 1"), "{text}");
    // the server is gone: nobody saves it
    s.stop(&ws, std::time::Duration::ZERO);
    let v = json();
    assert_eq!((&v["waiting"]["late"], codes(&v)), (&json!(true), vec!["waiting"]), "{v}");
    // the log of them cannot be read
    let log = seogo::accept_place::mark(fx.root()).unwrap().unwrap().log;
    let away = log.with_extension("away");
    std::fs::rename(&log, &away).unwrap();
    let v = json();
    assert!(v["waiting"].is_null() && why_unknown(&v, "waiting") == ["error"], "{v}");
    std::fs::rename(&away, &log).unwrap();
    // someone else changed the same lines
    let (ws, s) = start();
    std::fs::write(fx.root().join("wiki/pages/beta.md"), "# Beta\n\nTheirs.\n").unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["conflicts"], 1);
    assert_eq!(saver::conflicts(fx.root()).len(), 1);
    let v = json();
    assert_eq!((&v["waiting"]["writes"], &v["kept_aside"]), (&json!(0), &json!(1)), "{v}");
    assert!(codes(&v).contains(&"kept_aside"), "{v}");
}

/// Answered at 21:59 and saved at 22:03: the summary of 22:00 has it, and only that one.
#[test]
fn a_write_counts_when_it_is_answered_whenever_it_is_saved() {
    use seogo::saver::{PATIENCE, Saver, Settings};
    let fx = common::fixture();
    audit(fx.root(), json!({"time": ago(9 * 86_400), "tool": "wiki_page_update", "room": "Dev", "targets": ["wiki/pages/beta.md"], "files": []}));
    let long = std::time::Duration::from_secs(3600);
    let ws = std::sync::Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
    let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: None }, true).unwrap();
    let c = common::hr();
    let begin = util::now_secs() - 5;
    seogo::wiki::page_create(&ws, "Late", "x", None, &seogo::wiki::WriteOpts { caller: &c, dry_run: false, confirm: None }).unwrap();
    let ten = util::now_secs() + 1;
    let of = |v: &Value| (v["writes"]["total"].clone(), v["writes"]["rooms"][0]["room"].clone(), v["pages"]["created"].clone());
    let first = summary::collect(&ws, (begin, ten)).unwrap();
    assert_eq!((of(&first), &first["waiting"]["writes"]), ((json!(1), json!("HR"), json!(["wiki/pages/late.md"])), &json!(1)), "{first}");
    while util::now_secs() <= ten {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    let next = summary::collect(&ws, (ten, util::now_secs() + 5)).unwrap();
    assert_eq!((&next["writes"]["total"], &next["waiting"]["writes"]), (&json!(0), &json!(0)), "{next}");
    // once, and the same as before
    assert_eq!(of(&summary::collect(&ws, (begin, ten)).unwrap()), of(&first));
}

/// The disk is so busy that git does not answer in time.
#[test]
fn a_git_that_does_not_answer_is_said_first() {
    let fx = repository();
    known_for_days(&fx);
    remember(&fx);
    let ask = |args: &[&str]| seogo_with(&fx, args, &[("SEOGO_TEST_GIT_SECS", "status 0")]).1;
    let v: Value = serde_json::from_str(&ask(&["summary", "--format", "json"])).unwrap();
    assert_eq!((codes(&v), why_unknown(&v, "uncommitted")), (vec![], vec!["error"]), "{v}");
    assert!(v["uncommitted"].is_null() && v["push"]["outgoing"] == 0, "{v}");
    let text = ask(&["summary"]);
    assert!(text.contains("**No problem was found, but this is not known: files not committed.**"), "{text}");
    assert!(!text.contains("Nothing to look at"), "{text}");
    // no git command at all answers: each part is named
    let v = seogo_with(&fx, &["summary", "--format", "json"], &[("SEOGO_TEST_GIT_SECS", "rev-parse 0")]).1;
    let v: Value = serde_json::from_str(&v).unwrap();
    for what in ["commits", "push", "uncommitted"] {
        assert_eq!(why_unknown(&v, what), ["error"], "{v}");
    }
    assert!(v["commits"].is_null() && v["push"].is_null(), "{v}");
}

/// The nightly commit was killed at 23:33, and the summary is made at 23:35 of
/// this night and of the next one, in which the run did not begin any more.
#[test]
fn a_killed_commit_is_seen_in_that_night_and_the_next() {
    let day = 86_400;
    for (secs_ago, code) in [(300, "commit_running"), (3900, "commit_unfinished"), (day + 300, "commit_unfinished")] {
        let fx = repository();
        began(&fx, 3 * day, true);
        began(&fx, secs_ago, false);
        let v = last(&fx, 1);
        assert_eq!(codes(&v), [code], "{secs_ago}: {v}");
        assert!(!summary::text::markdown(&v, "en").contains("Nothing to look at"), "{v}");
    }
    // and not for ever
    let fx = repository();
    began(&fx, 3 * day, true);
    began(&fx, day + 3900, false);
    assert_eq!(codes(&last(&fx, 1)), Vec::<&str>::new());
}

/// Commits were not noted before this version: whether one failed is not known.
#[test]
fn the_time_before_the_first_note_is_not_known() {
    let fx = repository();
    let a = fx.root();
    // a new workspace: there was nothing to commit
    assert_eq!(why_unknown(&last(&fx, 7), "runs"), Vec::<&str>::new());
    write(a, &ago(3 * 86_400), "Dev", "memory_add", &["0001"]);
    assert_eq!(why_unknown(&last(&fx, 7), "runs"), ["no_runs"]);
    began(&fx, 86_400 + 600, true);
    let v = last(&fx, 7);
    assert_eq!((codes(&v), why_unknown(&v, "runs")), (vec![], vec!["noted_since"]), "{v}");
    let (en, ko) = (summary::text::markdown(&v, "en"), summary::text::markdown(&v, "ko"));
    assert!(en.contains("this is not known: failed commits and syncs") && !en.contains("Nothing to look at"), "{en}");
    assert_ne!(en.lines().nth(4), ko.lines().nth(4));
    // since then everything is noted
    assert_eq!(why_unknown(&last(&fx, 1), "runs"), Vec::<&str>::new());
}

/// Why nothing is pushed: a choice, or something a person should look at.
#[test]
fn commits_that_go_nowhere_are_said() {
    let fx = repository();
    let a = fx.root();
    known_for_days(&fx);
    let look = || {
        let v = last(&fx, 1);
        (v["push"]["why"].clone(), codes(&v).join(" "))
    };
    assert_eq!(look(), (Value::Null, String::new()));
    git(a, &["branch", "--unset-upstream"]);
    assert_eq!(look(), (json!("no_upstream"), "no_upstream".into()));
    git(a, &["checkout", "-q", "--detach"]);
    assert_eq!(look(), (json!("detached"), "detached".into()));
    git(a, &["checkout", "-q", "main"]);
    git(a, &["remote", "remove", "origin"]);
    assert_eq!(look(), (json!("no_remote"), String::new()));
}

/// A call log that someone turned off is no warning, and no "none" either.
#[test]
fn a_call_log_that_is_off_is_said_once() {
    let fx = repository();
    known_for_days(&fx);
    remember(&fx);
    let off = [("SEOGO_LOG", "off")];
    let v: Value = serde_json::from_str(&seogo_with(&fx, &["summary", "--format", "json"], &off).1).unwrap();
    assert_eq!((&v["calls"], &v["failures"], &v["slow"], &v["unknown"]), (&json!({"why": "off"}), &Value::Null, &Value::Null, &json!([])), "{v}");
    let text = seogo_with(&fx, &["summary"], &off).1;
    assert!(text.contains("**Nothing to look at.**") && text.contains("because the call log is turned off"), "{text}");
    assert!(!text.contains("Writes that failed: none"), "{text}");
}

#[test]
fn left_out_files_are_not_none_when_the_state_cannot_be_read() {
    let fx = repository();
    assert_eq!(last(&fx, 1)["skipped"], json!([]));
    fx.write(".seogo/local/commit-state.json", "{");
    let v = last(&fx, 1);
    assert_eq!((&v["skipped"], why_unknown(&v, "skipped")), (&Value::Null, vec!["error"]), "{v}");
}

/// The nightly push failed. A sync without `--push` does not make up for it.
#[test]
fn a_failed_push_is_over_only_when_something_pushed() {
    let fx = repository();
    let run = |secs_ago: u64, push: bool, end: Value| {
        let mut l = json!({"id": format!("p{secs_ago}"), "time": ago(secs_ago), "cmd": "sync", "state": "end", "push": push});
        l.as_object_mut().unwrap().extend(end.as_object().unwrap().clone());
        txn::append_audit(fx.root(), ".seogo/local/runs.jsonl", &l).unwrap();
    };
    let of = |push: bool| -> Value {
        let v = last(&fx, 1);
        v["attention"].as_array().unwrap().iter().find(|a| a["push"] == push).unwrap_or_else(|| panic!("{v}")).clone()
    };
    let refused = json!({"ok": false, "error": "refused", "pushed": false, "outgoing": 1});
    run(5000, true, refused.clone());
    // the same error of a sync that was not to push is another matter
    run(4000, false, refused);
    run(3000, false, json!({"ok": true, "pushed": false, "outgoing": 2}));
    assert!(of(true)["worked_later"].is_null() && of(false)["worked_later"].is_string(), "{}", of(true));
    let text = summary::text::markdown(&last(&fx, 1), "en");
    assert!(text.contains("No run of seogo has pushed since."), "{text}");
    run(2000, true, json!({"ok": true, "pushed": true, "outgoing": 0}));
    assert!(of(true)["worked_later"].is_string(), "{}", of(true));
    assert!(of(true)["worked_later"].as_str() > of(false)["worked_later"].as_str(), "{}", of(true));
}

/// The first line that differs says more than two whole texts.
fn pretty(got: &str, want: &str) {
    for (g, w) in got.lines().zip(want.lines()) {
        assert_eq!(g, w);
    }
    assert_eq!(got, want);
}

#[test]
fn writes_are_counted_by_room_and_page() {
    let fx = common::fixture();
    let a = fx.root();
    write(a, "2026-01-04T23:59:59.999Z", "Dev", "memory_add", &["0001"]);
    for (time, owner) in [("2026-01-05T00:00:00.000Z", "0001"), ("2026-01-05T08:00:00.000Z", "0001"), ("2026-01-05T09:00:00.000Z", "0002")] {
        write(a, time, "Dev", "memory_add", &[owner]);
    }
    for (time, tool, targets) in [
        ("2026-01-05T10:00:00.000Z", "wiki_page_create", &["wiki/pages/plan.md"][..]),
        ("2026-01-05T10:01:00.000Z", "wiki_page_update", &["wiki/pages/plan.md"][..]),
        ("2026-01-05T10:02:00.000Z", "wiki_page_update", &["wiki/pages/beta.md"][..]),
        ("2026-01-05T10:03:00.000Z", "wiki_page_update", &["wiki/pages/beta.md"][..]),
        ("2026-01-05T10:04:00.000Z", "wiki_page_move", &["wiki/pages/new.md", "wiki/pages/gamma.md"][..]),
    ] {
        write(a, time, "Ops", tool, targets);
    }
    // taken back, and seogo's own notes: no writes
    write(a, "2026-01-05T11:00:00.000Z", "Ops", "wiki_page_update", &["wiki/pages/alpha.md"]);
    audit(a, json!({"time": "2026-01-05T11:00:01.000Z", "txn": "t-2026-01-05T11:00:00.000Z", "rolled_back": true}));
    audit(a, json!({"time": "2026-01-05T12:00:00.000Z", "actor": "seogo", "room": "", "tool": "sync", "targets": ["origin/main"], "pulled": ["a.md"]}));
    // answered on this day, saved on the next
    audit(
        a,
        json!({"time": "2026-01-06T00:10:00.000Z", "accepted_at": "2026-01-05T23:50:00.000Z", "actor": "Bo", "room": "Ops", "tool": "node_update", "targets": ["0001"], "files": []}),
    );
    let v = day(&fx, "2026-01-05");
    assert_eq!(v["writes"]["total"], 9, "{v}");
    let ops = json!({"room": "Ops", "count": 6, "tools": {"node_update": 1, "wiki_page_create": 1, "wiki_page_move": 1, "wiki_page_update": 3}});
    assert_eq!(v["writes"]["rooms"], json!([ops, {"room": "Dev", "count": 3, "tools": {"memory_add": 3}}]));
    assert_eq!(v["pages"]["created"], json!(["wiki/pages/plan.md"]));
    assert_eq!(v["pages"]["changed"], json!([{"path": "wiki/pages/beta.md", "writes": 2}]));
    assert_eq!(v["pages"]["moved"], json!([{"from": "wiki/pages/gamma.md", "to": "wiki/pages/new.md"}]));
    assert_eq!(v["memory"], json!({"added": 3, "updated": 0, "archived": 0, "owners": 2, "in_rooms": true}));
    // no repository: known, and no warning every day
    assert_eq!((&v["repository"], &v["push"]["why"]), (&json!(false), &json!("no_repository")), "{v}");
    assert!(v["uncommitted"].is_null() && v["commits"].is_null(), "{v}");
    for what in ["commits", "uncommitted", "push", "runs"] {
        assert_eq!(why_unknown(&v, what), Vec::<&str>::new(), "{v}");
    }
    assert!(summary::text::markdown(&v, "en").contains("in no git repository"));
}

/// The commit of the night ran into the time limit. The next one worked, and the
/// day still shows it; so does a run that was ended in the middle.
#[test]
fn a_failed_night_is_seen_after_a_commit_that_works() {
    let fx = repository();
    let run = |id: &str, cmd: &str, start: &str, end: Option<(&str, Value)>| {
        let mut lines = vec![json!({"id": id, "time": start, "cmd": cmd, "state": "start"})];
        if let Some((time, mut v)) = end {
            v["id"] = json!(id);
            v["time"] = json!(time);
            v["cmd"] = json!(cmd);
            v["state"] = json!("end");
            lines.push(v);
        }
        for l in lines {
            txn::append_audit(fx.root(), ".seogo/local/runs.jsonl", &l).unwrap();
        }
    };
    let stopped = || json!({"ok": false, "error": "git read-tree 1a2b3c: stopped after 120s"});
    run("1", "commit", "2026-01-05T23:30:00.000Z", Some(("2026-01-05T23:32:00.000Z", stopped())));
    run("2", "commit", "2026-01-05T23:50:00.000Z", Some(("2026-01-05T23:52:00.000Z", stopped())));
    run("3", "sync", "2026-01-05T23:55:00.000Z", None);
    let v = day(&fx, "2026-01-05");
    assert_eq!(codes(&v), ["commit_failed", "sync_unfinished"], "{v}");
    let first = &v["attention"][0];
    assert_eq!((&first["count"], &first["worked_later"]), (&json!(2), &Value::Null), "{v}");
    assert_eq!((&first["time"], &first["last"]), (&json!("2026-01-05T23:30:00.000Z"), &json!("2026-01-05T23:50:00.000Z")));
    // a commit that works later does not end the sync that did not
    run("4", "commit", "2026-01-06T01:41:00.000Z", Some(("2026-01-06T01:42:00.000Z", json!({"ok": true}))));
    let v = day(&fx, "2026-01-05");
    assert_eq!(v["attention"][0]["worked_later"], "2026-01-06T01:41:00.000Z", "{v}");
    assert!(v["attention"][1]["worked_later"].is_null(), "{v}");
    // it was sure on the next day that the sync was stopped
    assert_eq!(codes(&day(&fx, "2026-01-06")), ["sync_unfinished"]);
    // a note names only the first files it left out: said, not taken for all
    let left = json!({"ok": true, "skipped": [{"path": "a.md", "why": "w"}], "skipped_count": 3});
    run("5", "commit", "2026-01-08T01:41:00.000Z", Some(("2026-01-08T01:42:00.000Z", left)));
    let v = day(&fx, "2026-01-08");
    assert_eq!(v["skipped"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["unknown"].as_array().unwrap().iter().any(|u| u["what"] == "skipped"), "{v}");
    // the daily commit of a server is in the audit log
    audit(
        fx.root(),
        json!({"time": "2026-01-07T23:30:00.000Z", "actor": "seogo", "room": "", "tool": "scheduled_commit", "targets": [], "files": [], "result": stopped()}),
    );
    let v = day(&fx, "2026-01-07");
    assert_eq!((codes(&v), &v["writes"]["total"]), (vec!["commit_failed"], &json!(0)), "{v}");
}

/// What a workspace has after its log was left out: git wrote it with CRLF, and
/// seogo 0.3.1 added its lines with LF.
#[test]
fn a_left_out_file_that_seogo_wrote_is_probably_a_mistake() {
    let fx = repository();
    let a = fx.root();
    git(a, &["config", "core.autocrlf", "true"]);
    let sha = |t: &str| txn::sha256(t.as_bytes());
    let crlf = |t: &str| t.replace("\r\n", "\n").replace('\n', "\r\n");
    let (log, page, mixed, theirs) = ("wiki/log.md", "wiki/pages/alpha.md", "wiki/pages/beta.md", "wiki/pages/gamma.md");
    fx.write(log, "# Log\n");
    git(a, &["add", "-A"]);
    git(a, &["commit", "-q", "-m", "log"]);
    let last = "2026-01-05T02:21:00.000Z";
    let mut state = json!({"last_id": "last", "pending": {}, "skipped": {}});
    let mut leave = |path: &str, starts: &[String], after: String, why: &str| {
        state["pending"][path] = json!({"starts": starts, "before": starts.first(), "after": after, "gap": false});
        state["skipped"][path] = json!({"why": why, "first": last, "last": last});
    };
    let (before, after) = ("had uncommitted changes before seogo wrote it", "changed by someone else after seogo wrote it");
    fx.write(log, "# Log\r\n- a line\n");
    leave(log, &[sha("# Log\r\n")], sha("# Log\r\n- a line\n"), before);
    // git wrote it anew after seogo did
    let seogos = fx.read(page).replace("\r\n", "\n") + "more\n";
    fx.write(page, &crlf(&seogos));
    leave(page, &[sha(&fx.read(page))], sha(&seogos), after);
    // git wrote it, then seogo added a line
    let gits = crlf(&fx.read(mixed));
    fx.write(mixed, &(gits.clone() + "more\n"));
    leave(mixed, &[sha(&gits)], sha(&fx.read(mixed)), before);
    // and one that a person did change
    fx.write(theirs, &(fx.read(theirs) + "a sentence of a person\nmore\n"));
    leave(theirs, &[sha("something else\n")], sha(&fx.read(theirs)), before);
    audit(a, json!({"id": "last", "time": last, "actor": "Ada", "room": "Ops", "tool": "wiki_page_update", "targets": [page], "files": []}));
    fx.write(".seogo/local/commit-state.json", &state.to_string());

    let v = day(&fx, "2026-01-05");
    let why: Vec<_> = v["skipped"].as_array().unwrap().iter().map(|s| json!([s["path"], s["why"], s["suspect"], s["now"]])).collect();
    let want = [
        json!([log, "changed_before", "generated", true]),
        json!([page, "changed_after", "line_ends", true]),
        json!([mixed, "changed_before", "line_ends", true]),
        json!([theirs, "changed_before", null, true]),
    ];
    assert_eq!(why, want, "{v}");
    assert_eq!(codes(&v), ["skipped_suspect", "skipped_suspect", "skipped", "not_pushed"], "{v}");
    assert_eq!((&v["attention"][0]["paths"], &v["attention"][0]["count"]), (&json!([log]), &json!(1)));
    assert_eq!(v["uncommitted"]["files"], 4, "{v}");
    // a person commits them: nothing is left out any more
    git(a, &["add", "-A"]);
    git(a, &["commit", "-q", "-m", "all"]);
    let v = day(&fx, "2026-01-05");
    assert!(v["skipped"].as_array().unwrap().iter().all(|s| s["now"] == false), "{v}");
    assert_eq!(codes(&v), ["not_pushed"], "{v}");
}

/// The whole way with the real commands: before the commit, after it, after the push.
#[test]
fn the_nightly_job_ends_with_a_summary() {
    let fx = repository();
    let a = fx.root();
    let look = || -> Value { serde_json::from_str(&seogo(&fx, &["summary", "--format", "json"]).1).unwrap() };
    remember(&fx);
    let state = || {
        let mut all: Vec<_> = std::fs::read_dir(a.join(".seogo/local")).unwrap().map(|e| e.unwrap().file_name()).collect();
        all.sort();
        (all, std::fs::read(a.join(".git/index")).unwrap())
    };
    let before = state();
    let v = look();
    assert_eq!(state(), before, "a summary changes nothing");
    assert_eq!((&v["uncommitted"]["files"], &v["uncommitted"]["writes"], &v["push"]["outgoing"]), (&json!(1), &json!(1), &json!(0)), "{v}");
    assert_eq!((why_unknown(&v, "runs"), &v["calls"]["why"]), (vec!["no_runs"], &json!("not_logged")), "{v}");

    known_for_days(&fx);
    assert!(seogo(&fx, &["commit"]).0);
    let v = look();
    assert_eq!((&v["uncommitted"]["files"], &v["commits"][0]["files"]), (&json!(0), &json!(1)), "{v}");
    assert_eq!((codes(&v), &v["unknown"]), (vec!["not_pushed"], &json!([])), "{v}");

    // another PC pushed first: the rebase gives the noted commit a new id, which is no loss
    let noted = git(a, &["rev-parse", "HEAD"]);
    let b = fx.dir.path().join("b");
    git(fx.dir.path(), &["clone", "-q", fx.dir.path().join("remote.git").to_str().unwrap(), b.to_str().unwrap()]);
    std::fs::write(b.join("theirs.txt"), "theirs\n").unwrap();
    git(&b, &["add", "theirs.txt"]);
    git(&b, &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "theirs"]);
    git(&b, &["push", "-q"]);
    let (ok, said) = seogo(&fx, &["sync", "--push", "--yes"]);
    assert!(ok, "{said}");
    assert!(fx.read(".seogo/local/runs.jsonl").contains(&noted) && !git(a, &["log", "--format=%H"]).contains(&noted));
    let v = look();
    assert!(v["commits"].as_array().unwrap().iter().any(|c| c["files"] == 1) && v["unknown"] == json!([]), "{v}");
    assert_eq!((codes(&v), &v["push"]["outgoing"]), (vec![], &json!(0)), "{v}");
    assert!(v["push"]["last"].is_string(), "{v}");
    let (ok, text) = seogo(&fx, &["summary"]);
    assert!(ok && text.contains("Nothing to look at.") && text.contains("| HR | 1 | memory added 1 |"), "{text}");
    let (ok, ko) = seogo(&fx, &["summary", "--lang", "ko"]);
    assert!(ok && ko != text && ko.contains("| HR | 1 |"), "{ko}");
    assert!(!seogo(&fx, &["summary", "--days", "32"]).0);
    assert!(!seogo(&fx, &["summary", "--date", "2026-13-01"]).0);
}

#[test]
fn failed_and_slow_writes_come_from_the_call_log() {
    let fx = common::fixture();
    let here = util::display_path(fx.root());
    let now = util::now_rfc3339();
    let call = |v: Value| {
        let mut line = json!({"ts": now, "call": "c", "tool": "wiki_page_update", "ms": 12.0, "ok": true, "wrote": true, "workspace": here, "args": {}});
        line.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        line.to_string() + "\n"
    };
    let conflict = json!({"ok": false, "wrote": false, "error": {"code": "conflict", "chars": 9, "hash": "x"}});
    let mut dry = conflict.clone();
    dry["args"] = json!({"dry_run": true});
    let mut elsewhere = conflict.clone();
    elsewhere["workspace"] = json!("another workspace");
    let read = json!({"ts": now, "tool": "node_get", "ms": 99000.0, "ok": true, "workspace": here}).to_string() + "\n";
    let lines = [call(json!({})), call(json!({"ms": 12345.6})), call(conflict.clone()), call(conflict), call(dry), call(elsewhere), read];
    let dir = seogo::calllog::default_dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("calls-{}.jsonl", &now[..10])), lines.concat()).unwrap();
    let v = summary::collect(&fx.ws, summary::period(None, None, 0, util::now_secs()).unwrap()).unwrap();
    assert_eq!(v["failures"], json!([{"tool": "wiki_page_update", "code": "conflict", "count": 2}]), "{v}");
    assert_eq!(v["slow"], json!({"writes": 1, "of": 4, "max_ms": 12346}), "{v}");
    assert_eq!(v["calls"], json!({"why": null}));
    // no log of the writes is not shown as none that failed. `seogo memory add`
    // leaves none without a server: that is no warning every day
    let before = ago(5 * 86_400);
    write(fx.root(), &before, "Dev", "memory_add", &["0001"]);
    let v = day(&fx, &before[..10]);
    assert_eq!((&v["failures"], &v["calls"]["why"], why_unknown(&v, "calls")), (&Value::Null, &json!("not_logged"), vec![]), "{v}");
    assert!(!summary::text::markdown(&v, "en").contains("Writes that failed: none"));
    // but a write that is always logged; the log has only calls of another workspace
    let elsewhere = json!({"ts": before, "tool": "node_update", "ms": 1.0, "ok": true, "wrote": true, "workspace": "another workspace"});
    std::fs::write(dir.join(format!("calls-{}.jsonl", &before[..10])), elsewhere.to_string() + "\n").unwrap();
    write(fx.root(), &before, "Dev", "node_update", &["0001"]);
    let v = day(&fx, &before[..10]);
    assert!(v["calls"].is_null(), "{v}");
    assert_eq!((&v["failures"], &v["slow"], why_unknown(&v, "calls")), (&Value::Null, &Value::Null, vec!["no_calls"]), "{v}");
}

/// The weekly look as a job runs it: how it ended, and its text.
fn look(fx: &common::Fx, lang: &str) -> (i32, String) {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
    for (k, d) in [("SEOGO_CONFIG_DIR", "config"), ("SEOGO_STATE_DIR", "state"), ("SEOGO_LOG_DIR", "logs")] {
        c.env(k, fx.dir.path().join(d));
    }
    let args = ["summary", "--days", "7", "--needs-look", "--lang", lang];
    let o = c.arg("--workspace").arg(fx.root()).args(args).stdin(std::process::Stdio::null()).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8(o.stdout).unwrap().replace("\r\n", "\n"))
}

/// A folder in which nothing is left to do: what seogo wrote is committed and pushed.
fn quiet_week() -> common::Fx {
    let fx = repository();
    known_for_days(&fx);
    remember(&fx);
    let (ok, said) = seogo(&fx, &["commit"]);
    assert!(ok, "{said}");
    git(fx.root(), &["push", "-q", "origin", "main"]);
    fx
}

/// The exit code decides whether an agent is started, so nothing is 3 and everything else is 0.
#[test]
fn a_week_without_anything_starts_nobody() {
    let fx = quiet_week();
    assert_eq!(look(&fx, "en"), (3, "Nothing to look at.\n".into()));
    // no server runs here: the folder is checked by the command itself
    let list = fx.read("people.jsonl");
    fx.write("people.jsonl", &format!("{list}{{ broken\n"));
    let (code, said) = look(&fx, "en");
    assert!(code == 0 && said.starts_with("To look at this week: ") && said.contains("found errors"), "{said}");
    // the number is that of the list below it, also with the warnings that are named beside the error
    let (_, v) = seogo(&fx, &["summary", "--days", "7", "--needs-look", "--format", "json"]);
    let v: Value = serde_json::from_str(&v).unwrap();
    assert!(codes(&v).contains(&"check_warnings") && codes(&v).len() > 1, "{v}");
    assert_eq!(v["count"], codes(&v).len(), "{v}");
    assert_eq!(said.lines().filter(|l| l.starts_with("- ")).count(), codes(&v).len(), "{said}");
}

#[test]
fn what_waits_for_git_is_to_be_looked_at() {
    let fx = quiet_week();
    std::fs::write(fx.root().join("own.txt"), "x\n").unwrap();
    git(fx.root(), &["add", "own.txt"]);
    git(fx.root(), &["commit", "-q", "-m", "own"]);
    let (code, said) = look(&fx, "en");
    assert!(code == 0 && said.starts_with("To look at this week: 2\n- ") && said.contains("Say \"push it\"."), "{said}");
    git(fx.root(), &["push", "-q", "origin", "main"]);
    assert_eq!(look(&fx, "en").0, 3);
    // written for less than a day, and for more
    fx.write("wiki/new.md", "# New\n");
    let wrote = |secs: u64| {
        let sha = txn::sha256(b"# New\n");
        audit(
            fx.root(),
            json!({"time": ago(secs), "txn": format!("t{secs}"), "actor": "Ada", "room": "HR", "tool": "wiki_page_create", "targets": ["wiki/new.md"], "files": [{"path": "wiki/new.md", "sha256": sha}]}),
        );
    };
    wrote(3 * 86_400);
    let (code, said) = look(&fx, "en");
    assert!(code == 0 && said.contains("more than a day: 1") && said.contains("Say \"commit it\"."), "{said}");
}

/// Only how many, never a text. (`private.rs` has those that nobody else may know of.)
#[test]
fn memories_to_tidy_up_are_counted() {
    let fx = quiet_week();
    let m = tools::NewMemory { owner: "0001", text: "The lift is out of order.", source: "t", expires: Some("2026-01-01"), ..Default::default() };
    let id = tools::memory_add(&fx.ws, m).unwrap()["item"]["id"].as_str().unwrap().to_string();
    let (code, said) = look(&fx, "en");
    assert!(code == 0 && said.contains("out of date 1, the same text twice 0. Say \"tidy up the memories\".") && !said.contains("lift"), "{said}");
    // the same text again, from another computer
    let last = if id.ends_with('0') { "1" } else { "0" };
    let other = format!("{}{last}", &id[..id.len() - 1]);
    let entry = fx.read(&format!("memories/0001/{id}.md"));
    fx.write(&format!("memories/0001/{other}.md"), &entry.replace(&id, &other).replace("expires: 2026-01-01", "expires: 2999-01-01"));
    let (code, said) = look(&fx, "ko");
    assert!(code == 0 && said.lines().count() == 3 && said.contains("1"), "{said}");
    let (_, said) = look(&fx, "en");
    assert!(said.contains("out of date 1, the same text twice 1."), "{said}\n{entry}");
}

/// A check that does not work must not be as quiet as a week without anything.
#[test]
fn a_look_that_fails_is_not_quiet() {
    let fx = quiet_week();
    fx.write("seogo.toml", "= broken");
    let (code, said) = look(&fx, "en");
    assert!(code == 0 && said.contains("this is not known: the folder") && said.contains("seogo.toml cannot be used"), "{said}");
    let gone = common::fixture();
    std::fs::remove_dir_all(gone.root()).unwrap();
    assert_eq!(look(&gone, "en").0, 0);
}

/// A computer that is made up, with folders in it.
struct Pc(tempfile::TempDir);

impl Pc {
    fn new() -> Pc {
        Pc(tempfile::tempdir().unwrap())
    }

    fn folder(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
        for v in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME", "SEOGO_CONFIG_DIR", "SEOGO_STATE_DIR", "SEOGO_LOG_DIR"] {
            c.env(v, self.folder("pc"));
        }
        for v in ["SEOGO_LANG", "SEOGO_WORKSPACE", "LC_ALL", "LC_MESSAGES", "LANG"] {
            c.env_remove(v);
        }
        let o = c.current_dir(self.0.path()).args(args).stdin(std::process::Stdio::null()).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {out}{err}");
        out
    }

    /// `seogo init` and `seogo setup --apply`, in a repository, and nothing else.
    fn made(&self, name: &str, lang: &str, memory: &str) -> std::path::PathBuf {
        self.ok(&["init", name, "--preset", "personas", "--lang", lang, "--access", "full", "--memory", memory]);
        let d = self.folder(name);
        let set = d.join(".seogo/setup.toml");
        let text = std::fs::read_to_string(&set).unwrap();
        assert!(text.contains("autostart = true"), "{text}");
        std::fs::write(&set, text.replace("autostart = true", "autostart = false")).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "ada@example.com"], &["config", "user.name", "Ada"]] {
            git(&d, args);
        }
        self.ok(&["--workspace", name, "setup", "--apply", "--yes"]);
        d
    }

    fn look(&self, name: &str) -> (i32, String) {
        let (code, out, err) = self.run(&["--workspace", name, "summary", "--days", "7", "--needs-look", "--lang", "en"]);
        (code, out + &err)
    }

    fn remember(&self, name: &str) {
        self.ok(&["--workspace", name, "memory", "add", "--owner", "0001", "--text", "Likes tea.", "--room", "Home", "--actor", "Seorangi"]);
    }
}

/// Nothing was written yet, so nothing is missing: no agent is started. Neither where nothing is
/// committed yet, nor in a clone, nor after a commit and a sync that had nothing of seogo.
#[test]
fn a_folder_in_which_nobody_wrote_yet_starts_nobody() {
    let pc = Pc::new();
    let d = pc.made("ws", "en", "markdown");
    let quiet = (3, "Nothing to look at.\n".to_string());
    assert!(d.join(".seogo/local/write.lock").is_file() && !d.join(LOG).exists(), "setup took the lock, and wrote no log");
    assert_eq!(pc.look("ws"), quiet, "as init and setup left it, not committed");
    pc.ok(&["--workspace", "ws", "commit"]);
    assert!(d.join(".seogo/local/commit-state.json").is_file());
    assert_eq!(pc.look("ws"), quiet, "after a commit that had nothing to do");
    let text = pc.ok(&["--workspace", "ws", "summary", "--lang", "en"]);
    assert!(!text.contains("audit log") && text.contains("Writes: 0"), "{text}");
    // on another computer somebody wrote, and here nobody did
    pc.remember("ws");
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "all"]);
    let other = Pc::new();
    git(other.0.path(), &["clone", "-q", d.to_str().unwrap(), "ws"]);
    assert_eq!(other.look("ws"), quiet, "a new clone");
    other.ok(&["--workspace", "ws", "setup", "--apply", "--yes"]);
    assert_eq!(other.look("ws").0, 3, "a clone after setup");
}

/// A write to a card, without a number.
const CARD: &str = "{\"id\": \"0001\", \"fields\": {\"role\": \"hello\"}, \"actor\": \"Seorangi\", \"room\": \"Home\"}";

/// The log is gone and one trace of a write is there: as before, that is something to look at. So is a
/// trace that cannot be read.
#[test]
fn a_lost_log_is_something_to_look_at() {
    let pc = Pc::new();
    let d = pc.made("ws", "en", "markdown");
    let local = d.join(".seogo/local");
    let (requests, locks) = (pc.folder("pc/requests"), d.join("memories/.locks"));
    pc.remember("ws");
    assert_eq!(pc.look("ws").0, 3, "written, not yet a day ago");
    std::fs::remove_file(d.join(LOG)).unwrap();
    let lost = |why: &str| {
        let (code, said) = pc.look("ws");
        assert!(code == 0 && said.contains("Not known (writes): this computer has no audit log"), "{why}: {said}");
    };
    assert!(requests.is_dir() && locks.join("0001.lock").is_file());
    lost("the answer and the lock of the owner");
    std::fs::remove_dir_all(&requests).unwrap();
    lost("only the lock of the owner");
    std::fs::remove_dir_all(&locks).unwrap();
    lost("only what an undo needs");
    std::fs::remove_dir_all(pc.folder("pc/undo")).unwrap();
    assert_eq!(pc.look("ws").0, 3, "no trace is left");
    // a write without a number is not remembered as answered, and one of a card takes no lock of an owner
    pc.ok(&["--workspace", "ws", "call", "node_update", "--json", CARD]);
    assert!(!requests.exists() && !locks.exists());
    std::fs::remove_file(d.join(LOG)).unwrap();
    lost("a card was changed");
    std::fs::remove_dir_all(pc.folder("pc/undo")).unwrap();
    let state = local.join("commit-state.json");
    std::fs::write(&state, "{\"last_id\": \"01\", \"pending\": {}}").unwrap();
    lost("a commit saw the log");
    std::fs::write(&state, "{ broken").unwrap();
    let (code, said) = pc.look("ws");
    assert!(code == 0 && said.contains("not known: writes") && said.contains("commit-state.json"), "{said}");
    std::fs::remove_file(&state).unwrap();
    std::fs::create_dir_all(local.join("txn/0123")).unwrap();
    lost("a write that did not end");
    std::fs::remove_dir_all(local.join("txn")).unwrap();
    std::fs::write(local.join("workspace-id.json"), "{ broken").unwrap();
    assert_eq!(pc.look("ws").0, 0, "it cannot be told whether writes were answered first");
    std::fs::remove_file(local.join("workspace-id.json")).unwrap();
    // and one that is there and cannot be read
    std::fs::create_dir(d.join(LOG)).unwrap();
    assert_eq!(pc.look("ws").0, 0);
}

/// The entries of a database are not in the audit log: with only those there is none, and none is missed.
#[test]
fn a_folder_with_only_a_database_misses_no_log() {
    let pc = Pc::new();
    let d = pc.made("ws", "en", "sqlite");
    pc.remember("ws");
    assert!(d.join("memory.db").is_file() && !d.join(LOG).exists());
    let (_, v, _) = pc.run(&["--workspace", "ws", "summary", "--days", "7", "--needs-look", "--format", "json"]);
    let v: Value = serde_json::from_str(&v).unwrap();
    assert!(why_unknown(&v, "audit").is_empty() && why_unknown(&v, "uncommitted").is_empty(), "{v}");
}

/// Without `--lang` and `SEOGO_LANG` the texts are in the language of the folder, as those of init and setup.
#[test]
fn doctor_and_summary_speak_the_language_of_the_folder() {
    let pc = Pc::new();
    pc.made("en", "en", "markdown");
    let ko = pc.made("ko", "ko", "markdown");
    let hangul = |s: &str| s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
    for args in [&["doctor", "--format", "text"][..], &["doctor", "--fix"], &["summary"], &["summary", "--needs-look"]] {
        let said = |name: &str, more: &[&str]| pc.run(&[&["--workspace", name], args, more].concat()).1;
        assert!(hangul(&said("ko", &[])) && !hangul(&said("ko", &["--lang", "en"])), "{args:?}: {}", said("ko", &[]));
        assert!(!hangul(&said("en", &[])) && hangul(&said("en", &["--lang", "ko"])), "{args:?}: {}", said("en", &[]));
        let set = |lang: &str| {
            let mut c = common::seogo();
            let o = c.env("SEOGO_LANG", lang).arg("--workspace").arg(&ko).args(args).stdin(std::process::Stdio::null()).output().unwrap();
            hangul(&String::from_utf8_lossy(&o.stdout))
        };
        assert!(!set("en") && set("ko_KR.UTF-8"), "{args:?}");
    }
    // a program reads the same whatever the language is
    let json = pc.run(&["--workspace", "ko", "doctor"]).1;
    let v: Value = serde_json::from_str(&json).unwrap();
    assert!(v["items"].as_array().unwrap().iter().any(|i| i["check"] == "server token"), "{v}");
}
