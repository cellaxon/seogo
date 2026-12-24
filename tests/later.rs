//! Memory writes that a server answers first and saves later.

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use seogo::memory::markdown::MarkdownStore;
use seogo::memory::{Backend as _, MemoryItem};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The fixture on a PC whose server answers early.
fn early() -> common::Fx {
    let fx = common::fixture();
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let local = fx.dir.path().join("config").join("workspaces").join(name);
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, "[accept]\nmode = \"async\"\n").unwrap();
    fx
}

fn ok(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn add(fx: &common::Fx, text: &str) -> Value {
    ok(fx, "memory_add", hr(fx, json!({"id": "0001", "text": text, "date": "2026-01-05"})))
}

fn file(fx: &common::Fx, id: &Value) -> PathBuf {
    fx.root().join("memories/0001").join(format!("{}.md", id.as_str().unwrap()))
}

/// The entries whose text starts with "T", as a store says them.
fn texts(v: &Value) -> Vec<(String, String)> {
    let item = |m: &Value| (m["text"].as_str().unwrap().to_string(), m["status"].as_str().unwrap().to_string());
    let mut t: Vec<_> = v["items"].as_array().unwrap().iter().map(item).filter(|(t, _)| t.starts_with('T')).collect();
    t.sort();
    t
}

fn listed(fx: &common::Fx) -> Vec<(String, String)> {
    texts(&ok(fx, "memory_list", json!({"id": "0001", "status": "all"})))
}

/// What the files say, read without seogo's help.
fn on_disk(fx: &common::Fx) -> Vec<MemoryItem> {
    let mut v = MarkdownStore::open(&fx.root().join("memories"), "Active", "Archived").unwrap().all().unwrap();
    v.retain(|m| m.text.starts_with('T'));
    v
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn everybody_sees_an_answered_entry_before_it_is_in_a_file() {
    let fx = early();
    let (_s, _) = serve(&fx);
    let a = add(&fx, "Tea at four.");
    assert_eq!((&a["status"], &a["saved"], a["op"].is_string(), a["request_id"].is_string()), (&json!("accepted"), &json!(false), true, true), "{a}");
    let b = add(&fx, "Tidy desk.");
    let c = add(&fx, "Tall ladder.");
    assert_eq!(on_disk(&fx).len(), 0);
    // the same fact is found, though no file has it
    assert_eq!(add(&fx, "Tea  at four.")["duplicate"], true);
    let u = ok(&fx, "memory_update", hr(&fx, json!({"id": a["item"]["id"], "text": "Tea at five."})));
    assert_eq!((&u["status"], &u["archived"]["id"]), (&json!("accepted"), &a["item"]["id"]));
    ok(&fx, "memory_forget", hr(&fx, json!({"id": c["item"]["id"], "reason": "sold"})));
    let want = pairs(&[("Tall ladder.", "archived"), ("Tea at five.", "active"), ("Tea at four.", "archived"), ("Tidy desk.", "active")]);
    assert_eq!(listed(&fx), want);
    let found = ok(&fx, "memory_search", json!({"text": "five"}));
    assert_eq!(found["items"][0]["id"], u["item"]["id"]);
    // similar entries too, and both answers say what they are
    let near = ok(&fx, "memory_search", json!({"text": "teaat, five!", "limit": 1}));
    assert_eq!((&near["items"][0]["id"], &near["similar"], &near["count"]), (&u["item"]["id"], &json!(true), &json!(1)), "{near}");
    let (_, near, _) = run(&fx, &["memory", "search", "--text", "teaat, five!"], "");
    assert_eq!((&near["items"][0]["id"], &near["similar"], near["note"].is_string()), (&u["item"]["id"], &json!(true), true), "{near}");
    assert!(found.get("similar").is_none() && found.get("note").is_none(), "{found}");
    // a similar fact is not a duplicate
    let (code, v, _) = call(&fx, "memory_add", &hr(&fx, json!({"id": "0001", "text": "Teaat, five!", "date": "2026-01-05", "dry_run": true})), &[]);
    assert!(code == 0 && v.get("duplicate").is_none() && v["would_add"].is_object(), "{v}");
    // a command that reads the files itself
    let (_, v, _) = run(&fx, &["memory", "list", "--owner", "0001", "--all"], "");
    assert_eq!(texts(&v), want);
    // an entry archived meanwhile cannot be changed any more
    let (code, e, _) = call(&fx, "memory_update", &hr(&fx, json!({"id": a["item"]["id"], "text": "No."})), &[]);
    assert!(code == 1 && e["error"]["message"].as_str().unwrap().contains("archived"), "{e}");
    assert_eq!(on_disk(&fx).len(), 0);

    let f = ok(&fx, "workspace_flush", json!({}));
    assert_eq!((&f["ok"], &f["saved"], &f["left"]), (&json!(true), &json!(5), &json!(0)), "{f}");
    let mut now: Vec<_> = on_disk(&fx).into_iter().map(|m| (m.text, m.status)).collect();
    now.sort();
    assert_eq!(now, want);
    assert_eq!(listed(&fx), want);
    assert!(file(&fx, &b["item"]["id"]).is_file());
    assert_eq!((audited(&fx, "memory_add"), audited(&fx, "memory_update"), audited(&fx, "memory_forget")), (3, 1, 1));
}

#[test]
fn both_ways_of_answering_leave_the_same_files() {
    let run = |fx: common::Fx| {
        let (_s, _) = serve(&fx);
        let a = add(&fx, "Tea at four.");
        ok(&fx, "memory_update", hr(&fx, json!({"id": a["item"]["id"], "text": "Tea at five."})));
        let b = add(&fx, "Tidy desk.");
        ok(&fx, "memory_forget", hr(&fx, json!({"id": b["item"]["id"], "reason": "done"})));
        let mut answer: Vec<String> = a.as_object().unwrap().keys().cloned().collect();
        answer.sort();
        let _ = call(&fx, "workspace_flush", &json!({}), &[]);
        // ids and times differ between two runs
        let mut m: Vec<_> = on_disk(&fx).into_iter().map(|m| (m.text, m.status, m.tags, m.owner, m.source.split(':').next().unwrap().to_string())).collect();
        m.sort();
        let t = fx.read(".seogo/local/audit.jsonl");
        let entries: Vec<Value> =
            t.lines().map(|l| serde_json::from_str(l).unwrap()).filter(|v: &Value| v["tool"].as_str().unwrap().starts_with("memory_")).collect();
        let seen: Vec<_> =
            entries.iter().map(|e| (e["tool"].clone(), e["targets"].clone(), e["actor"].clone(), e["files"].as_array().unwrap().len())).collect();
        (m, seen, answer)
    };
    let (now, later) = (run(common::fixture()), run(early()));
    assert_eq!((now.0, now.1), (later.0, later.1));
    // without the setting an answer is what it was
    assert_eq!(now.2, ["item", "request_id", "target"]);
}

#[test]
fn a_killed_server_loses_nothing_and_a_repeated_request_is_not_written_again() {
    let fx = early();
    let (s, _) = serve(&fx);
    let args = hr(&fx, json!({"id": "0001", "text": "Tea at four.", "date": "2026-01-05"}));
    let first = call(&fx, "memory_add", &args, &["--request-id", "tea-request-1"]);
    assert_eq!(first.0, 0, "{}", first.1);
    drop(s);
    assert_eq!(on_disk(&fx).len(), 0);
    let want = pairs(&[("Tea at four.", "active")]);
    // reading saves nothing
    let (_, v, _) = run(&fx, &["memory", "list", "--owner", "0001", "--all"], "");
    assert_eq!((texts(&v), listed(&fx), on_disk(&fx).len()), (want.clone(), want.clone(), 0));
    let again = call(&fx, "memory_add", &args, &["--request-id", "tea-request-1"]);
    assert_eq!((again.0, &again.1["repeated"], &again.1["item"]["id"]), (0, &json!(true), &first.1["item"]["id"]), "{}", again.1);
    assert_eq!(on_disk(&fx).len(), 1);

    // the next write without a server comes after what waits
    let (s, _) = serve(&fx);
    let tea = add(&fx, "Tidy desk.");
    drop(s);
    let (code, u, err) = call(&fx, "memory_update", &hr(&fx, json!({"id": tea["item"]["id"], "text": "Tidy room."})), &[]);
    assert_eq!(code, 0, "{u} {err}");
    assert_eq!(on_disk(&fx).len(), 3);

    // the next server has it too
    let (s, _) = serve(&fx);
    add(&fx, "Tall ladder.");
    drop(s);
    let (_s, _) = serve(&fx);
    assert_eq!(listed(&fx).len(), 4);
    assert_eq!(run(&fx, &["flush"], "").0, 0);
    assert_eq!((on_disk(&fx).len(), listed(&fx).len()), (4, 4));
}

/// What a killed server left is saved before the call begins, with a command's
/// patience and not within the time limit of one call.
#[test]
fn a_command_has_time_to_save_what_a_killed_server_left() {
    let fx = early();
    let (s, _) = serve(&fx);
    let tea = add(&fx, "Tea at four.");
    drop(s);
    let (held, is_held) = std::sync::mpsc::channel();
    std::thread::scope(|t| {
        t.spawn(|| {
            let _lock = seogo::writer::hold(fx.root(), std::time::Duration::from_secs(5)).unwrap();
            held.send(()).unwrap();
            // longer than a call waits for that, shorter than a command does
            std::thread::sleep(std::time::Duration::from_millis(3300));
        });
        is_held.recv().unwrap();
        let (code, u, err) = call(&fx, "memory_update", &hr(&fx, json!({"id": tea["item"]["id"], "text": "Tea at five."})), &[]);
        assert_eq!(code, 0, "{u} {err}");
    });
    assert_eq!(on_disk(&fx).len(), 2);
}

/// Another process has the log of answered writes: what `f` does meanwhile.
fn while_taken<T>(fx: &common::Fx, f: impl FnOnce() -> T) -> T {
    let log = seogo::accept_place::mark(fx.root()).unwrap().unwrap().log;
    let _owner = seogo::txn::lock_file(&log.join("owner.lock"), std::time::Duration::from_secs(5)).unwrap();
    f()
}

/// What `/health` says of answered writes.
fn writes_of(fx: &common::Fx, port: u16) -> Value {
    let path = format!("/health/{}", token(fx));
    let (_, h) = seogo::client::get(port, &path, std::time::Duration::from_secs(1), std::time::Duration::from_secs(10)).unwrap();
    serde_json::from_str::<Value>(&h).unwrap()["writes"].clone()
}

/// `seogo flush --stop` counts also for a server that still waits for the log.
#[test]
fn a_server_that_waits_for_the_log_can_be_told_to_stop() {
    let fx = early();
    let (s, _) = serve(&fx);
    add(&fx, "Tea at four.");
    drop(s);
    let log = seogo::accept_place::mark(fx.root()).unwrap().unwrap().log;
    let owner = seogo::txn::lock_file(&log.join("owner.lock"), std::time::Duration::from_secs(5)).unwrap();
    let (_s, port) = serve(&fx);
    assert_eq!(writes_of(&fx, port)["state"], "starting");
    std::thread::scope(|t| {
        let stop = t.spawn(|| run(&fx, &["flush", "--stop"], ""));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while writes_of(&fx, port)["state"] == "starting" {
            assert!(std::time::Instant::now() < until, "it goes on trying");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // the other one still has them, so this is not over
        assert!(!stop.is_finished());
        drop(owner);
        let (code, v, err) = stop.join().unwrap();
        assert_eq!((code, &v["ok"], on_disk(&fx).len()), (0, &json!(true), 1), "{v} {err}");
    });
    // longer than the pause between two tries
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(seogo::accept_place::mark(fx.root()).unwrap().is_none() && writes_of(&fx, port)["accepting"] != true);
    assert_ne!(add(&fx, "Tidy desk.")["status"], "accepted");
    assert_eq!(on_disk(&fx).len(), 2);
}

/// The log is not whole, so the server cannot take it: being told to stop does not
/// mean that nothing is left.
#[test]
fn stopping_a_server_without_its_log_does_not_hide_what_is_left() {
    let fx = early();
    let (s, _) = serve(&fx);
    add(&fx, "Tea at four.");
    drop(s);
    let meta = seogo::accept_place::mark(fx.root()).unwrap().unwrap().log.join("meta.json");
    let aside = fx.dir.path().join("meta.json");
    std::fs::rename(&meta, &aside).unwrap();
    let (_s, _) = serve(&fx);
    // the second time the server has stopped trying
    for _ in 0..2 {
        let (code, v, err) = run(&fx, &["flush", "--stop"], "");
        assert_eq!((code, on_disk(&fx).len()), (1, 0), "{v} {err}");
    }
    std::fs::rename(&aside, &meta).unwrap();
    let (code, v, err) = run(&fx, &["flush", "--stop"], "");
    assert_eq!((code, &v["ok"], on_disk(&fx).len()), (0, &json!(true), 1), "{v} {err}");
    assert!(seogo::accept_place::mark(fx.root()).unwrap().is_none());
}

/// A server that starts does not listen yet: it has not been told.
#[test]
fn a_server_that_does_not_listen_yet_was_not_told_to_stop() {
    let fx = early();
    // the token file is there from an earlier start
    drop(serve(&fx));
    let _lock = instance_lock(&fx);
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(state_file(&fx, "json"), json!({"port": port}).to_string()).unwrap();
    let (code, v, err) = run(&fx, &["flush", "--stop"], "");
    let said = format!("{v} {err}");
    assert!(code == 1 && said.contains("Stop the server") && said.contains("it is starting or stopping"), "{code} {said}");
}

/// A command saves what a killed server left, longer than a new server waits: that
/// one says so, and answers first as soon as the log is free, without a restart.
#[test]
fn a_server_that_started_while_a_command_saved_answers_first_later() {
    let fx = early();
    let (s, _) = serve(&fx);
    add(&fx, "Tea at four.");
    drop(s);
    let health = |port| writes_of(&fx, port);
    let (_s, port) = while_taken(&fx, || {
        let (s, port) = serve(&fx);
        let h = health(port);
        assert_eq!((&h["state"], &h["accepting"], h["last_error"].is_string()), (&json!("starting"), &json!(false), true), "{h}");
        // it does not say that nothing is left
        let f = ok(&fx, "workspace_flush", json!({}));
        assert_eq!((&f["ok"], &f["elsewhere"]), (&json!(false), &json!(true)), "{f}");
        let mut cfg = (*fx.ws.config().unwrap()).clone();
        cfg.server.port = port;
        let items = seogo::setup::server_items(&cfg);
        assert!(items.iter().any(|i| i["check"] == "answered writes" && i["status"] == "warn"), "{items:?}");
        (s, port)
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while health(port)["accepting"] != true {
        assert!(std::time::Instant::now() < until, "{}", health(port));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(add(&fx, "Tidy desk.")["status"], "accepted");
    assert_eq!(ok(&fx, "workspace_flush", json!({}))["ok"], true);
    assert_eq!((on_disk(&fx).len(), listed(&fx).len(), audited(&fx, "memory_add")), (2, 2, 2));
}

/// What was left cannot be saved now: the error does not say that a request which was
/// answered before will never be written, and with the same number it is written once.
#[test]
fn a_command_that_cannot_look_says_nothing_about_an_earlier_try() {
    let fx = early();
    let (s, _) = serve(&fx);
    let args = hr(&fx, json!({"id": "0001", "text": "Tea at four.", "date": "2026-01-05"}));
    let again = || call(&fx, "memory_add", &args, &["--request-id", "tea-request-1"]);
    assert_eq!(again().0, 0);
    drop(s);
    let (code, v, _) = while_taken(&fx, again);
    let e = &v["error"];
    assert_eq!((code, &e["code"]), (1, &json!("not_accepted")), "{v}");
    let said = format!("{} {}", e["message"], e["hint"]);
    assert!(!said.contains("will not be written later") && !said.contains("nothing will be") && said.contains("same request_id"), "{said}");
    let (code, v, _) = again();
    assert_eq!((code, &v["repeated"], on_disk(&fx).len()), (0, &json!(true), 1), "{v}");
}

/// The same when the 5 seconds of the request are over while the next server still
/// saves what the last one left (here on a slow disk).
#[test]
fn a_server_that_did_not_look_yet_says_nothing_about_an_earlier_try() {
    let fx = early();
    let (s, _) = serve(&fx);
    let args = hr(&fx, json!({"id": "0001", "text": "Tea at four.", "date": "2026-01-05"}));
    let again = || call(&fx, "memory_add", &args, &["--request-id", "tea-request-1"]);
    assert_eq!(again().0, 0);
    drop(s);
    let (s, _) = while_taken(&fx, || running::serve_as(&fx, "state", |c| c.env("SEOGO_TEST_SLOW", "3000").spawn().unwrap()));
    let (code, v, _) = again();
    let e = &v["error"];
    assert_eq!((code, &e["code"]), (1, &json!("not_accepted")), "{v}");
    let said = format!("{} {}", e["message"], e["hint"]);
    // (a server that was itself too slow to get the log says that instead)
    let why = ["could not start within", "does not have the log"].iter().any(|w| said.contains(w));
    assert!(why && !said.contains("will not be written later") && said.contains("same request_id"), "{said}");
    drop(s);
    let (code, v, _) = again();
    assert_eq!((code, &v["repeated"], on_disk(&fx).len()), (0, &json!(true), 1), "{v}");
}

/// To look at what was kept aside nothing has to be saved first.
#[test]
fn kept_writes_are_listed_while_nothing_can_be_saved() {
    let fx = early();
    let (s, _) = serve(&fx);
    ok(&fx, "wiki_page_update", hr(&fx, json!({"id": "Gamma", "text": "# Gamma\n\nOurs.\n"})));
    fx.write("wiki/pages/gamma.md", "# Gamma\n\nTheirs.\n");
    ok(&fx, "workspace_flush", json!({}));
    add(&fx, "Tea at four.");
    drop(s);
    let (code, v, err) = while_taken(&fx, || call(&fx, "write_resolve", &hr(&fx, json!({})), &[]));
    assert_eq!((code, &v["count"]), (0, &json!(1)), "{v} {err}");
    assert_eq!(on_disk(&fx).len(), 0);
}

#[test]
fn an_entry_somebody_changed_meanwhile_stays_as_they_left_it() {
    let fx = early();
    let (_s, _) = serve(&fx);
    let a = add(&fx, "Tea at four.");
    assert_eq!(run(&fx, &["flush"], "").0, 0);
    let path = file(&fx, &a["item"]["id"]);
    ok(&fx, "memory_update", hr(&fx, json!({"id": a["item"]["id"], "text": "Tea at five."})));
    let mine = std::fs::read_to_string(&path).unwrap().replace("Tea at four.", "Tea at noon.");
    std::fs::write(&path, &mine).unwrap();
    let (code, f, _) = run(&fx, &["flush"], "");
    assert_eq!((code, &f["set_aside"], &f["conflicts"]), (0, &json!(1), &json!(1)), "{f}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);
    assert_eq!(listed(&fx), pairs(&[("Tea at noon.", "active")]));
    // the correction is kept, and check names it
    let kept = std::fs::read_dir(fx.root().join(".seogo/local/conflicts")).unwrap().next().unwrap().unwrap().path();
    let all: String = std::fs::read_dir(kept).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    assert!(all.contains("Tea at five."));
    let (_, c, _) = run(&fx, &["check"], "");
    assert!(c["warnings"].to_string().contains(".seogo/local/conflicts"), "{c}");
}

#[test]
fn a_sqlite_store_answers_the_same_way() {
    let fx = early();
    let cfg = fx.read("seogo.toml").replace("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"memory.db\"");
    fx.write("seogo.toml", &cfg);
    let (_s, _) = serve(&fx);
    let a = add(&fx, "Tea at four.");
    assert_eq!((&a["status"], &a["saved"]), (&json!("accepted"), &json!(false)), "{a}");
    assert_eq!(listed(&fx), pairs(&[("Tea at four.", "active")]));
    let (code, f, _) = run(&fx, &["flush"], "");
    assert_eq!((code, &f["ok"]), (0, &json!(true)), "{f}");
    let db = seogo::memory::sqlite::SqliteStore::open(&fx.root().join("memory.db")).unwrap();
    assert!(db.all().unwrap().iter().any(|m| m.text == "Tea at four."));
}

#[test]
fn the_flush_tool_is_there_only_when_something_can_wait() {
    let fx = common::fixture();
    let (_s, _) = serve(&fx);
    // over the tool protocol; the command line asks another way
    let (code, v, err) = call(&fx, "workspace_flush", &json!({}), &["--direct"]);
    assert!(code != 0 && format!("{v}{err}").contains("not available here"), "{code} {v} {err}");
}
