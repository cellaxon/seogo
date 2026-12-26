//! sqlite memory held in a server's memory (`memory.sqlite_sync = "idle"`):
//! when changes reach the database file, other writers of the file, conflicts,
//! search on the memory copy, and a server that ends with unwritten changes.
mod common;
use seogo::idle::{Scheduler, Settings};
use seogo::memory::sqlite_mem::{MemSqliteStore, doctor_items};
use seogo::memory::{self, Backend, Change, MemoryItem};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// A store whose idle job runs on its own scheduler with these settings.
fn scheduled(db: &Path, quiet_ms: u64, max_ms: u64) -> (MemSqliteStore, std::sync::Arc<Scheduler>) {
    let s = MemSqliteStore::open(db).unwrap();
    let sched = Scheduler::new(Settings {
        quiet: Duration::from_millis(quiet_ms),
        max_delay: Duration::from_millis(max_ms),
        full_check: Duration::from_secs(3600),
        watch: false,
    });
    sched.register(s.idle_job(None));
    (s, sched)
}

const NEVER: u64 = 3_600_000;

fn item(id: &str, owner: &str, text: &str, updated: &str) -> MemoryItem {
    MemoryItem {
        id: id.into(),
        owner: owner.into(),
        text: text.into(),
        tags: vec![],
        date: "2026-12-22".into(),
        created: "2026-12-22T00:00:00.000Z".into(),
        updated: updated.into(),
        status: "active".into(),
        source: "test".into(),
        reason: String::new(),
        expires: String::new(),
    }
}

fn insert(b: &dyn Backend, m: &MemoryItem) {
    b.apply(&m.owner, &[Change::Insert(m.clone())]).unwrap();
}

/// Replace the text of `id`, as of `expected`, with a new `updated`.
fn replace(b: &dyn Backend, id: &str, text: &str, expected: &str, updated: &str) {
    let mut m = b.get(id).unwrap().unwrap();
    let old = MemoryItem { updated: expected.into(), ..m.clone() };
    m.text = text.into();
    m.updated = updated.into();
    b.apply(&m.owner.clone(), &[Change::Replace { item: m, old: Box::new(old) }]).unwrap();
}

/// What the database file holds, read like the command line does.
fn file(path: &Path) -> memory::sqlite::SqliteStore {
    memory::sqlite::SqliteStore::open(path).unwrap()
}

fn file_text(path: &Path, id: &str) -> Option<String> {
    file(path).get(id).unwrap().map(|m| m.text)
}

fn pending_files(db: &Path) -> Vec<PathBuf> {
    let dir = db.parent().unwrap().join(".locks");
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains(".pending-")).collect()
}

fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < limit {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

#[test]
fn changes_reach_the_file_after_the_quiet_time() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let (s, sched) = scheduled(&db, 300, NEVER);
    let call = sched.call_guard();
    insert(&s, &item("a", "p1", "Likes tea.", "2026-12-22T00:00:01.000Z"));
    // in memory at once, in the file only after the quiet time
    assert_eq!(s.get("a").unwrap().unwrap().text, "Likes tea.");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(file_text(&db, "a"), None, "not while a call runs");
    assert_eq!(s.pending(), 1);
    assert_eq!(s.sync_status().unwrap()["pending"], 1);
    let ended = Instant::now();
    drop(call);
    assert!(wait_until(Duration::from_secs(5), || file_text(&db, "a").is_some()));
    assert!(ended.elapsed() >= Duration::from_millis(250), "after the quiet time: {:?}", ended.elapsed());
    assert!(wait_until(Duration::from_secs(1), || s.pending() == 0));
    let st = s.stats();
    assert!(st.syncs >= 1 && st.written == 1 && !st.last_sync.is_empty(), "{st:?}");
}

#[test]
fn a_busy_server_still_writes_after_the_maximum_delay() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let (s, sched) = scheduled(&db, NEVER, 800);
    // calls keep coming: never quiet
    let _busy = sched.call_guard();
    let t = Instant::now();
    insert(&s, &item("a", "p1", "Busy.", "2026-12-22T00:00:01.000Z"));
    let mut written_at = None;
    while t.elapsed() < Duration::from_secs(6) {
        s.all().unwrap();
        if file_text(&db, "a").is_some() {
            written_at = Some(t.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let at = written_at.expect("written while calls kept coming");
    assert!(at >= Duration::from_millis(700), "not before the maximum delay: {at:?}");
}

#[test]
fn closing_the_store_writes_everything_and_removes_the_pending_file() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("a", "p1", "One.", "2026-12-22T00:00:01.000Z"));
    insert(&s, &item("b", "p1", "Two.", "2026-12-22T00:00:01.000Z"));
    assert_eq!(pending_files(&db).len(), 1);
    assert_eq!(file_text(&db, "a"), None);
    drop(s);
    assert_eq!(file_text(&db, "a").as_deref(), Some("One."));
    assert_eq!(file_text(&db, "b").as_deref(), Some("Two."));
    assert!(pending_files(&db).is_empty(), "{:?}", pending_files(&db));
}

#[test]
fn command_line_and_server_writes_are_both_kept() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let cli = file(&db);
    insert(&cli, &item("old", "p1", "Before the server.", "2026-12-22T00:00:01.000Z"));
    let s = MemSqliteStore::open(&db).unwrap();
    assert!(s.get("old").unwrap().is_some(), "loaded at start");
    insert(&s, &item("srv", "p1", "From the server.", "2026-12-22T00:00:02.000Z"));
    insert(&cli, &item("cli1", "p2", "From the command line.", "2026-12-22T00:00:02.000Z"));
    // a read picks up the other writer's row, without writing the server's
    let sig = s.signature();
    assert_eq!(s.get("cli1").unwrap().unwrap().text, "From the command line.");
    assert_ne!(sig, "mem:0");
    assert_eq!(file_text(&db, "srv"), None);
    // a command-line write right before a sync is kept too
    insert(&cli, &item("cli2", "p2", "Just before the sync.", "2026-12-22T00:00:03.000Z"));
    s.sync_now().unwrap();
    let ids: Vec<String> = file(&db).all().unwrap().into_iter().map(|m| m.id).collect();
    for id in ["old", "srv", "cli1", "cli2"] {
        assert!(ids.contains(&id.to_string()), "{id} in the file: {ids:?}");
        assert!(s.get(id).unwrap().is_some(), "{id} in memory");
    }
    assert_eq!(s.stats().conflicts, 0);
    // a second server process (another store on the same file) sees all of it
    let s2 = MemSqliteStore::open(&db).unwrap();
    assert_eq!(s2.all().unwrap().len(), 4);
}

#[test]
fn a_row_changed_on_both_sides_keeps_the_later_update() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let cli = file(&db);
    let t0 = "2026-12-22T00:00:00.000Z";
    insert(&cli, &item("x", "p1", "original x", t0));
    insert(&cli, &item("y", "p1", "original y", t0));
    let s = MemSqliteStore::open(&db).unwrap();
    // x: the server first, the command line later -> the command line wins
    replace(&s, "x", "server x", t0, "2026-12-22T00:00:01.000Z");
    replace(&cli, "x", "cli x", t0, "2026-12-22T00:00:02.000Z");
    // y: the command line first, the server later -> the server wins
    replace(&cli, "y", "cli y", t0, "2026-12-22T00:00:01.000Z");
    replace(&s, "y", "server y", t0, "2026-12-22T00:00:02.000Z");
    s.sync_now().unwrap();
    assert_eq!(file_text(&db, "x").as_deref(), Some("cli x"));
    assert_eq!(s.get("x").unwrap().unwrap().text, "cli x");
    assert_eq!(file_text(&db, "y").as_deref(), Some("server y"));
    assert_eq!(s.get("y").unwrap().unwrap().text, "server y");
    assert_eq!(s.stats().conflicts, 2);
    assert_eq!(s.pending(), 0);
    assert_eq!(s.sync_status().unwrap()["conflicts"], 2);
}

#[test]
fn full_text_search_runs_on_the_memory_copy() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let cli = file(&db);
    insert(&cli, &item("a", "p1", "Prefers green tea in the morning.", "2026-12-22T00:00:01.000Z"));
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("b", "p2", "Drinks black tea.", "2026-12-22T00:00:01.000Z"));
    insert(&cli, &item("c", "p1", "Avoids tea after six.", "2026-12-22T00:00:01.000Z"));
    s.signature();
    let ids = |terms: &[&str], owner: Option<&str>| {
        let t: Vec<String> = terms.iter().map(|x| x.to_string()).collect();
        let mut v: Vec<String> = s.candidates(&t, owner).unwrap().into_iter().map(|m| m.id).collect();
        v.sort();
        v
    };
    // the file's rows (loaded and picked up) and the server's own, by FTS
    assert_eq!(ids(&["tea"], None), vec!["a", "b", "c"]);
    assert_eq!(ids(&["tea"], Some("p1")), vec!["a", "c"]);
    assert_eq!(ids(&["green", "morning"], None), vec!["a"]);
    // the index follows an update
    replace(&s, "b", "Drinks coffee now.", "2026-12-22T00:00:01.000Z", "2026-12-22T00:00:05.000Z");
    assert_eq!(ids(&["black"], None), Vec::<String>::new());
    assert_eq!(ids(&["coffee"], None), vec!["b"]);
    // nothing was written to the file by searching
    assert_eq!(file_text(&db, "b"), None);
}

#[test]
fn reads_do_not_wait_for_a_sync() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = std::sync::Arc::new(MemSqliteStore::open(&db).unwrap());
    insert(&*s, &item("a", "p1", "Pending tea.", "2026-12-22T00:00:01.000Z"));
    // another program holds the file's write lock: a sync waits for it
    let blocker = rusqlite::Connection::open(&db).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let s2 = s.clone();
    let sync = std::thread::spawn(move || s2.sync_now());
    std::thread::sleep(Duration::from_millis(300));
    assert!(!sync.is_finished(), "the sync waits for the file");
    let t = Instant::now();
    for _ in 0..20 {
        s.signature();
        assert_eq!(s.all().unwrap().len(), 1);
        assert_eq!(s.candidates(&["tea".into()], None).unwrap().len(), 1);
        assert!(s.get("a").unwrap().is_some());
    }
    assert!(t.elapsed() < Duration::from_millis(1000), "reads took {:?} while a sync waited", t.elapsed());
    blocker.execute_batch("COMMIT").unwrap();
    sync.join().unwrap().unwrap();
    assert_eq!(file_text(&db, "a").as_deref(), Some("Pending tea."));
}

#[test]
fn changes_of_a_killed_server_are_written_by_the_next_start() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("a", "p1", "Unwritten.", "2026-12-22T00:00:01.000Z"));
    replace(&s, "a", "Unwritten, changed.", "2026-12-22T00:00:01.000Z", "2026-12-22T00:00:02.000Z");
    s.abandon();
    assert_eq!(file_text(&db, "a"), None);
    // doctor reports what is waiting
    let items = doctor_items(&db);
    assert!(items.iter().any(|(st, m)| *st == "warn" && m.contains("not yet")), "{items:?}");
    // a command-line write after the crash with a later time is not undone
    let s2 = MemSqliteStore::open(&db).unwrap();
    assert_eq!(s2.stats().recovered, 1);
    assert_eq!(file_text(&db, "a").as_deref(), Some("Unwritten, changed."));
    assert_eq!(s2.get("a").unwrap().unwrap().text, "Unwritten, changed.");
    assert_eq!(pending_files(&db).len(), 1, "only the new server's own");
    let items = doctor_items(&db);
    assert!(items.iter().all(|(st, _)| *st == "ok"), "{items:?}");
}

#[test]
fn a_change_that_comes_during_a_sync_stays_in_the_pending_file() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = std::rc::Rc::new(MemSqliteStore::open(&db).unwrap());
    insert(&*s, &item("a", "p1", "One.", "2026-12-22T00:00:01.000Z"));
    let other = s.clone();
    seogo::txn::fault::on("memory_synced", move || insert(&*other, &item("b", "p1", "Two.", "2026-12-22T00:00:02.000Z")));
    s.sync_now().unwrap();
    assert_eq!((s.pending(), file_text(&db, "b")), (1, None));
    // whenever the server is killed now, the row is in the file
    let text = std::fs::read_to_string(&pending_files(&db)[0]).unwrap();
    assert!(text.contains("One.") && text.contains("Two."), "nothing was taken out of it meanwhile: {text}");
    std::rc::Rc::into_inner(s).unwrap().abandon();
    let s = MemSqliteStore::open(&db).unwrap();
    assert_eq!((s.stats().recovered, file_text(&db, "b").as_deref()), (1, Some("Two.")));
    s.sync_now().unwrap();
    assert_eq!(std::fs::metadata(&pending_files(&db)[0]).unwrap().len(), 0);
}

#[test]
fn recovery_keeps_a_later_command_line_write() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let cli = file(&db);
    insert(&cli, &item("a", "p1", "start", "2026-12-22T00:00:00.000Z"));
    let s = MemSqliteStore::open(&db).unwrap();
    replace(&s, "a", "server", "2026-12-22T00:00:00.000Z", "2026-12-22T00:00:01.000Z");
    s.abandon();
    replace(&cli, "a", "cli later", "2026-12-22T00:00:00.000Z", "2026-12-22T00:00:09.000Z");
    let s2 = MemSqliteStore::open(&db).unwrap();
    assert_eq!(s2.stats().recovered, 0);
    assert_eq!(file_text(&db, "a").as_deref(), Some("cli later"));
}

/// A server answered and was ended before it wrote to the database. A copy of
/// the store has that entry too, and a target that is replaced does not get
/// its old one back at the next start.
#[test]
fn a_migrate_takes_what_an_ended_server_left() {
    use seogo::migrate::migrate;
    let d = tempfile::tempdir().unwrap();
    let left = |name: &str, text: &str| {
        let db = d.path().join(name).join("m.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        insert(&file(&db), &item(&format!("{name}-1"), "p1", "Written.", "2026-12-22T00:00:00.000Z"));
        let s = MemSqliteStore::open(&db).unwrap();
        insert(&s, &item(&format!("{name}-2"), "p1", text, "2026-12-22T00:00:01.000Z"));
        s.abandon();
        db
    };
    let spec = |db: &Path| format!("sqlite:{}", db.display());
    let texts = |db: &Path| -> Vec<String> { file(db).all().unwrap().into_iter().map(|m| m.text).collect() };
    let (from, to) = (left("from", "Answered."), left("to", "Replaced."));

    // the preview counts it and writes nothing
    let copy = format!("markdown:{}", d.path().join("copy").display());
    let r = migrate(&spec(&from), &copy, false, false, true, &[]).unwrap();
    assert_eq!((&r["source_entries"], texts(&from).len(), pending_files(&from).len()), (&json!(2), 1, 1), "{r}");
    let r = migrate(&spec(&from), &copy, false, false, false, &[]).unwrap();
    assert_eq!((&r["source_entries"], &r["target_entries_after"], &r["verified"]), (&json!(2), &json!(2), &json!(true)), "{r}");

    let r = migrate(&copy, &spec(&to), false, true, true, &[]).unwrap();
    assert_eq!(r["target_entries_before"], 2, "{r}");
    migrate(&copy, &spec(&to), false, true, false, &[]).unwrap();
    drop(MemSqliteStore::open(&to).unwrap());
    let mut now = texts(&to);
    now.sort();
    assert_eq!(now, ["Answered.", "Written."]);
}

/// What cannot be read is not left out without a word. A last line that was
/// cut short is of a write that nobody was told about.
#[test]
fn a_migrate_stops_at_a_pending_file_it_cannot_read() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("a", "p1", "Answered.", "2026-12-22T00:00:01.000Z"));
    s.abandon();
    let p = pending_files(&db).remove(0);
    let good = std::fs::read_to_string(&p).unwrap();
    let to = format!("markdown:{}", d.path().join("copy").display());
    let run = |dry| seogo::migrate::migrate(&format!("sqlite:{}", db.display()), &to, false, false, dry, &[]);
    std::fs::write(&p, format!("{{\"id\": \n{good}")).unwrap();
    for dry in [true, false] {
        let e = run(dry).unwrap_err();
        assert!(e.contains("line 1 could not be read; nothing changed"), "{e}");
    }
    assert!(p.is_file() && file(&db).all().unwrap().is_empty());
    std::fs::write(&p, format!("{good}{{\"id\": ")).unwrap();
    assert_eq!(run(false).unwrap()["source_entries"], 1);
}

// ------------------------------------------------------------ the real server

fn sqlite_fixture(extra: &str) -> common::Fx {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml");
    let from = "backend = \"markdown\"\npath = \"memories\"\n";
    assert!(cfg.contains(from));
    fx.write("seogo.toml", &cfg.replacen(from, &format!("backend = \"sqlite\"\npath = \"memdb/memory.db\"\n{extra}"), 1));
    fx
}

struct Server {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    next: u64,
}

impl Server {
    fn start(fx: &common::Fx, env: &[(&str, &str)]) -> Server {
        let mut child = common::seogo()
            .args(["--workspace", fx.root().to_str().unwrap(), "serve"])
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .env("SEOGO_LOG", "off")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut s = Server { child, stdin, stdout, next: 1 };
        s.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}));
        s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }
    fn send(&mut self, v: &Value) {
        let i = self.stdin.as_mut().unwrap();
        writeln!(i, "{v}").unwrap();
        i.flush().unwrap();
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "server closed stdout");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }
    fn call(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let text: String = r["result"]["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect();
        assert_ne!(r["result"]["isError"], true, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    }
    /// Close stdin (the client went away) and wait for the exit.
    fn close(mut self) {
        drop(self.stdin.take());
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if self.child.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("server did not exit");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn texts_in_file(fx: &common::Fx) -> Vec<String> {
    file(&fx.root().join("memdb/memory.db")).all().unwrap().into_iter().map(|m| m.text).collect()
}

/// Idle work (and so the memory sync) never runs on its own.
const NO_IDLE: &[(&str, &str)] = &[("SEOGO_IDLE_QUIET_MS", "600000"), ("SEOGO_IDLE_MAX_DELAY_MS", "600000")];

fn cli_add(fx: &common::Fx, owner: &str, text: &str) {
    let o = common::seogo()
        .args(["--workspace", fx.root().to_str().unwrap(), "memory", "add", "--owner", owner, "--text", text, "--room", "Dev", "--actor", "a"])
        .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
        .env("SEOGO_LOG", "off")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn server_writes_held_changes_when_the_client_goes_away() {
    // the default is "idle"
    let fx = sqlite_fixture("");
    let mut s = Server::start(&fx, NO_IDLE);
    let v = s.call("memory_add", json!({"id": "0001", "text": "Likes tea.", "room": "Dev", "actor": "a"}));
    assert_eq!(v["memory_sync"]["mode"], "idle", "{v}");
    assert_eq!(v["memory_sync"]["pending"], 1, "{v}");
    let c = s.call("workspace_check", json!({}));
    assert_eq!(c["memory_sync"]["pending"], 1, "{c}");
    assert!(texts_in_file(&fx).is_empty(), "not written before the shutdown");
    s.close();
    assert_eq!(texts_in_file(&fx), vec!["Likes tea."]);
    // closed cleanly: no pending or status file left for doctor to report
    let db = fx.root().join("memdb/memory.db");
    assert!(pending_files(&db).is_empty(), "{:?}", pending_files(&db));
    assert!(doctor_items(&db).is_empty(), "{:?}", doctor_items(&db));
}

#[test]
fn server_writes_when_idle_and_picks_up_command_line_writes() {
    let fx = sqlite_fixture("");
    let mut s = Server::start(&fx, &[("SEOGO_IDLE_QUIET_MS", "200")]);
    s.call("memory_add", json!({"id": "0001", "text": "Server fact.", "room": "Dev", "actor": "a"}));
    assert!(wait_until(Duration::from_secs(10), || texts_in_file(&fx) == vec!["Server fact."]), "{:?}", texts_in_file(&fx));
    cli_add(&fx, "0003", "Command line fact.");
    // the file watcher sees the database change; the next idle time reads it
    let mut seen = false;
    for _ in 0..40 {
        if s.call("memory_list", json!({"id": "0003"})).to_string().contains("Command line fact.") {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(seen, "the server picked up the command-line write");
    let v = s.call("workspace_check", json!({}));
    assert_eq!(v["memory_sync"]["pending"], 0, "{v}");
    assert!(v["memory_sync"]["syncs"].as_u64().unwrap() >= 1, "{v}");
    s.close();
}

#[test]
fn a_killed_server_loses_nothing_and_a_command_line_write_meanwhile_stays() {
    let fx = sqlite_fixture("");
    let mut s = Server::start(&fx, NO_IDLE);
    s.call("memory_add", json!({"id": "0001", "text": "Server fact.", "room": "Dev", "actor": "a"}));
    // a command-line write while the server holds its change in memory
    cli_add(&fx, "0003", "Command line fact.");
    drop(s); // killed: no shutdown
    assert_eq!(texts_in_file(&fx), vec!["Command line fact."]);
    let db = fx.root().join("memdb/memory.db");
    assert!(doctor_items(&db).iter().any(|(st, _)| *st == "warn"), "{:?}", doctor_items(&db));
    // the next start writes what the killed server held
    let s2 = Server::start(&fx, NO_IDLE);
    let mut t = texts_in_file(&fx);
    t.sort();
    assert_eq!(t, vec!["Command line fact.", "Server fact."]);
    s2.close();
}

#[test]
fn immediate_mode_writes_the_file_before_answering() {
    let fx = sqlite_fixture("sqlite_sync = \"immediate\"\n");
    let mut s = Server::start(&fx, NO_IDLE);
    let v = s.call("memory_add", json!({"id": "0001", "text": "Straight to the file.", "room": "Dev", "actor": "a"}));
    assert!(v.get("memory_sync").is_none(), "{v}");
    assert_eq!(texts_in_file(&fx), vec!["Straight to the file."]);
}

/// The database is in somebody's home, and they may not look into the folder of
/// all homes: that one cannot be flushed and need not be.
#[cfg(unix)]
#[test]
fn a_folder_above_that_may_not_be_read_is_no_obstacle() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = tempfile::tempdir().unwrap();
    let homes = d.path().join("homes");
    let db = homes.join("me/m.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&homes, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o311);
    // root may read everything: then this shows nothing
    println!("may be read: {}", std::fs::read_dir(&homes).is_ok());
    let r = MemSqliteStore::open(&db).map(|s| insert(&s, &item("a", "p", "tea", "2026-12-22T00:00:00.000Z")));
    let kept = r.is_ok() && file(&db).get("a").is_ok_and(|m| m.is_some());
    mode(0o755);
    r.unwrap();
    assert!(kept);
}

/// Every line of a pending file is a write that was answered. One that cannot be read
/// takes no other with it, and is kept and told.
fn with_a_damaged_line(bad: &[u8]) {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("a", "p1", "One.", "2026-12-22T00:00:01.000Z"));
    insert(&s, &item("b", "p1", "Two.", "2026-12-22T00:00:02.000Z"));
    s.abandon();
    let p = pending_files(&db).remove(0);
    let good = std::fs::read(&p).unwrap();
    let first = good.iter().position(|c| *c == b'\n').unwrap() + 1;
    std::fs::write(&p, [&good[..first], bad, b"\n", &good[first..]].concat()).unwrap();
    let s = MemSqliteStore::open(&db).unwrap();
    let there = ["a", "b"].map(|id| s.get(id).unwrap().is_some());
    assert_eq!(there, [true, true], "an answered write after the damaged line is gone");
    let kept = || {
        let files = std::fs::read_dir(d.path().join(".locks")).unwrap().flatten();
        files.filter(|f| std::fs::read(f.path()).is_ok_and(|b| b.windows(bad.len()).any(|w| w == bad))).count()
    };
    assert_eq!(kept(), 1, "the damaged line is nowhere any more");
    assert!(doctor_items(&db).iter().any(|(st, _)| *st == "warn"), "{:?}", doctor_items(&db));
    // the next start neither stops at it nor writes its rows once more
    drop(s);
    assert_eq!((MemSqliteStore::open(&db).unwrap().stats().recovered, kept()), (0, 1));
}

#[test]
fn a_damaged_line_takes_no_other_with_it() {
    with_a_damaged_line(b"{\"id\": \"x\", \xff\xfe");
}

#[test]
fn a_line_that_is_no_entry_is_kept() {
    with_a_damaged_line(b"{\"id\": ");
}

/// A last line that was cut short is of a write that nobody was told about.
#[test]
fn a_last_line_that_was_cut_short_is_dropped() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let s = MemSqliteStore::open(&db).unwrap();
    insert(&s, &item("a", "p1", "One.", "2026-12-22T00:00:01.000Z"));
    s.abandon();
    let p = pending_files(&db).remove(0);
    // (in the middle of a letter)
    let mut b = std::fs::read(&p).unwrap();
    b.extend_from_slice(b"{\"id\": \"b\", \"text\": \"caf\xc3");
    std::fs::write(&p, b).unwrap();
    let s = MemSqliteStore::open(&db).unwrap();
    assert!(s.get("a").unwrap().is_some());
    let left = std::fs::read_dir(d.path().join(".locks")).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().contains("m.db")).count();
    assert_eq!(left, 2, "the pending file and the status of this server");
}
