//! sqlite memory travels through git as entry files that `seogo commit` and
//! `seogo sync` write by themselves: a real `git clone` gives the same
//! entries, no accepted change is left out, and a change on two sides is
//! never lost without a word.
mod common;

use seogo::memory::sqlite_mem::MemSqliteStore;
use seogo::memory::{Backend, Change, MemoryItem};
use seogo::store::Workspace;
use seogo::{setup, sync, tools, write};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const EXE: &str = env!("CARGO_BIN_EXE_seogo");
const DB: &str = "memdb/memory.db";
const DIR: &str = "memdb/memory-export";

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn identity(dir: &Path, autocrlf: &str) {
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "core.autocrlf", autocrlf]);
}

/// A workspace with a sqlite memory store in a repository with a remote.
struct Pc {
    fx: common::Fx,
    remote: PathBuf,
    crlf: String,
}

impl Pc {
    fn new() -> Pc {
        Pc::with("", "false")
    }
    fn with(extra: &str, crlf: &str) -> Pc {
        let mut fx = common::fixture();
        let from = "backend = \"markdown\"\npath = \"memories\"\n";
        let cfg = fx.read("seogo.toml");
        assert!(cfg.contains(from));
        let cfg = cfg.replacen(from, &format!("backend = \"sqlite\"\npath = \"{DB}\"\n{extra}"), 1);
        let listed = cfg.split_once("[commit]\n").unwrap().1.replacen("paths = [", &format!("paths = [\"{DIR}/**\", "), 1);
        fx.write("seogo.toml", &format!("{}[commit]\n{listed}", cfg.split_once("[commit]\n").unwrap().0));
        fx.write(".gitignore", "/.seogo/local/\n");
        // whole, so that no sync has to make it again (the fixture leaves out a page)
        fx.write("wiki/index.md", &format!("{}- [Gamma](pages/gamma.md)\n", fx.read("wiki/index.md")));
        fx.ws = Workspace::open(fx.root(), None).unwrap();
        let remote = fx.dir.path().join("remote.git");
        git(fx.dir.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        let root = fx.root().to_path_buf();
        git(&root, &["init", "-q", "-b", "main"]);
        identity(&root, crlf);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        git(&root, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&root, &["push", "-q", "-u", "origin", "main"]);
        Pc { fx, remote, crlf: crlf.into() }
    }
    fn ws(&self) -> &Workspace {
        &self.fx.ws
    }
    fn root(&self) -> &Path {
        self.fx.root()
    }
    /// A new clone of the remote, as on another PC.
    fn clone_to(&self, name: &str) -> Workspace {
        let to = self.fx.dir.path().join(name);
        git(self.fx.dir.path(), &["clone", "-q", "-c", &format!("core.autocrlf={}", self.crlf), self.remote.to_str().unwrap(), name]);
        identity(&to, &self.crlf);
        assert!(!to.join(DB).exists(), "the database is not in git");
        Workspace::open(&to, None).unwrap()
    }
}

fn add(ws: &Workspace, owner: &str, text: &str) -> String {
    let tags = ["history".to_string()];
    let m = tools::NewMemory { owner, text, tags: &tags, source: "t", expires: Some("2031-02-03"), ..Default::default() };
    tools::memory_add(ws, m).unwrap()["item"]["id"].as_str().unwrap().to_string()
}

/// Every entry with every field, sorted by id.
fn all(ws: &Workspace) -> Vec<MemoryItem> {
    ws.invalidate();
    ws.snapshot().unwrap();
    let mut v = ws.memory().unwrap().unwrap().backend.all().unwrap();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

fn get(ws: &Workspace, id: &str) -> MemoryItem {
    all(ws).into_iter().find(|m| m.id == id).unwrap_or_else(|| panic!("{id} is missing"))
}

/// Change an entry the way a store does, with a chosen `updated`.
fn set(ws: &Workspace, id: &str, text: &str, updated: &str) {
    let b = &ws.memory().unwrap().unwrap().backend;
    let old = b.get(id).unwrap().unwrap();
    let item = MemoryItem { text: text.into(), updated: updated.into(), ..old.clone() };
    b.apply(&old.owner, &[Change::Replace { item, old: Box::new(old.clone()) }]).unwrap();
}

fn push(ws: &Workspace) -> Result<Value, String> {
    sync::push(ws, &git(&ws.root, &["rev-parse", "HEAD"]), "origin/main")
}

fn commit(ws: &Workspace) -> Value {
    let r = write::commit(ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    r
}

fn commit_push(ws: &Workspace) -> Value {
    let r = commit(ws);
    git(&ws.root, &["push", "-q"]);
    r
}

fn file_of(ws: &Workspace, owner: &str, id: &str) -> PathBuf {
    ws.root.join(DIR).join(owner).join(format!("{id}.md"))
}

fn doctor(ws: &Workspace, status: &str) -> Vec<String> {
    let v = setup::doctor(ws);
    let of = |i: &Value| i["check"] == "memory export" && i["status"] == status;
    v["items"].as_array().unwrap().iter().filter(|i| of(i)).map(|i| i["detail"].as_str().unwrap().to_string()).collect()
}

fn round_trip(crlf: &str) {
    let a = Pc::with("", crlf);
    let ws = a.ws();
    let kept = add(ws, "0001", "Likes tea.\n\n---\nSecond part: \"quoted\", # not a comment.");
    let changed = add(ws, "0001", "Works on the search page.");
    let gone = add(ws, "0002", "Sits near the window.");
    tools::memory_update(ws, &changed, "Works on the index page.", false, None).unwrap();
    tools::memory_forget(ws, &gone, "moved: \"new\" desk", false, None).unwrap();
    let r = commit_push(ws);
    assert_eq!(r["memory_export"]["written"], 4, "{r}");
    assert_eq!(r["files"].as_array().unwrap().len(), 4, "{r}");
    let here = all(ws);
    assert_eq!(here.len(), 4);
    let there = all(&a.clone_to("b"));
    assert_eq!(there, here, "every field of every entry");
    let g = there.iter().find(|m| m.id == gone).unwrap();
    assert_eq!((g.status.as_str(), g.reason.as_str(), g.expires.as_str()), ("archived", "moved: \"new\" desk", "2031-02-03"));
    assert!(there.iter().any(|m| m.id == kept && m.tags == ["history"]));
    // nothing changed: no file is touched and there is nothing to commit
    let f = file_of(ws, "0001", &kept);
    let before = std::fs::metadata(&f).unwrap().modified().unwrap();
    let r = commit(ws);
    assert_eq!(r["files"], json!([]), "{r}");
    assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), before);
    assert_eq!(git(ws.root.as_path(), &["ls-files", "memdb"]).lines().count(), 4, "entry files only");
}

#[test]
fn a_clone_has_the_same_entries_after_commit() {
    round_trip("false");
}

#[test]
fn a_clone_has_the_same_entries_with_crlf_checkouts() {
    round_trip("true");
}

#[test]
fn sync_carries_changes_both_ways_and_ignores_the_database() {
    let a = Pc::new();
    let first = add(a.ws(), "0001", "From A.");
    let r = sync::sync(a.ws(), false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["commit"]["memory_export"]["written"], 1, "{r}");
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    push(a.ws()).unwrap();
    assert!(a.fx.read(".gitignore").contains("/memdb/memory.db-wal"));
    git(a.root(), &["add", "-A"]);
    assert_eq!(git(a.root(), &["status", "--porcelain"]), "", "git add -A does not pick the database up");
    let b = a.clone_to("b");
    // B archives A's entry and adds one; A adds one meanwhile
    tools::memory_forget(&b, &first, "over", false, None).unwrap();
    add(&b, "0002", "From B.");
    add(a.ws(), "0003", "Later from A.");
    assert_eq!(sync::sync(&b, false).unwrap()["ok"], true);
    push(&b).unwrap();
    let r = sync::sync(a.ws(), false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    push(a.ws()).unwrap();
    assert_eq!(get(a.ws(), &first).reason, "over");
    assert_eq!(sync::sync(&b, false).unwrap()["ok"], true);
    let v = all(a.ws());
    assert_eq!(v.len(), 3);
    assert_eq!(all(&b), v);
    assert_eq!(all(&a.clone_to("c")), v);
    assert_eq!(doctor(a.ws(), "warn"), Vec::<String>::new());
    assert_eq!(doctor(a.ws(), "ok").len(), 1);
}

// ------------------------------------------------- writes not in the file yet

fn seogo(root: &Path, dir: &Path) -> Command {
    let mut c = Command::new(EXE);
    c.args(["--workspace", root.to_str().unwrap()])
        .env("SEOGO_STATE_DIR", dir.join("state"))
        .env("SEOGO_CONFIG_DIR", dir.join("config"))
        .env("SEOGO_LOG", "off")
        .env("SEOGO_IDLE_QUIET_MS", "600000")
        .env("SEOGO_IDLE_MAX_DELAY_MS", "600000");
    c
}

#[test]
fn a_commit_has_what_a_running_server_holds_in_memory() {
    let a = Pc::new();
    let mut server = seogo(a.root(), a.fx.dir.path()).arg("serve").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = server.stdin.take().unwrap();
    let mut stdout = BufReader::new(server.stdout.take().unwrap());
    let mut call = |id: u64, method: &str, params: Value| {
        writeln!(stdin, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "server ended");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    };
    call(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}));
    let args = json!({"id": "0001", "text": "Held by the server.", "room": "Dev", "actor": "a"});
    let v = call(2, "tools/call", json!({"name": "memory_add", "arguments": args}));
    assert_ne!(v["result"]["isError"], true, "{v}");
    let file = seogo::memory::sqlite::SqliteStore::open(&a.root().join(DB)).unwrap();
    assert!(file.all().unwrap().is_empty(), "not in the database file yet");
    // another process commits while the server runs, and again after a kill
    let run = |what: &str| {
        let o = seogo(a.root(), a.fx.dir.path()).arg("commit").output().unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{what}: {}", String::from_utf8_lossy(&o.stderr)));
        assert_eq!(v["ok"], true, "{what}: {v}");
        v
    };
    let r = run("server running");
    assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["memory_export"].get("notes").is_none(), "{r}");
    let args = json!({"id": "0002", "text": "Held by a killed server.", "room": "Dev", "actor": "a"});
    call(3, "tools/call", json!({"name": "memory_add", "arguments": args}));
    server.kill().unwrap();
    server.wait().unwrap();
    let r = run("server killed");
    assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
    git(a.root(), &["push", "-q"]);
    let texts: Vec<String> = all(&a.clone_to("b")).into_iter().map(|m| m.text).collect();
    assert_eq!(texts, ["Held by the server.", "Held by a killed server."]);
}

#[test]
fn a_commit_saves_this_process_and_the_queue_first() {
    let mut a = Pc::new();
    let root = a.root().to_path_buf();
    a.fx.ws = Workspace::open(&root, None).unwrap();
    a.fx.ws.hold_memory = true; // as a server: entries stay in memory
    a.fx.ws.set_scheduler(seogo::idle::Scheduler::new(seogo::idle::Settings { quiet: std::time::Duration::from_secs(3600), ..Default::default() }));
    add(a.ws(), "0001", "In this process.");
    let e = seogo::pending::MemoryEntry {
        owner: "0002".into(),
        text: "In the queue.".into(),
        date: "2026-12-01".into(),
        source: "cli:Dev:a".into(),
        room: "Dev".into(),
        actor: "a".into(),
        ..Default::default()
    };
    seogo::pending::enqueue(&root, &e, "locked").unwrap();
    // a dry run says what would happen and writes nothing
    let r = write::commit(a.ws(), true).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
    assert!(!root.join(DIR).exists());
    let r = commit_push(a.ws());
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
    assert!(seogo::pending::files(&root).is_empty());
    assert_eq!(all(&a.clone_to("b")).len(), 2);
}

#[test]
fn a_row_changed_without_a_new_time_reaches_a_running_store() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("m.db");
    let cli = seogo::memory::sqlite::SqliteStore::open(&db).unwrap();
    let m: MemoryItem = serde_json::from_value(json!({"id": "a", "owner": "p", "text": "one", "created": "t", "updated": "t", "status": "active"})).unwrap();
    cli.apply("p", &[Change::Insert(m.clone())]).unwrap();
    let s = MemSqliteStore::open(&db).unwrap();
    cli.apply("p", &[Change::Replace { item: MemoryItem { text: "two".into(), ..m.clone() }, old: Box::new(m) }]).unwrap();
    s.signature();
    assert_eq!(s.get("a").unwrap().unwrap().text, "two");
}

// ---------------------------------------------------- both sides changed

#[test]
fn a_change_on_both_sides_keeps_both_and_says_so() {
    let a = Pc::new();
    let x = add(a.ws(), "0001", "Start.");
    let y = add(a.ws(), "0001", "Start too.");
    commit_push(a.ws());
    let b = a.clone_to("b");
    all(&b);
    // x: later in git; y: later in this PC's database
    set(&b, &x, "x from B", "2030-01-02T00:00:00.000Z");
    set(&b, &y, "y from B", "2030-01-01T00:00:00.000Z");
    commit_push(&b);
    set(a.ws(), &x, "x from A", "2030-01-01T00:00:00.000Z");
    set(a.ws(), &y, "y from A", "2030-01-02T00:00:00.000Z");
    git(a.root(), &["pull", "-q", "--rebase"]);
    assert_eq!(get(a.ws(), &x).text, "x from B");
    assert_eq!(get(a.ws(), &y).text, "y from A");
    let v = all(a.ws());
    for (id, lost) in [(&x, "x from A"), (&y, "y from B")] {
        let c = v.iter().find(|m| m.source == format!("conflict-of:{id}")).unwrap();
        assert_eq!((c.text.as_str(), c.status.as_str()), (lost, "archived"));
    }
    // visible in a write answer, check, doctor
    let w = tools::memory_forget(a.ws(), &x, "checked", false, None).unwrap();
    assert_eq!(w["memory_conflicts"], 2, "{w}");
    let c = tools::check(a.ws()).unwrap();
    assert_eq!(c["memory_conflicts"].as_array().unwrap().len(), 2, "{c}");
    assert_eq!(doctor(a.ws(), "warn").len(), 2, "{:?}", doctor(a.ws(), "warn"));
    // after a commit both PCs agree, and nothing is a new conflict
    let r = commit_push(a.ws());
    assert!(r["memory_export"].get("conflicts").is_none(), "{r}");
    git(&b.root, &["pull", "-q", "--rebase"]);
    assert_eq!(all(&b), all(a.ws()));
    assert!(tools::check(&b).unwrap().get("memory_conflicts").is_none());
}

/// A file changed (`git pull`), and while it is taken in the same entry is
/// changed by a call that gets its answer: the later one stays, the other one is
/// kept as well. Entries of another owner that were settled before are named once.
#[test]
fn a_change_while_a_file_is_taken_in_is_not_overwritten() {
    use seogo::memory::{export::Exported, sqlite::SqliteStore};
    for server in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("memory.db");
        let inner: Box<dyn Backend> = if server { Box::new(MemSqliteStore::open(&db).unwrap()) } else { Box::new(SqliteStore::open(&db).unwrap()) };
        let store = std::rc::Rc::new(Exported::open(inner, &db, None, true).unwrap());
        let item = |id: &str, owner: &str, text: &str, updated: &str| MemoryItem {
            id: id.into(),
            owner: owner.into(),
            text: text.into(),
            tags: vec![],
            date: "2026-01-01".into(),
            created: "2026-01-01T00:00:00Z".into(),
            updated: updated.into(),
            status: "active".into(),
            source: String::new(),
            reason: String::new(),
            expires: String::new(),
        };
        let change = |store: &Exported, new: MemoryItem| {
            let old = Box::new(store.get(&new.id).unwrap().unwrap());
            store.apply(&new.owner.clone(), &[Change::Replace { item: new, old }]).unwrap();
        };
        for (id, owner) in [("a", "0001"), ("b", "0002")] {
            store.apply(owner, &[Change::Insert(item(id, owner, "first", "2026-01-01T00:00:01Z"))]).unwrap();
        }
        store.export(false).unwrap();
        // "a" was changed here already, "b" is changed at the worst moment
        change(&store, item("a", "0001", "by a call", "2026-01-01T00:00:02Z"));
        for (id, owner) in [("a", "0001"), ("b", "0002")] {
            let p = d.path().join(format!("memory-export/{owner}/{id}.md"));
            let t = std::fs::read_to_string(&p).unwrap().replace("first", "pulled").replace("00:00:01Z", "00:00:03Z");
            std::fs::write(&p, t).unwrap();
        }
        let s = store.clone();
        seogo::txn::fault::on("memory_import", move || change(&s, item("b", "0002", "by a call", "2026-01-01T00:00:04Z")));
        store.signature();
        let mut now: Vec<_> = store.all().unwrap().into_iter().map(|m| (m.owner, m.text, m.status)).collect();
        now.sort();
        let is = |o: &str, t: &str, s: &str| (o.to_string(), t.to_string(), s.to_string());
        let want = [is("0001", "by a call", "archived"), is("0001", "pulled", "active"), is("0002", "by a call", "active"), is("0002", "pulled", "archived")];
        assert_eq!(now, want, "server {server}");
        let st = store.export_status().unwrap();
        assert_eq!(st.problems, Vec::<String>::new());
        assert_eq!(st.conflicts.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }
}

/// A server answered a change and has not written it to the database yet, and the
/// file of the same entry is changed by a later version (`git pull`). Another
/// process takes the file in and commits, also after that server was killed.
#[test]
fn a_later_file_of_an_entry_a_server_still_holds_is_taken_in() {
    for (killed, start) in [(false, "commit"), (true, "look")] {
        let what = format!("killed {killed}, {start}");
        let a = Pc::new();
        let mut server = seogo(a.root(), a.fx.dir.path()).arg("serve").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut stdin = server.stdin.take().unwrap();
        let mut stdout = BufReader::new(server.stdout.take().unwrap());
        let mut call = |id: u64, method: &str, params: Value| -> Value {
            writeln!(stdin, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
            stdin.flush().unwrap();
            loop {
                let mut line = String::new();
                assert!(stdout.read_line(&mut line).unwrap() > 0, "server ended");
                let v: Value = serde_json::from_str(&line).unwrap();
                if v["id"] == id {
                    return v;
                }
            }
        };
        call(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}));
        for (n, text) in [(2, "First."), (3, "Second, by the server.")] {
            let args = json!({"id": "0001", "text": text, "room": "Dev", "actor": "a"});
            let v = call(n, "tools/call", json!({"name": "memory_add", "arguments": args}));
            assert_ne!(v["result"]["isError"], true, "{v}");
        }
        let run = |step: &str| {
            let o = seogo(a.root(), a.fx.dir.path()).arg("commit").output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{what}, {step}: {}", String::from_utf8_lossy(&o.stderr)));
            assert_eq!(v["ok"], true, "{what}, {step}: {v}");
            assert!(v["memory_export"].get("problems").is_none(), "{what}, {step}: {v}");
            v
        };
        run("before the pull");
        let db = seogo::memory::sqlite::SqliteStore::open(&a.root().join(DB)).unwrap();
        assert!(db.all().unwrap().is_empty(), "{what}: not in the database file yet");
        // the first entry is in the database as it was before; of the second one only the server knows
        let (held, _) = db.accepted().unwrap();
        assert_eq!(held.len(), 2, "{what}");
        let first = held.iter().find(|m| m.text == "First.").unwrap();
        db.apply("0001", &[Change::Insert(MemoryItem { text: "Older.".into(), updated: "2026-01-01T00:00:00Z".into(), ..first.clone() })]).unwrap();
        // replaced by a new entry after the commit: that the first one was archived is
        // nowhere else, so this version of it is kept as an entry of its own
        let v = call(4, "tools/call", json!({"name": "memory_update", "arguments": {"id": first.id, "text": "First, again.", "room": "Dev", "actor": "a"}}));
        assert_ne!(v["result"]["isError"], true, "{v}");
        for m in &held {
            let p = file_of(a.ws(), "0001", &m.id);
            let t = std::fs::read_to_string(&p).unwrap().replace(&m.text, "Pulled.").replace(&m.updated, "2099-01-01T00:00:00Z");
            std::fs::write(&p, t).unwrap();
        }
        if killed {
            server.kill().unwrap();
            server.wait().unwrap();
        }
        if start == "look" {
            let o = seogo(a.root(), a.fx.dir.path()).arg("check").output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap();
            assert!(!v.to_string().contains("could not read"), "{what}: {v}");
        }
        run("after the pull");
        let mut now: Vec<_> = db.accepted().unwrap().0.into_iter().map(|m| (m.text, m.status)).collect();
        now.sort();
        let is = |t: &str, s: &str| (t.to_string(), s.to_string());
        assert_eq!(now, [is("First, again.", "active"), is("First.", "archived"), is("Pulled.", "active"), is("Pulled.", "active")], "{what}");
        assert_eq!(git(a.root(), &["status", "--porcelain", "--", DIR]), "", "{what}");
        // what the server still holds does not come back
        drop(stdin);
        server.wait().unwrap();
        let after = seogo::memory::sqlite_mem::MemSqliteStore::open(&a.root().join(DB)).unwrap();
        let mut end: Vec<_> = after.all().unwrap().into_iter().map(|m| (m.text, m.status)).collect();
        end.sort();
        assert_eq!(end, now, "{what}, at the end");
    }
}

#[test]
fn a_change_after_an_entry_from_a_fast_clock_is_later_than_it() {
    let a = Pc::new();
    let x = add(a.ws(), "0001", "Start.");
    set(a.ws(), &x, "From the future.", "2090-01-01T23:59:59.999Z");
    commit(a.ws());
    let m = tools::memory_forget(a.ws(), &x, "over", false, None).unwrap();
    assert_eq!(m["archived"]["updated"], "2090-01-02T00:00:00.000Z");
    commit_push(a.ws());
    assert_eq!(get(&a.clone_to("b"), &x).status, "archived");
}

#[test]
fn edited_and_broken_files() {
    let a = Pc::new();
    let x = add(a.ws(), "0001", "Edit me.");
    let y = add(a.ws(), "0001", "Break me.");
    commit(a.ws());
    // an edit by hand is taken in like a change from another PC
    let f = file_of(a.ws(), "0001", &x);
    std::fs::write(&f, std::fs::read_to_string(&f).unwrap().replace("Edit me.", "Edited.")).unwrap();
    assert_eq!(get(a.ws(), &x).text, "Edited.");
    // a file with conflict markers is reported and left alone; the rest goes on
    let g = file_of(a.ws(), "0001", &y);
    let broken = "<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> other\n";
    std::fs::write(&g, broken).unwrap();
    assert_eq!(get(a.ws(), &y).text, "Break me.");
    let c = tools::check(a.ws()).unwrap();
    assert!(c["errors"].to_string().contains(&y), "{c}");
    assert!(doctor(a.ws(), "warn").iter().any(|w| w.contains(&y)));
    let r = commit(a.ws());
    assert_eq!(r["files"], json!([format!("{DIR}/0001/{x}.md")]), "{r}");
    assert!(r["memory_export"]["problems"].to_string().contains(&y), "{r}");
    assert_eq!(std::fs::read_to_string(&g).unwrap(), broken);
    // a deleted file comes back: nothing is lost because one side misses it
    std::fs::remove_file(&g).unwrap();
    let r = commit(a.ws());
    assert_eq!(r["memory_export"]["restored"], 1, "{r}");
    assert_eq!(git(a.root(), &["status", "--porcelain", "--", DIR]), "");
}

// ------------------------------------------------- interrupted, full disk

#[test]
fn a_failed_or_interrupted_export_is_finished_by_the_next_commit() {
    let a = Pc::new();
    for i in 0..3 {
        add(a.ws(), "0001", &format!("Fact {i}."));
    }
    let head = git(a.root(), &["rev-parse", "HEAD"]);
    // the disk is full: no file changes, nothing is committed, and sync stops
    seogo::txn::fault::set("memory_stage");
    let r = write::commit(a.ws(), false).unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().unwrap().contains("nothing committed"), "{r}");
    seogo::txn::fault::set("memory_stage");
    let r = sync::sync(a.ws(), false).unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(git(a.root(), &["rev-parse", "HEAD"]), head);
    assert_eq!(all(a.ws()).len(), 3);
    // files written, then a crash before the commit, with a staged file left
    a.ws().memory().unwrap().unwrap().backend.export(false).unwrap();
    let junk = a.root().join(DIR).join("0001/.x.md.tmp1-abc");
    std::fs::write(&junk, "half").unwrap();
    let r = commit_push(a.ws());
    assert_eq!(r["files"].as_array().unwrap().len(), 3, "{r}");
    assert!(!junk.exists());
    assert_eq!(all(&a.clone_to("b")), all(a.ws()));
}

#[test]
fn nothing_is_exported_in_the_middle_of_a_rebase() {
    let a = Pc::new();
    add(a.ws(), "0001", "Waiting.");
    std::fs::create_dir(a.root().join(".git/rebase-merge")).unwrap();
    let r = write::commit(a.ws(), false).unwrap();
    assert!(r["memory_export"]["note"].as_str().unwrap().contains("rebase"), "{r}");
    assert!(!a.root().join(DIR).exists());
    std::fs::remove_dir(a.root().join(".git/rebase-merge")).unwrap();
    assert_eq!(commit(a.ws())["files"].as_array().unwrap().len(), 1);
}

// ------------------------------------------------------- existing stores

#[test]
fn a_lost_or_older_database_is_filled_from_the_files() {
    let a = Pc::new();
    let x = add(a.ws(), "0001", "Old text.");
    commit(a.ws());
    let db = a.root().join(DB);
    let drop_wal = || ["memory.db-wal", "memory.db-shm"].iter().for_each(|f| drop(std::fs::remove_file(db.with_file_name(f))));
    let open = || Workspace::open(a.root(), None).unwrap();
    a.ws().close_memory();
    std::fs::copy(&db, a.fx.dir.path().join("backup.db")).unwrap();
    let ws = open();
    set(&ws, &x, "New text.", "2030-01-01T00:00:00.000Z");
    add(&ws, "0002", "Second.");
    commit(&ws);
    let want = all(&ws);
    ws.close_memory();
    // an older copy of the database is put back
    drop_wal();
    std::fs::copy(a.fx.dir.path().join("backup.db"), &db).unwrap();
    let ws = open();
    assert_eq!(all(&ws), want);
    ws.close_memory();
    // the database is gone, this PC's records are not
    drop_wal();
    std::fs::remove_file(&db).unwrap();
    let ws = open();
    assert_eq!(all(&ws), want);
    assert_eq!(commit(&ws)["files"], json!([]));
    assert!(tools::check(&ws).unwrap().get("memory_conflicts").is_none());
}

#[test]
fn a_folder_exported_by_hand_is_taken_over() {
    let a = Pc::new();
    let x = add(a.ws(), "0001", "Known.");
    let spec = |b: &str, p: &str| format!("{b}:{}", a.root().join(p).display());
    a.ws().close_memory();
    // one export by hand to the folder seogo uses, one elsewhere
    for to in [DIR, "by-hand"] {
        seogo::migrate::migrate_typed(&spec("sqlite", DB), &spec("markdown", to), false, false, false, &[], Some("person")).unwrap();
    }
    git(a.root(), &["add", DIR, "by-hand"]);
    git(a.root(), &["commit", "-q", "-m", "by hand"]);
    // stale since: archived and one more entry
    tools::memory_forget(a.ws(), &x, "over", false, None).unwrap();
    add(a.ws(), "0001", "Newer.");
    let r = commit_push(a.ws());
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
    assert!(r["memory_export"].get("conflicts").is_none(), "{r}");
    assert_eq!(all(&a.clone_to("b")), all(a.ws()));
    assert!(a.fx.read(&format!("by-hand/0001/{x}.md")).contains("status: active"), "other folders are left alone");
}

#[test]
fn many_entries_fit_in_one_commit() {
    let a = Pc::new();
    let b = &a.ws().memory().unwrap().unwrap().backend;
    let items: Vec<Change> = (0..700)
        .map(|i| {
            let v = json!({"id": format!("01M0000000000000000000{i:04}"), "owner": "0001", "text": format!("Fact {i}"), "date": "2026-01-01", "created": "2026-01-01T00:00:00.000Z", "updated": "2026-01-01T00:00:00.000Z", "status": "active"});
            Change::Insert(serde_json::from_value(v).unwrap())
        })
        .collect();
    b.apply("0001", &items).unwrap();
    let r = commit_push(a.ws());
    assert_eq!(r["files"].as_array().unwrap().len(), 700);
    assert_eq!(git(a.root(), &["status", "--porcelain", "--", DIR]), "");
    assert_eq!(all(&a.clone_to("b")), all(a.ws()));
}

#[test]
fn a_workspace_in_a_subfolder_of_the_repository() {
    let a = Pc::new();
    let sub = a.fx.dir.path().join("mono/team");
    std::fs::create_dir_all(sub.join("memdb")).unwrap();
    std::fs::copy(a.root().join("seogo.toml"), sub.join("seogo.toml")).unwrap();
    let top = sub.parent().unwrap();
    git(top, &["init", "-q", "-b", "main"]);
    identity(top, "true");
    git(top, &["add", "-A"]);
    git(top, &["commit", "-q", "-m", "init"]);
    let ws = Workspace::open(&sub, None).unwrap();
    let b = &ws.memory().unwrap().unwrap().backend;
    for i in 0..20 {
        let v = json!({"id": format!("m{i}"), "owner": "0001", "text": "Fact", "created": "t", "updated": "t", "status": "active"});
        b.apply("0001", &[Change::Insert(serde_json::from_value(v).unwrap())]).unwrap();
    }
    assert_eq!(commit(&ws)["files"].as_array().unwrap().len(), 20);
    assert_eq!(git(top, &["ls-files", &format!("team/{DIR}")]).lines().count(), 20);
}

// ------------------------------------------------------------ what git sees

#[test]
fn doctor_names_what_keeps_memory_out_of_git() {
    let a = Pc::new();
    add(a.ws(), "0001", "Fact.");
    assert!(doctor(a.ws(), "info")[0].contains("1 entr"), "{:?}", doctor(a.ws(), "info"));
    a.ws().close_memory();
    git(a.root(), &["add", "-f", DB]);
    a.fx.write(".gitignore", "/.seogo/local/\nmemdb/\n");
    let w = doctor(a.ws(), "warn").join("\n");
    assert!(w.contains("git ignores") && w.contains("tracked by git"), "{w}");
    let r = write::commit(a.ws(), false).unwrap();
    assert!(r["memory_export"]["ignored"].is_string(), "{r}");
}

/// `[commit] paths` lists other files only.
fn allow_list_without_the_folder() -> Pc {
    let mut a = Pc::new();
    let cfg = a.fx.read("seogo.toml").replace(&format!("\"{DIR}/**\", \"people.jsonl\", "), "");
    assert!(!cfg.contains(DIR));
    a.fx.write("seogo.toml", &cfg);
    git(a.root(), &["commit", "-q", "-am", "allow list"]);
    a.fx.ws = Workspace::open(a.root(), None).unwrap();
    a
}

#[test]
fn an_allow_list_does_not_hold_memory_back() {
    let a = allow_list_without_the_folder();
    let first = add(a.ws(), "0001", "Fact.");
    let r = sync::sync(a.ws(), false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["commit"]["files"], json!([format!("{DIR}/0001/{first}.md")]), "{r}");
    assert!(r["notes"][0].as_str().unwrap().contains("[commit] paths"), "{r}");
    assert_eq!(r["warnings"], json!([]), "{r}");
    assert!(doctor(a.ws(), "info").iter().any(|w| w.contains("[commit] paths")));
    assert_eq!(doctor(a.ws(), "warn"), Vec::<String>::new());
    // any other file outside the list still stays out
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(a.ws(), "0001", None, json!({"note": "new"}).as_object().unwrap().clone(), Default::default(), &o).unwrap();
    let second = add(a.ws(), "0002", "Another.");
    let want = json!([format!("{DIR}/0002/{second}.md")]);
    assert_eq!(write::commit(a.ws(), true).unwrap()["files"], want);
    let r = commit_push(a.ws());
    assert_eq!(r["files"], want, "{r}");
    assert!(r["skipped"].to_string().contains("people.jsonl"), "{r}");
    assert!(r["memory_export"]["auto_included"].is_string(), "{r}");
    assert_eq!(git(a.root(), &["status", "--porcelain"]), "M people.jsonl");
    assert_eq!(all(&a.clone_to("b")), all(a.ws()));
}

#[test]
fn an_ignored_folder_is_never_added() {
    let a = allow_list_without_the_folder();
    a.fx.write(".gitignore", &format!("/.seogo/local/\n/{DIR}/\n"));
    git(a.root(), &["commit", "-q", "-am", "keep memory out"]);
    add(a.ws(), "0001", "Private.");
    for dry_run in [true, false] {
        let r = write::commit(a.ws(), dry_run).unwrap();
        assert_eq!(r["files"], json!([]), "{r}");
        assert!(r["memory_export"]["ignored"].is_string() && r["memory_export"].get("auto_included").is_none(), "{r}");
    }
    let r = sync::sync(a.ws(), false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["warnings"].to_string().contains("git ignores") && r.get("notes").is_none(), "{r}");
    assert_eq!(git(a.root(), &["ls-files", "memdb"]), "");
    assert!(doctor(a.ws(), "warn").iter().any(|w| w.contains("git ignores")));
    assert!(!doctor(a.ws(), "info").iter().any(|w| w.contains("[commit] paths")));
}

#[test]
fn a_markdown_workspace_is_left_as_it_was() {
    let fx = common::fixture();
    git(fx.root(), &["init", "-q", "-b", "main"]);
    identity(fx.root(), "false");
    fx.write(".gitignore", "/.seogo/local/\n");
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "init"]);
    let v = tools::memory_add(&fx.ws, tools::NewMemory { owner: "0001", text: "Plain.", source: "t", ..Default::default() }).unwrap();
    let id = v["item"]["id"].as_str().unwrap();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0001", &[id], &Default::default()).unwrap();
    let r = commit(&fx.ws);
    assert_eq!(r["files"], json!([format!("memories/0001/{id}.md")]));
    assert!(r.get("memory_export").is_none(), "{r}");
    assert!(setup::ensure_blocks(&fx.ws, true).unwrap().iter().all(|f| f != ".gitignore"));
    assert!(doctor(&fx.ws, "ok").is_empty());
}

/// Entries that are only in the database count as not committed, and a
/// person's broken edit does not keep them from the remote.
#[test]
fn entries_are_backed_up_beside_a_broken_edit() {
    let a = Pc::new();
    assert_eq!(sync::sync(a.ws(), false).unwrap()["ok"], true);
    let id = add(a.ws(), "0001", "Only in the database.");
    set(a.ws(), &id, "Only in the database.", &seogo::util::rfc3339_days_ago(4));
    let uncommitted = || setup::doctor(a.ws())["items"].as_array().unwrap().iter().find(|i| i["check"] == "uncommitted").unwrap().clone();
    let u = uncommitted();
    assert!(u["status"] == "warn" && u["count"] == 1 && u["detail"].as_str().unwrap().contains("4 days old"), "{u}");
    a.fx.write("people.jsonl", &(a.fx.read("people.jsonl") + "{\"half\": \n"));
    let mut r = sync::sync(a.ws(), false).unwrap();
    assert_eq!((&r["ok"], &r["check"]["ok"], &r["dirty"]), (&json!(true), &json!(false), &json!(["people.jsonl"])), "{r}");
    sync::push_into(a.ws(), &mut r);
    assert_eq!(r["push"]["pushed"], true, "{r}");
    assert!(git(&a.remote, &["log", "-p", "main"]).contains("Only in the database."));
    assert_eq!(uncommitted()["count"], 0);
}

/// Killed after `git commit`, before git's index followed: the next night puts
/// that right by itself, also when the remote has new commits.
#[test]
fn a_kill_right_after_the_commit_does_not_stop_the_nights_after_it() {
    let pc = Pc::new();
    let ws = pc.ws();
    let night = |ws: &Workspace| {
        let r = sync::sync(ws, false).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        push(ws).unwrap();
        r
    };
    let old = add(ws, "0001", "First.");
    night(ws);
    let other = pc.clone_to("b");
    let new = add(ws, "0001", "Second.");
    set(ws, &old, "First, changed.", "2031-01-01T00:00:00+00:00");
    pc.fx.write("staged.md", "a person's\n");
    git(pc.root(), &["add", "staged.md"]);
    seogo::txn::fault::on("commit_after_commit", || panic!("killed"));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write::commit(ws, false))).is_err());
    let made = git(pc.root(), &["rev-parse", "HEAD"]);
    let r = write::commit(ws, false).unwrap();
    assert_eq!((&r["ok"], &r["files"]), (&json!(true), &json!([])), "{r}");
    assert_eq!(git(pc.root(), &["rev-parse", "HEAD"]), made, "no other commit");
    assert_eq!(git(pc.root(), &["status", "--porcelain"]), "A  staged.md", "what a person staged is still staged");
    push(ws).unwrap();
    // with nothing of a person around, a rebase goes on too
    git(pc.root(), &["commit", "-q", "-m", "by hand"]);
    add(ws, "0002", "Third.");
    seogo::txn::fault::on("commit_after_commit", || panic!("killed"));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write::commit(ws, false))).is_err());
    add(&other, "0002", "From the other PC.");
    night(&other);
    let r = night(ws);
    assert!(r["incoming"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(git(pc.root(), &["status", "--porcelain"]), "");
    assert_eq!(get(ws, &new).text, "Second.");
}

/// What a person staged for an entry file is not touched, and does not make
/// seogo try a commit with nothing in it.
#[test]
fn a_staged_entry_that_git_has_already_is_not_committed_again() {
    let pc = Pc::new();
    let ws = pc.ws();
    let id = add(ws, "0001", "First.");
    assert_eq!(commit(ws)["ok"], true);
    let head = git(pc.root(), &["rev-parse", "HEAD"]);
    let file = file_of(ws, "0001", &id);
    let rel = file.strip_prefix(&ws.root).unwrap().to_str().unwrap().replace('\\', "/");
    let text = std::fs::read(&file).unwrap();
    std::fs::write(&file, "another text\n").unwrap();
    git(pc.root(), &["add", &rel]);
    std::fs::write(&file, &text).unwrap();
    let staged = git(pc.root(), &["ls-files", "-s", "--", &rel]);
    let r = write::commit(ws, false).unwrap();
    assert_eq!((&r["ok"], &r["files"]), (&json!(true), &json!([])), "{r}");
    assert_eq!(git(pc.root(), &["rev-parse", "HEAD"]), head);
    assert_eq!(git(pc.root(), &["ls-files", "-s", "--", &rel]), staged);
}

/// A seogo stopped right before `git commit` leaves a note without a commit.
/// A later commit with the same message (the managed blocks always have the
/// same) is not taken for it.
#[test]
fn a_note_of_a_commit_that_was_never_made_holds_nothing() {
    let pc = Pc::new();
    let (ws, root) = (pc.ws(), pc.root());
    let night = || {
        let r = sync::sync(ws, false).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(push(ws).unwrap()["pushed"], true);
        r
    };
    let person = |f: &str, text: &str| {
        pc.fx.write(f, text);
        git(root, &["add", f]);
        git(root, &["commit", "-q", "-m", "by hand"]);
    };
    night();
    let block = pc.fx.read(".gitattributes");
    person(".gitattributes", "*.png binary\n");
    seogo::txn::fault::on("commit_noted", || panic!("killed"));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync::sync(ws, false))).is_err());
    assert_ne!(pc.fx.read(".gitattributes"), "*.png binary\n", "the block was written");
    person(".gitattributes", &block);
    // the block of the other file, some day
    person(".gitignore", "/.seogo/local/\n/build/\n");
    let r = night();
    assert_eq!(r["git_files_updated"], json!([".gitignore"]), "{r}");
    assert!(!pc.fx.read(".seogo/local/held-commits.json").contains("from"));
}

/// The same while HEAD has not moved: the commit that takes the place of the
/// one that was not made has the same message and more files. Also when that
/// seogo is killed too.
#[test]
fn a_commit_that_replaces_one_never_made_is_not_held() {
    for killed in [false, true] {
        let pc = Pc::new();
        let (ws, root) = (pc.ws(), pc.root());
        let stop = |point: &'static str| {
            seogo::txn::fault::on(point, || panic!("killed"));
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync::sync(ws, false))).is_err());
        };
        let plain = pc.fx.read(".gitignore");
        // a person edits one file, so only the block of the other is committed
        pc.fx.write(".gitignore", &format!("{plain}/build/\n"));
        stop("commit_noted");
        pc.fx.write(".gitignore", &plain);
        std::fs::remove_file(root.join(".gitattributes")).unwrap();
        if killed {
            stop("commit_after_commit");
        }
        let r = sync::sync(ws, false).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(push(ws).unwrap()["pushed"], true);
        let files = git(root, &["show", "--name-only", "--format=", "HEAD"]);
        assert!(files.contains(".gitignore") && files.contains(".gitattributes"), "{files}");
        assert_eq!(git(root, &["status", "--porcelain"]), "");
        assert!(!pc.fx.read(".seogo/local/held-commits.json").contains("from"));
    }
}
