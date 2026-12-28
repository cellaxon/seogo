//! Writes of nodes and resources that a server answers first and saves later.

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use seogo::saver::{self, PATIENCE, Saver, Settings};
use seogo::store::Workspace;
use seogo::txn::fault;
use seogo::write::{self, Opts, RegisterArgs};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(3600);

/// The fixture, where nothing needs the owner and events have a time and an id
/// (`stamped`) or not.
fn fixture(stamped: bool) -> common::Fx {
    let fx = common::fixture();
    let mut cfg = fx.read("seogo.toml").replace("confirm = [\"node_update:replace\", \"node_end\"]", "confirm = []");
    assert!(cfg.contains("confirm = []"));
    if stamped {
        cfg = cfg.replacen("order = \"date\"\n", "order = \"date\"\nrecorded = \"recorded\"\nevent_id = \"event\"\n", 1);
    }
    fx.write("seogo.toml", &cfg);
    fx.write("inbox/plan.txt", "The plan.\n");
    fx
}

fn open(root: &Path, later: bool) -> (Arc<Workspace>, Option<Arc<Saver>>) {
    let ws = Arc::new(Workspace::open(root, None).unwrap());
    let s = later.then(|| Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap());
    (ws, s)
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn opts<'a>(c: &'a seogo::perms::Caller, tool: &'a str, confirm: Option<&'a str>) -> Opts<'a> {
    Opts { caller: c, tool, dry_run: false, confirm, date: None }
}

fn person(slug: &str, emoji: &str) -> Map<String, Value> {
    obj(json!({"team": "02", "lead": false, "tag": format!("{emoji} [Ops\u{b7}Eng] {slug}"), "name": slug, "slug": slug}))
}

fn hire(ws: &Workspace, slug: &str, emoji: &str) -> Result<Value, String> {
    write::node_create(
        ws,
        "person",
        person(slug, emoji),
        obj(json!({"NOTES.md": format!("# Notes\n\n{slug} is new.\n")})),
        &opts(&common::hr(), "node_create", None),
    )
}

/// The text files the tools of this test change. What is new on every call is
/// `*`: ids of resources and events, and times.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.join("people")];
    let mut add = |p: &Path| {
        let text = std::fs::read_to_string(p).unwrap();
        let text = regex::Regex::new(r"\d{4}-\d\d-\d\dT[0-9:.]+Z|[0-9A-HJKMNP-TV-Z]{26}").unwrap().replace_all(&text, "*").into_owned();
        out.insert(seogo::util::rel(root, p), text);
    };
    for f in ["people.jsonl", "resources.jsonl"] {
        if root.join(f).exists() {
            add(&root.join(f));
        }
    }
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if p.is_dir() { dirs.push(p) } else { add(&p) }
        }
    }
    out
}

const STEPS: usize = 14;

fn resource(ws: &Workspace, kind: &str) -> String {
    let v = write::resource_list(ws, None, Some(kind), Some("all")).unwrap();
    v["resources"][0]["id"].as_str().unwrap().into()
}

/// One write after another, each kind at least once.
fn step(ws: &Workspace, n: usize) -> Result<Value, String> {
    let c = common::hr();
    let o = |tool| opts(&c, tool, None);
    let none = Map::new;
    match n {
        1 => hire(ws, "eve", "\u{1f989}"),
        2 => write::node_update(
            ws,
            "0002",
            None,
            obj(json!({"tag": "\u{1f43b} [Dev\u{b7}Ops] Bora"})),
            obj(json!({"NOTES.md": "# Notes\n\nMoved.\n"})),
            &o("node_update"),
        ),
        3 => write::node_suspend(ws, "0002", None, "leave", false, &o("node_suspend")),
        4 => write::node_suspend(ws, "0002", None, "", true, &o("node_suspend")),
        5 => hire(ws, "fay", "\u{1f995}"),
        6 => write::node_delete(ws, "0005", None, "moved on", false, &o("node_end")),
        7 => write::node_restore(ws, "0005", None, none(), &o("node_restore")),
        8 => write::node_update(ws, "0001", None, none(), obj(json!({"NOTES.md": "# Notes\n\nLikes 42% tea.\n"})), &o("node_update")),
        9 => write::resource_register(
            ws,
            &RegisterArgs { owner: "0006", kind: "avatar", path: Some("people/0006-fay/NOTES.md"), source: None, description: "her notes" },
            &o("resource_register"),
        ),
        10 => write::resource_register(
            ws,
            &RegisterArgs { owner: "0006", kind: "file", path: None, source: Some("inbox/plan.txt"), description: "a plan" },
            &o("resource_register"),
        ),
        11 => write::resource_update(ws, &resource(ws, "avatar"), Some("notes"), None, &o("resource_update")),
        12 => write::resource_update(ws, &resource(ws, "file"), None, Some("people/0005-eve/NOTES.md"), &o("resource_update")),
        13 => write::resource_delete(ws, &resource(ws, "file"), "old", false, &o("resource_delete")),
        14 => {
            let mut f = person("fay", "\u{1f995}");
            f.insert("name".into(), json!("Fay"));
            f.remove("slug");
            write::node_replace(ws, "0006", None, f, none(), &o("node_update"))
        }
        _ => unreachable!(),
    }
}

#[test]
fn both_ways_of_answering_leave_the_same_nodes() {
    for stamped in [false, true] {
        let (a, b, c) = (fixture(stamped), fixture(stamped), fixture(stamped));
        let (now, _) = open(a.root(), false);
        let (once, s) = open(b.root(), true);
        let (each, t) = open(c.root(), true);
        let before = files(b.root());
        for n in 1..=STEPS {
            let v = step(&now, n).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert!(v["status"].is_null() && v["ok"] == true, "{v}");
            for (ws, s) in [(&once, None), (&each, Some(&t))] {
                let w = step(ws, n).unwrap_or_else(|e| panic!("{n}: {e}"));
                assert_eq!((&w["status"], &w["saved"]), (&json!("accepted"), &json!(false)), "{n}: {w}");
                // the same answer but for that
                let keys =
                    |v: &Value| v.as_object().unwrap().keys().filter(|k| !["status", "op", "saved"].contains(&k.as_str())).cloned().collect::<BTreeSet<_>>();
                assert_eq!((keys(&v), &v["target"], &v["notice"], &v["owner"]), (keys(&w), &w["target"], &w["notice"], &w["owner"]), "{n}");
                if let Some(s) = s {
                    assert_eq!(s.as_ref().unwrap().flush(ws, PATIENCE)["saved"], 1);
                    assert_eq!(files(c.root()), files(a.root()), "{n}");
                }
            }
        }
        assert_eq!(files(b.root()), before);
        let f = s.unwrap().flush(&once, PATIENCE);
        assert_eq!((&f["ok"], &f["saved"]), (&json!(true), &json!(STEPS)), "{f}");
        assert_eq!(files(b.root()), files(a.root()));
        assert!(saver::conflicts(b.root()).is_empty() && saver::conflicts(c.root()).is_empty());
        // what the tools refuse is the same
        for ws in [&now, &once, &each] {
            let c = common::hr();
            let mut bad = person("gil", "\u{1f995}");
            assert!(write::node_create(ws, "person", bad.clone(), Map::new(), &opts(&c, "node_create", None)).unwrap_err().contains("emoji"), "taken");
            bad.insert("lead".into(), json!(true));
            bad.insert("tag".into(), json!("\u{1f422} [Ops\u{b7}Eng] gil"));
            assert!(
                write::node_create(ws, "person", bad.clone(), Map::new(), &opts(&c, "node_create", None)).unwrap_err().contains("verification failed"),
                "a second lead"
            );
            bad.insert("id".into(), json!("0005"));
            assert!(write::node_create(ws, "person", bad, Map::new(), &opts(&c, "node_create", None)).unwrap_err().contains("already exists"));
            assert!(write::node_restore(ws, "0005", None, Map::new(), &opts(&c, "node_restore", None)).unwrap_err().contains("not allowed"));
        }
    }
}

/// A server that answers early, on the fixture.
fn early() -> common::Fx {
    let fx = fixture(true);
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let file = fx.dir.path().join("config").join("workspaces").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[accept]\nmode = \"async\"\n").unwrap();
    fx
}

#[test]
fn every_tool_sees_an_answered_node_as_if_it_were_in_its_files() {
    let fx = early();
    let (_s, _) = serve(&fx);
    let before = files(fx.root());
    let ok = |tool: &str, args: Value| {
        let (code, v, err) = call(&fx, tool, &hr(&fx, args), &[]);
        assert_eq!((code, &v["status"]), (0, &json!("accepted")), "{tool}: {v} {err}");
        v
    };
    ok("node_create", json!({"type": "person", "fields": person("eve", "\u{1f989}"), "docs": {"NOTES.md": "# Notes\n\nPlays chess.\n"}}));
    ok("node_update", json!({"id": "0002", "fields": {"name": "Bora"}, "docs": {"NOTES.md": "# Notes\n\nPlays go.\n"}}));
    ok("node_suspend", json!({"id": "0002", "reason": "leave"}));
    let link = ok("resource_register", json!({"id": "0005", "kind": "avatar", "path": "people/0005-eve/PROFILE.md", "text": "profile"}));
    let copy = ok("resource_register", json!({"id": "0005", "kind": "file", "source": "people/0002-bora/NOTES.md", "text": "notes"}));
    ok("resource_update", json!({"id": copy["id"], "text": "her notes"}));
    ok("memory_add", json!({"id": "0005", "text": "Tea at four."}));
    let asks = [
        ("workspace_check", json!({})),
        ("node_query", json!({"type": "person"})),
        ("node_search", json!({"text": "chess"})),
        ("node_search", json!({"text": "Plays go"})),
        ("node_get", json!({"id": "0005"})),
        ("node_get", json!({"id": "Bora", "docs": ["NOTES.md"]})),
        ("node_get", json!({"id": link["id"]})),
        ("node_related", json!({"id": "0005"})),
        ("context_bundle", json!({"name": "room", "id": "home"})),
        ("resource_list", json!({"id": "0005"})),
        ("resource_get", json!({"id": link["id"]})),
        ("resource_get", json!({"id": copy["id"]})),
    ];
    let reads = || -> Vec<(String, Value)> {
        let ask = |(tool, args): &(&str, Value)| {
            let (code, mut v, err) = call(&fx, tool, args, &[]);
            assert_eq!(code, 0, "{tool} {args}: {v} {err}");
            for k in ["elapsed_ms", "snapshot_stale", "pending_changes", "snapshot_loaded_at", "load_ms", "note"] {
                v.as_object_mut().map(|o| o.remove(k));
            }
            for r in v.get_mut("resources").and_then(Value::as_array_mut).into_iter().flatten() {
                r.as_object_mut().unwrap().remove("note");
            }
            if let Some(t) = v.as_str() {
                v = json!(t.lines().filter(|l| !l.starts_with("<!-- seogo: snapshot_stale")).collect::<Vec<_>>());
            }
            (format!("{tool} {args}"), v)
        };
        asks.iter().map(ask).collect()
    };
    let waiting = reads();
    assert_eq!(files(fx.root()), before, "nothing is in a file yet");
    let text = serde_json::to_string(&waiting).unwrap();
    assert!(text.contains("Plays chess.") && text.contains("her notes") && text.contains("\"hash_ok\":true") && !text.contains("\"hash_ok\":null"), "{text}");
    let (_, v, _) = call(&fx, "resource_get", &json!({"id": copy["id"]}), &[]);
    assert!(v["note"].as_str().unwrap().contains("workspace_flush"), "{v}");
    let (_, f, _) = call(&fx, "workspace_flush", &json!({}), &[]);
    assert_eq!((&f["ok"], &f["saved"]), (&json!(true), &json!(7)), "{f}");
    for (was, is) in waiting.into_iter().zip(reads()) {
        assert_eq!(was, is);
    }
    assert!(call(&fx, "resource_get", &json!({"id": copy["id"]}), &[]).1["note"].is_null());
}

/// Another name on a server that answers before it saves: what was answered comes first,
/// and gets the new name too.
#[test]
fn a_name_changes_after_the_answered_writes() {
    const BORA: &str = "\u{AE40}\u{BCF4}\u{B77C}";
    let fx = early();
    // (whoever changes a name needs the rooms too, which have it in their texts)
    let cfg = fx.read("seogo.toml").replace("types = [\"person\"]\n\n[[permissions.rooms]]", "\n[[permissions.rooms]]");
    fx.write("seogo.toml", &cfg);
    let (_s, _) = serve(&fx);
    let go = |tool: &str, args: Value| {
        let (code, v, err) = call(&fx, tool, &hr(&fx, args), &[]);
        assert_eq!(code, 0, "{tool}: {v} {err}");
        v
    };
    let see = |tool: &str, args: Value| {
        let (code, v, err) = call(&fx, tool, &args, &[]);
        assert_eq!(code, 0, "{tool}: {v} {err}");
        v
    };
    let person = |name: &str| see("node_get", json!({"id": "0002", "docs": ["NOTES.md"]})).to_string().contains(name);
    let waits = go("node_update", json!({"id": "0002", "docs": {"NOTES.md": format!("# Notes\n\n{BORA} plays go.\n")}}));
    assert_eq!(waits["status"], "accepted", "{waits}");
    go("memory_add", json!({"id": "0001", "text": format!("{BORA} came at four.")}));
    let mut change = json!({"id": "0002", "name": "Dana", "slug": "dana"});
    let asked = go("node_rename", json!({"changes": [change]}));
    let words: Map<String, Value> =
        asked["changes"][0]["words"].as_array().unwrap().iter().map(|w| (w["old"].as_str().unwrap().to_string(), w["new"].clone())).collect();
    change["words"] = json!(words);
    let shown = go("node_rename", json!({"changes": [change]}));
    let all = shown["choose"]["shown"].as_array().map(|c| c.iter().map(|c| c["n"].clone()).collect::<Vec<_>>()).unwrap_or_default();
    let shown = go("node_rename", json!({"changes": [change], "choose": all}));
    let code = shown["confirm"].as_str().unwrap_or_else(|| panic!("{shown:#}"));
    let done = go("node_rename", json!({"changes": [change], "choose": all, "confirm": code}));
    assert_eq!(done["ok"], true, "{done:#}");
    let notes = fx.read("people/0002-dana/NOTES.md");
    assert!(notes.contains("Dana plays go.") && !fx.root().join("people/0002-bora").exists(), "{notes}");
    assert!(see("memory_list", json!({"id": "0001"})).to_string().contains("Dana came at four."));
    assert_eq!(see("workspace_check", json!({}))["ok"], true);
    // a write after it, and all of it goes back
    let list = go("workspace_undo", json!({}));
    let n = list["writes"].as_array().unwrap().iter().find(|w| w["tool"] == "node_rename").unwrap_or_else(|| panic!("{list:#}"))["id"].clone();
    go("workspace_undo", json!({"id": n}));
    assert!(person(&format!("{BORA} plays go.")) && !person("Dana plays go."));
    assert_eq!(see("workspace_check", json!({}))["ok"], true);
}

/// What a registration says of git is said again when the same request comes
/// again, before and after the write is in the files.
#[test]
fn a_repeated_registration_says_the_same_of_git() {
    let fx = early();
    let kinds = "kinds = [\n  { name = \"photo\", mode = \"link\", owner_types = [\"person\"], local_only = true },\n  { name = \"face\", mode = \"copy\", store = \"faces/{file}\", owner_types = [\"person\"], single = true, local_only = true },\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", kinds, 1));
    for i in 0..3 {
        fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
    }
    assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(fx.root()).status().unwrap().success());
    let (_s, _) = serve(&fx);
    let asked = [
        ("one", json!({"id": "0001", "kind": "photo", "path": "media/0.png"})),
        ("many", json!({"id": "0001", "kind": "photo", "path": "media"})),
        ("copy", json!({"id": "0001", "kind": "face", "source": "inbox/plan.txt"})),
    ];
    let mut first = Vec::new();
    for round in 0..3 {
        for (i, (id, args)) in asked.iter().enumerate() {
            let mut args = hr(&fx, args.clone());
            args["request_id"] = json!(format!("photo-{id}-1"));
            let (code, v, err) = call(&fx, "resource_register", &args, &[]);
            assert!(code == 0 && (v["repeated"] == true) == (round > 0), "{id}, {round}: {v} {err}");
            assert!(v["git"].as_str().is_some_and(|g| g.contains("local_only = true are not excluded")), "{id}, {round}: {v}");
            if round == 0 {
                first.push(v["git"].clone());
            }
            assert_eq!(v["git"], first[i]);
        }
        if round == 1 {
            call(&fx, "workspace_flush", &json!({}), &[]);
        }
    }
}

/// docs/write-guarantees.md says of every tool that writes when it answers. Each
/// line is tried on a server.
#[test]
fn every_write_tool_answers_when_the_documents_say() {
    let source = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
    let docs = source("docs/write-guarantees.md").replace("\r\n", "\n");
    let (_, table) = docs.split_once("| tool | answer |").unwrap();
    let mut said: BTreeMap<String, String> = BTreeMap::new();
    for l in table.lines().skip(2).take_while(|l| l.starts_with('|')) {
        let cells: Vec<&str> = l.split('|').map(str::trim).collect();
        for tool in cells[1].split("<br>") {
            assert!(said.insert(tool.replace('`', ""), cells[2].replace('`', "")).is_none(), "{l}");
        }
    }
    let fx = early();
    std::fs::write(fx.root().join("inbox/image.png"), [0x89, 0xff]).unwrap();
    fx.write("inbox/big.txt", &"x".repeat((1 << 20) + 1));
    let cfg = fx
        .read("seogo.toml")
        .replace("docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }", "docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }\npurge = [\"room\"]");
    let more = "groups = [\"read\", \"memory\", \"persona\", \"resource\", \"wiki\"]\ntypes = [\"person\"";
    assert!(cfg.contains(more));
    let cfg = cfg.replace(more, &format!("{}, \"room\"", more.replace("\"wiki\"", "\"wiki\", \"workspace\"")));
    fx.write("seogo.toml", &cfg);
    let (_s, _) = serve(&fx);
    let mut tried: BTreeSet<String> = BTreeSet::new();
    let mut ask = |what: &str, args: Value| {
        let tool = what.split(' ').next().unwrap();
        let want = said.get(what).unwrap_or_else(|| panic!("{what} is not in the table"));
        // such a write waits for those before it, on a busy disk longer than a request may
        if want == "saved" {
            call(&fx, "workspace_flush", &json!({}), &[]);
        }
        let (code, v, err) = call(&fx, tool, &hr(&fx, args), &[]);
        assert_eq!((code, v["status"].as_str(), v["saved"].as_bool()), (0, Some(want.as_str()), Some(want == "saved")), "{what}: {v} {err}");
        tried.insert(what.into());
        v
    };
    let m = ask("memory_add", json!({"id": "0001", "text": "Tea at four."}));
    let m = ask("memory_update", json!({"id": m["item"]["id"], "text": "Tea at five."}));
    ask("memory_forget", json!({"id": m["item"]["id"], "reason": "done"}));
    ask("wiki_page_create", json!({"title": "Delta Plan", "text": "Words."}));
    ask("wiki_page_update", json!({"id": "Delta Plan", "text": "# Delta Plan\n\nMore words.\n"}));
    ask("wiki_page_move", json!({"id": "Delta Plan", "dir": "plans"}));
    ask("wiki_page_archive", json!({"id": "Delta Plan", "reason": "old"}));
    ask("wiki_ingest", json!({"title": "Market Note", "text": "raw"}));
    ask("node_create", json!({"type": "person", "fields": person("eve", "\u{1f989}")}));
    ask("node_update", json!({"id": "0005", "fields": {"name": "Eve"}}));
    ask("node_suspend", json!({"id": "0005", "reason": "leave"}));
    ask("node_resume", json!({"id": "0005"}));
    let mut rename = json!({"changes": [{"id": "0005", "name": "Eva", "slug": "eva", "words": {"Eve": "Eva", "eve": "eva"}}]});
    call(&fx, "workspace_flush", &json!({}), &[]);
    let shown = call(&fx, "node_rename", &hr(&fx, rename.clone()), &[]).1;
    rename["confirm"] = json!(shown["confirm"].as_str().unwrap_or_else(|| panic!("{shown:#}")));
    ask("node_rename", rename);
    ask("node_end", json!({"id": "0005", "reason": "moved on"}));
    ask("node_restore", json!({"id": "0005"}));
    ask("node_end (purge)", json!({"id": "02", "type": "room", "reason": "gone", "purge": true}));
    ask("resource_register (a link)", json!({"id": "0001", "kind": "avatar", "path": "people/0001-ada/NOTES.md", "text": "x"}));
    for i in 0..3 {
        fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
    }
    ask("resource_register (a folder, a pattern or a catalog)", json!({"id": "0001", "kind": "avatar", "path": "media", "text": "x"}));
    let photos = call(&fx, "resource_list", &json!({"kind": "avatar"}), &[]).1;
    let ids: Vec<&Value> = photos["resources"].as_array().unwrap().iter().map(|r| &r["id"]).collect();
    ask("resource_update (several, ids)", json!({"ids": ids, "text": "y"}));
    let r = ask("resource_register (a text of up to 1 MiB)", json!({"id": "0001", "kind": "file", "source": "inbox/plan.txt", "text": "x"}));
    ask("resource_register (another file)", json!({"id": "0001", "kind": "file", "source": "inbox/image.png", "text": "x"}));
    let big = ask("resource_register (another file)", json!({"id": "0001", "kind": "file", "source": "inbox/big.txt", "text": "x"}));
    ask("resource_update (a text of up to 1 MiB, or only values)", json!({"id": r["id"], "text": "y"}));
    ask("resource_update (a text of up to 1 MiB, or only values)", json!({"id": r["id"], "replace_with": "people/0001-ada/NOTES.md"}));
    ask("resource_update (another file)", json!({"id": r["id"], "replace_with": "inbox/image.png"}));
    ask("resource_delete", json!({"id": r["id"], "reason": "old"}));
    ask("resource_delete (purge)", json!({"id": big["id"], "reason": "old", "purge": true}));
    ask("workspace_keeper", json!({"id": "0002"}));
    for (how, args) in [("write_resolve (`seogo` or `text`)", json!({"keep": "seogo"})), ("write_resolve (`person`)", json!({"keep": "person"}))] {
        call(&fx, "wiki_page_update", &hr(&fx, json!({"id": "Gamma", "text": format!("# Gamma\n\nOurs, {how}.\n")})), &[]);
        fx.write("wiki/pages/gamma.md", "# Gamma\n\nTheirs.\n");
        call(&fx, "workspace_flush", &json!({}), &[]);
        let mut args = args;
        args["op"] = call(&fx, "write_resolve", &hr(&fx, json!({})), &[]).1["conflicts"][0]["op"].clone();
        ask(&how.replace('`', ""), args);
        call(&fx, "workspace_flush", &json!({}), &[]);
    }
    let v = ask("wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNew.\n"}));
    ask("workspace_undo", json!({"id": v["request_id"]}));
    // what changes nothing waits as long as the first one does
    ask("memory_add", json!({"id": "0002", "text": "Tea at six."}));
    ask("node_update", json!({"id": "0002", "fields": {"name": "Bora"}}));
    for want in ["accepted", "saved"] {
        for (tool, args) in [("memory_add", json!({"id": "0002", "text": "Tea at six."})), ("node_update", json!({"id": "0002", "fields": {"name": "Bora"}}))] {
            let (_, v, _) = call(&fx, tool, &hr(&fx, args), &[]);
            assert_eq!((&v["status"], v["op"].is_null()), (&json!(want), true), "{tool}: {v}");
        }
        call(&fx, "workspace_flush", &json!({}), &[]);
    }
    assert_eq!(tried, said.keys().cloned().collect(), "a line of the table was not tried");
    // and no tool that writes is missing
    let server = source("src/server.rs").replace("\r\n", "\n");
    let tools: BTreeSet<&str> = server.split("read_only_hint = false").skip(1).filter_map(|t| t.split_once("    fn ")?.1.split('(').next()).collect();
    let mut of_table: BTreeSet<&str> = said.keys().map(|k| k.split(' ').next().unwrap()).collect();
    of_table.insert("workspace_flush");
    assert_eq!(tools, of_table);
}

/// The same question to the source: what these tools read goes through the
/// workspace, except what is said to be on disk on purpose.
#[test]
fn the_write_tools_read_no_file_by_themselves() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/write.rs")).unwrap();
    let rest: String = src
        .lines()
        .filter(|l| {
            // the check with the writer lock, for a write made at once; a file to import that no write changes
            ![
                "let now = Plan::read(&ws.root, &f.rel)?;",
                "Plan::read(&ws.root, &m.from)?",
                "std::fs::read(import_path(ws, rc, src)?).map_err(",
                "std::fs::symlink_metadata(",
                "if !meta.is_file()",
                "|| abs.is_file(),",
                "Err(e) if abs.is_file()",
            ]
            .iter()
            .any(|known| l.contains(known))
        })
        .collect::<Vec<_>>()
        .join("\n");
    for past in ["std::fs", "util::read_text(", "Plan::read", ".exists()", ".is_file()", ".is_dir()", "File::open", "plan.put(&ws.root", "append_line(&ws.root"]
    {
        let found: Vec<&str> = rest.lines().filter(|l| l.contains(past)).collect();
        assert!(found.is_empty(), "{past}: {found:?}");
    }
}

#[test]
fn numbers_count_what_waits_was_kept_aside_or_comes_at_the_same_time() {
    let fx = fixture(false);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let emoji = |n: usize| char::from_u32(0x1f400 + n as u32).unwrap().to_string();
    // while others are saved, and while somebody adds lines to the list
    let ids: Vec<String> = std::thread::scope(|t| {
        let some: Vec<_> = (0..4)
            .map(|a| {
                let ws = &ws;
                t.spawn(move || {
                    (0..4).map(|b| hire(ws, &format!("p{a}{b}"), &emoji(a * 4 + b)).unwrap()["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
                })
            })
            .collect();
        let (ws, s) = (&ws, &s);
        t.spawn(move || {
            for _ in 0..4 {
                assert_eq!(s.flush(ws, PATIENCE)["ok"], true);
            }
        });
        some.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(sorted, (5..21).map(|n| format!("{n:04}")).collect::<Vec<_>>());
    // after a kill the next process goes on from what was answered
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    hire(&ws, "quin", "\u{1f989}").unwrap();
    s.stop(&ws, Duration::ZERO);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let id = |v: Result<Value, String>| v.unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(id(hire(&ws, "ray", "\u{1f995}")), "0022");
    // somebody made that folder first: the number was given all the same
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!(id(hire(&ws, "sue", "\u{1f98b}")), "0023");
    fx.write("people/0023-sue/NOTES.md", "Mine.\n");
    s.flush(&ws, PATIENCE);
    assert_eq!((saver::conflicts(fx.root()).len(), fx.read("people/0023-sue/NOTES.md")), (1, "Mine.\n".into()));
    assert!(!fx.read("people.jsonl").contains("0023"));
    std::fs::remove_dir_all(fx.root().join("people/0023-sue")).unwrap();
    assert_eq!(id(hire(&ws, "tom", "\u{1f98c}")), "0024");
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert!(ws.snapshot().unwrap().graph.load_errors.is_empty());
}

/// Another write is answered after this one looked at what there is and before
/// it reads the list: it is planned again, and not refused for the other's number.
#[test]
fn a_write_that_was_overtaken_is_planned_again() {
    let fx = fixture(true);
    let (ws, _s) = open(fx.root(), true);
    let id = |v: Result<Value, String>| v.unwrap()["id"].as_str().unwrap().to_string();
    // the second one also wants the same name of the folder
    for (n, slugs) in [(5, ["ann", "ben"]), (7, ["cat", "cat"])] {
        let (other, seen) = (ws.clone(), std::rc::Rc::new(std::cell::Cell::new(None)));
        let (set, slug) = (seen.clone(), slugs[0]);
        seogo::txn::fault::on("looked", move || {
            let e = char::from_u32(0x1f400 + n).unwrap().to_string();
            set.set(Some(std::thread::spawn(move || hire(&other, slug, &e)).join().unwrap()));
        });
        let mine = id(hire(&ws, slugs[1], &char::from_u32(0x1f410 + n).unwrap().to_string()));
        assert_eq!((id(seen.take().unwrap()), mine), (format!("{n:04}"), format!("{:04}", n + 1)));
    }
}

/// Lines go from the layer into the file while others are answered and somebody
/// else adds theirs: each is there once, at any moment.
#[test]
fn events_at_the_same_time_are_all_in_the_list_once() {
    let fx = fixture(true);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let hired = |text: &str| -> Vec<String> { text.lines().filter(|l| l.contains("\"hire\"")).map(String::from).collect() };
    let list = fx.root().join("people.jsonl");
    std::thread::scope(|t| {
        let (ws, s, list) = (&ws, &s, &list);
        for (a, id) in ["0001", "0002", "0003"].into_iter().enumerate() {
            t.spawn(move || {
                let c = common::hr();
                hire(ws, &format!("w{a}"), &char::from_u32(0x1f420 + a as u32).unwrap().to_string()).unwrap();
                for b in 0..5 {
                    write::node_update(ws, id, None, obj(json!({"seat": format!("{a}-{b}")})), Map::new(), &opts(&c, "node_update", None)).unwrap();
                }
            });
        }
        let saving = t.spawn(move || {
            for n in 0..6 {
                // a person, or git: not while seogo writes the file
                let held = seogo::writer::hold(&ws.root, PATIENCE).unwrap();
                let mut text = std::fs::read_to_string(list).unwrap();
                text.push_str(&format!("{{\"date\": \"2026-01-04\", \"op\": \"change\", \"id\": \"0003\", \"desk\": \"d{n}\", \"event\": \"outside-{n}\"}}\n"));
                seogo::util::replace_file(list, text.as_bytes()).unwrap();
                drop(held);
                assert_eq!(s.flush(ws, PATIENCE)["ok"], true);
            }
        });
        let mut had = 0;
        while !saving.is_finished() {
            let text = String::from_utf8(ws.read_file("people.jsonl").unwrap().unwrap()).unwrap();
            let mut now: Vec<&str> = text.lines().collect();
            assert!(now.len() >= had, "a line is gone: {text}");
            had = now.len();
            now.sort();
            now.dedup();
            assert_eq!(now.len(), had, "a line is there twice: {text}");
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let text = fx.read("people.jsonl");
    let count = |what: &str| text.lines().filter(|l| l.contains(what)).count();
    assert_eq!((hired(&text).len(), count("\"seat\""), count("outside-")), (4 + 3, 15, 6), "{text}");
    let snap = ws.snapshot().unwrap();
    assert!(snap.graph.load_errors.is_empty(), "{:?}", snap.graph.load_errors);
    for (a, id) in ["0001", "0002", "0003"].iter().enumerate() {
        assert_eq!(snap.graph.nodes[snap.graph.node("person", id).unwrap()].get_str("seat"), format!("{a}-4"));
    }
    assert!(saver::conflicts(fx.root()).is_empty());
}

/// What was right when it was answered is not any more because of somebody
/// else's event: theirs stays, seogo's is kept aside, and the rest is saved.
#[test]
fn an_event_that_does_not_go_with_somebody_elses_is_kept_aside() {
    let fx = fixture(false);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    // a new team: its lead is hired after its first member was moved
    fx.write("rooms/03-lab.md", "# Lab\n\n- Room name: Lab\n");
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("\"02\" = \"Ops\"", "\"02\" = \"Ops\"\n\"03\" = \"Lab\""));
    let mut lead = person("lin", "\u{1f98e}");
    (lead["team"], lead["lead"], lead["tag"]) = (json!("03"), json!(true), json!("\u{1f98e} [Lab\u{b7}Lead] lin"));
    write::node_update(&ws, "0002", None, obj(json!({"seat": "7"})), Map::new(), &opts(&c, "node_update", None)).unwrap();
    assert_eq!(write::node_create(&ws, "person", lead, Map::new(), &opts(&c, "node_create", None)).unwrap()["id"], "0005");
    write::node_update(&ws, "0002", None, obj(json!({"team": "03", "tag": "\u{1f43b} [Lab\u{b7}Eng] Bora"})), Map::new(), &opts(&c, "node_update", None))
        .unwrap();
    hire(&ws, "eve", "\u{1f989}").unwrap();
    // the same number on another PC
    let theirs = "{\"date\": \"2026-01-05\", \"op\": \"hire\", \"id\": \"0006\", \"folder\": \"0006-ann\", \"team\": \"02\", \"lead\": false, \"tag\": \"\u{1f41d} [Ops\u{b7}Eng] Ann\", \"name\": \"Ann\"}\n";
    fx.write("people.jsonl", &(fx.read("people.jsonl") + theirs));
    fx.write("people/0006-ann/PROFILE.md", "# Ann\n\n- Emoji: \u{1f41d}\n");
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["set_aside"]), (&json!(true), &json!(3), &json!(1)), "{f}");
    let snap = ws.snapshot().unwrap();
    assert!(snap.graph.load_errors.is_empty(), "{:?}", snap.graph.load_errors);
    let get = |id: &str, k: &str| snap.graph.nodes[snap.graph.node("person", id).unwrap()].get_str(k);
    assert_eq!((get("0006", "name"), get("0005", "name"), get("0002", "team"), get("0002", "seat")), ("Ann".into(), "lin".into(), "03".into(), "7".into()));
    assert!(!fx.root().join("people/0006-eve").exists());
    // the number is not given to anybody else
    assert_eq!(hire(&ws, "gus", "\u{1f98b}").unwrap()["id"], "0007");
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
}

/// A write that cannot be saved for now holds up those that need it. They are
/// not taken for a conflict.
#[test]
fn a_write_that_needs_one_that_is_held_up_waits_with_it() {
    let fx = fixture(false);
    fx.write("rooms/03-lab.md", "# Lab\n\n- Room name: Lab\n");
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("\"02\" = \"Ops\"", "\"02\" = \"Ops\"\n\"03\" = \"Lab\""));
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    let mut lead = person("lin", "\u{1f98e}");
    (lead["team"], lead["lead"], lead["tag"]) = (json!("03"), json!(true), json!("\u{1f98e} [Lab\u{b7}Lead] lin"));
    write::node_create(&ws, "person", lead, Map::new(), &opts(&c, "node_create", None)).unwrap();
    write::node_update(&ws, "0002", None, obj(json!({"team": "03", "tag": "\u{1f43b} [Lab\u{b7}Eng] Bora"})), Map::new(), &opts(&c, "node_update", None))
        .unwrap();
    // a file where her folder has to be
    let blocked = fx.root().join("people/0005-lin");
    std::fs::write(&blocked, "").unwrap();
    let f = s.flush(&ws, Duration::from_secs(3));
    assert_eq!((&f["ok"], &f["left"], &f["conflicts"]), (&json!(false), &json!(2), &json!(0)), "{f}");
    std::fs::remove_file(&blocked).unwrap();
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["conflicts"]), (&json!(true), &json!(2), &json!(0)), "{f}");
}

/// When a write waits for another one whose file is open, the open file is the
/// reason: a flush that came before the other one does not speak of that itself.
#[cfg(windows)]
#[test]
fn a_write_that_waits_for_one_of_an_open_file_names_the_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = fixture(false);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    hire(&ws, "eve", "\u{1f989}").unwrap();
    let docs = obj(json!({"NOTES.md": "# Notes\n\nNew.\n"}));
    let c = common::hr();
    let page = write::node_update(&ws, "0002", None, Map::new(), docs, &opts(&c, "node_update", None)).unwrap()["changed"][0]["path"].clone();
    let page = page.as_str().unwrap();
    // the same number on another PC
    let theirs = json!({"date": "2026-01-05", "op": "hire", "id": "0005", "folder": "0005-ann", "team": "02", "lead": false, "tag": "\u{1f41d} [Ops\u{b7}Eng] Ann", "name": "Ann"});
    fx.write("people.jsonl", &format!("{}{theirs}\n", fx.read("people.jsonl")));
    fx.write("people/0005-ann/PROFILE.md", "# Ann\n\n- Emoji: \u{1f41d}\n");
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(fx.root().join(page)).unwrap();
    // (on a busy disk the first try of the other one takes all of that time)
    let depends = |f: &Value| {
        f["failed"].as_array().unwrap().iter().any(|f| {
            let why = f["error"].as_str().unwrap();
            why.starts_with("it depends on other answered writes") && why.contains(page)
        })
    };
    let all: Vec<Value> = (0..8).map(|_| s.flush(&ws, Duration::from_secs(3))).take_while(|f| !depends(f)).collect();
    drop(held);
    assert!(all.len() < 8, "{all:?}");
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["set_aside"]), (&json!(true), &json!(1), &json!(1)), "{f}");
}

/// A rebase writes a file again with the line ends of git: nobody changed it.
#[test]
fn a_document_that_git_gave_other_line_ends_is_no_conflict() {
    let fx = fixture(false);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    let write = |text: &str| {
        let docs = obj(json!({"NOTES.md": text}));
        let v = write::node_update(&ws, "0002", None, Map::new(), docs, &opts(&c, "node_update", None)).unwrap();
        assert_eq!(v["status"], "accepted", "{v}");
        v["changed"][0]["path"].as_str().unwrap().to_string()
    };
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let page = write("# Notes\n\nOne.\n");
    s.flush(&ws, PATIENCE);
    // two writes, one on top of the other
    write("# Notes\n\nTwo.\n");
    write("# Notes\n\nThree.\n");
    fx.write(&page, &crlf("# Notes\n\nOne.\n"));
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["saved"], &f["conflicts"]), (&json!(2), &json!(0)), "{f}");
    assert_eq!(fx.read(&page), crlf("# Notes\n\nThree.\n"));
    // nobody's text was put together with it
    assert!(!fx.read(".seogo/local/audit.jsonl").contains("\"merged\""));
    // the file has the new text already
    write("# Notes\n\nFour.\n");
    fx.write(&page, "# Notes\n\nFour.\n");
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["saved"], &f["conflicts"]), (&json!(1), &json!(0)), "{f}");
    assert_eq!(fx.read(&page), "# Notes\n\nFour.\n");
    // a person's text is still theirs
    write("# Notes\n\nFive.\n");
    fx.write(&page, &crlf("# Notes\n\nBy hand.\n"));
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["set_aside"], fx.read(&page)), (&json!(1), crlf("# Notes\n\nBy hand.\n")), "{f}");
}

/// The server is killed as soon as it has answered. The next one has the photos,
/// once, and answers the same request as before.
#[test]
fn photos_are_there_after_a_kill_right_after_the_answer() {
    common::isolate_state();
    let run = |later: bool| {
        let fx = if later { early() } else { fixture(true) };
        let kinds = r#"kinds = [
  { name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["person"], single = true },
  { name = "photo", mode = "link", owner_types = ["person"], fields = ["scene"] },
"#;
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", kinds, 1));
        for i in 0..500 {
            fx.write(&format!("media/{i:03}.png"), &format!("photo {i}"));
        }
        fx.write("media/none.txt", "no picture");
        fx.write("inbox/one.txt", "One.");
        fx.write("inbox/two.txt", "Two.");
        let mut lines = 0;
        let mut killed = |tool: &str, args: Value, adds: usize| {
            let mut args = hr(&fx, args);
            args["request_id"] = json!(format!("photos-{adds}-{lines}"));
            let (server, _) = serve(&fx);
            let (code, v, err) = call(&fx, tool, &args, &[]);
            drop(server);
            assert_eq!((code, v["status"].as_str()), (0, later.then_some("accepted")), "{v} {err}");
            let (_server, _) = serve(&fx);
            let (code, mut again, err) = call(&fx, tool, &args, &[]);
            assert_eq!((code, again.as_object_mut().unwrap().remove("repeated")), (0, Some(json!(true))), "{again} {err}");
            assert_eq!(again, v);
            call(&fx, "workspace_flush", &json!({}), &[]);
            lines += adds;
            let registry = fx.read("resources.jsonl");
            assert_eq!(registry.lines().count(), lines, "{tool}");
            assert_eq!(registry.lines().collect::<BTreeSet<_>>().len(), lines, "{tool}");
            v
        };
        // as many as one write takes, and each is answered in the time a request has
        let v = killed("resource_register", json!({"id": "0001", "kind": "photo", "path": "media", "fields": {"scene": "cafe"}, "text": "x"}), 500);
        assert_eq!((&v["registered"], &v["left"]), (&json!(500), &json!(0)), "{v}");
        let ids: Vec<String> = fx.read("resources.jsonl").lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_str().unwrap().into()).collect();
        let w = killed("resource_update", json!({"ids": ids, "fields": {"scene": "sea"}}), 500);
        killed("workspace_undo", json!({"id": w["request_id"]}), 500);
        let u = killed("workspace_undo", json!({"id": v["request_id"]}), 500);
        killed("workspace_undo", json!({"id": u["request_id"]}), 500);
        // the audit log names the list once for each write
        let audit = fx.read(&fx.ws.config().unwrap().write.audit_log);
        for e in audit.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()) {
            assert_eq!(e["files"].as_array().unwrap().len(), 1, "{}", e["tool"]);
        }
        let a = killed("resource_register", json!({"id": "0001", "kind": "portrait", "source": "inbox/one.txt", "text": "x"}), 1);
        let b = killed("resource_register", json!({"id": "0001", "kind": "portrait", "source": "inbox/two.txt", "text": "x"}), 2);
        assert_eq!(b["archived"], json!([a["id"]]), "{b}");
        let u = killed("workspace_undo", json!({"id": b["request_id"]}), 2);
        assert_eq!(u["ok"], true, "{u}");
        let ws = Workspace::open(fx.root(), None).unwrap();
        let active = write::resource_list(&ws, None, Some("portrait"), None).unwrap();
        assert_eq!((&active["count"], &active["resources"][0]["id"]), (&json!(1), &a["id"]));
    };
    std::thread::scope(|t| {
        t.spawn(|| run(false));
        run(true);
    });
}

/// Nobody can tell then whether a number is taken: another PC may have used it.
#[test]
fn nodes_wait_as_long_as_the_workspace_cannot_be_loaded() {
    let fx = fixture(false);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    hire(&ws, "eve", "\u{1f989}").unwrap();
    let theirs = json!({"date": "2026-01-05", "op": "hire", "id": "0005", "folder": "0005-ivy", "team": "02", "lead": false, "tag": "\u{1f99a} [Ops\u{b7}Eng] Ivy", "name": "Ivy"});
    fx.write("people.jsonl", &format!("{}{theirs}\n", fx.read("people.jsonl")));
    fx.write("people/0005-ivy/PROFILE.md", "# Ivy\n");
    // a pull brought both, and one source is no text
    let source = fx.root().join("rooms/01-dev.md");
    let whole = std::fs::read(&source).unwrap();
    std::fs::write(&source, [0xff, 0xfe, 0x00]).unwrap();
    let mut f = s.flush(&ws, Duration::from_secs(3));
    // on a busy PC the first try may not be over yet
    for _ in 0..10 {
        if f["failed"] != json!([]) {
            break;
        }
        f = s.flush(&ws, Duration::from_secs(3));
    }
    assert_eq!((&f["ok"], &f["left"], &f["conflicts"]), (&json!(false), &json!(1), &json!(0)), "{f}");
    assert!(f["error"].as_str().unwrap().contains("cannot") || f["error"].as_str().unwrap().contains("wait until"), "{f}");
    assert!(s.status(fx.root())["last_error"].as_str().unwrap().contains("wait until"));
    assert_eq!(fx.read("people.jsonl").matches("\"0005\"").count(), 1);
    std::fs::write(&source, whole).unwrap();
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["conflicts"]), (&json!(true), &json!(1)), "{f}");
    assert_eq!(fx.read("people.jsonl").matches("\"0005\"").count(), 1, "theirs stays");
}

/// While such an event waits nobody can read the workspace: it does not wait long.
#[test]
fn a_workspace_that_two_events_broke_is_whole_again_soon() {
    let fx = fixture(false);
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    let ms = Duration::from_millis;
    assert!(ws.set_scheduler(seogo::idle::Scheduler::new(seogo::idle::Settings { quiet: ms(200), max_delay: ms(4000), full_check: LONG, watch: true })));
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    seogo::watch::start(&ws, None);
    let c = common::hr();
    let swap = |ws: &Workspace, id: &str| write::node_update(ws, id, None, obj(json!({"name": "Cy"})), Map::new(), &opts(&c, "node_update", None));
    swap(&ws, "0003").unwrap();
    hire(&ws, "eve", "\u{1f989}").unwrap();
    std::thread::sleep(ms(1500));
    assert_eq!(s.status(fx.root())["waiting"], 2, "own writes have time");
    // two leads in one team: with ours, or without
    let theirs = "{\"date\": \"2026-01-05\", \"op\": \"hire\", \"id\": \"0005\", \"folder\": \"0005-ann\", \"team\": \"02\", \"lead\": false, \"tag\": \"\u{1f41d} [Ops\u{b7}Eng] Ann\", \"name\": \"Ann\"}\n";
    fx.write("people/0005-ann/PROFILE.md", "# Ann\n\n- Emoji: \u{1f41d}\n");
    fx.write("people.jsonl", &(fx.read("people.jsonl") + theirs));
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while saver::conflicts(fx.root()).is_empty() || s.status(fx.root())["waiting"] != 0 {
        assert!(std::time::Instant::now() < end, "{}", s.status(fx.root()));
        std::thread::sleep(ms(20));
    }
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while !ws.snapshot().is_ok_and(|s| s.graph.load_errors.is_empty()) {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(ms(20));
    }
    assert!(fx.read("people.jsonl").contains("\"Cy\""));
}

#[test]
fn big_files_and_no_texts_are_answered_when_they_are_saved() {
    let fx = fixture(false);
    fx.write("inbox/most.txt", &"x".repeat(1 << 20));
    fx.write("inbox/more.txt", &"x".repeat((1 << 20) + 1));
    std::fs::write(fx.root().join("inbox/image.png"), [0x89, b'P', 0xff, 0]).unwrap();
    fx.write(
        "seogo.toml",
        &fx.read("seogo.toml")
            .replace("docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }", "docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }\npurge = [\"room\"]"),
    );
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    let take = |file: &str| {
        let source = format!("inbox/{file}");
        write::resource_register(
            &ws,
            &RegisterArgs { owner: "0001", kind: "file", path: None, source: Some(&source), description: file },
            &opts(&c, "resource_register", None),
        )
        .unwrap()
    };
    let here = |file: &str| fx.root().join("people/0001-ada/files").join(file).exists();
    let v = take("most.txt");
    assert_eq!((&v["status"], &v["saved"], here("most.txt")), (&json!("accepted"), &json!(false), false), "{v}");
    for file in ["more.txt", "image.png"] {
        let v = take(file);
        assert_eq!((&v["status"], &v["saved"], here(file)), (&json!("saved"), &json!(true), true), "{v}");
        assert!(v["op"].is_null() && v["id"].is_string(), "{v}");
        // the list had a line that waited: it came first
        assert!(here("most.txt") && fx.read("resources.jsonl").contains(file));
    }
    // what is to be gone does not stay in the log of answered writes
    let id = |file: &str| {
        let v = write::resource_list(&ws, None, None, None).unwrap();
        v["resources"].as_array().unwrap().iter().find(|r| r["description"] == file).unwrap()["id"].as_str().unwrap().to_string()
    };
    let v = write::resource_delete(&ws, &id("most.txt"), "gone", true, &opts(&c, "resource_delete", None)).unwrap();
    assert_eq!((&v["status"], here("most.txt")), (&json!("saved"), false), "{v}");
    let v = write::node_delete(&ws, "02", Some("room"), "gone", true, &opts(&c, "node_end", None)).unwrap();
    assert_eq!((&v["status"], fx.root().join("rooms/02-ops.md").exists()), (&json!("saved"), false), "{v}");
    let v = write::node_update(&ws, "0001", None, obj(json!({"name": "Ada Lovelace"})), Map::new(), &opts(&c, "node_update", None)).unwrap();
    assert_eq!((&v["note"], &v["status"]), (&json!("nothing to change"), &json!("saved")));
    assert_eq!(s.unwrap().flush(&ws, PATIENCE)["saved"], 0);
}

#[test]
fn an_approval_of_a_departure_is_used_once_also_after_a_kill() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    let end = |ws: &Workspace, confirm: Option<&str>| write::node_delete(ws, "0002", None, "moved on", false, &opts(&c, "node_end", confirm));
    let code = end(&ws, None).unwrap()["confirm"].as_str().unwrap().to_string();
    assert!(end(&ws, Some(&code)).unwrap_err().contains("approve"));
    seogo::approval::approve(fx.root(), &code).unwrap();
    let file = std::fs::read_dir(fx.root().join(".seogo/local/approvals")).unwrap().next().unwrap().unwrap().path();
    let kept = std::fs::read(&file).unwrap();
    assert_eq!(end(&ws, Some(&code)).unwrap()["status"], "accepted");
    // killed before the file of the code was gone
    std::fs::write(&file, &kept).unwrap();
    s.unwrap().stop(&ws, Duration::ZERO);
    let (ws, s) = open(fx.root(), true);
    assert!(!file.exists(), "used, whatever its file says");
    let s = s.unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    // she comes back: the same departure needs a new approval
    write::node_restore(&ws, "0002", None, Map::new(), &opts(&c, "node_restore", None)).unwrap();
    assert!(end(&ws, Some(&code)).is_err() || end(&ws, Some(&code)).unwrap()["confirmation_required"].is_string());
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    assert_eq!(fx.read("people.jsonl").matches("\"leave\", \"id\": \"0002\"").count(), 1);
}

// ---------------------------------------------------------------- killed

const ROOT: &str = "SEOGO_TEST_NODE_ROOT";
const POINT: &str = "SEOGO_TEST_NODE_POINT";

/// The process that is killed. Prints a line for each answer.
#[test]
fn killed_child() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    let (point, at) = point.split_once('@').unwrap();
    for n in 1..=STEPS {
        if at == n.to_string() {
            fault::die_at(point);
        }
        step(&ws, n).unwrap();
        println!("answered {n}");
    }
    if point == "answered" {
        seogo::txn::fault::end_now();
    }
    fault::die_at(point);
    s.unwrap().flush(&ws, PATIENCE);
    // the last points are after the last answer
    std::thread::sleep(Duration::from_secs(20));
}

#[test]
fn a_kill_at_any_point_leaves_the_nodes_of_the_answered_writes() {
    let points = [
        "log_half@5",
        "log_synced@5",
        "accepted@10",
        "answered@0",
        "save_begin@0",
        "txn_staging@0",
        "txn_audited@0",
        "txn_renaming@0",
        "txn_committed@0",
        "save_files@0",
        "save_answers@0",
        "save_noted@0",
    ];
    // what the files are after so many writes
    let fx = fixture(true);
    let (ws, _) = open(fx.root(), false);
    let mut want = vec![files(fx.root())];
    for n in 1..=STEPS {
        step(&ws, n).unwrap();
        want.push(files(fx.root()));
    }
    for some in points.chunks(4) {
        std::thread::scope(|t| {
            for p in some {
                let want = &want;
                t.spawn(move || killed_at(p, want));
            }
        });
    }
}

fn killed_at(point: &str, want: &[BTreeMap<String, String>]) {
    let fx = fixture(true);
    let child = |test: &str| {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--nocapture", "--test-threads=1"]).env(ROOT, fx.root()).env(POINT, point);
        c.output().unwrap()
    };
    let out = child("killed_child");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let bad = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && !said.contains("panicked") && !bad.contains("panicked"), "{point}: {said}{bad}");
    let answered = (1..=STEPS).filter(|n| said.contains(&format!("answered {n}\n")) || said.contains(&format!("answered {n}\r"))).count();
    // first a command that only reads: it has neither the log nor the files put right
    let only_read = child("a_reader_after_the_kill");
    let seen = String::from_utf8_lossy(&only_read.stdout).to_string();
    assert!(only_read.status.success(), "{point}: {seen}{}", String::from_utf8_lossy(&only_read.stderr));
    let out = child("after_the_kill");
    let after = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{point}: {after}{}", String::from_utf8_lossy(&out.stderr));
    let now = files(fx.root());
    let line = |t: &str, name: &str| t.lines().find_map(|l| l.split_once(name)).map(|(_, v)| v.trim().to_string());
    assert!(line(&seen, "seen: ").is_some() && line(&seen, "seen: ") == line(&after, "seen: "), "{point}: a reader saw something else: {seen}\n{after}");
    let count = want.iter().position(|w| *w == now).unwrap_or_else(|| panic!("{point}: {now:?}"));
    assert!(count == answered || (count == answered + 1 && !point.starts_with("log_half")), "{point}: {count} of {answered}");
}

/// The two lists and the nodes, as whoever reads sees them, for [`killed_at`].
fn said(ws: &Workspace) {
    let s = ws.snapshot().unwrap();
    let mut all = String::new();
    for list in ["people.jsonl", "resources.jsonl"] {
        let text = ws.read_file(list).unwrap().map(|t| String::from_utf8(t).unwrap()).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.iter().collect::<BTreeSet<_>>().len(), lines.len(), "a line of {list} is there twice: {text}");
        all += &text;
    }
    assert!(s.graph.load_errors.is_empty(), "{:?}", s.graph.load_errors);
    s.graph.nodes.iter().for_each(|n| all += &format!("{} {} {:?}", n.ty, n.id, n.fields));
    println!("\nseen: {}", all.replace('\n', " | "));
}

/// A process that does not have the log and saves nothing (`seogo check`, `get`).
#[test]
fn a_reader_after_the_kill() {
    let (Ok(root), Ok(_)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let before = files(&root);
    let (ws, _) = open(&root, false);
    said(&ws);
    assert_eq!(files(&root), before, "reading saves nothing");
}

/// Writes are saved while another process reads: at the start of its load, after it
/// looked which writes wait. It sees each line once all the same.
#[test]
fn a_reader_beside_the_one_that_saves_sees_each_line_once() {
    let fx = fixture(true);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let (other, _) = open(fx.root(), false);
    for (n, (slug, emoji)) in [("eve", "\u{1f989}"), ("fay", "\u{1f995}")].into_iter().enumerate() {
        hire(&ws, slug, emoji).unwrap();
        let (its, saver) = (ws.clone(), s.clone());
        fault::on("load_begin", move || assert_eq!(saver.flush(&its, PATIENCE)["saved"], 1));
        let now = other.snapshot().unwrap();
        assert!(now.graph.load_errors.is_empty(), "{slug}: {:?}", now.graph.load_errors);
        assert_eq!(now.graph.nodes.iter().filter(|x| x.id == ["0005", "0006"][n]).count(), 1, "{slug}");
        assert_eq!(s.status(fx.root())["waiting"], 0, "it was not saved meanwhile");
    }
    s.stop(&ws, PATIENCE);
}

/// The process after the killed one: it sees every line once from the start, goes
/// on with the numbers, and saves what it finds, twice.
#[test]
fn after_the_kill() {
    let (Ok(root), Ok(_)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    let s = s.unwrap();
    let list = || String::from_utf8(ws.read_file("people.jsonl").unwrap().unwrap()).unwrap();
    let nodes = || {
        let s = ws.snapshot().unwrap();
        assert!(s.graph.load_errors.is_empty(), "{:?}", s.graph.load_errors);
        s.graph.nodes.iter().map(|n| format!("{} {} {:?}", n.ty, n.id, n.fields)).collect::<Vec<_>>()
    };
    said(&ws);
    let seen = (list(), nodes());
    let mut lines: Vec<&str> = seen.0.lines().collect();
    let all = lines.len();
    lines.sort();
    lines.dedup();
    assert_eq!(lines.len(), all, "{}", seen.0);
    for _ in 0..2 {
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        assert_eq!((list(), nodes()), seen);
    }
    assert!(saver::conflicts(&root).is_empty() && seogo::txn::leftovers(&root).is_empty());
    s.stop(&ws, PATIENCE);
}
