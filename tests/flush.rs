//! Commands and servers around answered writes that are not in the files yet:
//! nothing is committed, pulled or pushed past them.

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use seogo::accept_log::{Accept, FileOp};
use seogo::saver::{Saver, Settings};
use seogo::{accept_place, schedule};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(3600);
/// Files `seogo commit` takes in the fixture.
const PAGE: &str = "wiki/pages/later.md";
const OTHER: &str = "wiki/pages/other.md";

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The fixture as a repository with a remote.
fn repository() -> (common::Fx, tempfile::TempDir) {
    let fx = common::fixture();
    let far = tempfile::tempdir().unwrap();
    git(far.path(), &["init", "-q", "--bare", "-b", "main"]);
    fx.write(".gitignore", "/.seogo/local/\n");
    git(fx.root(), &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(fx.root(), &["config", k, v]);
    }
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "init"]);
    git(fx.root(), &["remote", "add", "origin", far.path().to_str().unwrap()]);
    git(fx.root(), &["push", "-q", "-u", "origin", "main"]);
    (fx, far)
}

/// Writes that a process answered before it was gone.
fn answered(fx: &common::Fx, paths: &[&str]) -> Arc<Saver> {
    let s = answered_in(fx.root(), paths);
    assert_eq!(accept_place::mark(fx.root()).unwrap().is_some(), !paths.is_empty());
    s
}

fn answered_in(root: &Path, paths: &[&str]) -> Arc<Saver> {
    let ws = Arc::new(seogo::store::Workspace::open(root, None).unwrap());
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    for p in paths {
        let w = Accept {
            op: seogo::util::ulid(),
            records: false,
            at: seogo::util::now_rfc3339(),
            date: "2026-01-05".into(),
            request: None,
            tool: "test_write".into(),
            room: "Build".into(),
            actor: "ada".into(),
            targets: vec![],
            confirm: None,
            files: vec![FileOp::Put { path: p.to_string(), before: None, after: format!("# {p}\n") }],
            answer: json!({"ok": true}),
        };
        s.accept(s.number(), w).unwrap();
    }
    s.stop(&ws, Duration::ZERO);
    s
}

fn marked(fx: &common::Fx) -> bool {
    accept_place::mark(fx.root()).unwrap().is_some()
}

fn there(fx: &common::Fx, rel: &str) -> bool {
    fx.root().join(rel).is_file()
}

fn health(fx: &common::Fx, port: u16) -> Value {
    let t = token(fx);
    let (_, body) = seogo::client::get(port, &format!("/health/{t}"), Duration::from_secs(1), Duration::from_secs(10)).unwrap();
    serde_json::from_str(&body).unwrap()
}

#[test]
fn commit_and_sync_save_first_what_a_stopped_server_answered() {
    let (fx, far) = repository();
    answered(&fx, &[PAGE]);
    let (code, r, err) = run(&fx, &["commit"], "");
    assert_eq!((code, &r["ok"], &r["files"]), (0, &json!(true), &json!([PAGE])), "{r} {err}");
    assert!(!marked(&fx));
    answered(&fx, &[OTHER]);
    let (code, r, err) = run(&fx, &["sync", "--push", "--yes"], "");
    assert_eq!((code, &r["push"]["pushed"]), (0, &json!(true)), "{r} {err}");
    assert!(git(far.path(), &["ls-tree", "-r", "--name-only", "main"]).contains(OTHER));
}

/// The mirror runs last in a sync. What was answered since the commit is saved
/// before it: it would bring back an older file of that name. What cannot be saved
/// is in the report, and the mirror waits for the next run.
#[test]
fn the_mirror_of_a_sync_comes_after_every_answered_write() {
    let (fx, _far) = repository();
    fx.write(
        ".seogo/setup.toml",
        "schema_version = 1\n[[resources.tracking]]\npath = \"photos/**\"\nstore = \"exclude\"\n[resources.mirror]\nenabled = true\n",
    );
    fx.write(".gitignore", "/.seogo/local/\n/photos/\n");
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "photos"]);
    let nas = fx.dir.path().join("nas");
    std::fs::create_dir_all(nas.join("photos")).unwrap();
    std::fs::write(nas.join("photos/a.txt"), "an older one").unwrap();
    let local = seogo::local::path(fx.root());
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", nas.to_string_lossy().replace('\\', "/"))).unwrap();
    let sync = |paths: &'static [&'static str]| {
        let root = fx.root().to_path_buf();
        seogo::txn::fault::on("sync_mirror", move || drop(answered_in(&root, paths)));
        let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
        seogo::sync::sync(&ws, false).unwrap()
    };
    let r = sync(&["photos/a.txt", "photos/b.txt"]);
    let m = &r["mirror"];
    assert!(r["ok"] == true && m["error"].is_null() && !marked(&fx), "{r}");
    assert_eq!((&m["to_mirror"], &m["from_mirror"], &m["differ"]), (&json!(["photos/b.txt"]), &json!([]), &json!(["photos/a.txt"])), "{r}");
    assert_eq!(fx.read("photos/a.txt"), "# photos/a.txt\n");

    // a folder is where one should go
    std::fs::create_dir_all(fx.root().join("photos/c.txt/x")).unwrap();
    std::fs::write(nas.join("photos/d.txt"), "from another PC").unwrap();
    let r = sync(&["photos/c.txt"]);
    assert!(r["ok"] == true && r["mirror"]["error"].as_str().unwrap().contains("not in the files yet"), "{r}");
    assert!(r["warnings"].to_string().contains("the mirror is not complete") && !there(&fx, "photos/d.txt"), "{r}");
    std::fs::remove_dir_all(fx.root().join("photos/c.txt")).unwrap();
    let r = sync(&[]);
    assert!(r["mirror"]["error"].is_null() && there(&fx, "photos/c.txt") && there(&fx, "photos/d.txt"), "{r}");
    assert!(nas.join("photos/c.txt").is_file());

    // a mirror of its own leaves out what waits, on both sides
    std::fs::write(nas.join("photos/e.txt"), "an older one").unwrap();
    fx.write("photos/f.txt", "before the write");
    fx.write("photos/g.txt", "nothing waits for it");
    drop(answered_in(fx.root(), &["photos/e.txt", "photos/f.txt"]));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let r = seogo::setup::mirror(&ws, false, false).unwrap();
    assert!(nas.join("photos/g.txt").is_file() && !nas.join("photos/f.txt").exists() && !there(&fx, "photos/e.txt"), "{r}");
}

/// Memories that a killed server answered are in its log only.
#[test]
fn memories_are_not_copied_without_those_that_wait() {
    let fx = common::fixture();
    let to = tempfile::tempdir().unwrap();
    let store = |p: &Path| format!("markdown:{}", p.display());
    let (from, to) = (store(&fx.root().join("memories")), to.path().join("copy"));
    let first = hr(&fx, json!({"id": "0001", "text": "Saved before."}));
    assert_eq!(call(&fx, "memory_add", &first, &["--direct"]).0, 0);
    answered(&fx, &["memories/0001/waits.md"]);
    let export = |more: &[&str]| run(&fx, &[&["export", "--to", &store(&to)], more].concat(), "");
    for r in [export(&[]), export(&["--dry-run"]), run(&fx, &["migrate", "--from", &from, "--to", &store(&to)], "")] {
        assert!(r.0 != 0 && r.2.contains("run `seogo flush` first") && !to.join("0001").exists(), "{r:?}");
    }
    // (the text of the test is no memory: only the refusal is looked at)
    assert_eq!(run(&fx, &["flush"], "").0, 0);
    std::fs::remove_file(fx.root().join("memories/0001/waits.md")).unwrap();
    let r = export(&[]);
    assert!(r.0 == 0 && r.1["verified"] == true && r.1["source_entries"] == 1, "{r:?}");
}

#[test]
fn what_cannot_be_saved_stops_the_sync_before_the_pull() {
    let (fx, far) = repository();
    // the remote has something new
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["clone", "-q", far.path().to_str().unwrap(), "."]);
    std::fs::write(other.path().join("new.txt"), "x").unwrap();
    git(other.path(), &["add", "-A"]);
    git(other.path(), &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "-m", "new"]);
    git(other.path(), &["push", "-q"]);
    // a folder is where the page should go; the other page can be saved
    std::fs::create_dir_all(fx.root().join(PAGE).join("x")).unwrap();
    answered(&fx, &[PAGE, OTHER]);
    let seen = git(fx.root(), &["rev-parse", "origin/main"]);
    let (code, r, err) = run(&fx, &["sync", "--push", "--yes"], "");
    assert_eq!((code, &r["ok"]), (1, &json!(false)), "{r} {err}");
    let why = r["message"].as_str().unwrap();
    assert!(why.starts_with("nothing was pulled or pushed") && why.contains("not in the files yet"), "{why}");
    assert!(r.get("push").is_none() && !there(&fx, "new.txt"));
    assert_eq!(git(fx.root(), &["rev-parse", "origin/main"]), seen);
    assert!(!git(far.path(), &["ls-tree", "-r", "--name-only", "main"]).contains(OTHER));
    // the page that could be saved is committed, and the report names the other
    let c = &r["commit"];
    assert_eq!((&c["files"], &c["waiting_left"]["left"], &c["waiting_left"]["failed"][0]["path"]), (&json!([OTHER]), &json!(1), &json!(PAGE)), "{c}");
    // no command writes past it, and the doctor says what to do
    let args = hr(&fx, json!({"id": "0001", "text": "Not past it."}));
    let (code, v, _) = call(&fx, "memory_add", &args, &["--direct"]);
    assert!(code == 1 && v["error"]["message"].as_str().unwrap().contains("not in the files yet"), "{v}");
    let (_, d, _) = run(&fx, &["doctor"], "");
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "answered writes").unwrap();
    assert!(item["status"] == "warn" && item["detail"].as_str().unwrap().contains("seogo flush"), "{item}");
    // the reason is gone
    std::fs::remove_dir_all(fx.root().join(PAGE)).unwrap();
    let (code, r, err) = run(&fx, &["sync", "--push", "--yes"], "");
    assert_eq!((code, &r["push"]["pushed"]), (0, &json!(true)), "{r} {err}");
    assert!(there(&fx, "new.txt") && there(&fx, PAGE) && !marked(&fx));
}

/// A power failure while a git worked leaves its lock too: what the disk lost is
/// found all the same when the server starts.
#[test]
fn a_lock_of_git_does_not_hide_what_the_power_took() {
    let (fx, _far) = repository();
    fx.write(PAGE, "old\n");
    let ws = Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    let accept = |path: &str, before: Option<&str>| {
        let files = vec![FileOp::Put { path: path.into(), before: before.map(String::from), after: "new\n".into() }];
        let w = Accept { op: seogo::util::ulid(), at: seogo::util::now_rfc3339(), tool: "test_write".into(), files, answer: json!({}), ..Default::default() };
        s.accept(s.number(), w).unwrap();
    };
    accept(PAGE, Some("old\n"));
    assert_eq!(s.flush(&ws, Duration::from_secs(20))["ok"], true);
    accept(OTHER, None);
    s.stop(&ws, Duration::ZERO);
    // as it was, with its old time
    fx.write(PAGE, "old\n");
    let days = std::time::SystemTime::now() - Duration::from_secs(9 * 86_400);
    std::fs::File::options().write(true).open(fx.root().join(PAGE)).unwrap().set_modified(days).unwrap();
    let lock = fx.root().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let booted = (seogo::util::now_secs() + 60).to_string();
    let (_s, port) = serve_as(&fx, "state", |c| c.env("SEOGO_TEST_BOOTED", &booted).spawn().unwrap());
    let mut w = json!(null);
    for _ in 0..400 {
        w = health(&fx, port)["writes"].clone();
        if w["waiting"] == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(w["waiting"], 2, "{w}");
    assert!(!there(&fx, OTHER));
    std::fs::remove_file(&lock).unwrap();
    let (code, r, err) = run(&fx, &["flush"], "");
    assert_eq!((code, &r["ok"], &r["left"], &r["conflicts"]), (0, &json!(true), &json!(0), &json!(1)), "{r} {err}");
    assert_eq!((fx.read(PAGE).as_str(), fx.read(OTHER).as_str()), ("old\n", "new\n"));
    let kept = &seogo::saver::conflicts(fx.root())[0];
    assert_eq!(std::fs::read_to_string(kept.join("0.seogo")).unwrap(), "new\n");
}

/// Copied back by a person, a file has its old time. After a restart of the PC it
/// looks as if the power had taken the new one.
#[test]
fn an_old_file_that_is_back_stays_and_the_saved_text_is_kept_aside() {
    let fx = common::fixture();
    fx.write(PAGE, "old\n");
    let ws = Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    let accept = |path: &str, before: Option<&str>| {
        let files = vec![FileOp::Put { path: path.into(), before: before.map(String::from), after: "new\n".into() }];
        let w = Accept { op: seogo::util::ulid(), at: seogo::util::now_rfc3339(), tool: "test_write".into(), files, answer: json!({}), ..Default::default() };
        s.accept(s.number(), w).unwrap();
    };
    accept(PAGE, Some("old\n"));
    assert_eq!(s.flush(&ws, Duration::from_secs(20))["ok"], true);
    accept(OTHER, None);
    s.stop(&ws, Duration::ZERO);
    fx.write(PAGE, "old\n");
    let days = std::time::SystemTime::now() - Duration::from_secs(9 * 86_400);
    std::fs::File::options().write(true).open(fx.root().join(PAGE)).unwrap().set_modified(days).unwrap();
    let booted = seogo::util::now_secs() + 60;
    let o = command(&fx).arg("flush").env("SEOGO_TEST_BOOTED", booted.to_string()).output().unwrap();
    let r: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((&r["ok"], &r["set_aside"], &r["conflicts"]), (&json!(true), &json!(1), &json!(1)), "{r}");
    assert_eq!((fx.read(PAGE).as_str(), fx.read(OTHER).as_str()), ("old\n", "new\n"));
    let kept = &seogo::saver::conflicts(fx.root())[0];
    assert_eq!(std::fs::read_to_string(kept.join("0.seogo")).unwrap(), "new\n");
}

#[test]
fn a_server_saves_what_the_last_one_left_also_when_it_accepts_nothing() {
    let fx = common::fixture();
    answered(&fx, &[PAGE]);
    let (_s, port) = serve(&fx);
    for _ in 0..400 {
        if !marked(&fx) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(there(&fx, PAGE) && !marked(&fx));
    let h = health(&fx, port);
    assert_eq!((&h["writes"]["state"], &h["writes"]["accepting"]), (&json!("ok"), &json!(false)), "{h}");
}

/// A flush that takes long says how much is left, whether this command saves or a
/// server does, and counts everything once.
#[test]
fn a_flush_on_a_slow_disk_says_that_it_goes_on() {
    for by_server in [false, true] {
        let fx = common::fixture();
        answered(&fx, &[PAGE, OTHER, "wiki/pages/third.md"]);
        fn slow(c: &mut std::process::Command) -> &mut std::process::Command {
            c.env("SEOGO_TEST_SLOW", "500").env("SEOGO_TEST_PART_MS", "300")
        }
        let _s = by_server.then(|| serve_as(&fx, "state", |c| slow(c).spawn().unwrap()));
        let o = slow(&mut command(&fx)).arg("flush").output().unwrap();
        let (r, err): (Value, _) = (serde_json::from_slice(&o.stdout).unwrap(), String::from_utf8_lossy(&o.stderr));
        assert_eq!((&r["ok"], &r["saved"], &r["left"], r.get("going")), (&json!(true), &json!(3), &json!(0), None), "{r} {err}");
        assert!(o.status.success() && err.contains("3 answered write(s) are not in the files yet; saving goes on"), "{by_server} {err}");
        assert!(there(&fx, PAGE) && there(&fx, OTHER));
    }
}

#[test]
fn the_server_flushes_for_a_command_and_can_be_told_to_stop() {
    let fx = common::fixture();
    // as it is without the setting: no log, no mark, no word about it
    let (s, port) = serve(&fx);
    assert!(health(&fx, port).get("writes").is_none() && !marked(&fx));
    let nothing = json!({"ok": true, "saved": 0, "left": 0, "conflicts": 0});
    assert_eq!(run(&fx, &["flush"], "").1, nothing);
    let (_, d, _) = run(&fx, &["doctor"], "");
    assert!(d["items"].as_array().unwrap().iter().all(|i| i["check"] != "answered writes"));
    drop(s);

    let local = seogo_config(&fx);
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, "[accept]\nmode = \"async\"\n").unwrap();
    let (_s, port) = serve(&fx);
    let w = health(&fx, port)["writes"].clone();
    assert_eq!((&w["state"], &w["accepting"]), (&json!("ok"), &json!(true)), "{w}");
    assert!(marked(&fx));
    // a write without the server asks it first
    let args = hr(&fx, json!({"id": "0001", "text": "Beside the server."}));
    assert_eq!(call(&fx, "memory_add", &args, &["--direct"]).0, 0);
    assert_eq!(run(&fx, &["flush"], ""), (0, nothing.clone(), String::new()));
    assert!(marked(&fx));
    let (_, d, _) = run(&fx, &["doctor"], "");
    assert_eq!(d["items"].as_array().unwrap().iter().filter(|i| i["check"] == "answered writes").count(), 2, "{d}");
    assert_eq!(run(&fx, &["flush", "--stop"], "").1, nothing);
    assert!(!marked(&fx));
    assert_eq!(health(&fx, port)["writes"]["accepting"], false);
}

/// A server dies right after it wrote the files and before its log says so, while a sync is
/// on its way: the sync does not take the lines for made twice, and pushes that day too.
#[test]
fn a_sync_goes_on_when_the_server_is_killed_while_it_saves() {
    let (fx, far) = repository();
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("consistent_with = [\"lists\"]\n", "").replace("require_docs = true\n", ""));
    git(fx.root(), &["commit", "-q", "-am", "a page of a person"]);
    let hold = fx.dir.path().join("hold");
    std::fs::write(&hold, "").unwrap();
    let mut sync = command(&fx);
    sync.args(["sync", "--push", "--yes"]).env("SEOGO_TEST_HOLD", format!("sync_committed@{}", hold.display()));
    let sync = sync.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let at = std::path::PathBuf::from(format!("{}.at", hold.display()));
    let begun = std::time::Instant::now();
    while !at.exists() {
        assert!(begun.elapsed() < Duration::from_secs(120), "the sync does not get on");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (mut server, _) = serve_as(&fx, "state", |c| c.env("SEOGO_ACCEPT_MODE", "async").env("SEOGO_TEST_DIE", "save_files@0").spawn().unwrap());
    let eve = json!({"type": "person", "fields": {"team": "02", "lead": false, "tag": "E [Ops\u{b7}Eng] Eve", "name": "Eve", "slug": "eve"}});
    let (code, v, err) = call(&fx, "node_create", &hr(&fx, eve), &[]);
    assert_eq!((code, &v["status"]), (0, &json!("accepted")), "{v} {err}");
    let _ = call(&fx, "workspace_flush", &json!({}), &[]);
    assert!(!server.0.wait().unwrap().success());
    assert_eq!(fx.read("people.jsonl").matches("\"Eve\"").count(), 1, "it was killed after it wrote");
    std::fs::remove_file(&hold).unwrap();
    let o = sync.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{o:?}"));
    assert_eq!((&v["ok"], &v["push"]["pushed"]), (&json!(true), &json!(true)), "{v}");
    assert_eq!(fx.read("people.jsonl").matches("\"Eve\"").count(), 1);
    assert!(git(far.path(), &["show", "main:people.jsonl"]).contains("Eve"));
}

/// Nobody has to edit a file by hand to turn it on or off, and all else in the file stays.
#[test]
fn a_person_turns_it_on_and_off() {
    let fx = common::fixture();
    let local = seogo_config(&fx);
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, "# mine\n[idle]\nquiet_ms = 1500\n").unwrap();
    let setup = |args: &[&str]| run(&fx, &[&["setup", "--json"], args].concat(), "").1;
    assert!(run(&fx, &["setup", "--answer-first", "yes"], "").2.contains("on or off"));
    assert_eq!(setup(&["--answer-first", "off"])["actions"][0]["status"], "ok", "the default");
    // only shown
    let plan = setup(&["--answer-first", "on"]);
    let text = plan["actions"][0]["detail"].as_str().unwrap();
    assert!(plan["actions"].as_array().unwrap().len() == 1 && text.contains("10 minutes") && text.contains("started again"), "{plan}");
    assert!(plan["next"].as_str().unwrap().contains("--answer-first \"on\" --plan"), "{plan}");
    assert!(!std::fs::read_to_string(&local).unwrap().contains("accept"));
    // a server from before goes on as it was, until it is started again
    let (s, port) = serve(&fx);
    let done = setup(&["--apply", "--answer-first", "on", "--plan", plan["plan"].as_str().unwrap()]);
    assert_eq!((&done["ok"], &done["actions"][0]["status"]), (&json!(true), &json!("done")), "{done}");
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "# mine\n[idle]\nquiet_ms = 1500\n\n[accept]\nmode = \"async\"\n");
    assert!(health(&fx, port).get("writes").is_none());
    drop(s);
    let (s, port) = serve(&fx);
    let write = |title: &str| call(&fx, "wiki_page_create", &hr(&fx, page(&fx, title)), &[]).1;
    let first = write("While it is on");
    assert_eq!((&first["status"], &first["saved"]), (&json!("accepted"), &json!(false)), "{first}");
    let file = first["path"].as_str().unwrap().to_string();
    assert!(!there(&fx, &file) && marked(&fx));

    // off: at once, with nothing left behind
    let done = setup(&["--apply", "--yes", "--answer-first", "off"]);
    assert_eq!((&done["ok"], &done["actions"][0]["status"]), (&json!(true), &json!("done")), "{done}");
    assert!(there(&fx, &file) && !marked(&fx), "{done}");
    assert_eq!(health(&fx, port)["writes"]["accepting"], false);
    let next = write("After it was turned off");
    assert!(next["saved"] != false && there(&fx, next["path"].as_str().unwrap()), "{next}");
    drop(s);
    let (_s, port) = serve(&fx);
    assert!(health(&fx, port).get("writes").is_none() && !marked(&fx));
    assert_eq!(setup(&["--answer-first", "off"])["actions"][0]["status"], "ok");
}

/// The local config of the commands `running::command` starts.
fn seogo_config(fx: &common::Fx) -> std::path::PathBuf {
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    fx.dir.path().join("config").join("workspaces").join(name)
}

#[test]
fn the_daily_commit_comes_back_for_what_it_had_to_leave_out() {
    let (fx, _far) = repository();
    let cfg = fx.read("seogo.toml").replace("[commit]\n", "[commit]\nschedule = { enabled = true, at = \"00:00\", window_minutes = 1440 }\n");
    fx.write("seogo.toml", &cfg);
    std::fs::create_dir_all(fx.root().join(PAGE).join("x")).unwrap();
    answered(&fx, &[PAGE, OTHER]);
    // noon in the workspace's time zone: the window does not end meanwhile
    let now = 1_767_571_200;
    let r = schedule::tick(&fx.ws, now).unwrap();
    assert_eq!((&r["ok"], &r["files"]), (&json!(false), &json!([OTHER])), "{r}");
    assert_eq!(schedule::tick(&fx.ws, now + 30), None);
    std::fs::remove_dir_all(fx.root().join(PAGE)).unwrap();
    let r = schedule::tick(&fx.ws, now + 601).unwrap();
    assert_eq!((&r["ok"], &r["files"]), (&json!(true), &json!([PAGE])), "{r}");
    assert_eq!(schedule::tick(&fx.ws, now + 1300), None, "once a day");
}
