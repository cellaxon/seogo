//! The log of accepted writes, the layer of waiting writes, and the number and
//! the mark that tie the log to its workspace. Saving is in saver.rs.

mod common;

use seogo::accept_log::{Accept, Done, Entry, FileOp, Log, Refused, Request, read};
use seogo::accept_place::{MARK, Mark, clear_mark, mark, set_mark, workspace_id};
use seogo::store::Workspace;
use seogo::txn::{self, Leftover, fault};
use seogo::waiting::Waiting;
use seogo::wiki::WriteOpts;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const SHORT: Duration = Duration::from_millis(50);

fn write(op: &str, files: Vec<FileOp>) -> Accept {
    Accept {
        op: op.into(),
        records: false,
        at: "2026-01-05T01:02:03.456Z".into(),
        date: "2026-01-05".into(),
        request: Some(Request { id: format!("req-{op}"), hash: "h".into() }),
        tool: "wiki_page_update".into(),
        room: "Build".into(),
        actor: "ada".into(),
        targets: vec!["wiki/a.md".into()],
        confirm: None,
        files,
        answer: json!({"ok": true, "op": op}),
    }
}

fn put(path: &str, before: Option<&str>, after: &str) -> FileOp {
    FileOp::Put { path: path.into(), before: before.map(String::from), after: after.into() }
}

fn line(path: &str, line: &str) -> FileOp {
    FileOp::Line { path: path.into(), line: line.into(), replace: Vec::new() }
}

fn accept(op: &str) -> Entry {
    // line breaks and a CRLF file must come back as they were
    Entry::Accept(Box::new(write(
        op,
        vec![put("wiki/a.md", Some("one\r\ntwo"), "one\n\u{e9}\n"), line("log.md", "- x"), FileOp::Derive { path: "i.md".into() }],
    )))
}

fn saved(ops: &[&str]) -> Entry {
    Entry::Saved { at: "t".into(), ops: ops.iter().map(|s| s.to_string()).collect() }
}

fn open(dir: &Path) -> (Log, seogo::accept_log::Contents) {
    Log::open(dir, Path::new("/ws"), false, SHORT).unwrap()
}

/// (number, saved or set aside) of every write in the log.
fn ops(dir: &Path) -> Vec<(String, bool)> {
    read(dir).unwrap().writes.into_iter().map(|w| (w.write.op, w.done.is_some())).collect()
}

fn want(v: &[(&str, bool)]) -> Vec<(String, bool)> {
    v.iter().map(|(o, d)| (o.to_string(), *d)).collect()
}

fn segments(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    v.sort();
    v
}

/// Change the bytes of a file.
fn edit(path: &Path, f: impl FnOnce(&mut Vec<u8>)) {
    let mut b = std::fs::read(path).unwrap();
    f(&mut b);
    std::fs::write(path, b).unwrap();
}

#[test]
fn what_was_appended_is_there_after_a_restart() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("log");
    assert!(read(&dir).is_err());
    assert!(!dir.exists(), "reading makes nothing");
    let (mut log, c) = open(&dir);
    assert!(c.writes.is_empty());
    log.append(&[accept("1"), accept("2")]).unwrap();
    log.append(&[accept("3")]).unwrap();
    log.append(&[saved(&["1"]), Entry::Conflict { at: "t".into(), ops: vec!["3".into()], archive: "aside/3".into() }]).unwrap();
    // others can read it while its owner is running, but not take it
    assert_eq!(ops(&dir), want(&[("1", true), ("2", false), ("3", true)]));
    assert!(Log::open(&dir, Path::new("/ws"), true, SHORT).err().unwrap().contains("owner.lock"));
    drop(log);

    let (_log, c) = open(&dir);
    assert!(c.damaged.is_empty());
    assert_eq!(Entry::Accept(Box::new(c.writes[1].write.clone())), accept("2"));
    assert_eq!(c.writes[0].done, Some(Done { at: "t".into(), archive: None }));
    assert_eq!(c.writes[2].done, Some(Done { at: "t".into(), archive: Some("aside/3".into()) }));
    #[cfg(unix)]
    for (p, mode) in [(dir.clone(), 0o700), (segments(&dir)[0].clone(), 0o600)] {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, mode);
    }
}

#[test]
fn a_cut_last_line_was_never_answered() {
    let d = tempfile::tempdir().unwrap();
    let (mut log, _) = open(d.path());
    log.append(&[accept("1")]).unwrap();
    log.append(&[accept("2")]).unwrap();
    drop(log);
    let first = segments(d.path())[0].clone();
    let whole = std::fs::read(&first).unwrap();
    let one = whole.iter().position(|b| *b == b'\n').unwrap() + 1;
    // cut anywhere in the second line, or filled with zeros by a power failure
    for cut in [one, one + 1, one + 30, whole.len() - 1] {
        std::fs::write(&first, &whole[..cut]).unwrap();
        assert_eq!(ops(d.path()), want(&[("1", false)]), "cut at {cut}");
    }
    edit(&first, |b| b.extend([0; 500]));
    let (mut log, c) = open(d.path());
    assert!(c.damaged.is_empty());
    // what comes after goes to a new segment, not behind the cut line
    log.append(&[accept("3")]).unwrap();
    assert_eq!(ops(d.path()), want(&[("1", false), ("3", false)]));
    assert_eq!(segments(d.path()).len(), 2);
    assert!(!d.path().join("damaged").exists());
}

#[test]
fn a_damaged_line_is_kept_aside_and_the_others_are_used() {
    let d = tempfile::tempdir().unwrap();
    let (mut log, _) = open(d.path());
    log.append(&[accept("1"), accept("2"), accept("3")]).unwrap();
    drop(log);
    let seg = segments(d.path())[0].clone();
    edit(&seg, |b| {
        let second = b.iter().position(|b| *b == b'\n').unwrap() + 40;
        b[second] ^= 1;
    });
    let bytes = std::fs::read(&seg).unwrap();
    for _ in 0..2 {
        let (_log, c) = open(d.path());
        assert_eq!(c.damaged, [(seg.clone(), 1)]);
        assert_eq!(ops(d.path()), want(&[("1", false), ("3", false)]));
        assert_eq!(std::fs::read(&seg).unwrap(), bytes, "the segment itself stays as it is");
    }
    let copies: Vec<_> = std::fs::read_dir(d.path().join("damaged")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(copies.len(), 1, "one copy, however often it is opened");
    assert_eq!(std::fs::read(&copies[0]).unwrap(), bytes);
    // the last line, when it is complete: it may have been answered
    edit(&seg, |b| {
        let n = b.len();
        b[n - 5] ^= 1;
    });
    assert_eq!(read(d.path()).unwrap().damaged, [(seg, 2)]);
}

#[test]
fn a_log_that_is_not_whole_is_not_empty() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("log");
    let look = |what: &str| {
        for e in [read(&dir).err(), Log::open(&dir, Path::new("/ws"), true, SHORT).err()] {
            let e = e.unwrap();
            assert!(e.starts_with("answered writes are missing") && e.contains(what) && e.contains("--accept-loss"), "{e}");
        }
    };
    look("meta.json");
    assert!(!dir.exists(), "no new one in its place");
    let (mut log, _) = open(&dir);
    for op in ["1", "2", "3"] {
        log.append(&[accept(op)]).unwrap();
        log.sweep().unwrap();
    }
    log.append(&[saved(&["1"])]).unwrap();
    log.sweep().unwrap();
    log.sweep().unwrap();
    drop(log);
    // the first one is gone because it was finished
    assert_eq!(ops(&dir), want(&[("2", false), ("3", false)]));
    for seg in segments(&dir) {
        let away = d.path().join("away");
        std::fs::rename(&seg, &away).unwrap();
        look(seg.file_name().unwrap().to_str().unwrap());
        std::fs::rename(&away, &seg).unwrap();
        assert_eq!(ops(&dir).len(), 2);
    }
    // nothing waits for a workspace without a mark
    std::fs::remove_file(&segments(&dir)[0]).unwrap();
    drop(open(&dir));
    assert_eq!(ops(&dir), want(&[("3", false)]));
}

#[test]
fn a_newer_log_is_left_alone() {
    let d = tempfile::tempdir().unwrap();
    let (mut log, _) = open(d.path());
    log.append(&[accept("1")]).unwrap();
    drop(log);
    let seg = segments(d.path())[0].clone();
    let good = std::fs::read(&seg).unwrap();
    let line = |v: u64, json: &str| format!("{v} {} {json}\n", &txn::sha256(format!("{v} {json}").as_bytes())[..16]);
    let json = String::from_utf8(good.clone()).unwrap().splitn(3, ' ').nth(2).unwrap().trim_end().to_string();
    let refused = |what: &str| {
        for e in [read(d.path()).err(), Log::open(d.path(), Path::new("/ws"), true, SHORT).err()] {
            let e = e.unwrap_or_else(|| panic!("{what}: accepted"));
            assert!(e.contains("newer version"), "{what}: {e}");
        }
    };
    for (what, l) in [
        ("version", line(2, &json)),
        ("kind of line", line(1, r#"{"kind":"else"}"#)),
        ("field", line(1, &json.replacen("\"op\":", "\"more\":1,\"op\":", 1))),
        ("file change", line(1, &json.replacen("\"do\":\"derive\"", "\"do\":\"else\"", 1))),
    ] {
        std::fs::write(&seg, [good.clone(), l.into_bytes()].concat()).unwrap();
        refused(what);
    }
    std::fs::write(&seg, &good).unwrap();
    std::fs::write(d.path().join("meta.json"), r#"{"v":2}"#).unwrap();
    refused("folder");
}

#[test]
fn a_failed_append_leaves_nothing_or_says_so() {
    for point in ["log_write", "log_sync"] {
        let d = tempfile::tempdir().unwrap();
        let (mut log, _) = open(d.path());
        log.append(&[accept("1")]).unwrap();
        fault::set(point);
        assert!(matches!(log.append(&[accept("2")]), Err(Refused::Clean(_))), "{point}");
        log.append(&[accept("3")]).unwrap();
        assert_eq!(ops(d.path()), want(&[("1", false), ("3", false)]), "{point}");

        // it cannot be taken back: nobody may say that it was not accepted
        fault::set(point);
        fault::set("log_undo");
        assert!(matches!(log.append(&[accept("4")]), Err(Refused::Unknown(_))), "{point}");
        let e = log.append(&[accept("5")]).unwrap_err();
        assert!(matches!(&e, Refused::Clean(e) if e.contains("closed")), "{e:?}");
        assert!(!ops(d.path()).iter().any(|(o, _)| o == "5"));
        assert!(read(d.path()).unwrap().damaged.is_empty(), "{point}");
    }
}

#[test]
fn segments_go_one_round_after_they_are_finished_and_oldest_first() {
    let d = tempfile::tempdir().unwrap();
    let (mut log, _) = open(d.path());
    log.append(&[accept("1")]).unwrap();
    log.sweep().unwrap();
    log.append(&[accept("2"), saved(&["1"])]).unwrap();
    log.sweep().unwrap();
    // 1 is finished since this round, 2 waits
    assert_eq!(ops(d.path()), want(&[("1", true), ("2", false)]));
    log.append(&[accept("3"), saved(&["3"])]).unwrap();
    log.sweep().unwrap();
    // 1 is gone, and the line that says so with 2 does no harm; 3 is finished
    // but stays behind 2
    log.sweep().unwrap();
    assert_eq!(ops(d.path()), want(&[("2", false), ("3", true)]));
    drop(log);

    // a new process starts the round again
    let (mut log, _) = open(d.path());
    log.append(&[saved(&["2"])]).unwrap();
    log.sweep().unwrap();
    assert_eq!(ops(d.path()), want(&[("2", true), ("3", true)]));
    log.sweep().unwrap();
    assert!(segments(d.path()).is_empty());
    log.append(&[accept("4")]).unwrap();
    assert_eq!(ops(d.path()), want(&[("4", false)]));
}

#[test]
fn the_waiting_layer_gives_each_file_as_it_will_be() {
    let mut w = Waiting::default();
    let add = |w: &mut Waiting, op: &str, files| w.add(Arc::new(write(op, files)));
    // what a file says, on top of `disk` (None = it must not be asked for)
    let on = |w: &Waiting, path: &str, disk: Option<&str>| {
        let disk = || disk.map(|d| Some(d.as_bytes().to_vec())).ok_or("asked for the disk");
        w.content(path, disk).map(|c| c.map(|b| String::from_utf8(b).unwrap()))
    };
    let text = |s: &str| Ok(Some(s.to_string()));
    add(&mut w, "1", vec![put("a", Some("0"), "1"), line("log", "one"), FileOp::Derive { path: "index".into() }]);
    add(&mut w, "2", vec![put("a", Some("1"), "2\n"), line("log", "two")]);
    add(&mut w, "3", vec![line("a", "3"), FileOp::Remove { path: "b".into(), before: "b".into() }, put("new", None, "n")]);
    assert_eq!(on(&w, "a", None), text("2\n3\n"));
    assert_eq!(on(&w, "b", None), Ok(None));
    assert_eq!(on(&w, "index", Some("as it is")), text("as it is"), "made when it is saved");
    assert_eq!(on(&w, "other", Some("as it is")), text("as it is"));
    // lines go to the end of whatever the file is now
    assert_eq!(on(&w, "log", Some("zero")), text("zero\none\ntwo\n"));
    assert_eq!(w.content("log", || Ok::<_, ()>(None)), Ok(Some(b"one\ntwo\n".to_vec())));
    assert_eq!((w.base("a"), w.base("b"), w.base("new"), w.base("log")), (Some(Some("0")), Some(Some("b")), Some(None), None));
    assert_eq!(w.paths().collect::<Vec<_>>(), ["a", "b", "index", "log", "new"]);

    // saving the first two leaves what came after them
    w.done(&["1".into(), "2".into()]);
    assert_eq!(on(&w, "a", Some("2\n")), text("2\n3\n"));
    assert!(on(&w, "log", None).is_err(), "the file itself counts again");
    assert_eq!(w.writes().len(), 1);
    w.done(&["3".into()]);
    assert!(w.writes().is_empty() && w.paths().next().is_none());
}

/// The text of a wiki page in the snapshot.
fn page(ws: &Workspace, path: &str) -> Option<String> {
    let s = ws.snapshot().unwrap();
    s.graph.nodes.iter().flat_map(|n| &n.docs).find(|d| d.path == path).map(|d| d.text().to_string())
}

const PAGE: &str = "wiki/pages/alpha.md";
const NEW: &str = "wiki/pages/waiting.md";

/// Accept an edit, a new page, a removal and a new log line.
fn accept_pages(ws: &Workspace) -> u64 {
    let disk = |p: &str| std::fs::read_to_string(ws.root.join(p)).unwrap();
    let alpha = disk(PAGE);
    ws.accepted(Arc::new(write(
        "1",
        vec![
            put(PAGE, Some(&alpha), &format!("{alpha}\nedited while it waits\n")),
            put(NEW, None, "# Waiting\n\nnew while it waits\n"),
            FileOp::Remove { path: "wiki/pages/gamma.md".into(), before: disk("wiki/pages/gamma.md") },
            line("people.jsonl", r#"{"event": "nothing seogo knows"}"#),
        ],
    )))
}

fn assert_shown(ws: &Workspace, when: &str) {
    assert!(page(ws, PAGE).unwrap().contains("edited while it waits"), "{when}");
    assert!(page(ws, NEW).unwrap().contains("new while it waits"), "{when}");
    assert_eq!(page(ws, "wiki/pages/gamma.md"), None, "{when}");
    let errors = ws.snapshot().unwrap().graph.load_errors.clone();
    assert_eq!(errors.iter().filter(|e| e.contains("people.jsonl")).count(), 1, "{when}: {errors:?}");
}

#[test]
fn no_reload_takes_an_accepted_write_away() {
    let fx = common::fixture();
    let ws = &fx.ws;
    let before = std::fs::read(ws.root.join(PAGE)).unwrap();
    ws.snapshot().unwrap();
    assert!(page(ws, "wiki/pages/gamma.md").is_some());
    let seq = accept_pages(ws);
    assert!(ws.read_file(NEW).unwrap().is_some() && ws.read_file("wiki/pages/gamma.md").unwrap().is_none(), "at once");
    ws.index(seq);
    assert_shown(ws, "indexed");

    // someone edits another page: a reload from the files
    std::fs::write(ws.root.join("wiki/pages/beta.md"), "# Beta\n\nby hand\n").unwrap();
    ws.invalidate();
    assert_shown(ws, "after a reload");
    assert!(page(ws, "wiki/pages/beta.md").unwrap().contains("by hand"));
    // a tool that writes at once plans on the waiting page and keeps it
    let c = common::hr();
    let o = WriteOpts { caller: &c, dry_run: false, confirm: None };
    let r = seogo::wiki::page_create(ws, "Other", "see it", None, &o).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_shown(ws, "after another write");
    assert_eq!(std::fs::read(ws.root.join(PAGE)).unwrap(), before, "the files are not touched");

    // a workspace that starts with waiting writes has them in its first load
    let again = Workspace::open(&ws.root, None).unwrap();
    accept_pages(&again);
    assert_shown(&again, "first load");
}

#[test]
fn a_saved_write_is_read_from_its_file_again() {
    let fx = common::fixture();
    let ws = &fx.ws;
    ws.snapshot().unwrap();
    ws.index(accept_pages(ws));
    for p in [PAGE, NEW, "wiki/pages/gamma.md", "people.jsonl"] {
        match ws.read_file(p).unwrap() {
            Some(b) => std::fs::write(ws.root.join(p), b).unwrap(),
            None => std::fs::remove_file(ws.root.join(p)).unwrap(),
        }
    }
    ws.saved(&["1".into()]);
    assert_shown(ws, "saved");
    std::fs::write(ws.root.join(NEW), "# Waiting\n\nby hand\n").unwrap();
    ws.invalidate();
    assert!(page(ws, NEW).unwrap().contains("by hand"));
}

/// A workspace that has a number, a mark and a log.
fn marked(root: &Path, log: &Path) -> String {
    std::fs::create_dir_all(root).unwrap();
    let held = txn::write_lock(root).unwrap();
    let id = workspace_id(root, &held).unwrap();
    set_mark(root, &Mark { id: id.clone(), log: log.into() }, &held).unwrap();
    Log::open(log, &root.canonicalize().unwrap(), false, SHORT).unwrap();
    id
}

fn id(root: &Path) -> Result<String, String> {
    workspace_id(root, &txn::write_lock(root).unwrap())
}

/// Copy the number and the mark, all that counts here.
fn copy(from: &Path, to: &Path) {
    let folder = Path::new(".seogo/local/txn").join(MARK);
    std::fs::create_dir_all(to.join(&folder)).unwrap();
    for f in [Path::new(".seogo/local/workspace-id.json").to_path_buf(), folder.join("journal.json")] {
        std::fs::copy(from.join(&f), to.join(&f)).unwrap();
    }
}

#[test]
fn a_moved_workspace_keeps_its_log_and_a_copy_gets_its_own() {
    let d = tempfile::tempdir().unwrap();
    let (a, b, c, log) = (d.path().join("a"), d.path().join("b"), d.path().join("c"), d.path().join("log"));
    let first = marked(&a, &log);
    assert_eq!(id(&a).unwrap(), first);

    copy(&a, &b);
    let second = id(&b).unwrap();
    assert_ne!(second, first);
    assert_eq!(mark(&b).unwrap(), None, "the mark spoke of the original's log");
    assert_eq!((id(&a).unwrap(), id(&b).unwrap()), (first.clone(), second));
    assert!(mark(&a).unwrap().is_some());

    std::fs::remove_dir_all(&b).unwrap();
    std::fs::rename(&a, &b).unwrap();
    assert_eq!(id(&b).unwrap(), first, "moved");
    assert_eq!(mark(&b).unwrap().unwrap().log, log);
    Log::open(&log, &b.canonicalize().unwrap(), true, SHORT).unwrap();

    // two copies of a workspace that is gone: the second must not get the log
    // the first one has taken over
    copy(&b, &c);
    copy(&b, &a);
    std::fs::remove_dir_all(&b).unwrap();
    assert_eq!(id(&c).unwrap(), first);
    Log::open(&log, &c.canonicalize().unwrap(), true, SHORT).unwrap();
    let e = id(&a).unwrap_err();
    assert!(e.contains("moved") && e.contains("copy"), "{e}");
}

#[test]
fn seogo_does_not_guess_where_a_workspace_came_from() {
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("ws");
    let first = marked(&ws, &d.path().join("log"));
    let file = ws.join(".seogo/local/workspace-id.json");
    // it was on a drive that is not there now
    let gone = d.path().join("drive/folder/ws").to_string_lossy().to_string();
    std::fs::write(&file, json!({"id": first, "path": gone}).to_string()).unwrap();
    let e = id(&ws).unwrap_err();
    assert!(e.contains("cannot tell") && e.contains("workspace-id.json"), "{e}");
    std::fs::remove_file(&file).unwrap();
    assert!(id(&ws).unwrap_err().contains("is missing"));
    // without the mark nothing waits, and any number will do
    std::fs::write(&file, json!({"id": first, "path": gone}).to_string()).unwrap();
    clear_mark(&ws, &txn::write_lock(&ws).unwrap()).unwrap();
    let new = id(&ws).unwrap();
    assert_ne!(new, first);
    assert_eq!(id(&ws).unwrap(), new);
}

/// Two names of one folder, as a mapped drive or a bind mount gives them. A
/// link resolves to the folder itself, so the test writes the other name.
#[test]
fn a_second_name_of_the_same_folder_is_no_copy() {
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("ws");
    let first = marked(&ws, &d.path().join("log"));
    let file = ws.join(".seogo/local/workspace-id.json");
    let other = ws.join(".seogo/../../ws").to_string_lossy().to_string();
    std::fs::write(&file, json!({"id": first, "path": other}).to_string()).unwrap();
    assert_eq!(id(&ws).unwrap(), first);
    assert!(mark(&ws).unwrap().is_some());
}

/// Versions that do not know the log judge its mark by the rules `txn` has had
/// since before it. The text they print was seen with the released 0.2.1.
#[test]
fn an_older_seogo_stops_at_the_mark() {
    let d = tempfile::tempdir().unwrap();
    let (ws, log) = (d.path().join("ws"), d.path().join("log"));
    marked(&ws, &log);
    // this version knows what it is, and that nothing waits
    assert_eq!(txn::recover(&ws, "audit.jsonl", &[]).unwrap(), Vec::<String>::new());
    assert!(txn::leftover_status(&ws, &[]).is_empty() && txn::leftovers(&ws).is_empty());
    drop(txn::write_lock(&ws).unwrap());
    // under another name it is to this version what it is to the older ones
    let txns = ws.join(".seogo/local/txn");
    std::fs::create_dir(txns.join("seen-by-an-older-one")).unwrap();
    std::fs::copy(txns.join(MARK).join("journal.json"), txns.join("seen-by-an-older-one/journal.json")).unwrap();
    let e = txn::recover(&ws, "audit.jsonl", &[]).unwrap_err();
    assert!(e.contains(txn::BLOCKED) && e.contains("Do not delete this folder") && e.contains("seogo flush"), "{e}");
    assert!(matches!(&txn::leftover_status(&ws, &[])[..], [(_, Leftover::NeedsPerson(_))]));
    // all that those versions read, in the types they expect
    let folder = ws.join(".seogo/local/txn").join(MARK);
    let j: Value = serde_json::from_slice(&std::fs::read(folder.join("journal.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(txns.join("seen-by-an-older-one")).unwrap();
    assert!(j["txn"].is_string() && j["txn"] != MARK && j["state"] == "staging" && j["files"] == json!([]) && j["new_dirs"] == json!([]));

    // a save that was cut short is no reason to keep it
    std::fs::write(folder.join(".journal.json.0.tmp"), "x").unwrap();
    let held = txn::write_lock(&ws).unwrap();
    clear_mark(&ws, &held).unwrap();
    clear_mark(&ws, &held).unwrap();
    assert_eq!(mark(&ws).unwrap(), None);
    drop(held);
    assert_eq!(txn::recover(&ws, "audit.jsonl", &[]).unwrap(), Vec::<String>::new());
}
