//! Writes do not wait for a reload of the workspace: they check the files they
//! change, are checked in memory before anything is written, and end with
//! `not_accepted` (never written later) when they cannot start in time.
mod common;
use common::Fx;
use seogo::accept::{Gate, within};
use seogo::idle::{Scheduler, Settings};
use seogo::server::Seogo;
use seogo::store::Workspace;
use seogo::tools::{self, NewMemory};
use seogo::txn::fault;
use seogo::wiki::{self, WriteOpts};
use seogo::write::{self, Opts};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);
/// Longer than any test runs; ended by setting the delay to 0.
const PAUSED: u64 = 600_000;

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn opts<'a>(c: &'a seogo::perms::Caller, tool: &'a str) -> Opts<'a> {
    Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

fn person(slug: &str, emoji: &str) -> Map<String, Value> {
    obj(json!({"team": "02", "lead": false, "tag": format!("{emoji} [Ops\u{b7}Eng] {slug}"), "name": slug, "slug": slug}))
}

fn memory<'a>(owner: &'a str, text: &'a str) -> NewMemory<'a> {
    NewMemory { owner, text, source: "test", ..Default::default() }
}

/// The fixture with its memory in this store.
fn fixture(backend: &str) -> Fx {
    let fx = common::fixture();
    if backend == "sqlite" {
        let from = "backend = \"markdown\"\npath = \"memories\"\n";
        let cfg = fx.read("seogo.toml");
        assert!(cfg.contains(from));
        fx.write("seogo.toml", &cfg.replacen(from, "backend = \"sqlite\"\npath = \"memdb/memory.db\"\n", 1));
    }
    fx
}

/// A server's workspace on `fx`, with a file watcher.
fn served(fx: &Fx) -> (Arc<Workspace>, Arc<seogo::watch::Watch>) {
    let mut ws = Workspace::open(fx.root(), None).unwrap();
    ws.hold_memory = true;
    let ws = Arc::new(ws);
    let s = Settings { quiet: Duration::from_millis(100), max_delay: Duration::from_secs(20), full_check: Duration::from_secs(3600), watch: true };
    assert!(ws.set_scheduler(Scheduler::new(s)));
    let w = seogo::watch::start(&ws, None);
    assert!(w.active(), "{}", w.status());
    (ws, w)
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Edit a file by hand and stop the reload that follows, before it reads the
/// files or (`end`) after it read them.
/// Called before the server's own writes: the reload after one of them may be
/// past that point already and take the edit in.
fn pause_reload(fx: &Fx, w: &seogo::watch::Watch, end: bool) {
    if end {
        w.set_test_delay_end(PAUSED)
    } else {
        w.set_test_delay(PAUSED)
    }
    fx.write("rooms/02-ops.md", &(fx.read("rooms/02-ops.md") + "\nedited by hand\n"));
    // a waiting caller makes the reload start at once; a report about another
    // file that came first is done with sooner, without the edit
    wait_for("the reload is paused", || w.pending() > 0 && !w.catch_up(Duration::from_millis(500)));
}

fn finish_reload(w: &seogo::watch::Watch) {
    w.set_test_delay(0);
    w.set_test_delay_end(0);
    std::thread::sleep(Duration::from_millis(700));
    wait_for("the reload ends", || w.catch_up(SECOND));
}

/// Everything a reader can see of a snapshot.
fn view(ws: &Workspace) -> Vec<String> {
    let s = ws.snapshot().unwrap();
    let mut v: Vec<String> = s
        .graph
        .nodes
        .iter()
        .map(|n| {
            let docs: Vec<Value> = n.docs.iter().map(|d| json!([d.name, d.path, &*d.text()])).collect();
            let related = tools::related(ws, &n.id, Some(&n.ty), None, 1).map(|r| r.to_string()).unwrap_or_default();
            json!([n.ty, n.id, n.label, n.fields, docs, related]).to_string()
        })
        .collect();
    v.extend(s.graph.load_errors.iter().cloned());
    v
}

/// The snapshot in memory is what a new process reads from the files.
fn same_as_disk(fx: &Fx, ws: &Workspace) {
    if let Ok(Some(m)) = ws.memory() {
        m.backend.flush().unwrap();
    }
    let disk = Workspace::open(fx.root(), None).unwrap();
    let (a, b) = (view(ws), view(&disk));
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x, y);
    }
    assert_eq!(a.len(), b.len());
}

/// Another program has the file open when a reload that started before a write
/// ends: the file is not gone, and neither is the write.
#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_read_is_not_gone() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let fx = fixture("markdown");
    let (ws, w) = served(&fx);
    ws.snapshot().unwrap();
    pause_reload(&fx, &w, true);
    let who = common::hr();
    let o = seogo::write::Opts { caller: &who, tool: "node_update", dry_run: false, confirm: None, date: None };
    seogo::write::node_update(&ws, "0001", None, Default::default(), json!({"NOTES.md": "just now\n"}).as_object().unwrap().clone(), &o).unwrap();
    let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(fx.root().join("people/0001-ada/NOTES.md")).unwrap();
    w.set_test_delay_end(0);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        // a reload that cannot read it says so; none may show the workspace without it
        if let Ok(s) = ws.snapshot() {
            let ada = &s.graph.nodes[s.graph.node("person", "0001").unwrap()];
            let notes = ada.docs.iter().find(|d| d.name == "NOTES.md").map(|d| d.text().to_string());
            assert_eq!(notes.as_deref(), Some("just now\n"), "after {:?}", t.elapsed());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(open);
    // the next change brings a reload that can read it
    fx.write("rooms/02-ops.md", &(fx.read("rooms/02-ops.md") + "\nand again\n"));
    finish_reload(&w);
    same_as_disk(&fx, &ws);
}

/// A write that waits for nothing. The time the disk takes to flush files does
/// not count: on a busy one a single flush can take seconds.
fn quick<T>(what: &str, f: impl FnOnce() -> Result<T, String>) -> T {
    let t = Instant::now();
    seogo::calllog::begin();
    let r = f();
    let (ms, steps) = (t.elapsed().as_secs_f64() * 1000.0, seogo::calllog::finish());
    let r = r.unwrap_or_else(|e| panic!("{what}: {e}"));
    let disk: f64 = ["disk.sync", "memory.pending_file"].iter().filter_map(|s| steps[s]["ms"].as_f64()).sum();
    assert!(ms - disk < 3000.0, "{what} took {ms:.0} ms, {disk:.0} ms of it flushing files: {steps}");
    r
}

/// Every kind of write, each looked up right after its answer.
fn write_everything(fx: &Fx, ws: &Workspace) {
    let c = common::hr();
    let o = WriteOpts { caller: &c, dry_run: false, confirm: None };
    let count = |v: Value| v["count"].as_u64().unwrap();
    let list = || tools::memory_list(ws, Some("0001"), &Default::default()).unwrap();

    let before = count(list());
    let v = quick("memory_add", || tools::memory_add(ws, memory("0001", "Plays the zither.")));
    let id = v["item"]["id"].as_str().unwrap().to_string();
    assert_eq!(count(list()), before + 1);
    assert!(tools::memory_search(ws, "zither", None, false).unwrap().to_string().contains(&id));
    assert!(tools::bundle(ws, "room", "Dev", &[], &[]).unwrap().contains("zither"));
    let v = quick("memory_update", || tools::memory_update(ws, &id, "Plays the theremin.", false, None));
    let id = v["item"]["id"].as_str().unwrap().to_string();
    let b = tools::bundle(ws, "room", "Dev", &[], &[]).unwrap();
    assert!(b.contains("theremin") && !b.contains("zither"), "{b}");
    quick("memory_forget", || tools::memory_forget(ws, &id, "wrong", false, None));
    assert!(!tools::bundle(ws, "room", "Dev", &[], &[]).unwrap().contains("theremin"));

    let v = quick("wiki_page_create", || wiki::page_create(ws, "Delta Quokka", "First quokka text.", None, &o));
    let path = v["path"].as_str().unwrap().to_string();
    assert!(wiki::page_get(ws, &path).unwrap().to_string().contains("First quokka"));
    assert!(tools::search(ws, "quokka", None, None, 10).unwrap().to_string().contains(&path));
    quick("wiki_page_update", || wiki::page_update(ws, &path, "# Delta Quokka\n\nSecond wombat text.\n", &o));
    assert!(wiki::page_get(ws, &path).unwrap().to_string().contains("wombat"));
    quick("wiki_page_move", || wiki::page_move(ws, &path, &wiki::PageMove { slug: Some("delta-two"), ..Default::default() }, &o));
    assert!(wiki::page_get(ws, "delta-two").unwrap().to_string().contains("wombat"));
    quick("wiki_page_archive", || wiki::page_archive(ws, "gamma", "old", &o));
    assert!(!fx.read("wiki/index.md").contains("gamma"));

    let v = quick("node_create", || write::node_create(ws, "person", person("eve", "\u{1f989}"), Map::new(), &opts(&c, "node_create")));
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(tools::get(ws, &id, Some("person"), &[], &[]).unwrap()["fields"]["name"], "eve");
    let docs = obj(json!({"NOTES.md": "# Notes\n\nCollects stamps.\n"}));
    quick("node_update", || write::node_update(ws, "0002", None, obj(json!({"note": "hello"})), docs, &opts(&c, "node_update")));
    assert!(tools::bundle(ws, "room", "Dev", &[], &[]).unwrap().contains("Collects stamps."));

    fx.write("people/0001-ada/pic.png", "not really a picture");
    let a = write::RegisterArgs { owner: "0001", kind: "avatar", path: Some("people/0001-ada/pic.png"), source: None, description: "a picture" };
    let v = quick("resource_register", || write::resource_register(ws, &a, &opts(&c, "resource_register")));
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(write::resource_get(ws, &id).unwrap()["description"], "a picture");
    quick("resource_update", || write::resource_update(ws, &id, Some("a drawing"), None, &opts(&c, "resource_update")));
    assert_eq!(write::resource_get(ws, &id).unwrap()["description"], "a drawing");
    quick("resource_delete", || write::resource_delete(ws, &id, "gone", false, &opts(&c, "resource_delete")));
}

fn writes_during_a_reload(backend: &str, end: bool) {
    let fx = fixture(backend);
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, end);
    write_everything(&fx, &ws);
    assert!(w.pending() > 0, "the reload was paused all the time");
    // the reload that started before the writes must not take them back
    let own = |ws: &Workspace| (wiki::page_get(ws, "delta-two").is_ok(), tools::get(ws, "eve", None, &[], &[]).is_ok());
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let (ws, stop) = (ws.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                assert_eq!(own(&ws), (true, true), "an answered write disappeared");
            }
        })
    };
    finish_reload(&w);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    reader.join().unwrap();
    let room = |ws: &Workspace| ws.snapshot().unwrap().graph.nodes.iter().any(|n| n.docs.iter().any(|d| d.text().contains("edited by hand")));
    wait_for("the hand edit is loaded", || room(&ws));
    same_as_disk(&fx, &ws);
}

#[test]
fn writes_do_not_wait_for_a_reload_markdown() {
    writes_during_a_reload("markdown", false);
}

#[test]
fn writes_do_not_wait_for_a_reload_that_has_read_the_files_markdown() {
    writes_during_a_reload("markdown", true);
}

#[test]
fn writes_do_not_wait_for_a_reload_sqlite() {
    writes_during_a_reload("sqlite", false);
}

#[test]
fn writes_do_not_wait_for_a_reload_that_has_read_the_files_sqlite() {
    writes_during_a_reload("sqlite", true);
}

/// Without a server every kind of write works too, and leaves the same state.
#[test]
fn writes_without_a_watcher_match_the_files() {
    let fx = fixture("markdown");
    write_everything(&fx, &fx.ws);
    same_as_disk(&fx, &fx.ws);
}

/// The check before the write refuses what the check after it refused, with
/// the same code and the same details, and accepts what that one accepted.
#[test]
fn the_check_before_writing_refuses_what_the_check_after_it_did() {
    type Write = Box<dyn Fn(&Workspace) -> Result<Value, String>>;
    let c = common::hr();
    let update = |id: &'static str, fields: Value, docs: Value| -> Write {
        let c = c.clone();
        Box::new(move |ws| write::node_update(ws, id, None, obj(fields.clone()), obj(docs.clone()), &opts(&c, "node_update")))
    };
    let create = |f: Map<String, Value>| -> Write {
        let c = c.clone();
        Box::new(move |ws| write::node_create(ws, "person", f.clone(), Map::new(), &opts(&c, "node_create")))
    };
    let mut other_team = person("eve", "\u{1f989}");
    other_team.insert("tag".into(), json!("\u{1f989} [Dev\u{b7}Eng] eve"));
    let mut lead = person("eve", "\u{1f989}");
    lead.insert("lead".into(), json!(true));
    let end = {
        let c = c.clone();
        Box::new(move |ws: &Workspace| write::node_delete(ws, "0001", None, "left", false, &opts(&c, "check")))
    };
    let tries: Vec<(&str, Write)> = vec![
        ("second lead", update("0002", json!({"lead": true}), json!({}))),
        ("no lead", update("0001", json!({"lead": false}), json!({}))),
        ("lead leaves", end),
        ("tag of another team", update("0002", json!({"team": "02"}), json!({}))),
        ("emoji taken", update("0002", json!({}), json!({"PROFILE.md": "# x\n\n- Emoji: \u{1f98a}\n"}))),
        ("new person, wrong tag", create(other_team)),
        ("new person, second lead", create(lead)),
        ("new person", create(person("eve", "\u{1f989}"))),
        ("new notes", update("0002", json!({"note": "x"}), json!({"NOTES.md": "# Notes\n\nNew.\n"}))),
    ];
    let mut refused = 0;
    for (what, f) in &tries {
        let run = |after: bool| {
            let fx = common::fixture();
            let before = fx.read("people.jsonl");
            if after {
                fault::set("check_after_write");
            }
            let r = f(&fx.ws).map(|_| ());
            if r.is_err() {
                assert_eq!(fx.read("people.jsonl"), before, "{what}");
            }
            same_as_disk(&fx, &fx.ws);
            r.map_err(|e| {
                let code = serde_json::from_str::<Value>(&seogo::server::error_json(&e)).unwrap()["error"]["code"].to_string();
                (code, e.split_once(": ").map(|(_, d)| d.to_string()).unwrap_or(e))
            })
        };
        let (old, new) = (run(true), run(false));
        assert_eq!(old, new, "{what}");
        refused += usize::from(new.is_err_and(|(code, _)| code == "\"check_failed\""));
    }
    assert!(refused >= 5, "only {refused} were refused by the workspace checks");
}

/// A target changed by hand just before the write: the reload has not seen
/// it, and the write neither overwrites it with old content nor misses it.
#[test]
fn an_outside_change_of_a_target_is_not_overwritten() {
    let fx = fixture("markdown");
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let c = common::hr();
    let o = WriteOpts { caller: &c, dry_run: false, confirm: None };
    // archiving keeps the page's text: the new one
    fx.write("wiki/pages/gamma.md", "# Gamma\n\nRewritten by hand.\n");
    wiki::page_archive(&ws, "gamma", "old", &o).unwrap();
    let text = fx.read("wiki/pages/gamma.md");
    assert!(text.contains("Rewritten by hand.") && text.contains("status: archived"), "{text}");
    // replacing the body keeps the new front matter
    fx.write("wiki/pages/alpha.md", "---\ntitle: Alpha\nowner: hand\n---\n\n# Alpha\n");
    let e = wiki::PageEdit { body_only: true, ..wiki::PageEdit::new("Body by seogo.") };
    wiki::page_update_with(&ws, "alpha", &e, &o).unwrap();
    assert!(fx.read("wiki/pages/alpha.md").contains("owner: hand"));
    // a stale expect_sha is refused
    let sha = wiki::page_get(&ws, "beta").unwrap()["sha256"].as_str().unwrap().to_string();
    fx.write("wiki/pages/beta.md", "# Beta\n\nOther text.\n");
    let e = wiki::page_update_with(&ws, "beta", &wiki::PageEdit { expect_sha: Some(&sha), ..wiki::PageEdit::new("# Beta\n\nMine.\n") }, &o).unwrap_err();
    assert!(e.contains("conflict"), "{e}");
    assert!(fx.read("wiki/pages/beta.md").contains("Other text."));
    // a page removed by hand is not found, and not brought back
    std::fs::remove_file(fx.root().join("wiki/pages/beta.md")).unwrap();
    assert!(within(Gate::new(SECOND), || wiki::page_archive(&ws, "beta", "old", &o)).unwrap_err().contains("no page matches"));
    assert!(!fx.root().join("wiki/pages/beta.md").exists());
    // a person added by hand has the next number, so the new one gets another
    let line = "{\"date\": \"2026-01-04\", \"op\": \"hire\", \"id\": \"0005\", \"folder\": \"0005-hand\", \"team\": \"02\", \"lead\": false, \"tag\": \"\u{1f994} [Ops\u{b7}Eng] hand\", \"name\": \"hand\"}\n";
    fx.write("people/0005-hand/PROFILE.md", "# hand\n\n- Emoji: \u{1f994}\n");
    fx.write("people/0005-hand/NOTES.md", "# Notes\n");
    fx.write("people.jsonl", &(fx.read("people.jsonl") + line));
    let v = within(Gate::new(4 * SECOND), || write::node_create(&ws, "person", person("eve", "\u{1f989}"), Map::new(), &opts(&c, "node_create")));
    // the folder of 0005 is not a target of the write: it is only known after
    // the reload, so the write may be refused, but never as a second 0005
    match v {
        Ok(v) => assert_eq!(v["id"], "0006"),
        Err(e) => assert!(e.contains("0005"), "{e}"),
    }
    assert_eq!(fx.read("people.jsonl").matches("\"id\": \"0005\"").count(), 1);
    finish_reload(&w);
    let v = write::node_create(&ws, "person", person("ivy", "\u{1f98b}"), Map::new(), &opts(&c, "node_create")).unwrap();
    assert!(["0006", "0007"].contains(&v["id"].as_str().unwrap()), "{v}");
    same_as_disk(&fx, &ws);
}

/// The target changes after the write was planned and before it is written.
#[test]
fn a_change_right_before_the_write_is_a_conflict() {
    let fx = fixture("markdown");
    let c = common::hr();
    let o = WriteOpts { caller: &c, dry_run: false, confirm: None };
    // at "accept" the files were compared; what the lock cannot stop is an
    // editor, and the last comparison is made right before the write
    let page = fx.root().join("wiki/pages/gamma.md");
    let p = page.clone();
    fault::on("accept", move || std::fs::write(p, "# Gamma\n\nJust saved.\n").unwrap());
    let e = wiki::page_archive(&fx.ws, "gamma", "old", &o).unwrap_err();
    assert!(e.contains("conflict"), "{e}");
    assert_eq!(std::fs::read_to_string(page).unwrap(), "# Gamma\n\nJust saved.\n");
    same_as_disk(&fx, &fx.ws);
}

// ------------------------------------------------------- through the server

/// An MCP client connected to a server in this process.
struct Client {
    rt: tokio::runtime::Runtime,
    tx: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    rx: tokio::io::Lines<tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    token: String,
    next: u64,
}

impl Client {
    fn new(ws: &Arc<Workspace>, limit: Duration) -> Client {
        use rmcp::ServiceExt;
        use tokio::io::AsyncBufReadExt;
        let token = seogo::perms::issue_room_token(&ws.config().unwrap(), "HR").unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (client, server) = tokio::io::duplex(1 << 20);
        let seogo = Seogo::new(ws.clone()).with_accept_limit(limit);
        rt.spawn(async move {
            if let Ok(s) = seogo.serve(tokio::io::split(server)).await {
                let _ = s.waiting().await;
            }
        });
        let (r, tx) = tokio::io::split(client);
        let rx = tokio::io::BufReader::new(r).lines();
        let mut c = Client { rt, tx, rx, token, next: 1 };
        c.send(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}));
        c.answer().1.unwrap_or_default();
        c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        c
    }

    fn send(&mut self, v: Value) {
        use tokio::io::AsyncWriteExt;
        self.rt.block_on(self.tx.write_all(format!("{v}\n").as_bytes())).unwrap();
    }

    fn start(&mut self, tool: &str, mut args: Value) -> u64 {
        for (k, v) in [("room", "HR"), ("room_token", self.token.clone().as_str()), ("actor", "t")] {
            args[k] = json!(v);
        }
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": self.next, "method": "tools/call", "params": {"name": tool, "arguments": args}}));
        self.next
    }

    /// The next answer: (request id, result).
    fn answer(&mut self) -> (u64, Result<Value, Value>) {
        loop {
            let l = self
                .rt
                .block_on(async { tokio::time::timeout(Duration::from_secs(30), self.rx.next_line()).await })
                .expect("no answer in 30 s")
                .unwrap()
                .unwrap();
            let v: Value = serde_json::from_str(&l).unwrap();
            let Some(id) = v["id"].as_u64() else { continue };
            let text = v["result"]["content"][0]["text"].as_str().unwrap_or("null");
            let body: Value = serde_json::from_str(text).unwrap_or(json!(text));
            return (id, if v["result"]["isError"] == true || v.get("error").is_some() { Err(body["error"].clone()) } else { Ok(body) });
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Result<Value, Value> {
        let id = self.start(tool, args);
        let (got, r) = self.answer();
        assert_eq!(got, id);
        r
    }
}

/// The writes of `not_accepted` tests: (tool, arguments, a text only they write).
fn blocked_writes() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("wiki_page_create", json!({"title": "Late page", "text": "late-wiki"}), "late-wiki"),
        ("node_update", json!({"id": "0002", "docs": {"NOTES.md": "late-notes"}}), "late-notes"),
        ("memory_add", json!({"id": "0001", "text": "late-memory"}), "late-memory"),
    ]
}

fn on_disk(dir: &std::path::Path, text: &str) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let p = e.path();
        if p.is_dir() { on_disk(&p, text) } else { std::fs::read(&p).is_ok_and(|b| String::from_utf8_lossy(&b).contains(text)) }
    })
}

/// A write that cannot start in time is refused, and stays unwritten when
/// what held it up goes away.
#[test]
fn a_refused_write_is_never_written_later() {
    let fx = fixture("markdown");
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let mut c = Client::new(&ws, Duration::from_millis(400));
    let lock = seogo::txn::write_lock(fx.root()).unwrap();
    std::fs::create_dir_all(fx.root().join("memories/.locks")).unwrap();
    let owner = seogo::txn::lock_file(&fx.root().join("memories/.locks/0001.lock"), SECOND).unwrap();
    for (tool, args, _) in blocked_writes() {
        let t = Instant::now();
        let e = c.call(tool, args).unwrap_err();
        assert!(t.elapsed() < 3 * SECOND, "{tool} took {:?}", t.elapsed());
        assert_eq!(e["code"], "not_accepted", "{tool}: {e}");
        assert!(e["message"].as_str().unwrap().contains("will not be written later"), "{e}");
    }
    drop((lock, owner));
    finish_reload(&w);
    std::thread::sleep(Duration::from_millis(500));
    // the short limit was for the refusals: a busy PC may need longer for a write
    let mut c = Client::new(&ws, 5 * SECOND);
    for (tool, args, text) in blocked_writes() {
        assert!(!on_disk(fx.root(), text), "{tool} was written after not_accepted");
        // the same request works now, once
        c.call(tool, args).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(on_disk(fx.root(), text), "{tool}");
    }
    same_as_disk(&fx, &ws);
}

/// The answer comes at the limit even when the write hangs somewhere, right
/// up to the last step before the files change.
#[test]
fn the_limit_holds_until_the_last_step_before_writing() {
    for backend in ["markdown", "sqlite"] {
        let fx = fixture(backend);
        let (ws, _w) = served(&fx);
        let c = common::hr();
        let before = view(&ws);
        let slow = || fault::on("accept", || std::thread::sleep(Duration::from_millis(1200)));
        let gate = || Gate::new(SECOND);
        slow();
        let e = within(gate(), || tools::memory_add(&ws, memory("0001", "late-memory"))).unwrap_err();
        assert!(e.starts_with("not_accepted: "), "{e}");
        slow();
        let o = WriteOpts { caller: &c, dry_run: false, confirm: None };
        let e = within(gate(), || wiki::page_create(&ws, "Late page", "late-wiki", None, &o)).unwrap_err();
        assert!(e.starts_with("not_accepted: "), "{e}");
        // a request the server refused stays refused, whatever time is left
        let g = Gate::new(Duration::from_secs(60));
        let refuse = g.clone();
        fault::on("accept", move || assert!(refuse.refuse()));
        let e = within(g, || write::node_create(&ws, "person", person("eve", "\u{1f989}"), Map::new(), &opts(&c, "node_create"))).unwrap_err();
        assert!(e.starts_with("not_accepted: "), "{e}");
        assert_eq!(view(&ws), before);
        same_as_disk(&fx, &ws);
        // once accepted, it cannot be refused any more
        let g = Gate::new(SECOND);
        within(g.clone(), || tools::memory_add(&ws, memory("0001", "in time"))).unwrap();
        assert!(!g.refuse());
    }
}

/// Several rooms write at the same time while a reload is paused: nothing is
/// lost, and every write is in the logs, the index and the snapshot. On a slow
/// disk some wait too long for their turn and are told that nothing was
/// written; they are sent again, and would be there twice if that was wrong.
#[test]
fn concurrent_writes_all_arrive() {
    let fx = fixture("markdown");
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let mut clients: Vec<Client> = (0..4).map(|_| Client::new(&ws, Duration::from_secs(20))).collect();
    let emoji = ["\u{1f989}", "\u{1f98b}", "\u{1f994}", "\u{1f422}"];
    let mut sent: Vec<HashMap<u64, (&str, Value)>> = vec![HashMap::new(); 4];
    for (i, c) in clients.iter_mut().enumerate() {
        let f = person(&format!("eve{}", ["a", "b", "c", "d"][i]), emoji[i]);
        let page = ["alpha", "beta", "gamma", "alpha"][i];
        for (tool, args) in [
            ("wiki_page_create", json!({"title": format!("Page {i}"), "text": format!("text {i}")})),
            ("memory_add", json!({"id": "0001", "text": format!("fact number {i}")})),
            ("node_create", json!({"type": "person", "fields": f})),
            ("wiki_page_update", json!({"id": page, "text": format!("# T\n\nedit {i}\n")})),
        ] {
            sent[i].insert(c.start(tool, args.clone()), (tool, args));
        }
    }
    let mut ids = Vec::new();
    let mut again = 0;
    for (c, sent) in clients.iter_mut().zip(&mut sent) {
        while !sent.is_empty() {
            let (id, r) = c.answer();
            let (tool, args) = sent.remove(&id).unwrap();
            match r {
                Ok(v) => ids.extend(v["id"].as_str().map(String::from)),
                Err(e) if e["code"] == "not_accepted" && again < 48 => {
                    again += 1;
                    sent.insert(c.start(tool, args.clone()), (tool, args));
                }
                // two edits of the same page: the later one may be told
                Err(e) => assert!(tool == "wiki_page_update" && e["code"] == "conflict", "{tool}: {e}"),
            }
        }
    }
    ids.retain(|i| i.len() == 4);
    ids.sort();
    assert_eq!(ids, ["0005", "0006", "0007", "0008"]);
    let (index, log) = (fx.read("wiki/index.md"), fx.read("wiki/log.md"));
    for i in 0..4 {
        assert!(index.contains(&format!("page-{i}.md")) && log.contains(&format!("page-{i}.md")), "page {i}: {index}\n{log}");
        assert!(wiki::page_get(&ws, &format!("page-{i}")).is_ok());
    }
    assert_eq!(index.matches("(pages/page-").count(), 4, "{index}");
    assert_eq!(tools::memory_search(&ws, "fact number", Some("0001"), false).unwrap()["count"], 4);
    finish_reload(&w);
    same_as_disk(&fx, &ws);
}

/// `seogo commit` right after a write, while a reload is paused, has it.
#[test]
fn a_commit_right_after_a_write_has_it() {
    let fx = fixture("markdown");
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).current_dir(fx.root()).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    fx.write(".gitignore", ".seogo/\n");
    git(&["init", "-q", "-b", "work"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let mut c = Client::new(&ws, Duration::from_secs(20));
    let m = c.call("memory_add", json!({"id": "0002", "text": "Prefers mornings."})).unwrap();
    c.call("wiki_page_create", json!({"title": "Epsilon", "text": "x"})).unwrap();
    let r = write::commit(&fx.ws, false).unwrap();
    let files = git(&["show", "--name-only", "--format=", "HEAD"]);
    for f in [format!("memories/0002/{}.md", m["item"]["id"].as_str().unwrap()), "wiki/pages/epsilon.md".into(), "wiki/index.md".into()] {
        assert!(files.lines().any(|l| l == f), "{f} is not in {files} ({r})");
    }
    finish_reload(&w);
}

// ------------------------------------------- sqlite memory and its git copy

/// A sqlite workspace whose memory was committed, and the export folder of it.
fn exported() -> (Fx, std::path::PathBuf) {
    let mut fx = fixture("sqlite");
    fx.ws = Workspace::open(fx.root(), None).unwrap();
    tools::memory_add(&fx.ws, memory("0001", "Known fact.")).unwrap();
    fx.ws.memory().unwrap().unwrap().backend.export(false).unwrap().unwrap();
    let dir = fx.root().join("memdb/memory-export");
    assert!(on_disk(&dir, "Known fact."));
    (fx, dir)
}

/// An entry file arrives, as with `git pull`: like the one with `old`.
fn pulled_like(dir: &std::path::Path, old: &str, id: &str, text: &str) {
    let has = |p: &std::path::PathBuf| std::fs::read_to_string(p).is_ok_and(|t| t.contains(old));
    let file = std::fs::read_dir(dir.join("0001")).unwrap().flatten().map(|e| e.path()).find(has).unwrap();
    let known = file.file_stem().unwrap().to_string_lossy().to_string();
    let new = std::fs::read_to_string(&file).unwrap().replace(&known, id).replace(old, text);
    std::fs::write(dir.join("0001").join(format!("{id}.md")), new).unwrap();
}

fn pulled(dir: &std::path::Path, id: &str, text: &str) {
    pulled_like(dir, "Known fact.", id, text);
}

fn knows(ws: &Workspace, text: &str) -> bool {
    tools::memory_list(ws, Some("0001"), &Default::default()).unwrap().to_string().contains(text)
}

/// Taking pulled entry files into the store is not the write of the request
/// that happens to look at them: it neither accepts that request nor is cut
/// short with it.
#[test]
fn pulled_entries_do_not_accept_the_write_that_finds_them() {
    // when a loaded store looks at the folder again, and when it is opened
    for reopen in [false, true] {
        let (mut fx, dir) = exported();
        if reopen {
            fx.ws = Workspace::open(fx.root(), None).unwrap();
        } else {
            fx.ws.snapshot().unwrap();
        }
        pulled(&dir, "01MAE5FKCA5ND91MGZS7MMKDVF", "Pulled fact.");
        let g = Gate::new(20 * SECOND);
        within(g.clone(), || tools::memory_add(&fx.ws, NewMemory { dry_run: true, ..memory("0001", "New fact.") })).unwrap();
        assert!(knows(&fx.ws, "Pulled fact."), "reopen {reopen}");
        assert!(g.refuse(), "the import accepted the request (reopen {reopen})");
    }
}

#[test]
fn a_request_out_of_time_does_not_lose_pulled_entries() {
    let (fx, dir) = exported();
    fx.ws.snapshot().unwrap();
    pulled(&dir, "01MAE5FKCA5ND91MGZS7MMKDVF", "Pulled fact.");
    let g = Gate::new(Duration::from_millis(1));
    std::thread::sleep(Duration::from_millis(20));
    let e = within(g, || tools::memory_add(&fx.ws, memory("0001", "Late fact."))).unwrap_err();
    assert!(e.starts_with("not_accepted: "), "{e}");
    fx.ws.snapshot().unwrap();
    assert!(knows(&fx.ws, "Pulled fact.") && !knows(&fx.ws, "Late fact."));
    assert!(fx.ws.memory().unwrap().unwrap().backend.problems().is_empty());
}

/// A queued entry is not a request that ends with `not_accepted`: it waits
/// for the lock as before and stays in the queue when it cannot be written.
#[test]
fn the_queue_waits_longer_than_a_request() {
    let fx = fixture("markdown");
    let locks = fx.root().join("memories/.locks");
    std::fs::create_dir_all(&locks).unwrap();
    let held = seogo::txn::lock_file(&locks.join("0001.lock"), SECOND).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5_600));
        drop(held);
    });
    tools::memory_add(&fx.ws, memory("0001", "Queued fact.")).unwrap();
    release.join().unwrap();
    assert!(knows(&fx.ws, "Queued fact."));
}

/// A commit by another process while the server's reload is paused has the
/// memory the server answered but holds only in memory, and the export folder
/// it writes does not upset the server.
#[test]
fn a_commit_exports_what_a_server_accepted_during_a_reload() {
    let fx = fixture("sqlite");
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let mut c = Client::new(&ws, Duration::from_secs(20));
    c.call("memory_add", json!({"id": "0001", "text": "Served fact."})).unwrap();
    let other = Workspace::open(fx.root(), None).unwrap();
    other.save_waiting_writes().unwrap();
    other.memory().unwrap().unwrap().backend.export(false).unwrap().unwrap();
    let dir = fx.root().join("memdb/memory-export");
    assert!(on_disk(&dir, "Served fact."));
    pulled_like(&dir, "Served fact.", "01MAE5FKCA5ND91MGZS7MMKDVF", "Pulled fact.");
    // a write while that waits, then everything is there
    c.call("wiki_page_create", json!({"title": "Zeta", "text": "x"})).unwrap();
    finish_reload(&w);
    wait_for("the pulled entry is loaded", || tools::bundle(&ws, "room", "Dev", &[], &[]).unwrap().contains("Pulled fact."));
    assert!(tools::bundle(&ws, "room", "Dev", &[], &[]).unwrap().contains("Served fact."));
    assert!(wiki::page_get(&ws, "zeta").is_ok());
    same_as_disk(&fx, &ws);
}

/// Another process makes a page right before this one takes the lock: the index
/// this one writes has both, and so has what it reads afterwards.
#[test]
fn a_page_of_another_process_stays_in_the_index() {
    let fx = common::fixture();
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    fn page(ws: &Workspace, title: &str) {
        wiki::page_create(ws, title, "x\n", None, &WriteOpts { caller: &common::hr(), dry_run: false, confirm: None }).unwrap();
    }
    let root = fx.root().to_path_buf();
    fault::on("planned", move || {
        let other = move || {
            let other = Workspace::open(&root, None).unwrap();
            page(&other, "theirs");
            page(&other, "more");
        };
        std::thread::spawn(other).join().unwrap();
    });
    page(&ws, "mine");
    page(&ws, "later");
    let (index, log) = (fx.read("wiki/index.md"), fx.read("wiki/log.md"));
    for t in ["theirs", "more", "mine", "later"] {
        assert_eq!((index.matches(&format!("[{t}]")).count(), log.matches(&format!("[{t}]")).count()), (1, 1), "{t}:\n{index}\n{log}");
    }
    finish_reload(&w);
    same_as_disk(&fx, &ws);
}

fn new_page(ws: &Workspace, title: &str) -> Result<Value, String> {
    wiki::page_create(ws, title, "x\n", None, &WriteOpts { caller: &common::hr(), dry_run: false, confirm: None })
}

const AUDIT: &str = ".seogo/local/audit.jsonl";

/// `ws` knows the audit log up to its end; then another process makes the page
/// "theirs" and `ws` makes "mine". Both are in the index.
fn both_in_the_index(fx: &Fx, ws: &Workspace, meanwhile: impl FnOnce()) {
    meanwhile();
    new_page(&Workspace::open(fx.root(), None).unwrap(), "theirs").unwrap();
    new_page(ws, "mine").unwrap();
    let index = fx.read("wiki/index.md");
    for t in ["first", "theirs", "mine"] {
        assert_eq!(index.matches(&format!("[{t}]")).count(), 1, "{t}:\n{index}");
    }
}

/// The last line of the log was cut (a full disk, a power failure): the
/// next entry is still read, by other processes and by `seogo commit`.
#[test]
fn an_entry_after_a_cut_line_is_not_lost() {
    // cut inside a letter of two bytes, and NUL bytes as some file systems leave them
    for cut in [&b"{\"id\":\"x\",\"actor\":\"\xc3"[..], &[0; 64]] {
        let fx = common::fixture();
        new_page(&fx.ws, "first").unwrap();
        let (ws, w) = served(&fx);
        pause_reload(&fx, &w, false);
        both_in_the_index(&fx, &ws, || {
            use std::io::Write as _;
            std::fs::OpenOptions::new().append(true).open(fx.root().join(AUDIT)).unwrap().write_all(cut).unwrap();
        });
        finish_reload(&w);
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(fx.root()).output().unwrap().status.success());
        git(&["init", "-q"]);
        let files = seogo::write::commit(&ws, true).unwrap()["files"].to_string();
        assert!(["first", "theirs", "mine"].iter().all(|t| files.contains(&format!("wiki/pages/{t}.md"))), "{files}");
    }
}

/// Another log in place of the one this process knows is read from its start,
/// however long it is.
#[test]
fn a_replaced_log_is_noticed_at_any_length() {
    for longer in [false, true] {
        let fx = common::fixture();
        new_page(&fx.ws, "first").unwrap();
        new_page(&fx.ws, "second").unwrap();
        let (ws, w) = served(&fx);
        pause_reload(&fx, &w, false);
        let log = fx.root().join(AUDIT);
        let known = std::fs::metadata(&log).unwrap().len() as usize;
        std::fs::remove_file(&log).unwrap();
        new_page(&Workspace::open(fx.root(), None).unwrap(), "theirs").unwrap();
        let mut now = fx.read(AUDIT);
        // the new log ends right where the old one did, or after it
        now += &" ".repeat(known.saturating_sub(now.len() + 1) + if longer { 500 } else { 0 });
        now += "\n";
        assert!(now.len() == known || longer, "the entry is too long for this test: {} {known}", now.len());
        fx.write(AUDIT, &now);
        new_page(&ws, "mine").unwrap();
        let index = fx.read("wiki/index.md");
        assert!(["first", "theirs", "mine"].iter().all(|t| index.contains(&format!("[{t}]"))), "longer: {longer}\n{index}");
        finish_reload(&w);
    }
}

/// A log that grew by more than one request can read: the request is not
/// accepted, and the next ones go on where it stopped.
#[test]
fn a_log_that_grew_by_very_much_is_read_in_steps() {
    let fx = common::fixture();
    new_page(&fx.ws, "first").unwrap();
    let (ws, w) = served(&fx);
    pause_reload(&fx, &w, false);
    let other = Workspace::open(fx.root(), None).unwrap();
    let theirs: Vec<String> = (0..8).map(|i| format!("theirs{i}")).collect();
    theirs.iter().for_each(|t| drop(new_page(&other, t).unwrap()));
    let (mut refused, mut why) = (0, String::new());
    loop {
        // every line takes a fifth of the limit
        (0..8).for_each(|_| fault::on("audit_line", || std::thread::sleep(Duration::from_millis(600))));
        match within(Gate::new(Duration::from_secs(3)), || new_page(&ws, "mine")) {
            Ok(_) => break,
            Err(e) => {
                assert!(e.starts_with(seogo::accept::NOT_ACCEPTED), "{e}");
                why = e;
            }
        }
        assert!(!fx.root().join("wiki/pages/mine.md").exists());
        refused += 1;
        assert!(refused < 5, "never accepted");
    }
    assert!(refused > 0 && why.contains("goes on from here"), "{refused} {why}");
    let index = fx.read("wiki/index.md");
    assert!(theirs.iter().chain([&"first".into(), &"mine".into()]).all(|t| index.contains(&format!("[{t}]"))), "{index}");
    finish_reload(&w);
}

/// A server read the workspace while a rebase of `seogo sync` had some files
/// away. Its next page write looks at them again.
#[test]
fn pages_a_rebase_took_away_for_a_moment_stay_in_the_index() {
    let fx = common::fixture();
    let dir = fx.dir.path().to_path_buf();
    let git = |at: &std::path::Path, args: &[&str]| {
        let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).current_dir(at).output().unwrap();
        assert!(o.status.success(), "{args:?} {}", String::from_utf8_lossy(&o.stderr));
    };
    let a = fx.root().to_path_buf();
    git(&dir, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    git(&a, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("core.autocrlf", "false")] {
        git(&a, &["config", k, v]);
    }
    fx.write(".gitignore", "/.seogo/local/\n");
    git(&a, &["add", "-A"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    git(&a, &["remote", "add", "origin", "../remote.git"]);
    git(&a, &["push", "-q", "-u", "origin", "main"]);
    // the other PC pushes, this one has a page that is not pushed yet
    git(&dir, &["clone", "-q", "-c", "core.autocrlf=false", "remote.git", "b"]);
    std::fs::write(dir.join("b/from-b.md"), "from B\n").unwrap();
    git(&dir.join("b"), &["add", "from-b.md"]);
    git(&dir.join("b"), &["commit", "-q", "-m", "B"]);
    git(&dir.join("b"), &["push", "-q"]);
    let cli = Workspace::open(&a, None).unwrap();
    new_page(&cli, "first").unwrap();
    seogo::write::commit(&cli, false).unwrap();
    // what the server sees in the middle of the rebase
    let page = a.join("wiki/pages/first.md");
    let text = std::fs::read(&page).unwrap();
    std::fs::remove_file(&page).unwrap();
    let (ws, w) = served(&fx);
    ws.snapshot().unwrap();
    w.set_test_delay(PAUSED);
    std::fs::write(&page, text).unwrap();
    let r = seogo::sync::sync(&cli, false).unwrap();
    assert_eq!((&r["ok"], &r["incoming"]), (&json!(true), &json!(1)), "{r}");
    new_page(&ws, "mine").unwrap();
    let index = fx.read("wiki/index.md");
    assert!(index.contains("[first]") && index.contains("[mine]"), "{index}");
    // the note about it is no write of seogo
    let c = seogo::write::commit(&cli, false).unwrap();
    assert!(!c["message"].as_str().unwrap().contains(" sync ") && !c["files"].to_string().contains("from-b"), "{c}");
    finish_reload(&w);
}
