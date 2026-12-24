//! The keeper, the commit and the check while answered writes wait to be saved.
mod common;
#[path = "common/repository.rs"]
mod repository;

use repository::git;
use seogo::saver::{PATIENCE, Saver, Settings};
use seogo::txn::fault;
use seogo::write::{self, Opts};
use seogo::{commit, keeper, persona, store::Workspace, tools};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(3600);

fn open(root: &Path) -> (Arc<Workspace>, Arc<Saver>) {
    let ws = Arc::new(Workspace::open(root, None).unwrap());
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    (ws, s)
}

/// The team, kept by 0001; nothing needs the owner, and rooms may be purged.
fn team(fx: &common::Fx) {
    let cfg = fx.read("seogo.toml").replace("confirm = [\"node_update:replace\", \"node_end\"]", "confirm = []");
    assert!(cfg.contains("confirm = []") && !cfg.contains("[persona]"));
    fx.write("seogo.toml", &format!("{cfg}\n[persona]\nkeeper = \"0001\"\n"));
}

fn opts<'a>(c: &'a seogo::perms::Caller, tool: &'a str) -> Opts<'a> {
    Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

fn set(ws: &Workspace, id: &str) -> Result<Value, String> {
    keeper::set(ws, id, &opts(&common::hr(), keeper::TOOL))
}

fn end(ws: &Workspace, id: &str) -> Result<Value, String> {
    write::node_delete(ws, id, Some("person"), "moved on", false, &opts(&common::hr(), "node_end"))
}

fn add(ws: &Workspace, owner: &str, text: &str) -> Value {
    let v = tools::memory_add(ws, tools::NewMemory { owner, text, source: "test", ..Default::default() }).unwrap();
    assert_eq!(v["status"], "accepted", "{v}");
    v
}

/// The config changes at once, whatever waits, and a departure that waits counts.
#[test]
fn a_keeper_is_somebody_who_is_not_about_to_leave() {
    let fx = common::fixture();
    team(&fx);
    let (ws, s) = open(fx.root());
    assert_eq!(end(&ws, "0003").unwrap()["status"], "accepted");
    let people = fx.read("people.jsonl");
    let e = set(&ws, "0003").unwrap_err();
    assert!(e.contains("does not work now"), "{e}");
    assert_eq!(set(&ws, "0002").unwrap()["ok"], true);
    assert!(fx.read("seogo.toml").contains("keeper = \"0002\"") && fx.read("people.jsonl") == people, "only the config changed");
    let e = end(&ws, "0002").unwrap_err();
    assert!(e.contains("keeps this workspace"), "{e}");
    let v = write::node_suspend(&ws, "0002", Some("person"), "a break", false, &opts(&common::hr(), "node_suspend")).unwrap();
    assert!(v["status"] == "accepted" && v["notice"].as_str().unwrap().contains("workspace_keeper"), "{v}");
    assert_eq!(end(&ws, "0001").unwrap()["status"], "accepted", "they handed over");
    let v = s.flush(&ws, PATIENCE);
    assert_eq!((&v["ok"], &v["saved"]), (&json!(true), &json!(3)), "{v}");
}

/// Handing over to somebody and that person leaving at the same moment: the
/// second one is refused, although a departure takes no write lock here.
#[test]
fn nobody_who_leaves_becomes_the_keeper() {
    for keeper_first in [true, false] {
        let fx = common::fixture();
        team(&fx);
        let (ws, _s) = open(fx.root());
        ws.snapshot().unwrap();
        let (tell, there) = std::sync::mpsc::channel();
        let (first, second) = std::thread::scope(|t| {
            let ws = &ws;
            let first = t.spawn(move || {
                // every check is over, and nothing is written or answered yet
                fault::on(if keeper_first { "keeper_checked" } else { "planned_later" }, move || {
                    tell.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(900));
                });
                if keeper_first { set(ws, "0003") } else { end(ws, "0003") }
            });
            there.recv().unwrap();
            let second = if keeper_first { end(ws, "0003") } else { set(ws, "0003") };
            (first.join().unwrap(), second)
        });
        assert_eq!(first.unwrap()["ok"], true);
        let e = second.unwrap_err();
        assert!(e.contains(if keeper_first { "keeps this workspace" } else { "does not work now" }), "{keeper_first}: {e}");
        let s = ws.snapshot().unwrap();
        assert!(matches!(persona::keeper(&s.cfg, &s.graph), Some(Ok(_))), "{keeper_first}");
    }
}

/// One commit has the changed config and the writes that waited.
#[test]
fn a_commit_has_the_config_and_what_waited() {
    let fx = repository::repository();
    team(&fx);
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "a keeper"]);
    let (ws, _s) = open(fx.root());
    add(&ws, "0002", "Likes green tea.");
    set(&ws, "0002").unwrap();
    assert_eq!(end(&ws, "0003").unwrap()["status"], "accepted");
    let v = commit::commit(&ws, false).unwrap();
    assert!(v["ok"] == true && v["auto_included"].as_str().unwrap().contains("workspace_keeper"), "{v}");
    let files = git(fx.root(), &["show", "--name-only", "--format=", "HEAD"]);
    assert!(["seogo.toml", "people.jsonl", "memories/"].iter().all(|f| files.contains(f)), "{files}");
    assert!(git(fx.root(), &["show", "HEAD:seogo.toml"]).contains("keeper = \"0002\""));
    assert_eq!(git(fx.root(), &["status", "--porcelain"]), "");
}

/// The check for memories without an owner knows the answered ones, and the
/// owners that were only just answered.
#[test]
fn a_check_knows_answered_memories_and_owners() {
    let fx = common::fixture();
    team(&fx);
    let cfg = fx.read("seogo.toml");
    fx.write(
        "seogo.toml",
        &cfg.replacen("[write]\nenabled = true\n", "[write]\nenabled = true\npurge = [\"room\"]\n", 1).replacen(
            "owner_types = [\"person\"]\nallowed_tags",
            "owner_types = [\"person\", \"room\"]\nallowed_tags",
            1,
        ),
    );
    let (ws, s) = open(fx.root());
    let lost = || tools::check(&ws).unwrap()["lost_memories"].clone();
    let c = common::hr();
    let fields = json!({"team": "02", "lead": false, "tag": "\u{1f989} [Ops\u{b7}Eng] eve", "name": "eve", "slug": "eve"});
    let v = write::node_create(&ws, "person", fields.as_object().unwrap().clone(), Map::new(), &opts(&c, "node_create")).unwrap();
    assert_eq!(v["status"], "accepted", "{v}");
    add(&ws, "0005", "Came from the north.");
    assert_eq!(lost(), Value::Null);
    let id = add(&ws, "02", "Has a window.")["item"]["id"].as_str().unwrap().to_string();
    assert_eq!(lost(), Value::Null);
    write::node_delete(&ws, "02", Some("room"), "gone", true, &opts(&c, "node_end")).unwrap();
    let now = lost();
    assert!(now.as_str().unwrap().contains(&format!("\"02\" (1: {id})")), "{now}");
    assert_eq!(tools::memory_forget(&ws, &id, "the room is gone", false, None).unwrap()["status"], "accepted");
    assert_eq!(lost(), Value::Null);
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!(lost(), Value::Null);
}
