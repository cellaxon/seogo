//! Writes that are answered first and saved later: nothing answered is lost and
//! nothing is saved twice, wherever the process is killed.

mod common;

use seogo::accept_log::{Accept, FileOp, Request, read};
use seogo::accept_place;
use seogo::requests::{self, Start};
use seogo::saver::{self, No, PATIENCE, Saver, Settings};
use seogo::store::Workspace;
use seogo::txn::{self, fault};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const LONG: Duration = Duration::from_secs(3600);
const LIST: &str = "list.jsonl";

fn later() -> Settings {
    Settings { quiet: LONG, max_delay: LONG, dir: None }
}

fn workspace(root: &Path) -> Arc<Workspace> {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("seogo.toml"), "schema_version = 1\n[write]\naudit_log = \"audit.jsonl\"\n").unwrap();
    open(root)
}

fn open(root: &Path) -> Arc<Workspace> {
    Arc::new(Workspace::open(root, None).unwrap())
}

fn request(op: &str) -> requests::Request {
    requests::Request::new(&format!("request-{op}"), "test_write", &Map::new()).unwrap()
}

fn write(op: &str, files: Vec<FileOp>) -> Accept {
    let r = request(op);
    Accept {
        op: op.into(),
        records: false,
        // the number is remembered for days from here on
        at: seogo::util::now_rfc3339(),
        date: "2026-01-05".into(),
        request: Some(Request { id: r.id, hash: r.hash }),
        tool: "test_write".into(),
        room: "Build".into(),
        actor: "ada".into(),
        targets: vec!["a".into()],
        confirm: None,
        files,
        answer: json!({"ok": true, "op": op}),
    }
}

fn put(path: &str, before: Option<&str>, after: &str) -> FileOp {
    FileOp::Put { path: path.into(), before: before.map(String::from), after: after.into() }
}

fn line(line: &str) -> FileOp {
    FileOp::Line { path: LIST.into(), line: line.into(), replace: Vec::new() }
}

fn text(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel)).ok()
}

/// The audit entries of writes that are in place.
fn audit(root: &Path) -> Vec<Value> {
    let all: Vec<Value> = text(root, "audit.jsonl").unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let back: Vec<Value> = all.iter().filter(|e| e["rolled_back"] == true).map(|e| e["txn"].clone()).collect();
    all.into_iter().filter(|e| e["op"].is_string() && !back.contains(&e["txn"])).collect()
}

fn ops(root: &Path) -> Vec<String> {
    audit(root).iter().map(|e| e["op"].as_str().unwrap().into()).collect()
}

fn sha(t: &str) -> Value {
    json!(txn::sha256(t.as_bytes()))
}

fn repeated(ws: &Workspace, op: &str) -> Option<Value> {
    match requests::start(ws, &request(op)).unwrap() {
        Start::Done(a) => Some(serde_json::from_str(&a).unwrap()),
        Start::Run(_) => None,
    }
}

fn wait_for(what: &str, f: impl FnMut() -> bool) {
    wait_within(Duration::from_secs(30), what, f);
}

fn wait_within(most: Duration, what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + most;
    while !f() {
        assert!(Instant::now() < end, "no {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A flush that cannot save says why. On a computer that is busy with other things a short one may end
/// before saving was tried once: then the next one says it.
fn refused(s: &Saver, ws: &Workspace, most: Duration, why: &str) -> String {
    let mut said = String::new();
    wait_within(Duration::from_secs(120), why, || {
        let r = s.flush(ws, most);
        assert_eq!(r["ok"], false, "{r}");
        said = r["error"].as_str().unwrap().to_string();
        assert!(said.contains(why) || said.contains("it takes too long"), "{r}");
        said.contains(why)
    });
    said
}

#[test]
fn an_answered_write_is_seen_at_once_and_saved_when_asked() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    std::fs::write(root.join("a.md"), "one\n").unwrap();
    std::fs::write(root.join("gone.md"), "x").unwrap();
    let s = Saver::start(&ws, later(), true).unwrap();
    let from = s.number();
    let n = s.accept(from, write("1", vec![put("a.md", Some("one\n"), "two\n"), line("{\"n\":1}")])).unwrap();
    // it was planned without the first one
    assert_eq!(s.accept(from, write("x", vec![put("a.md", Some("one\n"), "other\n")])), Err(No::Again));
    assert_eq!(s.number(), n);
    let (tell, told) = std::sync::mpsc::channel();
    s.when_saved("1", move || tell.send(()).unwrap());
    s.accept(n, write("2", vec![put("a.md", Some("two\n"), "three\n"), line("{\"n\":2}")])).unwrap();
    s.accept(n, write("3", vec![FileOp::Remove { path: "gone.md".into(), before: "x".into() }, put("new/b.md", None, "b")])).unwrap();
    assert_eq!(ws.read_file("a.md").unwrap().unwrap(), b"three\n");
    assert_eq!(ws.read_file("gone.md").unwrap(), None);
    assert_eq!(text(root, "a.md").unwrap(), "one\n");
    let st = s.status(root);
    assert_eq!((&st["state"], &st["waiting"], &st["accepting"]), (&json!("waiting"), &json!(3), &json!(true)));
    // the same request again gets the same answer; another with its number does not
    let again = repeated(&ws, "1").unwrap();
    assert_eq!((&again["op"], &again["repeated"]), (&json!("1"), &json!(true)));
    let other = requests::Request::with_hash("request-1", "test_write", "0".into()).unwrap();
    assert!(requests::start(&ws, &other).err().unwrap().text.starts_with(requests::REUSED));

    assert!(told.try_recv().is_err(), "its files are not there");
    let r = s.flush(&ws, PATIENCE);
    assert_eq!(r, json!({"ok": true, "saved": 3, "left": 0, "conflicts": 0}));
    told.recv_timeout(LONG).unwrap();
    assert_eq!(text(root, "a.md").unwrap(), "three\n");
    assert_eq!(text(root, LIST).unwrap(), "{\"n\":1}\n{\"n\":2}\n");
    assert_eq!((text(root, "gone.md"), text(root, "new/b.md").as_deref()), (None, Some("b")));
    // one entry per write, each from what the one before left
    let a = audit(root);
    assert_eq!(ops(root), ["1", "2", "3"]);
    assert_eq!((&a[0]["files"][0]["before"], &a[0]["files"][0]["after"]), (&sha("one\n"), &sha("two\n")));
    assert_eq!((&a[1]["files"][0]["before"], &a[1]["files"][0]["after"]), (&sha("two\n"), &sha("three\n")));
    assert_eq!(a[0]["files"][1]["after"], a[1]["files"][1]["before"]);
    assert_eq!((&a[0]["request_id"], &a[0]["room"], a[0]["accepted_at"].as_str() <= a[0]["time"].as_str()), (&json!("request-1"), &json!("Build"), true));
    assert_eq!(repeated(&ws, "1").unwrap()["op"], "1");
    assert_eq!(s.status(root)["state"], "ok");

    // a stop without anything left takes the mark away, and nothing is accepted
    s.stop(&ws, PATIENCE);
    assert_eq!(accept_place::mark(root).unwrap(), None);
    assert!(matches!(s.accept(s.number(), write("4", vec![])), Err(No::Closed(_) | No::Unknown(_))));
}

#[test]
fn it_is_saved_after_a_quiet_time_or_at_the_latest_after_the_delay() {
    common::isolate_state();
    for busy in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let ws = workspace(d.path());
        let short = Duration::from_millis(300);
        let settings = if busy { Settings { max_delay: short, ..later() } } else { Settings { quiet: short, ..later() } };
        let _call = busy.then(|| ws.scheduler().call_guard());
        let s = Saver::start(&ws, settings, true).unwrap();
        s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
        assert_eq!(text(d.path(), "a.md"), None);
        wait_for("saved file", || s.status(d.path())["waiting"] == 0);
        assert_eq!(text(d.path(), "a.md").unwrap(), "a");
        s.stop(&ws, PATIENCE);
    }
}

#[test]
fn what_somebody_else_wrote_stays_and_the_accepted_text_is_kept_aside() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    std::fs::write(root.join("a.md"), "one").unwrap();
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("a.md", Some("one"), "two"), put("b.md", None, "b")])).unwrap();
    // tied to the first by b.md; never half of it
    s.accept(1, write("2", vec![put("b.md", Some("b"), "bb"), put("c.md", None, "c")])).unwrap();
    s.accept(2, write("3", vec![put("d.md", None, "d")])).unwrap();
    // somebody writes the same text as seogo: nothing to do, and no write of seogo
    s.accept(3, write("4", vec![put("e.md", None, "e")])).unwrap();
    std::fs::write(root.join("e.md"), "e").unwrap();
    std::fs::write(root.join("a.md"), "mine").unwrap();
    let r = s.flush(&ws, PATIENCE);
    assert_eq!(r, json!({"ok": true, "saved": 2, "left": 0, "set_aside": 2, "conflicts": 1}));
    assert!(!saver::holds_back_push(&r));
    assert_eq!(text(root, "a.md").unwrap(), "mine");
    assert_eq!((text(root, "b.md"), text(root, "c.md"), text(root, "d.md").as_deref()), (None, None, Some("d")));
    assert_eq!(ops(root), ["3"]);
    // everybody sees the file as it is again
    assert_eq!(ws.read_file("a.md").unwrap().unwrap(), b"mine");
    let kept = &saver::conflicts(root)[0];
    let info: Value = serde_json::from_slice(&std::fs::read(kept.join("info.json")).unwrap()).unwrap();
    assert_eq!((info["writes"].as_array().unwrap().len(), &info["files"][0]["path"]), (2, &json!("a.md")));
    let file = |kind: &str| std::fs::read_to_string(kept.join(info["files"][0][kind].as_str().unwrap())).unwrap();
    assert_eq!((file("base"), file("seogo"), file("person")), ("one".into(), "two".into(), "mine".into()));
    assert_eq!(s.status(root)["state"], "conflict");
    // it was answered: the same request does not write it again
    assert_eq!(repeated(&ws, "1").unwrap()["op"], "1");
    s.stop(&ws, PATIENCE);
}

#[test]
fn one_blocked_file_does_not_hold_up_the_others() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    // a folder is where the file should go
    std::fs::create_dir_all(root.join("a.md/x")).unwrap();
    s.accept(0, write("1", vec![put("a.md", None, "a"), line("1")])).unwrap();
    s.accept(1, write("2", vec![put("b.md", None, "b"), line("2")])).unwrap();
    let r = s.flush(&ws, PATIENCE);
    assert_eq!((&r["ok"], &r["saved"], &r["left"], &r["failed"][0]["op"]), (&json!(false), &json!(1), &json!(1), &json!("1")), "{r}");
    assert!(saver::holds_back_push(&r));
    assert_eq!((text(root, "b.md").as_deref(), text(root, LIST).as_deref()), (Some("b"), Some("2\n")));
    // the reason is gone: it is saved by itself
    std::fs::remove_dir_all(root.join("a.md")).unwrap();
    wait_for("retry", || s.status(root)["waiting"] == 0);
    assert_eq!((text(root, "a.md").as_deref(), text(root, LIST).as_deref()), (Some("a"), Some("2\n1\n")));
    assert_eq!(ops(root), ["2", "1"]);
    s.stop(&ws, PATIENCE);
}

/// Some of a batch are saved, then something fails: when the rest is tried one by
/// one, the saved ones are not taken up again.
#[test]
fn what_a_batch_saved_before_it_failed_is_left_alone() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("seogo.toml"), "schema_version = 1\n[wiki]\npages = \"wiki/*.md\"\n[write]\naudit_log = \"audit.jsonl\"\n").unwrap();
    std::fs::create_dir_all(root.join("wiki")).unwrap();
    std::fs::write(root.join("wiki/a.md"), "# A\n\none\n\ntwo\n\nthree\n").unwrap();
    std::fs::write(root.join("b.md"), "b\n").unwrap();
    let ws = open(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    // two writes of one line: with the second in the file the first does not fit any more
    let say = |one: &str| format!("# A\n\n{one}\n\ntwo\n\nthree\n");
    s.accept(0, write("1", vec![put("wiki/a.md", Some(&say("one")), &say("ONE"))])).unwrap();
    s.accept(1, write("2", vec![put("wiki/a.md", Some(&say("ONE")), &say("1"))])).unwrap();
    s.accept(2, write("3", vec![put("b.md", Some("b\n"), "B\n")])).unwrap();
    // a person changed another line of the page, which is put together, and all of the
    // other file, which has to be kept aside; and that fails
    std::fs::write(root.join("wiki/a.md"), "# A\n\none\n\ntwo\n\nTHREE\n").unwrap();
    std::fs::write(root.join("b.md"), "by hand\n").unwrap();
    std::fs::create_dir_all(root.join(".seogo/local")).unwrap();
    std::fs::write(root.join(".seogo/local/conflicts"), "").unwrap();
    let r = s.flush(&ws, PATIENCE);
    assert_eq!((&r["ok"], &r["left"], &r["failed"][0]["op"]), (&json!(false), &json!(1), &json!("3")), "{r}");
    std::fs::remove_file(root.join(".seogo/local/conflicts")).unwrap();
    wait_for("retry", || s.status(root)["waiting"] == 0);
    let kept: Vec<String> = saver::conflicts(root).iter().map(|d| d.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(kept, ["3"], "a saved write is kept aside");
    assert_eq!(text(root, "wiki/a.md").unwrap(), "# A\n\n1\n\ntwo\n\nTHREE\n");
    assert_eq!(ops(root), ["1", "2"]);
    s.stop(&ws, PATIENCE);
}

/// The files of a batch are in place and only its commit could not be recorded: its
/// lines are not added again.
#[test]
fn a_batch_that_was_left_in_place_is_not_written_again() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![line("1")])).unwrap();
    s.accept(1, write("2", vec![line("2")])).unwrap();
    fault::set_in("flush_committed", &ws.root);
    fault::set_in("mark_taken_back", &ws.root);
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!((text(root, LIST).as_deref(), s.status(root)["waiting"].clone()), (Some("1\n2\n"), json!(0)));
    s.stop(&ws, PATIENCE);
}

#[test]
fn a_merge_of_a_person_puts_saving_off() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(root).status().unwrap().success();
    assert!(ok);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    std::fs::write(root.join(".git/MERGE_HEAD"), "0\n").unwrap();
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("a merge is in progress"), "{r}");
    assert_eq!((text(root, "a.md"), &s.status(root)["state"]), (None, &json!("waiting")));
    std::fs::remove_file(root.join(".git/MERGE_HEAD")).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!(text(root, "a.md").unwrap(), "a");
    // a git that was ended while it changed the files leaves only its lock. Whoever
    // takes that back with `git reset --hard` takes back what is saved before
    let lock = root.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    s.accept(s.number(), write("2", vec![put("a.md", Some("a"), "b")])).unwrap();
    refused(&s, &ws, Duration::from_secs(4), "index.lock");
    assert_eq!((text(root, "a.md").unwrap(), &s.status(root)["state"]), ("a".into(), &json!("waiting")));
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!(text(root, "a.md").unwrap(), "b");
    // one that is there for a moment is waited for, also longer than one look
    for (n, after) in [("2a", 300), ("3", 3000)] {
        std::fs::write(&lock, "").unwrap();
        s.accept(s.number(), write(n, vec![put("a.md", text(root, "a.md").as_deref(), n)])).unwrap();
        std::thread::scope(|t| {
            let f = t.spawn(|| s.flush(&ws, PATIENCE));
            std::thread::sleep(Duration::from_millis(after));
            std::fs::remove_file(&lock).unwrap();
            assert_eq!(f.join().unwrap()["ok"], true);
        });
        assert_eq!(text(root, "a.md").unwrap(), n);
    }
    s.accept(s.number(), write("4", vec![put("a.md", Some("3"), "4")])).unwrap();
    // a rebase takes the lock before it says that it is one: its files are not touched
    let (git, held) = (root.join(".git"), lock.clone());
    // on the thread that saves, when it has looked once and begins
    s.when_saved("4", move || {
        fault::on("save_begin", move || {
            std::fs::write(&held, "").unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                std::fs::create_dir(git.join("rebase-merge")).unwrap();
                std::fs::remove_file(held).unwrap();
            });
        })
    });
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    s.accept(s.number(), write("5", vec![put("a.md", Some("4"), "5")])).unwrap();
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("a rebase is in progress"), "{r}");
    assert_eq!(text(root, "a.md").unwrap(), "4");
    // the steps that the error names, done one after another as they stand there: a git
    // was ended when it had changed one file
    let git = |args: &[&str]| {
        let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        std::process::Command::new("git").args(id).args(args).current_dir(root).output().unwrap().status.success()
    };
    assert!(git(&["add", "a.md"]) && git(&["commit", "-q", "-m", "x"]));
    std::fs::write(&lock, "").unwrap();
    // not before: it would be saved in between
    std::fs::remove_dir(root.join(".git/rebase-merge")).unwrap();
    std::fs::write(root.join("a.md"), "half").unwrap();
    let e = refused(&s, &ws, Duration::from_secs(4), "index.lock");
    let steps = ["git status", "stop the seogo servers", "delete that file", "put those files back", "start the servers again"];
    let at: Vec<usize> = steps.iter().map(|p| e.find(p).unwrap_or_else(|| panic!("{p}: {e}"))).collect();
    assert!(at.is_sorted(), "{e}");
    let begun = Instant::now();
    s.stop(&ws, PATIENCE);
    assert!(begun.elapsed() < Duration::from_secs(20) && accept_place::mark(root).unwrap().is_some());
    assert!(!git(&["checkout", "--", "a.md"]), "git puts nothing back while its lock is there");
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(text(root, "a.md").unwrap(), "half", "nobody saves in between");
    assert!(git(&["checkout", "--", "a.md"]));
    assert_eq!(text(root, "a.md").unwrap(), "4");
    let ws = open(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!((text(root, "a.md").unwrap(), ops(root)), ("5".into(), ["1", "2", "2a", "3", "4", "5"].map(String::from).to_vec()));
    s.stop(&ws, PATIENCE);
}

/// From now on this step takes longer on this thread, each time.
fn slow(point: &'static str, by: Duration, begun: Arc<AtomicUsize>) {
    fault::on(point, move || {
        begun.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(by);
        slow(point, by, begun);
    });
}

/// On this thread a file gets to disk before each look at what is saved.
fn a_file_each_round() {
    fault::on("save_look", || {
        seogo::calllog::disk_sync(|| Ok::<_, ()>(())).unwrap();
        a_file_each_round();
    });
}

/// The flushes of the first transaction after the write "0", with its answers.
fn count_flushes(s: &Saver) -> std::sync::mpsc::Receiver<Option<u64>> {
    let (to, counted) = std::sync::mpsc::channel();
    // on the thread that saves
    s.when_saved("0", move || {
        fault::on("save_begin", seogo::calllog::begin);
        fault::on("save_answers", move || to.send(seogo::calllog::finish()["disk.sync"]["n"].as_u64()).unwrap());
    });
    counted
}

/// How often saving ten new pages flushes to disk. Each flush protects something
/// (docs/write-guarantees.md): one less may be a write that a power failure takes,
/// one more is time on a hard disk.
#[test]
fn a_batch_flushes_each_folder_once() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("0", vec![put("pages/0.md", None, "0")])).unwrap();
    let counted = count_flushes(&s);
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    for n in 1..=10 {
        s.accept(s.number(), write(&n.to_string(), vec![put(&format!("pages/{n}.md"), None, "p")])).unwrap();
    }
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == true && r["saved"] == 10, "{r}");
    // the journal three times, the audit log, ten new files, their names, ten answers
    let expected = if cfg!(windows) { 36 } else { 33 };
    assert_eq!(counted.recv().unwrap(), Some(expected));
    s.stop(&ws, PATIENCE);
}

/// Not only one folder: each whose names change is flushed once, also one above a
/// new folder and one that lost a file.
#[test]
fn every_folder_of_a_batch_is_flushed() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    for name in ["gone/x.md", "old/y.md"] {
        std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
        std::fs::write(root.join(name), "old").unwrap();
    }
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("0", vec![put("0.md", None, "0")])).unwrap();
    let counted = count_flushes(&s);
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let files = [put("a/b/new.md", None, "new"), FileOp::Remove { path: "gone/x.md".into(), before: "old".into() }, put("old/y.md", Some("old"), "new")];
    for (n, f) in files.into_iter().enumerate() {
        s.accept(s.number(), write(&format!("w{n}"), vec![f])).unwrap();
    }
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == true && r["saved"] == 3, "{r}");
    // two new texts and two copies of old ones; the folders a/b, a, the one above, gone, old
    assert_eq!(counted.recv().unwrap(), Some(if cfg!(windows) { 15 } else { 24 }));
    s.stop(&ws, PATIENCE);
}

/// Two writes fail one by one, then a third needs both: they are one from then on.
/// What was noted about the later one must not have it tried without a pause.
#[test]
fn writes_that_became_one_are_not_tried_without_end() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("0", vec![put("0.md", None, "0")])).unwrap();
    let (fails, looks) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
    let (to_fail, count) = (fails.clone(), looks.clone());
    fn counted(n: Arc<AtomicUsize>) {
        fault::on("save_look", move || {
            n.fetch_add(1, Ordering::SeqCst);
            counted(n);
        });
    }
    s.when_saved("0", move || {
        counted(count);
        fails_while(to_fail, Arc::default());
    });
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    s.accept(s.number(), write("y", vec![put("y.md", None, "y")])).unwrap();
    s.accept(s.number(), write("x", vec![put("x.md", None, "x")])).unwrap();
    let ops = |r: &Value| r["failed"].as_array().unwrap().iter().map(|f| f["op"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let r = s.flush(&ws, PATIENCE);
    assert_eq!(ops(&r), ["x", "y"], "{r}");
    s.accept(s.number(), write("both", vec![put("y.md", Some("y"), "Y"), put("x.md", Some("x"), "X")])).unwrap();
    let r = s.flush(&ws, PATIENCE);
    let before = looks.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_secs(3));
    let tried = looks.load(Ordering::SeqCst) - before;
    assert!(tried < 5, "{tried} times in 3 s: {r}");
    assert_eq!(ops(&r), ["y"], "{r}");
    fails.store(false, Ordering::SeqCst);
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == true && text(root, "x.md").unwrap() == "X", "{r}");
    s.stop(&ws, PATIENCE);
}

/// As long as `fails`, no transaction on this thread gets to disk. Counts them.
fn fails_while(fails: Arc<AtomicBool>, begun: Arc<AtomicUsize>) {
    fault::on("save_begin", move || {
        begun.fetch_add(1, Ordering::SeqCst);
        if fails.load(Ordering::SeqCst) {
            fault::set("keep_names");
        }
        fails_while(fails, begun);
    });
}

/// Saving fails again and again, and others keep asking for it, as a server that
/// answers no more writes first does for each write. Whoever waits still ends,
/// also when what they wrote later fails too, and not before it was tried for a while.
#[test]
fn flushes_of_others_do_not_keep_one_waiting() {
    common::isolate_state();
    // what concerns all writes, and one write alone
    for all in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
        // on the thread that saves
        let fails = Arc::new(AtomicBool::new(!all));
        let to_fail = fails.clone();
        let rounds = Arc::new(AtomicUsize::new(0));
        let count = rounds.clone();
        s.when_saved("1", move || {
            a_file_each_round();
            fails_while(to_fail, count);
        });
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        let log = root.join("audit.jsonl");
        if all {
            std::fs::rename(&log, root.join("kept.jsonl")).unwrap();
            std::fs::create_dir(&log).unwrap();
        }
        s.accept(s.number(), write("2", vec![put("b.md", None, "b")])).unwrap();
        let patience = Duration::from_secs(3);
        let over = AtomicBool::new(false);
        let (over, s, ws) = (&over, &s, &ws);
        std::thread::scope(|t| {
            let start = Instant::now();
            t.spawn(move || {
                let begun = start;
                // not for ever: this test has to end when it fails
                for n in 0.. {
                    if over.load(Ordering::SeqCst) || begun.elapsed() > Duration::from_secs(150) {
                        break;
                    }
                    if !all && n % 5 == 0 {
                        s.accept(s.number(), write(&format!("later{n}"), vec![put(&format!("later{n}.md"), None, "l")])).unwrap();
                    }
                    t.spawn(move || s.flush(ws, patience));
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            // on a computer that is busy with other things one may end before saving was tried once, and
            // has no reason to name: then the next one has. Each of them ends in its time
            let r = loop {
                let (begun, before) = (Instant::now(), rounds.load(Ordering::SeqCst));
                let r = s.flush(ws, patience);
                let took = begun.elapsed();
                // on a busy disk a round takes a second: then what counts is that they end
                let rounds = rounds.load(Ordering::SeqCst) - before;
                let ends = took < Duration::from_secs(15) || !all && rounds <= 40;
                let tried = !r["failed"].as_array().unwrap().is_empty();
                let ends = ends && (all || !tried || took > Duration::from_secs(5));
                if !(r["ok"] == false && ends && begun.duration_since(start) < Duration::from_secs(120)) {
                    over.store(true, Ordering::SeqCst);
                    panic!("{all} {took:?} {rounds} rounds {r}");
                }
                if tried {
                    break r;
                }
            };
            over.store(true, Ordering::SeqCst);
            // later ones fail too, but that is not why
            let failed: Vec<&Value> = r["failed"].as_array().unwrap().iter().map(|f| &f["op"]).collect();
            assert_eq!(failed, [if all { "" } else { "2" }], "{r}");
        });
        // the reason is gone: the next one does not count what failed before
        if all {
            std::fs::remove_dir(&log).unwrap();
            std::fs::rename(root.join("kept.jsonl"), &log).unwrap();
        }
        fails.store(false, Ordering::SeqCst);
        let r = s.flush(ws, PATIENCE);
        assert!(r["ok"] == true && text(root, "b.md").unwrap() == "b", "{all} {r}");
        s.stop(ws, Duration::ZERO);
    }
}

/// A transaction of many files on a hard disk takes longer than a flush waits for
/// something to happen: each file on disk is something. A server that ends does
/// not wait for all of it.
#[test]
fn a_big_transaction_on_a_slow_disk_is_not_given_up() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    // on the thread that saves
    let staging = Arc::new(AtomicUsize::new(0));
    let count = staging.clone();
    s.when_saved("1", move || slow("txn_staging", Duration::from_millis(1500), count));
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let many = |op: &str, files: usize| write(op, (0..files).map(|n| put(&format!("{op}/{n}.md"), None, op)).collect());
    s.accept(s.number(), many("2", 12)).unwrap();
    let begun = Instant::now();
    // longer than one file takes on a hard disk that others keep busy, shorter than all files
    let patience = Duration::from_secs(15);
    let r = s.flush(&ws, patience);
    assert!(r["ok"] == true && r["saved"] == 1 && begun.elapsed() > patience, "{:?} {r}", begun.elapsed());
    s.accept(s.number(), many("3", 8)).unwrap();
    std::thread::scope(|t| {
        let before = staging.load(Ordering::SeqCst);
        t.spawn(|| s.flush(&ws, PATIENCE));
        // it has begun, and all its files take 12 s from here
        wait_for("the transaction", || staging.load(Ordering::SeqCst) > before);
        let begun = Instant::now();
        s.stop_within(&ws, Duration::ZERO, Duration::from_millis(100));
        assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
        assert!(text(root, "3/4.md").is_none() && accept_place::mark(root).unwrap().is_some());
    });
    // here the process goes on, and so does its thread
    wait_within(Duration::from_secs(120), "file", || text(root, "3/4.md").is_some());
    assert_eq!(ops(root), ["1", "2", "3"]);
}

/// Another process has the writer lock for long (a sync whose rebase takes up to
/// 30 minutes): writes are answered meanwhile and saved soon after.
#[test]
fn writes_are_answered_while_another_process_holds_the_lock() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, Settings { quiet: Duration::ZERO, max_delay: Duration::ZERO, dir: None }, true).unwrap();
    let other = txn::lock_file(&root.join(".seogo/local/write.lock"), Duration::from_secs(5)).unwrap();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    // the saver has waited for the lock in vain
    wait_for("try", || s.status(root)["last_error"].as_str().is_some_and(|e| e.contains("write.lock")));
    // this one is answered while it tries again
    s.accept(0, write("2", vec![put("b.md", None, "b")])).unwrap();
    assert_eq!((text(root, "a.md"), text(root, "b.md")), (None, None));
    drop(other);
    wait_for("save", || s.status(root)["waiting"] == 0);
    assert_eq!((text(root, "a.md").unwrap(), text(root, "b.md").unwrap()), ("a".into(), "b".into()));
    assert_eq!(ops(root), ["1", "2"]);
    s.stop(&ws, PATIENCE);
}

#[test]
fn a_write_nobody_looks_after_is_not_written_past() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    // its owner is there and will save it
    drop(txn::write_lock(root).unwrap());
    // the time is over before it is saved
    std::fs::create_dir_all(root.join("a.md/x")).unwrap();
    s.stop(&ws, Duration::from_millis(300));
    drop((s, ws));
    // on Linux a process that another test starts right now has a copy of the open
    // log for a moment, so it still seems to have an owner
    let mut e = None;
    wait_for("refusal", || {
        e = txn::write_lock(root).err();
        e.is_some()
    });
    assert!(e.as_ref().unwrap().contains("seogo flush"), "{e:?}");
    std::fs::remove_dir_all(root.join("a.md")).unwrap();
    // the next process saves it without a server, then writes
    let ws = open(root);
    assert_eq!(Saver::absorb(&ws, PATIENCE).unwrap().unwrap()["ok"], true);
    assert_eq!(text(root, "a.md").unwrap(), "a");
    assert_eq!(Saver::absorb(&ws, PATIENCE).unwrap(), None);
    drop(txn::write_lock(root).unwrap());
}

#[test]
fn what_could_not_be_recorded_is_not_answered_as_done() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    let log = s.mark.log.clone();
    for point in ["log_write", "log_sync"] {
        fault::set_in(point, &log);
        let e = s.accept(s.number(), write("1", vec![put("a.md", None, "a")])).unwrap_err();
        assert!(matches!(&e, No::Refused(e) if e.contains("accept_log_full")), "{point}: {e:?}");
        assert_eq!((ws.read_file("a.md").unwrap(), repeated(&ws, "1")), (None, None), "{point}");
        assert_eq!(s.status(root)["waiting"], 0);
    }
    s.accept(s.number(), write("2", vec![put("a.md", None, "a")])).unwrap();

    // it cannot be taken back either: nobody says that it was done or was not,
    // until the log is read again
    fault::set_in("log_sync", &log);
    fault::set_in("log_undo", &log);
    let e = s.accept(s.number(), write("3", vec![put("b.md", None, "b")])).unwrap_err();
    assert!(matches!(e, No::Unknown(_)), "{e:?}");
    wait_for("answer after the log was read again", || repeated(&ws, "3").is_some());
    // what was read may have been in memory only: it is written once more
    let lines = |op: &str| {
        let all = std::fs::read_dir(&log).unwrap().filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok()).collect::<String>();
        all.matches(&format!("\"kind\":\"accept\",\"op\":\"{op}\"")).count()
    };
    assert_eq!((lines("2"), lines("3")), (1, 2));
    assert_eq!(read(&log).unwrap().writes.len(), 2);
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    s.stop(&ws, PATIENCE);
    assert_eq!((ops(root), text(root, "b.md").unwrap()), (vec!["2".to_string(), "3".to_string()], "b".to_string()));
}

#[test]
fn nothing_goes_on_without_a_log_that_is_not_there() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = &d.path().join("ws");
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    let log = s.mark.log.clone();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    s.stop(&ws, Duration::ZERO);
    drop((s, ws));
    let away = log.with_extension("away");
    let look = || {
        let ws = open(root);
        let start = Instant::now();
        let flush = saver::flush_command(&ws, false, false).err();
        assert!(start.elapsed() < PATIENCE / 2, "waiting does not bring it back");
        let left = ws.save_waiting_writes().unwrap().left.unwrap()["error"].as_str().map(String::from);
        let start = Saver::start(&ws, later(), true).err();
        for e in [flush, left, start, txn::write_lock(root).err()] {
            let e = e.unwrap();
            assert!(e.contains("answered writes are missing") && e.contains(&seogo::util::display_path(&log)), "{e}");
        }
        let doctor = saver::doctor_items(root);
        assert!(doctor.iter().any(|(s, t)| *s == "error" && t.contains("answered writes are missing")), "{doctor:?}");
        assert!(accept_place::mark(root).unwrap().is_some());
    };
    std::fs::rename(&log, &away).unwrap();
    look();
    assert!(!log.exists(), "no new one in its place");
    std::fs::rename(&away, &log).unwrap();
    let segment = std::fs::read_dir(&log).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "log")).unwrap();
    std::fs::rename(&segment, &away).unwrap();
    look();
    std::fs::rename(&away, &segment).unwrap();
    // it is back: nothing was lost
    let ws = open(root);
    assert_eq!(saver::flush_command(&ws, false, true).unwrap()["saved"], 1);
    assert_eq!(text(root, "a.md").unwrap(), "a");

    // a person gives it up
    for whole in [true, false] {
        let ws = open(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("2", vec![put("b.md", None, "b")])).unwrap();
        s.stop(&ws, Duration::ZERO);
        drop((s, ws));
        if whole {
            std::fs::remove_dir_all(&log).unwrap();
        } else {
            for e in std::fs::read_dir(&log).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")) {
                std::fs::remove_file(e).unwrap();
            }
        }
        look();
        let ws = open(root);
        let r = saver::flush_command(&ws, false, true).unwrap();
        assert!(r["ok"] == true && r["accepted_loss"].is_string(), "{r}");
        assert!(accept_place::mark(root).unwrap().is_none() && text(root, "b.md").is_none());
        drop(txn::write_lock(root).unwrap());
    }
}

#[test]
fn damaged_lines_are_named_until_somebody_removed_the_copies() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    let log = s.mark.log.clone();
    s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
    s.accept(0, write("2", vec![put("b.md", None, "b")])).unwrap();
    s.stop(&ws, Duration::ZERO);
    drop((s, ws));
    let segment = std::fs::read_dir(&log).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "log")).unwrap();
    let mut bytes = std::fs::read(&segment).unwrap();
    bytes[60] ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    // three times: the segment itself is gone by then
    for _ in 0..3 {
        let ws = open(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        for n in 0..3 {
            let path = format!("n{n}-{}.md", seogo::util::ulid());
            s.accept(s.number(), write(&path.clone(), vec![put(&path, None, "n")])).unwrap();
            assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        }
        let st = s.status(root);
        assert!(st["state"] == "damaged" && st["last_error"].as_str().unwrap().contains("damaged"), "{st}");
        s.stop(&ws, PATIENCE);
        let doctor = saver::doctor_items(root);
        assert!(doctor.iter().any(|(s, t)| *s == "error" && t.contains("damaged")), "{doctor:?}");
        let f = ws.save_waiting_writes().unwrap();
        assert!(f.left.is_none() && f.notes.iter().any(|n| n.contains("damaged")), "{:?}", f.notes);
    }
    assert!(!segment.exists() && text(root, "b.md").is_some());
    std::fs::remove_dir_all(log.join("damaged")).unwrap();
    assert!(saver::doctor_items(root).iter().all(|(_, t)| !t.contains("damaged")));
    assert!(open(root).save_waiting_writes().unwrap().notes.is_empty());
}

/// Only `meta.json` is gone or cannot be read: the writes are there and are saved,
/// and only what is really missing is called lost.
#[test]
fn giving_up_a_log_saves_what_is_still_there() {
    common::isolate_state();
    for (meta, gap) in [(None, false), (Some(""), false), (Some("{\"v\""), false), (None, true)] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        let log = s.mark.log.clone();
        s.accept(0, write("1", vec![put("a.md", None, "a")])).unwrap();
        s.stop(&ws, Duration::ZERO);
        drop((s, ws));
        match meta {
            Some(t) => std::fs::write(log.join("meta.json"), t).unwrap(),
            None => std::fs::remove_file(log.join("meta.json")).unwrap(),
        }
        if gap {
            std::fs::write(log.join("0000000003.log"), "").unwrap();
        }
        let ws = open(root);
        let e = saver::flush_command(&ws, false, false).unwrap_err();
        assert!(e.contains("answered writes are missing") && e.contains("--accept-loss"), "{e}");
        assert!(accept_place::mark(root).unwrap().is_some() && text(root, "a.md").is_none());
        let r = saver::flush_command(&ws, false, true).unwrap();
        assert_eq!((&r["ok"], &r["saved"], &r["left"], text(root, "a.md").as_deref()), (&json!(true), &json!(1), &json!(0), Some("a")), "{r}");
        assert_eq!((r["accepted_loss"].as_str().is_some_and(|l| l.contains("0000000002.log")), r["note"].is_string()), (gap, !gap), "{r}");
        assert!(accept_place::mark(root).unwrap().is_none());
        drop(txn::write_lock(root).unwrap());
        // a server that starts later finds nothing to save again
        let s = Saver::start(&ws, later(), true).unwrap();
        assert_eq!(s.status(root)["waiting"], 0);
        s.stop(&ws, PATIENCE);
    }
}

// ---------------------------------------------------------------- killed

const ROOT: &str = "SEOGO_TEST_SAVER_ROOT";
const POINT: &str = "SEOGO_TEST_SAVER_POINT";

/// The process that is killed. Prints a line for each answer.
#[test]
fn killed_child() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let ws = open(&root);
    let s = Saver::start(&ws, later(), true).unwrap();
    let first = write("1", vec![put("a.md", Some("one\n"), "two\n"), put("new/b.md", None, "b"), line("1")]);
    if point.starts_with("log_") || point == "accepted" {
        fault::die_at(&point);
    }
    s.accept(0, first).unwrap();
    println!("answered 1");
    s.accept(1, write("2", vec![put("a.md", Some("two\n"), "three\n"), line("2")])).unwrap();
    println!("answered 2");
    if point == "answered" {
        seogo::txn::fault::end_now();
    }
    if point == "txn_restore" {
        // the commit is not on disk, so the files are put back; the kill is in between
        fault::set_in("flush_committed", &ws.root);
    }
    fault::die_at(&point);
    s.flush(&ws, PATIENCE);
    // the last points are after the last answer
    std::thread::sleep(Duration::from_secs(20));
}

#[test]
fn a_kill_at_any_point_loses_nothing_and_saves_nothing_twice() {
    // in the order they are reached; see design table in docs/write-guarantees.md
    let points = [
        "log_half",
        "log_synced",
        "accepted",
        "answered",
        "save_begin",
        "txn_staging",
        "txn_audited",
        "txn_renaming",
        "txn_restore",
        "txn_committed",
        "save_files",
        "save_answers",
        "save_noted",
    ];
    std::thread::scope(|t| {
        for p in points {
            t.spawn(move || killed_at(p));
        }
    });
}

fn killed_at(point: &str) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("seogo.toml"), "schema_version = 1\n[write]\naudit_log = \"audit.jsonl\"\n").unwrap();
    std::fs::write(root.join("a.md"), "one\n").unwrap();
    let child = |point: &str, test: &str| {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--nocapture", "--test-threads=1"]).env(ROOT, &root).env(POINT, point);
        c.output().unwrap()
    };
    let out = child(point, "killed_child");
    assert!(!out.status.success(), "{point}: it was not killed");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!said.contains("panicked") && !String::from_utf8_lossy(&out.stderr).contains("panicked"), "{point}: {said}");
    // what comes after runs in a process of its own: the state folder is this one's
    let out = child(point, "after_the_kill");
    assert!(out.status.success(), "{point}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let after = String::from_utf8_lossy(&out.stdout).to_string();
    for op in ["1", "2"] {
        let answered = said.contains(&format!("answered {op}"));
        assert!(!answered || after.contains(&format!("saved {op}")), "{point}: answered write {op} is lost");
    }
}

/// The process after the killed one: it must find everything that was answered.
#[test]
fn after_the_kill() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    let state = seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let ws = open(&root);
    let s = Saver::start(&ws, later(), true).unwrap();
    // before anything is saved: whatever counts is visible
    let seen = String::from_utf8(ws.read_file("a.md").unwrap().unwrap()).unwrap();
    let count = ["one\n", "two\n", "three\n"].iter().position(|t| *t == seen).unwrap();
    let want = match point.as_str() {
        "log_half" => 0,
        "log_synced" | "accepted" => 1,
        _ => 2,
    };
    assert_eq!(count, want, "the writes that count");
    // the callers ask again, before and after
    for round in 0..2 {
        for n in 1..=2 {
            let r = repeated(&ws, &n.to_string());
            assert_eq!(r.map(|r| r["op"].clone()), (n <= count).then(|| json!(n.to_string())), "round {round}");
        }
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    }
    assert_eq!(text(&root, "a.md").unwrap(), ["one\n", "two\n", "three\n"][count]);
    assert_eq!(text(&root, LIST).unwrap_or_default(), ["", "1\n", "1\n2\n"][count]);
    assert_eq!(text(&root, "new/b.md").is_some(), count > 0);
    assert_eq!(ops(&root), &["1", "2"][..count]);
    assert!(saver::conflicts(&root).is_empty() && txn::leftovers(&root).is_empty());
    s.stop(&ws, PATIENCE);
    let log = std::fs::read_dir(state.join("state/accepted")).unwrap().next().unwrap().unwrap().path();
    assert!(read(&log).unwrap().writes.iter().all(|w| w.done.is_some()));
    // the last thing to be done; a panic above must not look like it
    (1..=count).for_each(|n| println!("saved {n}"));
}

/// Panics on this thread at a step as long as `on`, each time.
fn breaks(point: &'static str, on: Arc<AtomicBool>) {
    fault::on(point, move || {
        breaks(point, on.clone());
        if on.load(Ordering::SeqCst) {
            panic!("made up at {point}");
        }
    });
}

/// A bug in the thread that saves is a failure like others: what was answered waits in the log and is
/// saved once when it is over, everybody who writes hears of it at once, and the state says it.
#[test]
fn a_panic_while_saving_loses_nothing_and_is_said() {
    common::isolate_state();
    for point in ["save_look", "save_begin", "save_files"] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("0", vec![put("0.md", None, "0")])).unwrap();
        let on = Arc::new(AtomicBool::new(true));
        let bug = on.clone();
        s.when_saved("0", move || breaks(point, bug));
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        assert_eq!((s.warning(), &s.status(root)["state"]), (None, &json!("ok")));
        for op in ["1", "2"] {
            s.accept(s.number(), write(op, vec![put(&format!("{op}.md"), None, op), line(op)])).unwrap();
        }
        wait_for("the failure", || {
            let r = s.flush(&ws, Duration::from_secs(1));
            assert!(r["ok"] == false, "{point}: {r}");
            r["error"].as_str().unwrap().contains("internal error in seogo")
        });
        assert!(s.warning().is_some_and(|w| w.contains("internal error in seogo") && w.contains("They are safe")), "{point}: {:?}", s.warning());
        let v = s.status(root);
        assert!(v["state"] == "failing" && v["last_error"].as_str().unwrap().contains("internal error in seogo"), "{v}");
        // what a panic says may have some of the text of a write in it
        let said = format!("{:?} {v} {}", s.warning(), s.flush(&ws, Duration::from_millis(100)));
        assert!(!said.contains("made up") && !said.contains(".rs"), "{said}");
        // the log still takes others
        s.accept(s.number(), write("3", vec![put("3.md", None, "3")])).unwrap();
        on.store(false, Ordering::SeqCst);
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true, "{point}");
        assert_eq!((s.warning(), &s.status(root)["state"]), (None, &json!("ok")));
        let mut all = ops(root);
        all.sort();
        assert_eq!((all.join(" "), text(root, LIST).unwrap()), ("0 1 2 3".into(), "1\n2\n".into()), "{point}");
        s.stop(&ws, PATIENCE);
        assert!(accept_place::mark(root).unwrap().is_none(), "{point}");
    }
}

/// The same in the thread that accepts: whoever sent the write hears that it is not known whether it
/// counts, and the log says it afterwards.
#[test]
fn a_panic_while_accepting_is_not_the_end_of_accepting() {
    common::isolate_state();
    // before it is in the log, and after
    for (point, counts) in [("", false), ("log_synced", true)] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
        // (asked on the thread that accepts)
        let rest = Box::new(move |_: &str| {
            if point.is_empty() {
                panic!("made up");
            }
            fault::on(point, || panic!("made up"));
            false
        });
        let r = s.accept_with(0, write("2", vec![put("2.md", None, "2")]), Some(rest));
        assert!(matches!(r, Err(No::Unknown(_))), "{point}: {r:?}");
        // the next ones are accepted as soon as the log was read again
        wait_for("the log", || s.accept(s.number(), write("3", vec![put("3.md", None, "3")])).is_ok());
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        assert_eq!((text(root, "1.md").is_some(), text(root, "2.md").is_some(), text(root, "3.md").is_some()), (true, counts, true), "{point}");
        s.stop(&ws, PATIENCE);
        assert!(accept_place::mark(root).unwrap().is_none(), "{point}");
    }
}

/// Runs `f` on the thread that accepts, once, before the write is in the log.
fn there(f: impl Fn() + Send + 'static) -> Option<saver::Rest> {
    let done = AtomicBool::new(false);
    Some(Box::new(move |_: &str| {
        // (it is asked for each file that changed)
        if !done.swap(true, Ordering::SeqCst) {
            f();
        }
        false
    }))
}

/// The log of answered writes has one owner, also while it is read again after an error: another process
/// that took it then would save the writes and take the mark away, and what is accepted next would be
/// where nobody looks for it.
#[test]
fn nobody_else_gets_the_log_while_it_is_read_again() {
    common::isolate_state();
    for point in ["log_synced", "log_sync", "log_undo"] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("1", vec![put("1.md", None, "1"), line("1")])).unwrap();
        let bad = there(move || match point {
            "log_synced" => fault::on(point, || panic!("made up")),
            "log_sync" => fault::set(point),
            _ => ["log_sync", point].into_iter().for_each(fault::set),
        });
        let r = s.accept_with(0, write("2", vec![put("2.md", None, "2"), line("2")]), bad);
        assert_eq!(matches!(r, Err(No::Unknown(_))), point != "log_sync", "{point}: {r:?}");
        let lock = std::fs::OpenOptions::new().write(true).open(s.mark.log.join("owner.lock")).unwrap();
        for _ in 0..30 {
            assert!(lock.try_lock().is_err(), "{point}: the log is free");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(lock);
        // another process
        let r = saver::settle(&open(root), Duration::from_millis(200));
        assert!(r.is_err(), "{point}: {r:?}");
        wait_for("the log", || s.accept(s.number(), write("3", vec![put("3.md", None, "3"), line("3")])).is_ok());
        assert!(accept_place::mark(root).unwrap().is_some(), "{point}: nobody would look for it");
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        let all = if point == "log_sync" { "1\n3\n" } else { "1\n2\n3\n" };
        assert_eq!(text(root, LIST).unwrap(), all, "{point}");
        s.stop(&ws, PATIENCE);
        assert!(accept_place::mark(root).unwrap().is_none(), "{point}");
    }
}

/// Whoever wants everything saved is not told so while nobody knows what is in the log.
#[test]
fn all_is_saved_only_when_the_log_was_read_again() {
    common::isolate_state();
    for stop in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        let r = s.accept_with(0, write("2", vec![put("2.md", None, "2")]), there(|| fault::on("log_synced", || panic!("made up"))));
        assert!(matches!(r, Err(No::Unknown(_))), "{r:?}");
        let r = if stop { saver::flush_command(&ws, true, false).unwrap() } else { saver::settle(&ws, PATIENCE).unwrap().expect("something may wait") };
        assert!(r["ok"] == true && r["saved"] == 1 && r["left"] == 0, "{r}");
        assert_eq!((text(root, "2.md").is_some(), accept_place::mark(root).unwrap().is_none()), (true, stop));
        s.stop(&ws, PATIENCE);
    }
}

/// Nor when reading it again was over so fast that whoever waits did not see it.
#[test]
fn a_write_that_was_unknown_for_a_moment_is_saved_too() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let ((at, held), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let hold = std::sync::Mutex::new(Some((at, wait)));
    let bad = there(move || {
        let (at, wait) = hold.lock().unwrap().take().unwrap();
        fault::on("log_synced", move || {
            at.send(()).unwrap();
            let _ = wait.recv();
            panic!("made up")
        });
    });
    let (saver, ws) = (&s, &ws);
    // (`go` ends with this, so that a failure does not wait for ever)
    std::thread::scope(move |t| {
        let sent = t.spawn(move || saver.accept_with(0, write("2", vec![put("2.md", None, "2")]), bad));
        held.recv().unwrap();
        let stop = t.spawn(move || saver::flush_command(ws, true, false).unwrap());
        wait_for("the end of accepting", || !saver.accepting());
        // the next one has the log read again at once
        let next = t.spawn(move || saver.accept(saver.number(), write("3", vec![put("3.md", None, "3")])));
        std::thread::sleep(Duration::from_millis(200));
        go.send(()).unwrap();
        assert!(matches!(sent.join().unwrap(), Err(No::Unknown(_))));
        assert!(next.join().unwrap().is_err());
        let r = stop.join().unwrap();
        assert!(r["ok"] == true && r["saved"] == 1 && text(root, "2.md").is_some(), "{r}");
    });
    assert!(accept_place::mark(root).unwrap().is_none());
    s.stop(ws, PATIENCE);
}

/// Stops this thread at a step each time, until it hears that it may go on.
fn stands(point: &'static str, at: std::sync::mpsc::Sender<()>, go: std::sync::mpsc::Receiver<()>) {
    fault::on(point, move || {
        // (nobody listens any more when the test is over)
        let _ = at.send(());
        let _ = go.recv();
        stands(point, at, go);
    });
}

/// Others go on writing, and the log has to be read again and again: a flush is about what was answered
/// when it began, and ends while all that goes on.
#[test]
fn a_flush_ends_while_others_write_and_the_log_is_read_again_and_again() {
    common::isolate_state();
    for unsure in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("0", vec![line("0")])).unwrap();
        let ((at, held), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        s.when_saved("0", move || stands("save_begin", at, wait));
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        s.accept(s.number(), write("1", vec![line("1")])).unwrap();
        let (saver, ws) = (&s, &ws);
        let bad = |op: &str| {
            let r = saver.accept_with(0, write(op, vec![line(op)]), there(|| fault::on("log_synced", || panic!("made up"))));
            assert!(matches!(r, Err(No::Unknown(_))), "{r:?}");
        };
        if unsure {
            bad("2");
        }
        // (`go` ends with this, so that a failure does not wait for ever)
        std::thread::scope(move |t| {
            let flush = t.spawn(move || saver.flush(ws, PATIENCE));
            let mut round = 0;
            loop {
                let mut saves = false;
                // (longer than a flush waits: a busy computer can stand still for half a minute)
                wait_within(PATIENCE * 2, "a round of saving or the end", || {
                    saves = saves || held.try_recv().is_ok();
                    saves || flush.is_finished()
                });
                if !saves {
                    break;
                }
                round += 1;
                assert!(round < 8, "it waits for what came after it: unsure {unsure}");
                // while that round stands still: an error, and a write that is answered after it
                bad(&format!("bad-{round}"));
                wait_within(PATIENCE * 2, "the log", || {
                    saver.accept(saver.number(), write(&format!("good-{round}"), vec![line(&format!("good-{round}"))])).is_ok()
                });
                go.send(()).unwrap();
            }
            let r = flush.join().unwrap();
            assert!(round > 0 && r["ok"] == true && r["left"] == 0, "{r}");
            let saved = text(root, LIST).unwrap();
            assert!(["1", "2"][..1 + usize::from(unsure)].iter().all(|n| saved.lines().any(|l| l == *n)), "{saved}");
            assert!(saver.status(root)["waiting"].as_u64() > Some(0), "others wait still");
        });
        assert_eq!(s.flush(ws, PATIENCE)["ok"], true);
        let saved = text(root, LIST).unwrap();
        let mut once: Vec<&str> = saved.lines().collect();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), saved.lines().count(), "{saved}");
        s.stop(ws, PATIENCE);
        assert!(accept_place::mark(root).unwrap().is_none());
    }
}

/// A log that cannot be read again for some time is tried less and less often, for each try writes what it
/// found once more; whoever asks for a flush has it tried at once. Until then nobody hears that all is saved.
#[test]
fn a_log_that_cannot_be_read_again_does_not_grow_and_is_said() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let on = Arc::new(AtomicBool::new(true));
    let bug = on.clone();
    let begun = Instant::now();
    let bad = there(move || {
        breaks("log_again", bug.clone());
        fault::on("log_synced", || panic!("made up"));
    });
    let r = s.accept_with(0, write("2", vec![put("2.md", None, "2")]), bad);
    assert!(matches!(r, Err(No::Unknown(_))), "{r:?}");
    let written = || {
        let all = std::fs::read_dir(&s.mark.log).unwrap().filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok()).collect::<String>();
        all.matches("\"kind\":\"accept\",\"op\":\"2\"").count()
    };
    std::thread::sleep(Duration::from_millis(4500));
    let n = written();
    let most = 1 + [1, 2, 4, 8, 16, 32].iter().filter(|t| begun.elapsed() >= Duration::from_secs(**t)).count();
    assert!((2..=most).contains(&n), "{n} times, {most} at most");
    for r in [s.flush(&ws, Duration::from_millis(300)), saver::settle(&ws, Duration::from_millis(300)).unwrap().expect("something may wait")] {
        assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("internal error in seogo")), "{r}");
    }
    // each of them had it tried, so the pause that nobody waits for is half a minute by now
    wait_within(Duration::from_secs(60), "more tries", || {
        let r = s.flush(&ws, Duration::from_millis(300));
        assert_eq!(r["ok"], false, "{r}");
        written() >= n + 5
    });
    on.store(false, Ordering::SeqCst);
    let begun = Instant::now();
    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == true && text(root, "2.md").is_some() && begun.elapsed() < Duration::from_secs(20), "{:?} {r}", begun.elapsed());
    assert_eq!((s.warning(), &s.status(root)["state"]), (None, &json!("ok")));
    s.stop(&ws, PATIENCE);
    assert!(accept_place::mark(root).unwrap().is_none());
}

/// A write is done when its files and the log say so, whatever comes of what is done after it.
#[test]
fn a_panic_after_a_write_was_saved_is_no_failure_of_it() {
    common::isolate_state();
    for aside in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ws = workspace(root);
        let s = Saver::start(&ws, later(), true).unwrap();
        s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
        // (on the thread that saves)
        s.when_saved("1", || {
            fault::on("save_aside", || panic!("made up"));
            panic!("made up")
        });
        let r = s.flush(&ws, PATIENCE);
        assert!(r["ok"] == true && r["left"] == 0, "{r}");
        s.accept(s.number(), write("2", vec![put("2.md", None, "2")])).unwrap();
        if aside {
            std::fs::write(root.join("2.md"), "of somebody else").unwrap();
        } else {
            s.when_saved("2", || {
                fault::on("save_noted", || panic!("made up"));
                panic!("made up")
            });
        }
        let r = s.flush(&ws, PATIENCE);
        assert!(r["ok"] == true && r["left"] == 0 && r["conflicts"] == u64::from(aside), "{r}");
        s.stop(&ws, PATIENCE);
        // (its threads are gone: nothing is noted any more)
        assert_eq!((s.warning(), &s.status(root)["state"]), (None, &json!(if aside { "conflict" } else { "ok" })));
        assert_eq!(text(root, "2.md").unwrap(), if aside { "of somebody else" } else { "2" });
    }
}

/// `seogo flush --stop` while a write is on its way into the log: that one is saved too, before it is
/// said that nothing waits.
#[test]
fn stopping_waits_for_a_write_that_is_being_accepted() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![put("1.md", None, "1")])).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let ((at, there), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let hold = std::sync::Mutex::new(Some((at, wait)));
    let rest = Box::new(move |_: &str| {
        let (at, wait) = hold.lock().unwrap().take().unwrap();
        fault::on("log_synced", move || {
            at.send(()).unwrap();
            let _ = wait.recv();
        });
        false
    });
    let (saver, ws) = (&s, &ws);
    // (`go` ends with this, so that a failure does not wait for ever)
    std::thread::scope(move |t| {
        let sent = t.spawn(move || saver.accept_with(0, write("2", vec![put("2.md", None, "2")]), Some(rest)));
        there.recv().unwrap();
        let stop = t.spawn(move || saver::flush_command(ws, true, false).unwrap());
        wait_for("the end of accepting", || !saver.accepting());
        // time to answer too early
        std::thread::sleep(Duration::from_millis(200));
        assert!(!stop.is_finished(), "a write is on its way");
        go.send(()).unwrap();
        sent.join().unwrap().unwrap();
        let r = stop.join().unwrap();
        assert!(r["ok"] == true && r["saved"] == 1 && text(root, "2.md").is_some(), "{r}");
    });
    assert!(accept_place::mark(root).unwrap().is_none());
    s.stop(ws, PATIENCE);
}

/// What waits for others only as long as it was told does that also in the process that saves.
#[test]
fn whoever_waits_for_what_cannot_be_saved_waits_no_longer_than_it_said() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = workspace(d.path());
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("0", vec![put("0.md", None, "0")])).unwrap();
    let on = Arc::new(AtomicBool::new(true));
    let fails = on.clone();
    s.when_saved("0", move || fails_while(fails, Arc::default()));
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    s.accept(s.number(), write("1", vec![put("1.md", None, "1")])).unwrap();
    let begun = Instant::now();
    let r = saver::settle(&ws, Duration::from_millis(500)).unwrap().unwrap();
    // (7 s before)
    assert!(r["ok"] == false && begun.elapsed() < Duration::from_secs(5), "{:?} {r}", begun.elapsed());
    on.store(false, Ordering::SeqCst);
    s.stop(&ws, PATIENCE);
}

/// Another process that reads a list while the server saves it sees each line once.
#[test]
fn a_list_that_is_saved_while_another_process_reads_it_has_each_line_once() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let ws = workspace(root);
    let s = Saver::start(&ws, later(), true).unwrap();
    s.accept(0, write("1", vec![line("one")])).unwrap();
    // (it has a layer of its own, as another process does)
    let other = open(root);
    other.snapshot().unwrap();
    let (s2, ws2) = (s.clone(), ws.clone());
    fault::on("read_waiting", move || assert_eq!(s2.flush(&ws2, PATIENCE)["ok"], true));
    let seen = other.read_file(LIST).unwrap().unwrap();
    assert_eq!(String::from_utf8(seen).unwrap(), "one\n");
    s.stop(&ws, PATIENCE);
}
