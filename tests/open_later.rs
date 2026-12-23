//! Answered writes whose file another program has open. Only on Windows does an
//! open file stand in the way.
#![cfg(windows)]

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use serde_json::{Value, json};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const GAMMA: &str = "wiki/pages/gamma.md";
const BETA: &str = "wiki/pages/beta.md";
const NOTES: &str = "people/0002-bora/NOTES.md";

/// Open a file as many programs do: others may read and write it, but not
/// delete or replace it.
fn open(path: &Path) -> std::fs::File {
    std::fs::OpenOptions::new().read(true).share_mode(3).open(path).unwrap()
}

/// A server that answers first and saves after `quiet` ms without a call.
fn server(fx: &common::Fx, quiet: u64) -> (Server, u16) {
    serve_as(fx, "state", |c| {
        c.env("SEOGO_ACCEPT_MODE", "async").env("SEOGO_ACCEPT_QUIET_MS", quiet.to_string());
        c.env("SEOGO_ACCEPT_MAX_DELAY_MS", (quiet * 2).to_string()).spawn().unwrap()
    })
}

fn ok(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &hr(fx, args), &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn read(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn waits(fx: &common::Fx, port: u16) -> Value {
    let (_, body) = seogo::client::get(port, &format!("/health/{}", token(fx)), Duration::from_secs(1), Duration::from_secs(10)).unwrap();
    serde_json::from_str::<Value>(&body).unwrap()["writes"].clone()
}

fn soon(what: &str, most: Duration, mut f: impl FnMut() -> bool) -> Duration {
    let begin = Instant::now();
    while !f() {
        assert!(begin.elapsed() < most, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    begin.elapsed()
}

const LONG: Duration = Duration::from_secs(20);

/// A memory entry, a page, a person and a resource, each in its file: the file,
/// and the call that writes `word` into it.
fn four(fx: &common::Fx) -> Vec<(PathBuf, &'static str, Value)> {
    fx.write("inbox/one.txt", "first\n");
    fx.write("inbox/two.txt", "a new word\n");
    let m = ok(fx, "memory_add", json!({"id": "0001", "text": "Tea at four."}));
    let r = ok(fx, "resource_register", json!({"id": "0002", "kind": "file", "source": "inbox/one.txt", "text": "a plan"}));
    assert_eq!(run(fx, &["flush"], "").0, 0);
    let entry = format!("memories/0001/{}.md", m["item"]["id"].as_str().unwrap());
    let r = read(fx, "resource_get", json!({"id": r["id"]}));
    vec![
        (fx.root().join(entry), "memory_update", json!({"id": m["item"]["id"], "text": "Tea with a new word."})),
        (fx.root().join(GAMMA), "wiki_page_update", json!({"id": "Gamma", "text": "# Gamma\n\nA new word.\n"})),
        (fx.root().join(NOTES), "node_update", json!({"id": "0002", "docs": {"NOTES.md": "# Notes\n\nA new word.\n"}})),
        (fx.root().join(r["path"].as_str().unwrap_or_else(|| panic!("{r}"))), "resource_update", json!({"id": r["id"], "replace_with": "inbox/two.txt"})),
    ]
}

/// A changed memory entry is a new file next to the old one, which says so.
fn has_word(p: &Path) -> bool {
    let has = |p: &Path| std::fs::read_to_string(p).unwrap_or_default().contains("new word");
    match p.to_string_lossy().contains("memories") {
        true => std::fs::read_dir(p.parent().unwrap()).unwrap().any(|e| has(&e.unwrap().path())),
        false => has(p),
    }
}

#[test]
fn an_open_file_delays_only_its_own_writes_and_is_saved_when_it_is_closed() {
    let fx = common::fixture();
    let (_s, port) = server(&fx, 300);
    let all = four(&fx);
    let mut held: Vec<_> = all.iter().map(|(p, ..)| Some(open(p))).collect();
    for (_, tool, args) in &all {
        assert_eq!(ok(&fx, tool, args.clone())["saved"], false, "{tool}");
    }
    // everybody reads the new text
    for (tool, args) in
        [("memory_list", json!({"id": "0001"})), ("wiki_page_get", json!({"id": "Gamma"})), ("node_get", json!({"id": "0002", "docs": ["NOTES.md"]}))]
    {
        assert!(read(&fx, tool, args).to_string().contains("new word"), "{tool}");
    }
    // a page that is not open is saved as if nothing were open
    ok(&fx, "wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNot open.\n"}));
    let took = soon("the other page is saved", LONG, || fx.read(BETA).contains("Not open."));
    println!("the other page: {took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    soon("the rest waits", LONG, || waits(&fx, port)["waiting"] == 4);
    assert!(all.iter().all(|(p, ..)| !has_word(p)));
    // the saver looks at them again and again without keeping the writer lock
    let begin = Instant::now();
    let mut longest = Duration::ZERO;
    while begin.elapsed() < Duration::from_secs(3) {
        let one = Instant::now();
        drop(seogo::txn::write_lock(fx.root()).unwrap());
        longest = longest.max(one.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("longest wait for the lock: {longest:?}");
    assert!(longest < Duration::from_millis(1500), "{longest:?}");
    // who asks is told which file it is
    let (code, f, _) = run(&fx, &["flush"], "");
    assert_eq!((code, &f["left"]), (1, &json!(4)), "{f}");
    let told: Vec<String> = f["failed"].as_array().unwrap().iter().map(|t| t["path"].as_str().unwrap().into()).collect();
    let (_, d, _) = run(&fx, &["doctor"], "");
    for (p, ..) in &all {
        let rel = p.strip_prefix(fx.root()).unwrap().to_string_lossy().replace('\\', "/");
        assert!(told.contains(&rel) && f["failed"].to_string().contains(&format!("{rel} is open in another program")), "{rel}: {f}");
        assert!(d.to_string().contains(&format!("wait for {rel}: it is open in another program")), "{rel}: {d}");
    }
    // closed one after the other; nobody has to do anything
    for (n, (p, tool, _)) in all.iter().enumerate() {
        held[n] = None;
        let took = soon(tool, LONG, || has_word(p));
        println!("{tool}: {took:?} after it was closed");
        assert!(took < Duration::from_secs(5), "{tool}: {took:?}");
        assert!(all[n + 1..].iter().all(|(p, ..)| !has_word(p)), "{tool}");
    }
    soon("nothing waits", LONG, || waits(&fx, port)["waiting"] == 0);
    assert!(seogo::txn::leftovers(fx.root()).is_empty() && seogo::saver::conflicts(fx.root()).is_empty());
}

/// An open index holds up the pages that change it, not the memory.
#[test]
fn an_open_wiki_index_does_not_stop_the_memory() {
    let fx = common::fixture();
    let (_s, port) = server(&fx, 300);
    let index = open(&fx.root().join("wiki/index.md"));
    ok(&fx, "wiki_page_create", json!({"title": "Delta Plan", "text": "x"}));
    let m = ok(&fx, "memory_add", json!({"id": "0001", "text": "Tea at four."}));
    let entry = fx.root().join(format!("memories/0001/{}.md", m["item"]["id"].as_str().unwrap()));
    soon("the entry is saved", Duration::from_secs(5), || entry.is_file());
    soon("only the page waits", LONG, || waits(&fx, port)["waiting"] == 1);
    drop(index);
    soon("the page is saved", Duration::from_secs(5), || fx.read("wiki/index.md").contains("Delta Plan"));
}

/// The person who has the file open saves it: other lines are put together, the
/// same line stays theirs. The server is killed meanwhile.
#[test]
fn an_edit_in_the_open_file_and_a_kill_lose_nothing() {
    let text = "# Gamma\n\nfirst\n\nmiddle\n\nlast\n";
    for (theirs, kill) in [("last", false), ("last", true), ("first", false), ("first", true)] {
        let fx = common::fixture();
        fx.write(GAMMA, text);
        let (mut s, mut port) = server(&fx, 300);
        let page = open(&fx.root().join(GAMMA));
        ok(&fx, "wiki_page_update", json!({"id": "Gamma", "text": text.replace("first", "seogo's")}));
        fx.write(GAMMA, &text.replace(theirs, "by hand"));
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(fx.read(GAMMA), text.replace(theirs, "by hand"));
        if kill {
            drop(s);
            (s, port) = server(&fx, 300);
            std::thread::sleep(Duration::from_millis(500));
        }
        drop(page);
        soon("nothing waits", LONG, || waits(&fx, port)["waiting"] == 0);
        let kept = seogo::saver::conflicts(fx.root());
        if theirs == "last" {
            assert_eq!((fx.read(GAMMA), kept.len()), (text.replace("first", "seogo's").replace("last", "by hand"), 0));
        } else {
            assert_eq!((fx.read(GAMMA), kept.len()), (text.replace("first", "by hand"), 1));
            assert_eq!(waits(&fx, port)["conflicts"], 1);
        }
        drop(s);
    }
}

/// Killed while the files are open: the next server saves them when they are closed.
#[test]
fn a_kill_while_files_are_open_loses_nothing() {
    let fx = common::fixture();
    let (s, _) = server(&fx, 300);
    let all = four(&fx);
    let held: Vec<_> = all.iter().map(|(p, ..)| open(p)).collect();
    for (_, tool, args) in &all {
        ok(&fx, tool, args.clone());
    }
    std::thread::sleep(Duration::from_millis(1200));
    drop(s);
    let (_s, port) = server(&fx, 300);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(waits(&fx, port)["waiting"], 4);
    drop(held);
    soon("all are saved", LONG, || all.iter().all(|(p, ..)| has_word(p)));
    soon("nothing waits", LONG, || waits(&fx, port)["waiting"] == 0);
    for (_, tool, _) in &all {
        assert_eq!(audited(&fx, tool), 1, "{tool}");
    }
}
