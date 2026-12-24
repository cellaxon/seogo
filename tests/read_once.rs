//! Somebody saves a file at any moment while a write that is made from its text is
//! prepared. (A document or a copied file is replaced as a whole, whatever it says.)
mod common;
use common::{Fx, fixture, hr};
use seogo::perms::Caller;
use seogo::store::Workspace;
use seogo::txn::fault;
use seogo::wiki::{self, PageMove};
use seogo::write::{self, Opts, RegisterArgs};
use serde_json::{Map, Value, json};
use std::path::Path;

type Write = fn(&Workspace, &Caller) -> Result<Value, String>;

const GAMMA: &str = "wiki/pages/gamma.md";
const LOG: &str = "wiki/log.md";
/// A log that is not one of the wiki's pages: it is not in memory.
const OUTSIDE: &str = "notes/log.md";
const PEOPLE: &str = "people.jsonl";
const REGISTRY: &str = "resources.jsonl";
const NOTE: &str = "\nSaved by hand.\n";
/// A rebase puts files away for a moment. One that goes after it was listed does
/// not make the whole workspace unreadable.
#[test]
fn a_file_that_goes_while_the_workspace_is_read_is_no_error() {
    let mut gone = 0;
    for n in 0.. {
        let fx = fixture();
        fx.write("people/0001-ada/NOTES.md", "# Notes\n");
        let ws = Workspace::open(fx.root(), None).unwrap();
        let files = [GAMMA, "people/0001-ada/NOTES.md"].map(|p| fx.root().join(p));
        // after the listing with this number
        (0..n).for_each(|_| fault::on("load_listed", || ()));
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let now = done.clone();
        fault::on("load_listed", move || {
            files.iter().for_each(|f| std::fs::remove_file(f).unwrap());
            now.set(true);
        });
        let s = ws.snapshot();
        assert!(s.is_ok(), "after {n} listings: {:?}", s.err());
        if !done.get() {
            break;
        }
        gone += 1;
        // and it is not there as long as it is away
        assert!(ws.snapshot().unwrap().graph.nodes.iter().all(|n| n.get_str("_path") != GAMMA));
    }
    assert!(gone > 1, "nothing was listed");
}

const EVENT: &str = "{\"date\": \"2026-01-04\", \"op\": \"change\", \"id\": \"0003\", \"note\": \"Saved by hand.\"}\n";

fn o<'a>(caller: &'a Caller, tool: &'a str) -> Opts<'a> {
    Opts { caller, tool, dry_run: false, confirm: None, date: None }
}

fn wo(caller: &Caller) -> wiki::WriteOpts<'_> {
    wiki::WriteOpts { caller, dry_run: false, confirm: None }
}

fn update(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    wiki::page_update(ws, "Gamma", "# Gamma\n\nOurs.\n", &wo(c))
}

fn rename(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    wiki::page_move(ws, "Gamma", &PageMove { dir: Some("later"), ..Default::default() }, &wo(c))
}

fn archive(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    wiki::page_archive(ws, "Gamma", "old", &wo(c))
}

fn create(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    wiki::page_create(ws, "Delta", "Ours.\n", None, &wo(c))
}

fn person(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    let fields = json!({"note": "ours"}).as_object().unwrap().clone();
    let docs = json!({"NOTES.md": "# Notes\n\nOurs.\n"}).as_object().unwrap().clone();
    write::node_update(ws, "0002", None, fields, docs, &o(c, "node_update"))
}

fn hire(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    let v = json!({"team": "01", "lead": false, "tag": "\u{1f989} [Dev\u{b7}Eng] Eve", "name": "Eve", "slug": "eve"});
    write::node_create(ws, "person", v.as_object().unwrap().clone(), Map::new(), &o(c, "node_create"))
}

fn copy_in(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    let a = RegisterArgs { owner: "0001", kind: "file", path: None, source: Some("inbox/list.txt"), description: "a list" };
    write::resource_register(ws, &a, &o(c, "resource_register"))
}

fn replace(ws: &Workspace, c: &Caller) -> Result<Value, String> {
    let list = write::resource_list(ws, None, None, None)?;
    let id = list["resources"][0]["id"].as_str().unwrap().to_string();
    write::resource_update(ws, &id, Some("a new list"), Some("inbox/new/list.txt"), &o(c, "resource_update"))
}

/// Do `f` when a write planned on this thread has read its file number `n` (from 0).
fn after_read(n: usize, f: Box<dyn FnOnce()>) {
    fault::on("read_once", move || if n == 0 { f() } else { after_read(n - 1, f) });
}

/// Every text file of the workspace, except seogo's own.
fn files(dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        match e.file_type().unwrap().is_dir() {
            true if e.file_name() != ".seogo" => files(&e.path(), out),
            false => out.extend(std::fs::read_to_string(e.path())),
            _ => {}
        }
    }
}

fn prepared(before: &[Write], log: &str) -> Fx {
    let mut fx = fixture();
    if log == OUTSIDE {
        fx.write("seogo.toml", &fx.read("seogo.toml").replace(LOG, OUTSIDE));
        let root = fx.root().to_path_buf();
        fx.ws = Workspace::open(&root, None).unwrap();
    }
    for (rel, text) in [("list.txt", "one\n"), ("new/list.txt", "two\n")] {
        fx.write(&format!("inbox/{rel}"), text);
    }
    for w in before {
        w(&fx.ws, &hr()).unwrap();
    }
    fx
}

/// `text` is added to `file` by somebody after each of the reads of `write` in
/// turn: the write is refused, or what it writes has their text too.
fn never_overwritten(before: &'static [Write], write: Write, file: &'static str, text: &'static str) {
    // on its own thread: a step that is not reached is left there
    let steps = std::thread::spawn(move || {
        for n in 0..30 {
            let fx = prepared(before, file);
            let path = fx.root().join(file);
            let done = std::rc::Rc::new(std::cell::Cell::new(false));
            let flag = done.clone();
            after_read(
                n,
                Box::new(move || {
                    let was = std::fs::read_to_string(&path).unwrap_or_default();
                    std::fs::write(&path, was + text).unwrap();
                    flag.set(true);
                }),
            );
            let r = write(&fx.ws, &hr());
            if !done.get() {
                r.unwrap();
                return n;
            }
            let mut all = Vec::new();
            files(fx.root(), &mut all);
            assert_eq!(all.iter().filter(|t| t.contains(text.trim())).count(), 1, "{file} after read {n}: {r:?}");
            if let Err(e) = r {
                assert!(e.contains("conflict") || e.contains("changed"), "{file} after read {n}: {e}");
            }
        }
        panic!("too many reads")
    })
    .join()
    .unwrap();
    assert!(steps > 0);
}

#[test]
fn wiki_pages() {
    for w in [update, rename, archive] {
        never_overwritten(&[], w, GAMMA, NOTE);
    }
}

#[test]
fn the_wiki_log() {
    const BEFORE: &[Write] = &[|ws, c| wiki::page_update(ws, "Beta", "# Beta\n\nOurs.\n", &wo(c))];
    for w in [update, rename, archive, create] {
        // the first line of the log, and one more
        never_overwritten(&[], w, LOG, NOTE);
        never_overwritten(BEFORE, w, LOG, NOTE);
        never_overwritten(BEFORE, w, OUTSIDE, NOTE);
    }
}

#[test]
fn people() {
    for w in [person, hire] {
        never_overwritten(&[], w, PEOPLE, EVENT);
    }
}

#[test]
fn resources() {
    let line = "\n{\"date\": \"2026-01-04\", \"op\": \"note\", \"id\": \"none\", \"note\": \"Saved by hand.\"}\n";
    never_overwritten(&[], copy_in, REGISTRY, line);
    never_overwritten(&[copy_in], replace, REGISTRY, line);
}
