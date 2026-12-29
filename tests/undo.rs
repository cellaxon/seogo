//! Undoing a write (`workspace_undo`).

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use seogo::perms::Caller;
use seogo::requests::{self, Request, Start};
use seogo::resources::{self, Change, From, Many};
use seogo::saver::{PATIENCE, Saver, Settings};
use seogo::store::Workspace;
use seogo::txn::fault;
use seogo::wiki::{self, PageMove, WriteOpts};
use seogo::write::{self, Opts, RegisterArgs};
use seogo::{tools, undo};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(3600);

/// When a write is in the files: at once, when everything is over, or after
/// each write was answered.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    AtOnce,
    Waits,
    Saved,
}
use Mode::*;

struct Room {
    saver: Option<Arc<Saver>>,
    ws: Arc<Workspace>,
    mode: Mode,
    /// Last: its folder goes when nothing in it is open any more.
    fx: common::Fx,
}

/// The fixture, where nothing needs the owner and events have a time and an id
/// (`stamped`) or not.
fn room_with(mode: Mode, stamped: bool, change: impl Fn(String) -> String) -> Room {
    let fx = common::fixture();
    let mut cfg = fx.read("seogo.toml").replace("confirm = [\"node_update:replace\", \"node_end\"]", "confirm = []");
    if stamped {
        cfg = cfg.replacen("order = \"date\"\n", "order = \"date\"\nrecorded = \"recorded\"\nevent_id = \"event\"\n", 1);
    }
    fx.write("seogo.toml", &change(cfg));
    fx.write("inbox/plan.txt", "The plan.\n");
    fx.write("inbox/other.txt", "Another plan.\n");
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    let saver = (mode != AtOnce).then(|| Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap());
    Room { fx, ws, saver, mode }
}

fn room(mode: Mode) -> Room {
    room_with(mode, true, |c| c)
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn o(c: &Caller) -> WriteOpts<'_> {
    WriteOpts { caller: c, dry_run: false, confirm: None }
}

impl Room {
    fn flush(&self) {
        if let Some(s) = &self.saver {
            let f = s.flush(&self.ws, PATIENCE);
            assert_eq!(f["ok"], true, "{f}");
        }
    }

    /// One write under a number of its own, as a server makes it.
    fn try_once(&self, f: impl FnOnce(&Workspace) -> Result<Value, String>) -> Result<Value, String> {
        let r = Request::new(&requests::new_id(), "test", &Map::new()).unwrap();
        let Start::Run(t) = requests::start(&self.ws, &r).unwrap() else { panic!("a new number") };
        let v = match f(&self.ws) {
            Ok(v) => serde_json::from_str(&t.finish(false, &v.to_string())).unwrap(),
            Err(e) => {
                t.finish(true, "{}");
                return Err(e);
            }
        };
        if self.mode == Saved {
            self.flush();
        }
        Ok(v)
    }

    fn once(&self, f: impl FnOnce(&Workspace) -> Result<Value, String>) -> Value {
        let v = self.try_once(f).unwrap();
        if self.mode != AtOnce && v["path"].is_null() && v["note"].is_null() {
            assert!(v["status"] == "accepted" || v["status"] == "saved", "{v}");
        }
        v
    }

    fn try_undo(&self, id: &Value) -> Result<Value, String> {
        self.try_once(|ws| undo::undo(ws, id.as_str().unwrap(), &o(&common::hr())))
    }

    fn undo(&self, id: &Value) -> Value {
        self.try_undo(id).unwrap()
    }

    /// The last writes of the room, the newest first.
    fn recent(&self) -> Vec<Value> {
        undo::recent(&self.ws, "HR", |_, _| true).unwrap()["writes"].as_array().unwrap().clone()
    }

    /// Everything that is there for a reader: what is archived is not, but for
    /// the resources, where an old path may be used again.
    fn view(&self) -> BTreeMap<String, String> {
        let s = self.ws.snapshot().unwrap();
        assert!(s.graph.load_errors.is_empty(), "{:?}", s.graph.load_errors);
        let mut out = BTreeMap::new();
        for n in s.graph.nodes.iter().filter(|n| n.ty == "person" || n.get_str("status") == "active") {
            // every write adds a line to the log
            if n.ty == "memory" || n.id == "wiki/log" || (n.ty == "person" && n.get_str("status") == "left") {
                continue;
            }
            // null says the same as nothing; a resource has the day of its last line
            let fields: BTreeMap<_, _> = n.fields.iter().filter(|(k, v)| !k.starts_with('_') && !v.is_null() && *k != "date").collect();
            out.insert(format!("{} {}", n.ty, n.id), serde_json::to_string(&fields).unwrap());
            for d in n.docs.iter().filter(|d| !d.path.is_empty()) {
                out.insert(d.path.clone(), String::from_utf8_lossy(&self.ws.read_file(&d.path).unwrap().unwrap_or_default()).into_owned());
            }
        }
        for m in tools::memory_list(&self.ws, None, &Default::default()).unwrap()["items"].as_array().unwrap() {
            let known = json!([m["text"], m["tags"], m["expires"]]);
            out.insert(format!("memory {} {}", m["owner"], m["text"]), known.to_string());
        }
        out
    }
}

fn node_opts<'a>(c: &'a Caller, tool: &'a str) -> Opts<'a> {
    Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

fn hire(ws: &Workspace, slug: &str, emoji: &str) -> Result<Value, String> {
    let fields = obj(json!({"team": "02", "lead": false, "tag": format!("{emoji} [Ops\u{b7}Eng] {slug}"), "name": slug, "slug": slug}));
    write::node_create(ws, "person", fields, obj(json!({"NOTES.md": format!("# Notes\n\n{slug} is new.\n")})), &node_opts(&common::hr(), "node_create"))
}

fn person(ws: &Workspace, tool: &'static str, id: &str, fields: Value, docs: Value) -> Result<Value, String> {
    let c = common::hr();
    let o = node_opts(&c, tool);
    match tool {
        "node_update" => write::node_update(ws, id, None, obj(fields), obj(docs), &o),
        "node_end" => write::node_delete(ws, id, None, "moved on", false, &o),
        "node_restore" => write::node_restore(ws, id, None, obj(fields), &o),
        "node_suspend" => write::node_suspend(ws, id, None, "leave", false, &o),
        "node_resume" => write::node_suspend(ws, id, None, "", true, &o),
        _ => unreachable!(),
    }
}

fn resource(ws: &Workspace, kind: &str) -> String {
    let v = write::resource_list(ws, None, Some(kind), Some("all")).unwrap();
    v["resources"][0]["id"].as_str().unwrap().into()
}

fn memory(ws: &Workspace, text: &str) -> String {
    let v = tools::memory_list(ws, None, &Default::default()).unwrap();
    v["items"].as_array().unwrap().iter().find(|m| m["text"] == text).unwrap()["id"].as_str().unwrap().into()
}

fn add_memory(ws: &Workspace, text: &str) -> Result<Value, String> {
    let c = common::hr();
    let tags = ["history".to_string()];
    tools::memory_add(
        ws,
        tools::NewMemory { owner: "0001", text, tags: &tags, date: Some("2026-01-05"), expires: Some("2099-01-01"), caller: Some(&c), ..Default::default() },
    )
}

type Step = (&'static str, fn(&Workspace) -> Result<Value, String>);

/// Every kind of write, each on what the ones before it left.
fn steps() -> Vec<Step> {
    vec![
        ("hire", |ws| hire(ws, "eve", "\u{1f989}")),
        ("fields and a doc", |ws| {
            person(ws, "node_update", "0002", json!({"tag": "\u{1f43b} [Dev\u{b7}Ops] Bora", "phone": "12"}), json!({"NOTES.md": "# Notes\n\nMoved.\n"}))
        }),
        ("a field cleared", |ws| person(ws, "node_update", "0002", json!({"phone": "-"}), json!({}))),
        ("only a doc", |ws| person(ws, "node_update", "0001", json!({}), json!({"NOTES.md": "# Notes\n\nLikes 42% tea.\n"}))),
        ("suspend", |ws| person(ws, "node_suspend", "0002", json!({}), json!({}))),
        ("resume", |ws| person(ws, "node_resume", "0002", json!({}), json!({}))),
        ("suspend again", |ws| person(ws, "node_suspend", "0002", json!({}), json!({}))),
        ("end while asleep", |ws| person(ws, "node_end", "0002", json!({}), json!({}))),
        ("restore with fields", |ws| person(ws, "node_restore", "0002", json!({"name": "Bora K"}), json!({}))),
        ("link", |ws| {
            let c = common::hr();
            let a = RegisterArgs { owner: "0001", kind: "avatar", path: Some("people/0001-ada/NOTES.md"), source: None, description: "her notes" };
            write::resource_register(ws, &a, &node_opts(&c, "resource_register"))
        }),
        ("copy", |ws| {
            let c = common::hr();
            let a = RegisterArgs { owner: "0001", kind: "file", path: None, source: Some("inbox/plan.txt"), description: "a plan" };
            write::resource_register(ws, &a, &node_opts(&c, "resource_register"))
        }),
        ("describe", |ws| write::resource_update(ws, &resource(ws, "avatar"), Some("notes"), None, &node_opts(&common::hr(), "resource_update"))),
        ("replace", |ws| write::resource_update(ws, &resource(ws, "file"), None, Some("inbox/other.txt"), &node_opts(&common::hr(), "resource_update"))),
        ("archive a resource", |ws| write::resource_delete(ws, &resource(ws, "file"), "old", false, &node_opts(&common::hr(), "resource_delete"))),
        ("new page", |ws| wiki::page_create(ws, "Delta Plan", "See [[Alpha]].", None, &o(&common::hr()))),
        ("page", |ws| wiki::page_update(ws, "Alpha", "---\ntitle: Alpha\n---\n\n# Alpha\n\nSee [[Delta Plan]] and [it](delta-plan.md).\n", &o(&common::hr()))),
        ("move", |ws| wiki::page_move(ws, "Delta Plan", &PageMove { dir: Some("plans"), slug: Some("delta"), ..Default::default() }, &o(&common::hr()))),
        ("archive a page", |ws| wiki::page_archive(ws, "Beta", "old", &o(&common::hr()))),
        ("source", |ws| wiki::ingest(ws, "Report 7", "Numbers.", None, &o(&common::hr()))),
        ("remember", |ws| add_memory(ws, "Tea at four.")),
        ("correct", |ws| tools::memory_update(ws, &memory(ws, "Tea at four."), "Tea at five.", false, Some(&common::hr()))),
        ("forget", |ws| tools::memory_forget(ws, &memory(ws, "Tea at five."), "sold", false, Some(&common::hr()))),
    ]
}

#[track_caller]
fn same(is: &BTreeMap<String, String>, want: &BTreeMap<String, String>, when: &str) {
    let other = |a: &BTreeMap<String, String>, b: &BTreeMap<String, String>| {
        a.iter().filter(|(k, v)| b.get(*k) != Some(v)).map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>()
    };
    assert!(is == want, "{when}\n is: {:#?}\n should be: {:#?}", other(is, want), other(want, is));
}

/// Each write is undone, done again by undoing the undo, and all of it is what
/// was there before and after; also after a restart, from the files alone.
fn there_and_back(mode: Mode, stamped: bool, change: impl Fn(String) -> String) {
    let r = room_with(mode, stamped, change);
    // from here on the index is seogo's
    r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\nMore.\n", &o(&common::hr())));
    for (name, step) in steps() {
        let before = r.view();
        let done = r.once(step);
        assert!(done["undo_note"].is_null(), "{name}: {done}");
        if name == "source" {
            // the index gets a source with the next page only
            let index = |v: BTreeMap<String, String>| v.into_iter().filter(|(k, _)| k != "wiki/index.md").collect();
            let after: BTreeMap<_, _> = index(r.view());
            let undone = r.undo(&done["request_id"]);
            same(&index(r.view()), &index(before), "undone");
            r.undo(&undone["request_id"]);
            same(&index(r.view()), &after, "done again");
            continue;
        }
        let after = r.view();
        let undone = r.undo(&done["request_id"]);
        assert_eq!(undone["undone"]["id"], done["request_id"], "{name}: {undone}");
        same(&r.view(), &before, &format!("{mode:?} {name}: undone"));
        let e = r.try_undo(&done["request_id"]).unwrap_err();
        assert!(e.starts_with("cannot undo") && e.ends_with("nothing was changed"), "{name}: {e}");
        let again = r.undo(&undone["request_id"]);
        same(&r.view(), &after, &format!("{mode:?} {name}: done again"));
        // and once more
        r.undo(&again["request_id"]);
        same(&r.view(), &before, &format!("{mode:?} {name}: undone again"));
        let last = &r.recent()[0]["id"];
        r.undo(&last.clone());
        same(&r.view(), &after, &format!("{mode:?} {name}"));
    }
    r.flush();
    let fresh = Room { ws: Arc::new(Workspace::open(r.fx.root(), None).unwrap()), saver: None, mode: AtOnce, fx: common::fixture() };
    assert_eq!(fresh.view(), r.view());
}

#[test]
fn every_write_goes_back_and_forth_at_once() {
    there_and_back(AtOnce, true, |c| c);
}

#[test]
fn every_write_goes_back_and_forth_without_times_in_the_log() {
    there_and_back(AtOnce, false, |c| c);
}

#[test]
fn every_write_goes_back_and_forth_while_it_waits() {
    there_and_back(Waits, true, |c| c);
}

#[test]
fn every_write_goes_back_and_forth_after_it_was_saved() {
    there_and_back(Saved, true, |c| c);
}

fn sqlite(c: String) -> String {
    c.replace("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"memory.db\"")
}

#[test]
fn memory_in_a_database_and_memory_changed_in_place() {
    for mode in [AtOnce, Saved] {
        there_and_back(mode, true, sqlite);
    }
    for mode in [AtOnce, Waits] {
        there_and_back(mode, true, |c| c.replace("[memory]\n", "[memory]\nupdate_mode = \"replace\"\n"));
    }
}

/// All files of the workspace but seogo's own.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let (mut out, mut dirs) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            let rel = seogo::util::rel(root, &p);
            if rel == ".seogo" || rel == ".git" || rel.ends_with(".locks") {
                continue;
            }
            if p.is_dir() {
                dirs.push(p);
            } else {
                out.insert(rel, std::fs::read(p).unwrap());
            }
        }
    }
    out
}

/// It is refused for this reason, and no file is another one after it.
fn refused(r: &Room, id: &Value, why: &str) {
    r.flush();
    let before = tree(r.fx.root());
    let e = r.try_undo(id).unwrap_err();
    assert!(e.contains(why) && e.contains("nothing was changed"), "{e}");
    r.flush();
    assert_eq!(tree(r.fx.root()), before);
    let v = r.recent().into_iter().find(|v| v["id"] == *id).unwrap();
    assert!(v["can_undo"] == false && v["why_not"].as_str().unwrap().contains(why), "{v}");
}

const ALPHA: &str = "wiki/pages/alpha.md";

#[test]
fn what_was_changed_since_stays() {
    for mode in [AtOnce, Waits] {
        let r = room(mode);
        let c = common::hr();
        // a page: another write, then a person
        let a = r.once(|ws| wiki::page_update(ws, "Alpha", "# Alpha\n\nOne.\n", &o(&c)));
        let b = r.once(|ws| wiki::page_update(ws, "Alpha", "# Alpha\n\nTwo.\n", &o(&c)));
        refused(&r, &a["request_id"], "wiki/pages/alpha.md was changed again");
        r.fx.write(ALPHA, "# Alpha\n\nBy hand.\n");
        refused(&r, &b["request_id"], "wiki/pages/alpha.md was changed again");
        // the same field; another field of the same person does not matter
        let a = r.once(|ws| person(ws, "node_update", "0002", json!({"phone": "1"}), json!({})));
        r.once(|ws| person(ws, "node_update", "0002", json!({"desk": "7"}), json!({})));
        r.once(|ws| person(ws, "node_update", "0002", json!({"phone": "2"}), json!({})));
        refused(&r, &a["request_id"], "phone of person 0002 was changed again");
        r.once(|ws| person(ws, "node_update", "0002", json!({"phone": "1"}), json!({})));
        r.undo(&a["request_id"]);
        let s = r.ws.snapshot().unwrap();
        let n = &s.graph.nodes[s.graph.node("person", "0002").unwrap()];
        assert_eq!((n.get_str("phone").as_str(), n.get_str("desk").as_str()), ("", "7"));
        // somebody works in the folder of a new person
        let a = r.once(|ws| hire(ws, "eve", "\u{1f989}"));
        r.once(|ws| person(ws, "node_update", "0005", json!({}), json!({"NOTES.md": "# Notes\n\nHers.\n"})));
        refused(&r, &a["request_id"], "node_end archives it");
        // one of several files: none of them goes back
        let a = r.once(|ws| wiki::page_move(ws, "Beta", &PageMove { slug: Some("bee"), ..Default::default() }, &o(&c)));
        assert_eq!(a["links_updated"], json!([]), "{a}");
        r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\n[b](bee.md)\n", &o(&c)));
        let back = r.once(|ws| wiki::page_move(ws, "Beta", &PageMove { slug: Some("beta"), ..Default::default() }, &o(&c)));
        assert!(back["links_updated"].to_string().contains("gamma.md"), "{back}");
        r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\nNo link.\n", &o(&c)));
        refused(&r, &back["request_id"], "wiki/pages/gamma.md was changed again");
        // an entry of the memory
        let a = r.once(|ws| add_memory(ws, "Tea at four."));
        r.once(|ws| tools::memory_update(ws, &memory(ws, "Tea at four."), "Tea at five.", false, Some(&c)));
        refused(&r, &a["request_id"], "was changed again");
        let f = r.once(|ws| tools::memory_forget(ws, &memory(ws, "Tea at five."), "sold", false, Some(&c)));
        let e = &tools::memory_list(&r.ws, None, &tools_filter()).unwrap()["items"];
        let date = e.as_array().unwrap().iter().find(|m| m["text"] == "Tea at five.").unwrap()["date"].as_str().unwrap().to_string();
        r.once(|ws| tools::memory_add(ws, tools::NewMemory { owner: "0001", text: "Tea at five.", date: Some(&date), caller: Some(&c), ..Default::default() }));
        assert!(r.try_undo(&f["request_id"]).unwrap_err().contains("has the same text already"));
    }
}

/// A log without times is read in the order of its lines: writes and undos have
/// to be saved in the order they were answered, all of them in one go.
#[test]
fn an_undo_that_waits_keeps_its_place_among_the_writes() {
    let r = room_with(Waits, false, |c| c);
    let phone = || {
        let s = r.ws.snapshot().unwrap();
        s.graph.nodes[s.graph.node("person", "0002").unwrap()].get_str("phone").to_string()
    };
    for n in ["1", "2"] {
        let v = r.once(|ws| person(ws, "node_update", "0002", json!({"phone": n}), json!({})));
        r.undo(&v["request_id"]);
    }
    r.once(|ws| person(ws, "node_update", "0002", json!({"phone": "3"}), json!({})));
    assert_eq!(phone(), "3");
    r.flush();
    let lines = r.fx.read("people.jsonl");
    let said: Vec<Value> =
        lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).filter(|v| v.get("phone").is_some()).map(|v| v["phone"].clone()).collect();
    assert_eq!(said, [json!("1"), json!(null), json!("2"), json!(null), json!("3")], "{lines}");
    assert_eq!(phone(), "3");
}

fn tools_filter() -> seogo::memory::ListFilter {
    seogo::memory::ListFilter { status: Some("all".into()), ..Default::default() }
}

/// A page written after the move links to the new path: it follows the page back.
#[test]
fn a_moved_page_takes_new_links_back() {
    for mode in [AtOnce, Waits] {
        let r = room(mode);
        let c = common::hr();
        let v = r.once(|ws| wiki::page_move(ws, "Beta", &PageMove { slug: Some("bee"), ..Default::default() }, &o(&c)));
        r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\n[b](bee.md)\n", &o(&c)));
        let u = r.undo(&v["request_id"]);
        r.flush();
        assert!(!r.fx.root().join("wiki/pages/bee.md").exists() && r.fx.read("wiki/pages/gamma.md").contains("[b](beta.md)"), "{u}");
        let (log, index) = (r.fx.read("wiki/log.md"), r.fx.read("wiki/index.md"));
        assert!(!log.contains("(pages/bee.md)") && log.contains(" undo [") && index.contains("pages/beta.md") && !index.contains("bee.md"), "{log}\n{index}");
    }
}

#[test]
fn a_write_that_was_kept_aside_is_for_write_resolve() {
    let r = room(Waits);
    let c = common::hr();
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nOurs.\n", &o(&c)));
    r.fx.write("wiki/pages/beta.md", "# Beta\n\nTheirs.\n");
    assert_eq!(r.saver.as_ref().unwrap().flush(&r.ws, PATIENCE)["set_aside"], 1);
    let e = r.try_undo(&v["request_id"]).unwrap_err();
    assert!(e.contains("write_resolve") && e.contains("nothing was changed"), "{e}");
    assert_eq!(r.fx.read("wiki/pages/beta.md"), "# Beta\n\nTheirs.\n");
    // and an undo is kept aside like any other write
    let v = r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\nOurs.\n", &o(&c)));
    r.flush_all();
    r.undo(&v["request_id"]);
    r.fx.write("wiki/pages/gamma.md", "# Gamma\n\nTheirs.\n");
    assert_eq!(r.saver.as_ref().unwrap().flush(&r.ws, PATIENCE)["set_aside"], 1);
    assert_eq!(r.fx.read("wiki/pages/gamma.md"), "# Gamma\n\nTheirs.\n");
    assert_eq!(seogo::saver::conflicts(r.fx.root()).len(), 2);
}

impl Room {
    fn flush_all(&self) {
        self.saver.as_ref().unwrap().flush(&self.ws, PATIENCE);
    }

    fn state(&self, of: &str) -> std::path::PathBuf {
        common::isolate_state().join("state").join(of).join(seogo::server::instance_key(self.fx.root()))
    }

    /// What the records of this workspace hold.
    fn kept(&self) -> String {
        let all = std::fs::read_dir(self.state("undo")).into_iter().flatten().map(|e| std::fs::read(e.unwrap().path()).unwrap());
        all.map(|b| String::from_utf8_lossy(&b).into_owned()).collect()
    }
}

/// The write counts all the same; its answer says that it cannot be undone.
#[test]
fn what_cannot_be_undone_says_so_at_once() {
    let r = room(AtOnce);
    let c = common::hr();
    let note = |v: &Value, why: &str| {
        assert!(v["ok"] == true && v["undo_note"].as_str().is_some_and(|n| n.contains(why)), "{v}");
        refused(&r, &v["request_id"], why);
    };
    // text of a person that looks like a secret is not kept anywhere
    r.fx.write("wiki/pages/gamma.md", "# Gamma\n\npasscode: 1234\n");
    let v = r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\nClean.\n", &o(&c)));
    note(&v, "looks like a secret");
    r.fx.write("wiki/pages/gamma.md", &format!("# Gamma\n\n{}\n", "long ".repeat(250_000)));
    let v = r.once(|ws| wiki::page_update(ws, "Gamma", "# Gamma\n\nShort.\n", &o(&c)));
    note(&v, "too big");
    let a = RegisterArgs { owner: "0001", kind: "file", path: None, source: Some("inbox/plan.txt"), description: "a plan" };
    let v = r.once(|ws| write::resource_register(ws, &a, &node_opts(&c, "resource_register")));
    std::fs::write(r.fx.root().join("inbox/image.png"), [0x89, 0xff]).unwrap();
    let id = v["id"].as_str().unwrap();
    let v = r.once(|ws| write::resource_update(ws, id, None, Some("inbox/image.png"), &node_opts(&c, "resource_update")));
    note(&v, "is no text file");
    assert!(!r.kept().contains("1234") && !r.kept().contains("long long"));

    // the record cannot be made: a full disk, no rights
    fault::set("undo_record");
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&c)));
    assert!(v["ok"] == true && v["undo_note"].as_str().unwrap().contains("could not be kept"), "{v}");
    assert!(r.fx.read("wiki/pages/beta.md").contains("New."));
    assert!(r.try_undo(&v["request_id"]).unwrap_err().contains("not found among the writes of this computer"));
    // the number is as good as any
    let again = Request::new(v["request_id"].as_str().unwrap(), "test", &Map::new()).unwrap();
    assert!(matches!(requests::start(&r.ws, &again).unwrap(), Start::Done(a) if a.contains("undo_note")));
}

#[test]
fn a_purge_takes_the_kept_texts_with_it() {
    let r = room(AtOnce);
    let c = common::hr();
    let a = RegisterArgs { owner: "0001", kind: "file", path: None, source: Some("inbox/plan.txt"), description: "a plan" };
    let v = r.once(|ws| write::resource_register(ws, &a, &node_opts(&c, "resource_register")));
    let id = v["id"].as_str().unwrap();
    let u = r.once(|ws| write::resource_update(ws, id, None, Some("inbox/other.txt"), &node_opts(&c, "resource_update")));
    let page = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&c)));
    assert!(r.kept().contains("The plan."));
    let p = r.once(|ws| write::resource_delete(ws, id, "wrong file", true, &node_opts(&c, "resource_delete")));
    assert!(p["undo_note"].as_str().unwrap().contains("for good"), "{p}");
    assert!(!r.kept().contains("The plan."));
    for v in [&v, &u] {
        refused(&r, &v["request_id"], "purged");
    }
    refused(&r, &p["request_id"], "for good");
    r.undo(&page["request_id"]);
}

/// Also when nobody has removed its record yet.
#[test]
fn a_write_older_than_a_week_is_not_undone() {
    let r = room(AtOnce);
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&common::hr())));
    let aged = |days: u64| {
        for e in std::fs::read_dir(r.state("undo")).unwrap() {
            let f = std::fs::File::options().write(true).open(e.unwrap().path()).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 86_400 + 60)).unwrap();
        }
    };
    aged(7);
    let e = r.try_undo(&v["request_id"]).unwrap_err();
    assert!(e.contains("older than 7 days") && e.contains("nothing was changed"), "{e}");
    assert!(undo::needs(&r.ws, v["request_id"].as_str().unwrap()).is_err());
    assert_eq!(r.recent(), Vec::<Value>::new());
    aged(6);
    assert_eq!(r.recent().len(), 1);
    r.undo(&v["request_id"]);
}

#[test]
fn a_write_that_failed_or_was_only_shown_is_not_in_the_list() {
    let r = room(AtOnce);
    let c = common::hr();
    let look = WriteOpts { caller: &c, dry_run: true, confirm: None };
    r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &look));
    fault::set("mark_committed");
    let e = r.try_once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&c)));
    assert!(e.is_err(), "{e:?}");
    assert_eq!(r.recent(), Vec::<Value>::new());
    // the undo itself is shown first, too
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&c)));
    let id = v["request_id"].as_str().unwrap();
    let p = undo::undo(&r.ws, id, &look).unwrap();
    assert!(p["dry_run"] == true && p["files"].as_array().unwrap().iter().any(|f| f["path"] == "wiki/pages/beta.md"), "{p}");
    let m = r.once(|ws| add_memory(ws, "Tea at four."));
    let p = undo::undo(&r.ws, m["request_id"].as_str().unwrap(), &look).unwrap();
    assert!(p["dry_run"] == true && p["would_change"][0]["status"] == "archived", "{p}");
    assert!(r.fx.read("wiki/pages/beta.md").contains("New.") && r.recent().len() == 2);
}

/// What was there before is only in the records on this PC, not in the
/// workspace, which git and a mirror copy.
#[test]
fn committed_writes_are_undone_by_a_new_write_and_no_text_is_in_git() {
    let r = room(AtOnce);
    let c = common::hr();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(r.fx.root()).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?} {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "core.autocrlf", "true"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "first"]);
    r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNever committed.\n", &o(&c)));
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nCommitted.\n", &o(&c)));
    assert!(r.kept().contains("Never committed."));
    assert!(tree(r.fx.root()).values().all(|t| !String::from_utf8_lossy(t).contains("Never committed.")));
    let mut own = vec![r.fx.root().join(".seogo")];
    while let Some(d) = own.pop() {
        for p in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if p.is_dir() { own.push(p) } else { assert!(!String::from_utf8_lossy(&std::fs::read(&p).unwrap()).contains("Never committed."), "{p:?}") }
        }
    }
    assert!(seogo::write::commit(&r.ws, false).unwrap()["commit"].is_string());
    // as another checkout of the same commit has it
    r.fx.write("wiki/pages/beta.md", "# Beta\r\n\r\nCommitted.\r\n");
    r.undo(&v["request_id"]);
    assert_eq!(r.fx.read("wiki/pages/beta.md"), "# Beta\r\n\r\nNever committed.\r\n");
    assert!(seogo::write::commit(&r.ws, false).unwrap()["commit"].is_string());
    assert_eq!(git(&["show", "HEAD:wiki/pages/beta.md"]).trim_end(), "# Beta\n\nNever committed.");
    assert_eq!(git(&["rev-list", "--count", "HEAD"]).trim(), "3");
}

// ------------------------------------------------------------------ the tool

fn ok(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn no(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 1, "{tool}: {v} {err}");
    v["error"].clone()
}

#[test]
fn a_room_undoes_what_it_may_write_with_the_number_in_the_answer() {
    let fx = common::fixture();
    let cfg = fx
        .read("seogo.toml")
        .replace("[[permissions.rooms]]\nroom = \"HR\"", "[[permissions.rooms]]\nroom = \"Dev\"\nrole = \"member\"\n\n[[permissions.rooms]]\nroom = \"HR\"");
    fx.write("seogo.toml", &cfg);
    let (_s, _) = serve(&fx);
    let as_dev = |mut v: Value| {
        let t = seogo::perms::issue_room_token(&Workspace::open(fx.root(), None).unwrap().config().unwrap(), "Dev").unwrap();
        (v["room"], v["room_token"], v["actor"]) = (json!("Dev"), json!(t), json!("d"));
        v
    };
    let v = ok(&fx, "wiki_page_update", hr(&fx, json!({"id": "Beta", "text": "# Beta\n\nA very new text.\n"})));
    let id = v["request_id"].as_str().unwrap().to_string();

    let list = ok(&fx, "workspace_undo", hr(&fx, json!({})));
    let w = &list["writes"][0];
    assert_eq!((&list["count"], &w["id"], &w["can_undo"], &w["what"]), (&json!(1), &json!(id), &json!(true), &json!("changed wiki/pages/beta.md")), "{list}");
    assert!(!list.to_string().contains("very new"), "{list}");
    // another room sees its own writes, and undoes only what it may write
    assert_eq!(ok(&fx, "workspace_undo", as_dev(json!({})))["count"], 0);
    assert_eq!(no(&fx, "workspace_undo", as_dev(json!({"id": id})))["code"], "permission_denied");
    assert_eq!(no(&fx, "workspace_undo", json!({"id": id, "room": "HR", "actor": "t"}))["code"], "permission_denied");
    let m = ok(&fx, "memory_add", hr(&fx, json!({"id": "0001", "text": "Tea at four."})));
    let v = ok(&fx, "workspace_undo", as_dev(json!({"id": m["request_id"]})));
    assert_eq!((&v["ok"], &v["items"][0]["status"]), (&json!(true), &json!("archived")), "{v}");
    // the wrong place for the number
    let e = no(&fx, "workspace_undo", hr(&fx, json!({"id": "01JAAAAAAAAAAAAAAAAAAAAAAA", "request_id": id})));
    assert!(e["code"] == "request_id_reused" && e["message"].as_str().unwrap().contains("goes in `id`"), "{e}");
    assert_eq!(no(&fx, "workspace_undo", hr(&fx, json!({"id": "01JAAAAAAAAAAAAAAAAAAAAAAA"})))["code"], "not_found");

    // an answer that was lost: the undo is made once
    let args = hr(&fx, json!({"id": id, "request_id": "undo-number-1"}));
    let a = ok(&fx, "workspace_undo", args.clone());
    assert!(a["ok"] == true && fx.read("wiki/pages/beta.md").contains("12% of sales"), "{a}");
    let b = ok(&fx, "workspace_undo", args);
    assert_eq!((&b["repeated"], &b["changed"]), (&json!(true), &a["changed"]));
    let list = ok(&fx, "workspace_undo", hr(&fx, json!({})));
    let first = list["writes"].as_array().unwrap().iter().find(|w| w["id"] == json!(id)).unwrap();
    assert!(first["why_not"].as_str().unwrap().contains("undo undo-number-1"), "{list}");
    let audit = std::fs::read_to_string(fx.root().join(&fx.ws.config().unwrap().write.audit_log)).unwrap();
    let last: Value = serde_json::from_str(audit.lines().rfind(|l| l.contains("undo-number-1")).unwrap()).unwrap();
    assert_eq!((&last["tool"], &last["room"], &last["targets"][0]), (&json!("workspace_undo"), &json!("HR"), &json!("wiki/pages/beta.md")));
}

/// A caller that names no number gets one with the answer, and with an error none.
#[test]
fn every_answer_to_a_write_has_its_number() {
    let fx = common::fixture();
    let call = |tool: &str, args: Value| {
        let (bad, text) = seogo::server::call_tool(Workspace::open(fx.root(), None).unwrap(), tool, hr(&fx, args)).unwrap();
        (bad, serde_json::from_str::<Value>(&text).unwrap())
    };
    let (_, v) = call("wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNew.\n"}));
    let (_, m) = call("memory_add", json!({"id": "0001", "text": "Tea at four."}));
    assert!(v["ok"] == true && v["request_id"] != m["request_id"], "{v} {m}");
    for v in [v, m] {
        let (_, u) = call("workspace_undo", json!({"id": v["request_id"]}));
        assert!(u["ok"] == true && u["request_id"].is_string() && u["request_id"] != v["request_id"], "{u}");
    }
    let (_, look) = call("wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNew.\n", "dry_run": true}));
    let (bad, e) = call("wiki_page_update", json!({"id": "Nobody", "text": "New."}));
    assert!(look["request_id"].is_null() && bad && e["request_id"].is_null(), "{look} {e}");
}

/// Nobody can send a request again with a number that comes with the answer: it
/// costs no file, and is no number for another request.
#[test]
fn a_number_made_by_seogo_is_only_for_the_undo() {
    let r = room(AtOnce);
    let call = |tool: &str, args: Value| {
        let (bad, text) = seogo::server::call_tool(Workspace::open(r.fx.root(), None).unwrap(), tool, hr(&r.fx, args)).unwrap();
        (bad, serde_json::from_str::<Value>(&text).unwrap())
    };
    let numbers = || std::fs::read_dir(r.state("requests")).into_iter().flatten().count();
    let (_, v) = call("wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNew.\n"}));
    assert!(v["ok"] == true && numbers() == 0, "{v}");
    let audit = r.fx.read(&r.ws.config().unwrap().write.audit_log);
    let last: Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert!(last["request_id"] == v["request_id"] && last.get("request_hash").is_none(), "{last}");
    // sent as the number of a request, the same one or another
    for text in ["New.", "Newer."] {
        let (bad, e) = call("wiki_page_update", json!({"id": "Beta", "text": format!("# Beta\n\n{text}\n"), "request_id": v["request_id"]}));
        assert!(bad && e["error"]["code"] == "request_id_reused", "{e}");
    }
    let (bad, u) = call("workspace_undo", json!({"id": v["request_id"]}));
    assert!(!bad && u["ok"] == true, "{u}");
    let (_, v) = call("wiki_page_update", json!({"id": "Beta", "text": "# Beta\n\nNew.\n", "request_id": "chosen-by-me"}));
    assert!(v["request_id"] == "chosen-by-me" && numbers() > 0, "{v}");
}

/// The command makes a number up for a server that may not answer. Without one
/// nobody ever sees it before the answer.
#[test]
fn the_command_makes_no_number_file_without_a_server() {
    let fx = common::fixture();
    let v = ok(&fx, "wiki_page_update", hr(&fx, json!({"id": "Beta", "text": "# Beta\n\nNew.\n"})));
    let numbers = fx.dir.path().join("state/requests").join(seogo::server::instance_key(fx.root()));
    assert!(v["request_id"].is_string() && std::fs::read_dir(numbers).into_iter().flatten().count() == 0, "{v}");
    assert_eq!(ok(&fx, "workspace_undo", hr(&fx, json!({"id": v["request_id"]})))["ok"], true);
}

/// The code tells whether to read, to list or to give up.
#[test]
fn a_refused_undo_has_a_code_and_the_way_out() {
    let fx = common::fixture();
    let list = ok(&fx, "workspace_undo", hr(&fx, json!({})));
    assert!(list["count"] == 0 && list["note"].as_str().unwrap().contains("last 7 days"), "{list}");
    let page = |text: &str| ok(&fx, "wiki_page_update", hr(&fx, json!({"id": "Beta", "text": format!("# Beta\n\n{text}\n")})));
    let undo = |v: &Value| no(&fx, "workspace_undo", hr(&fx, json!({"id": v["request_id"]})));
    let first = page("One.");
    let second = page("Two.");
    let list = ok(&fx, "workspace_undo", hr(&fx, json!({})));
    assert!(list["note"].as_str().unwrap().contains("ask the user before"), "{list}");
    let e = undo(&first);
    assert!(e["code"] == "conflict" && e["hint"].as_str().unwrap().contains("ask the user before"), "{e}");
    let u = ok(&fx, "workspace_undo", hr(&fx, json!({"id": second["request_id"]})));
    assert_eq!(u["ok"], true, "{u}");
    let e = undo(&second);
    assert!(e["code"] == "unavailable" || e["code"] == "conflict", "{e}");
    let e = undo(&json!({"request_id": "01JAAAAAAAAAAAAAAAAAAAAAAA"}));
    assert!(e["code"] == "not_found" && e["hint"].as_str().unwrap().contains("without id lists"), "{e}");
    // a move has a tool of its own to go back with
    let m = ok(&fx, "wiki_page_move", hr(&fx, json!({"id": "Beta", "slug": "bee"})));
    fx.write("wiki/pages/bee.md", &format!("{}By hand.\n", fx.read("wiki/pages/bee.md")));
    let e = undo(&m);
    assert!(e["code"] == "conflict" && e["message"].as_str().unwrap().contains("wiki_page_move can move the page back"), "{e}");
}

/// The write needed no approval, but what undoes it does; and the other way round.
#[test]
fn an_undo_needs_the_approval_of_the_write_and_of_what_it_does() {
    for (gate, tool, args) in [
        (
            "node_end",
            "node_create",
            json!({"type": "person", "fields": {"team": "02", "lead": false, "tag": "\u{1f989} [Ops\u{b7}Eng] Eve", "name": "Eve", "slug": "eve"}}),
        ),
        ("wiki_page_create", "wiki_page_create", json!({"title": "Delta", "text": "New."})),
    ] {
        let fx = common::fixture();
        let cfg = fx.read("seogo.toml").replace("confirm = [\"node_update:replace\", \"node_end\"]", &format!("confirm = [\"{gate}\"]\napproval = \"code\""));
        fx.write("seogo.toml", &cfg);
        let twice = |tool: &str, args: Value| {
            let v = ok(&fx, tool, hr(&fx, args.clone()));
            let Some(why) = v["confirmation_required"].as_str() else { return (v, false) };
            assert!(why.starts_with(gate), "{v}");
            let mut args = args;
            args["confirm"] = v["confirm"].clone();
            (ok(&fx, tool, hr(&fx, args)), true)
        };
        let (v, asked) = twice(tool, args);
        assert_eq!((asked, &v["ok"]), (gate == tool, &json!(true)), "{v}");
        let (u, asked) = twice("workspace_undo", json!({"id": v["request_id"]}));
        assert_eq!((asked, &u["ok"]), (true, &json!(true)), "{u}");
        // to do it again needs it as well
        let (u, asked) = twice("workspace_undo", json!({"id": u["request_id"]}));
        assert_eq!((asked, &u["ok"]), (true, &json!(true)), "{u}");
    }
}

/// An undo makes people leave too, and the keeper stays until somebody took over.
#[test]
fn an_undo_does_not_take_the_keeper_away() {
    let c = common::hr();
    let set = |r: &Room, id: &str| seogo::keeper::set(&r.ws, id, &node_opts(&c, seogo::keeper::TOOL)).unwrap();
    for mode in [AtOnce, Waits, Saved] {
        let r = room_with(mode, true, |c| c + "\n[persona]\nkeeper = \"0001\"\n");
        // somebody new, and somebody who came back
        let hired = r.once(|ws| hire(ws, "eve", "\u{1f989}"))["request_id"].clone();
        let back = r.once(|ws| write::node_restore(ws, "0004", None, Map::new(), &node_opts(&c, "node_restore")))["request_id"].clone();
        for (id, write) in [("0005", &hired), ("0004", &back)] {
            set(&r, id);
            let e = r.try_undo(write).unwrap_err();
            assert!(e.contains("keeps this workspace"), "{mode:?} {id}: {e}");
            set(&r, "0001");
            assert_eq!(r.undo(write)["ok"], true);
        }
        r.flush();
        let s = r.ws.snapshot().unwrap();
        for id in ["0004", "0005"] {
            assert_eq!(s.graph.nodes[s.graph.node("person", id).unwrap()].get_str("status"), "left", "{mode:?}");
        }
    }
}

/// The registry says the hash of a registered file: whatever git does to its
/// line ends, a write saves it and an undo brings it back byte for byte.
#[test]
fn a_registered_text_keeps_its_hash_when_git_changes_the_line_ends() {
    for mode in [AtOnce, Waits] {
        let r = room(mode);
        let c = common::hr();
        let a = RegisterArgs { owner: "0001", kind: "file", path: None, source: Some("inbox/plan.txt"), description: "a plan" };
        let id = r.once(|ws| write::resource_register(ws, &a, &node_opts(&c, "resource_register")))["id"].as_str().unwrap().to_string();
        r.flush();
        let page = write::resource_get(&r.ws, &id).unwrap()["path"].as_str().unwrap().to_string();
        let git = || r.fx.write(&page, &r.fx.read(&page).replace('\n', "\r\n"));
        let is = |text: &str| {
            let g = write::resource_get(&r.ws, &id).unwrap();
            assert_eq!((r.fx.read(&page).as_str(), &g["hash_ok"]), (text, &json!(true)), "{mode:?}");
        };
        let two = r.once(|ws| write::resource_update(ws, &id, None, Some("inbox/other.txt"), &node_opts(&c, "resource_update")));
        if mode == Waits {
            // before the write is saved
            git();
            let f = r.saver.as_ref().unwrap().flush(&r.ws, PATIENCE);
            assert_eq!((&f["saved"], &f["conflicts"]), (&json!(1), &json!(0)), "{f}");
        }
        is("Another plan.\n");
        // before the undo, and before that is saved
        git();
        r.undo(&two["request_id"]);
        if mode == Waits {
            r.fx.write(&page, "Another plan.\n");
        }
        r.flush();
        is("The plan.\n");
    }
}

/// Lines of two would be a text whose hash nobody wrote down.
#[test]
fn a_registered_text_is_not_put_together_with_a_change_of_someone_else() {
    let kind = "kinds = [\n  { name = \"source\", mode = \"copy\", store = \"wiki/raw/{file}\", owner_types = [\"person\"] },\n";
    let r = room_with(Waits, true, |c| c.replacen("kinds = [\n", kind, 1));
    let c = common::hr();
    r.fx.write("inbox/one.md", "First.\n\nMiddle.\n\nLast.\n");
    r.fx.write("inbox/two.md", "First.\n\nMiddle.\n\nThe end.\n");
    let a = RegisterArgs { owner: "0001", kind: "source", path: None, source: Some("inbox/one.md"), description: "" };
    let v = r.once(|ws| write::resource_register(ws, &a, &node_opts(&c, "resource_register")));
    r.flush();
    let id = v["id"].as_str().unwrap();
    let page = write::resource_get(&r.ws, id).unwrap()["path"].as_str().unwrap().to_string();
    r.once(|ws| write::resource_update(ws, id, None, Some("inbox/two.md"), &node_opts(&c, "resource_update")));
    let theirs = "Begin.\n\nMiddle.\n\nLast.\n";
    r.fx.write(&page, theirs);
    let f = r.saver.as_ref().unwrap().flush(&r.ws, PATIENCE);
    assert_eq!((r.fx.read(&page).as_str(), &f["conflicts"]), (theirs, &json!(1)), "{f}");
}

/// The sweep removes folders without records. The first write of a workspace
/// may have made its folder at that moment.
#[test]
fn a_record_is_kept_when_its_empty_folder_was_just_swept_away() {
    let r = room(AtOnce);
    let folder = r.state("undo");
    // between the look at the folder and the file in it
    let sweep = move || std::fs::remove_dir(&folder).unwrap();
    seogo::txn::fault::on("undo_folder", || seogo::txn::fault::on("private_file", sweep));
    let v = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&common::hr())));
    assert!(v["undo_note"].is_null(), "{v}");
    r.undo(&v["request_id"]);
}

// ------------------------------------------------------------------ photos

/// A portrait that counts and photos with values.
fn photos(mode: Mode) -> Room {
    let kinds = r#"kinds = [
  { name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["person"], single = true },
  { name = "photo", mode = "link", owner_types = ["person"], local_only = true, fields = ["scene"] },
"#;
    room_with(mode, true, |c| c.replacen("kinds = [\n", kinds, 1))
}

impl Room {
    fn portrait(&self, source: &str) -> Value {
        let c = common::hr();
        let a = RegisterArgs { owner: "0001", kind: "portrait", path: None, source: Some(source), description: "" };
        self.once(|ws| write::resource_register(ws, &a, &node_opts(&c, "resource_register")))
    }

    fn change(&self, ids: &[String], fields: Value, status: Option<&str>) -> Value {
        let (c, fields) = (common::hr(), obj(fields));
        let change = Change { ids, fields: &fields, status, ..Default::default() };
        self.once(|ws| write::resource_change(ws, &change, &node_opts(&c, "resource_update")))
    }

    /// Id -> (status, scene, file there), of every registered file.
    fn registered(&self) -> BTreeMap<String, (String, String, bool)> {
        let v = write::resource_list(&self.ws, None, None, Some("all")).unwrap();
        let s = |r: &Value, k: &str| r[k].as_str().unwrap_or_default().to_string();
        v["resources"].as_array().unwrap().iter().map(|r| (s(r, "id"), (s(r, "status"), s(r, "scene"), r["exists"] == true))).collect()
    }

    /// The write goes back, is done again and goes back again; also as another
    /// process reads it from the files.
    #[track_caller]
    fn back_and_forth(&self, write: &Value, before: &BTreeMap<String, (String, String, bool)>) {
        let after = self.registered();
        let made = |id: &str| !before.contains_key(id);
        let mut id = write["request_id"].clone();
        for back in [true, false, true] {
            let u = self.undo(&id);
            assert_eq!(u["ok"], true, "{u}");
            let is = self.registered();
            assert_eq!(is.len(), after.len());
            for (id, now) in &is {
                // what was made is archived, and its file stays
                let want = if !back {
                    after[id].clone()
                } else if made(id) {
                    ("archived".into(), after[id].1.clone(), after[id].2)
                } else {
                    before[id].clone()
                };
                assert_eq!(*now, want, "{:?} {id}, back: {back}", self.mode);
            }
            id = u["request_id"].clone();
        }
        let is = self.registered();
        self.flush();
        let fresh = Room { ws: Arc::new(Workspace::open(self.fx.root(), None).unwrap()), saver: None, mode: AtOnce, fx: common::fixture() };
        assert_eq!(fresh.registered(), is);
        assert!(seogo::saver::conflicts(self.fx.root()).is_empty());
    }
}

const ALL: [Mode; 3] = [AtOnce, Waits, Saved];

#[test]
fn a_new_portrait_goes_back_to_the_one_before() {
    for mode in ALL {
        let r = photos(mode);
        let a = r.portrait("inbox/plan.txt");
        let one = r.registered();
        let b = r.portrait("inbox/other.txt");
        assert_eq!(b["archived"], json!([a["id"]]), "{b}");
        assert!(mode == AtOnce || b["status"] == "accepted", "{b}");
        r.back_and_forth(&b, &one);
        // an old one chosen again, by its id
        let before = r.registered();
        let ids = [b["id"].as_str().unwrap().to_string()];
        let again = r.change(&ids, json!({}), Some("active"));
        assert_eq!(again["archived"], json!([a["id"]]), "{again}");
        r.back_and_forth(&again, &before);
        // a picture is saved before the answer, whatever waits
        std::fs::write(r.fx.root().join("inbox/face.png"), [0x89, 0xff, 1]).unwrap();
        let before = r.registered();
        let p = r.portrait("inbox/face.png");
        assert!(mode == AtOnce || p["status"] == "saved", "{p}");
        r.back_and_forth(&p, &before);
    }
}

/// An owner has one portrait: an undo does not put a second one beside it.
#[test]
fn an_undo_brings_no_portrait_back_beside_a_newer_one() {
    for mode in ALL {
        let r = photos(mode);
        let a = r.portrait("inbox/plan.txt");
        let c = common::hr();
        let gone = r.once(|ws| write::resource_delete(ws, a["id"].as_str().unwrap(), "old", false, &node_opts(&c, "resource_delete")));
        let b = r.portrait("inbox/other.txt");
        let is = r.registered();
        let e = r.try_undo(&gone["request_id"]).unwrap_err();
        assert!(e.contains(&format!("{} is the portrait of 0001 by now", b["id"].as_str().unwrap())) && e.contains("nothing was changed"), "{e}");
        assert_eq!(r.registered(), is);
        r.undo(&b["request_id"]);
        r.undo(&gone["request_id"]);
        assert_eq!(r.registered()[a["id"].as_str().unwrap()].0, "active");
    }
}

/// A whole folder is one write, however many files it has: one undo.
#[test]
fn five_hundred_photos_go_back_with_one_undo() {
    std::thread::scope(|t| {
        for mode in ALL {
            t.spawn(move || {
                common::isolate_state();
                let r = photos(mode);
                std::fs::create_dir_all(r.fx.root().join("media")).unwrap();
                for i in 0..501 {
                    std::fs::write(r.fx.root().join(format!("media/{i:03}.png")), format!("photo {i}")).unwrap();
                }
                let (c, fields) = (common::hr(), obj(json!({"scene": "cafe"})));
                let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("media"), description: "", fields: &fields };
                let register = || r.once(|ws| resources::register_many(ws, &m, &node_opts(&c, "resource_register"), LONG));
                let before = r.registered();
                let v = register();
                assert_eq!((&v["registered"], &v["left"]), (&json!(500), &json!(1)), "{v}");
                assert!(mode == AtOnce || v["status"] == "accepted", "{v}");
                r.back_and_forth(&v, &before);
                let what = r.recent().iter().find(|w| w["id"] == v["request_id"]).unwrap()["what"].as_str().unwrap().to_string();
                assert!(what.contains("497 more") && what.len() < 300, "{what}");
                // what an undo archived is not registered again by the same call
                let v = register();
                assert_eq!((&v["registered"], &v["left"]), (&json!(1), &json!(0)), "{v}");
            });
        }
    });
}

#[test]
fn a_change_of_several_photos_goes_back_whole() {
    for mode in ALL {
        let r = photos(mode);
        for i in 0..3 {
            r.fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
        }
        let (c, fields) = (common::hr(), obj(json!({"scene": "cafe"})));
        let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("media"), description: "", fields: &fields };
        r.once(|ws| resources::register_many(ws, &m, &node_opts(&c, "resource_register"), LONG));
        let ids: Vec<String> = r.registered().into_keys().collect();
        r.once(|ws| write::resource_delete(ws, &ids[0], "blurred", false, &node_opts(&c, "resource_delete")));
        r.change(&ids[1..2], json!({"scene": "sea"}), None);
        // one of them is archived, and they have different values
        let before = r.registered();
        let v = r.change(&ids, json!({"scene": "park"}), Some("active"));
        assert!(r.registered().values().all(|f| f.0 == "active" && f.1 == "park"), "{v}");
        r.back_and_forth(&v, &before);
        // one write is one change of the registry, however many lines it has
        let audit = r.fx.read(&r.ws.config().unwrap().write.audit_log);
        let of = audit.lines().find(|l| l.contains(v["request_id"].as_str().unwrap())).unwrap();
        assert_eq!(of.matches("\"path\":\"resources.jsonl\"").count(), 1, "{of}");
    }
}

/// The hash of a file has to be the one of what it will say.
#[test]
fn a_file_that_an_answered_write_changes_is_not_registered_with_its_folder() {
    let r = photos(Waits);
    r.fx.write("wiki/pages/other.md", "# Other\n");
    let page = r.once(|ws| wiki::page_update(ws, "Beta", "# Beta\n\nNew.\n", &o(&common::hr())))["changed"][0]["path"].clone();
    let (c, none) = (common::hr(), Map::new());
    let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("wiki/pages/*.md"), description: "", fields: &none };
    let register = || r.once(|ws| resources::register_many(ws, &m, &node_opts(&c, "resource_register"), LONG));
    let v = register();
    let why = v["skipped"].as_array().unwrap();
    assert!(why.len() == 1 && why[0]["first"] == page && why[0]["count"] == 1 && why[0]["why"].as_str().unwrap().contains("not in the file yet"), "{v}");
    r.flush();
    assert_eq!(register()["registered"], 1);
}

/// The registry is read by time. A PC whose clock was ahead wrote its last line.
#[test]
fn an_undo_counts_when_a_clock_was_ahead() {
    for mode in ALL {
        let r = photos(mode);
        r.fx.write("media/1.png", "photo");
        let line = json!({"date": "2093-01-05", "recorded": "2093-01-05T10:00:00.000Z", "op": "register", "id": "r-ahead", "owner": "0001", "owner_type": "person", "kind": "photo", "path": "media/1.png", "sha256": "", "bytes": 5, "mime": "image/png", "description": "", "mode": "link", "scene": "cafe"});
        r.fx.write("resources.jsonl", &format!("{line}\n"));
        let before = r.registered();
        let v = r.change(&["r-ahead".into()], json!({"scene": "sea"}), None);
        assert_eq!(r.registered()["r-ahead"].1, "sea");
        r.back_and_forth(&v, &before);
    }
}

/// The code of a write is the same from call to call, though its lines have the
/// time and new ids in them, and one approval is enough.
#[test]
fn a_write_of_photos_keeps_its_code() {
    for mode in ALL {
        let gated = "confirm = [\"resource_register\", \"resource_update\"]";
        let r = photos(mode);
        r.fx.write("seogo.toml", &r.fx.read("seogo.toml").replace("confirm = []", gated));
        for i in 0..3 {
            r.fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
        }
        let (c, fields) = (common::hr(), obj(json!({"scene": "cafe"})));
        let approved = |tool: &'static str, f: &dyn Fn(&Workspace, &Opts) -> Result<Value, String>| {
            let ask = |code: Option<&str>| r.try_once(|ws| f(ws, &Opts { confirm: code, ..node_opts(&c, tool) })).unwrap();
            let v = ask(None);
            std::thread::sleep(Duration::from_millis(5));
            assert!(v["confirm"].is_string() && v["registered"].is_null() && v["confirm"] == ask(None)["confirm"], "{v}");
            let code = v["confirm"].as_str().unwrap();
            seogo::approval::approve(r.fx.root(), code).unwrap();
            let v = ask(Some(code));
            assert_eq!(v["ok"], true, "{v}");
        };
        let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("media"), description: "", fields: &fields };
        approved("resource_register", &|ws, o| resources::register_many(ws, &m, o, LONG));
        let ids: Vec<String> = r.registered().into_keys().collect();
        assert_eq!(ids.len(), 3);
        let sea = obj(json!({"scene": "sea"}));
        approved("resource_update", &|ws, o| write::resource_change(ws, &Change { ids: &ids, fields: &sea, ..Default::default() }, o));
        let portrait = |source| RegisterArgs { owner: "0001", kind: "portrait", path: None, source: Some(source), description: "" };
        approved("resource_register", &|ws, o| write::resource_register(ws, &portrait("inbox/plan.txt"), o));
        approved("resource_register", &|ws, o| write::resource_register(ws, &portrait("inbox/other.txt"), o));
        assert_eq!(r.registered().values().filter(|f| f.0 == "active").count(), 4);
    }
}
