//! `seogo backup` and `seogo restore`. Everything here is made up.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/pack_pc.rs"]
mod pack_pc;

use bad_pack::Pack;
use pack_pc::{Pc, lines, read};
use seogo::pack::zip::{Writer, Zip};
use seogo::store::Workspace;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

const STORES: [&str; 2] = ["markdown", "sqlite"];
/// In a private memory, and nowhere else.
const MARK: &str = "zqx-safe";
const SORA: &str = "people/0002-sora";
/// Path in a zip -> content.
type Files = BTreeMap<String, Vec<u8>>;

fn run(pc: &Pc, folder: &str, args: &[&str]) -> Result<Value, String> {
    pc.run(&[&["--workspace", folder], args].concat())
}

fn code(v: &Value) -> String {
    v["confirm"].as_str().unwrap_or_else(|| panic!("no code: {v}")).to_string()
}

/// Both calls.
fn done(pc: &Pc, folder: &str, args: &[&str]) -> Value {
    let code = code(&run(pc, folder, args).unwrap_or_else(|e| panic!("{args:?}: {e}")));
    let v = run(pc, folder, &[args, &["--confirm", &code]].concat()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn call(pc: &Pc, folder: &str, tool: &str, args: Value) -> Value {
    let mut args = args;
    (args["room"], args["actor"]) = (json!("Home"), json!("tester"));
    run(pc, folder, &["call", tool, "--json", &args.to_string()]).unwrap_or_else(|e| panic!("{tool}: {e}"))
}

fn remember(pc: &Pc, folder: &str, owner: &str, text: &str) -> String {
    let v = run(pc, folder, &["memory", "add", "--owner", owner, "--text", text, "--room", "Home", "--actor", "tester"]).unwrap();
    v["item"]["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
}

fn person(pc: &Pc, folder: &str, name: &str, slug: &str) {
    let new = json!({"type": "person", "fields": {"name": name, "emoji": "\u{1F35E}", "role": "Baker", "slug": slug, "rooms": ["01"]},
        "docs": {"PROFILE.md": format!("# {name}\n\n- Voice: chatty\n"), "NOTES.md": "Likes rye.\n"}});
    call(pc, folder, "node_create", new);
}

/// A folder `village` with the first person, Sora (0002) with a portrait, and a memory of everybody.
fn village(store: &str) -> Pc {
    let pc = Pc::new(&Pack::good());
    pc.init(&["--memory", store]);
    person(&pc, "village", "Sora", "sora");
    for (owner, text) in [
        ("user", "Allergic to walnuts."),
        ("user-private", &format!("{MARK} the number of the lock")),
        ("0002", "Burnt a loaf on Friday."),
        ("world", "The harbour freezes in January."),
    ] {
        remember(&pc, "village", owner, text);
    }
    std::fs::write(pc.at("w/village/face.jpg"), drawn::jpeg_with(&drawn::colours(64, 48), 64, 48, &[], false)).unwrap();
    let v = call(&pc, "village", "resource_register", json!({"id": "0002", "kind": "portrait", "source": "face.jpg", "text": "Sora at the oven"}));
    assert_eq!(v["ok"], true, "{v}");
    std::fs::remove_file(pc.at("w/village/face.jpg")).unwrap();
    pc
}

fn backup(pc: &Pc, to: &str, more: &[&str]) -> Value {
    let v = run(pc, "village", &[&["backup", "--to", to], more].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn open(pc: &Pc, folder: &str) -> Workspace {
    common::isolate_state();
    Workspace::open(&pc.at("w").join(folder), None).unwrap()
}

/// Every memory: number -> owner, status and text.
fn memories(pc: &Pc, folder: &str) -> BTreeMap<String, (String, String, String)> {
    let ws = open(pc, folder);
    let (all, bad) = ws.memory().unwrap().unwrap().backend.accepted().unwrap();
    assert!(bad.is_empty());
    all.into_iter().map(|m| (m.id, (m.owner, m.status, m.text))).collect()
}

fn texts_of(pc: &Pc, folder: &str, owner: &str, status: &str) -> Vec<String> {
    memories(pc, folder).into_values().filter(|(o, s, _)| o == owner && s == status).map(|(.., t)| t).collect()
}

/// A server answers a memory before others see it in the store.
fn until(what: &str, is: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !is() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Every file that is not only of this PC and no memory.
fn tree(pc: &Pc, folder: &str) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == ".seogo/local" || rel.ends_with(".locks") || rel.starts_with("memor") {
                continue;
            }
            if e.path().is_dir() { walk(root, &e.path(), out) } else { out.insert(rel, std::fs::read(e.path()).unwrap()).map_or((), |_| ()) }
        }
    }
    let (root, mut out) = (pc.at("w").join(folder), BTreeMap::new());
    walk(&root, &root, &mut out);
    out
}

/// The files of a zip.
fn unzip(file: &Path) -> BTreeMap<String, Vec<u8>> {
    let Ok(mut z) = Zip::open_large(std::fs::File::open(file).unwrap(), 10_000) else { panic!("{}", file.display()) };
    let names: Vec<String> = z.entries.iter().map(|e| e.name.clone()).collect();
    names.into_iter().enumerate().map(|(i, n)| (n, z.read(i, 100 << 20).ok().unwrap())).collect()
}

fn has(data: &[u8], mark: &str) -> bool {
    data.windows(mark.len()).any(|w| w == mark.as_bytes())
}

fn people(pc: &Pc, folder: &str) -> Vec<(String, String, String)> {
    let s = open(pc, folder).snapshot().unwrap();
    let mut all: Vec<_> = s.graph.of_type("person").map(|(_, n)| (n.id.clone(), n.get_str("name"), n.get_str("status"))).collect();
    all.sort();
    all
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(pc: &Pc) -> Server {
    let mut c = pc.command(&["--workspace", "village", "serve", "--http"]);
    c.env("SEOGO_TEST_ENDS_WITH", std::process::id().to_string());
    let mut s = Server(c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < end && s.0.try_wait().unwrap().is_none(), "the server did not start");
        if run(pc, "village", &["status"]).is_ok_and(|v| v["pid"] == s.0.id()) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The whole folder again, in each store, with a server and without one; and what is private only
/// from its own file.
#[test]
fn there_and_back() {
    std::thread::scope(|t| {
        for (store, server) in STORES.iter().flat_map(|s| [(s, false), (s, true)]) {
            t.spawn(move || {
                let pc = village(store);
                let _server = server.then(|| serve(&pc));
                std::fs::write(pc.at("w/village/diary.txt"), "nobody asked for this").unwrap();
                std::fs::write(pc.at("w/village/.env"), "KEY=1").unwrap();
                let v = backup(&pc, "../all.zip", &[]);
                assert_eq!((v["memories"].clone(), v["private_memories_not_in_it"].clone(), v["pictures"].clone()), (json!(3), json!(1), json!(2)), "{v}");
                assert!(!v.to_string().contains("walnuts") && !v.to_string().contains(MARK), "{v}");
                assert!(v["left_out"].to_string().contains("diary.txt") && v["left_out"].to_string().contains(".env"), "{v}");
                let all = unzip(&pc.at("all.zip"));
                assert!(
                    all.contains_key("DO-NOT-SHARE.txt") && all.contains_key("backup.toml") && !all.contains_key("workspace/diary.txt"),
                    "{:?}",
                    all.keys()
                );
                for (name, data) in &all {
                    assert!(!has(data, MARK) && !name.contains(".seogo/local") && !name.contains("memory.db"), "{name}");
                }
                assert!(!has(&std::fs::read(pc.at("all.zip")).unwrap(), MARK));

                // what is private: a second file, and only after a yes
                let args = ["backup", "--private", "--to", "../both.zip"];
                let first = run(&pc, "village", &args).unwrap();
                assert!(first["private_memories"] == 1 && !first.to_string().contains(MARK) && !pc.at("both.zip").exists(), "{first}");
                let v = done(&pc, "village", &args);
                let second = pc.at("both.private.seogo-backup.zip");
                assert!(v["private_file"].as_str().unwrap().ends_with("both.private.seogo-backup.zip") && second.exists(), "{v}");
                assert!(unzip(&pc.at("both.zip")).values().all(|d| !has(d, MARK)));
                assert_eq!(unzip(&second).values().filter(|d| has(d, MARK)).count(), 1);

                // a new folder
                let into = ["restore", "../all.zip", "--into", "again"];
                let first = pc.run(&into).unwrap();
                assert!(first["backup"]["from_elsewhere"].is_null() && !pc.at("w/again").exists(), "{first}");
                let v = pc.run(&[&into[..], &["--confirm", &code(&first)]].concat()).unwrap();
                assert!(v["ok"] == true && v["check"].is_null(), "{v}");
                let (mut before, after) = (tree(&pc, "village"), tree(&pc, "again"));
                before.remove("diary.txt");
                before.remove(".env");
                let names = |t: &BTreeMap<String, Vec<u8>>| t.keys().cloned().collect::<Vec<_>>();
                assert_eq!(names(&before), names(&after));
                assert!(before == after, "a file is another one");
                let mut old = memories(&pc, "village");
                old.retain(|_, m| m.0 != "user-private");
                assert_eq!(memories(&pc, "again"), old);
                assert_eq!(people(&pc, "again"), people(&pc, "village"));
                pc.check("again");
                assert!(pc.run(&into).unwrap_err().contains("again"), "never over a folder");

                // and what is private, from its own file
                let v = run(&pc, "again", &["restore", "../both.private.seogo-backup.zip"]).unwrap();
                assert!(v["would_bring"]["memories"] == 1 && !v.to_string().contains(MARK), "{v}");
                let v = done(&pc, "again", &["restore", "../both.private.seogo-backup.zip"]);
                assert!(v["memories"] == 1 && !v.to_string().contains(MARK), "{v}");
                assert_eq!(memories(&pc, "again"), memories(&pc, "village"));
                let u = call(&pc, "again", "workspace_undo", json!({"id": v["request_id"]}));
                assert!(u["ok"] == true && !u.to_string().contains(MARK), "{u}");
                assert!(texts_of(&pc, "again", "user-private", "active").is_empty());
            });
        }
    });
}

/// Somebody comes back into a folder where they are missing, where they left, and where they work.
#[test]
fn people_come_back() {
    std::thread::scope(|t| {
        for (store, server) in STORES.iter().flat_map(|s| [(s, false), (s, true)]) {
            t.spawn(move || {
                let pc = village(store);
                backup(&pc, "../all.zip", &[]);
                let bring = ["restore", "../all.zip", "--people", "Sora"];
                let _server = server.then(|| serve(&pc));

                // everything is there
                let v = run(&pc, "village", &bring).unwrap();
                assert!(v["confirm"].is_null() && v["next"].as_str().unwrap().contains("is here already"), "{v}");

                // a file is gone, a text is another one, and there are newer memories
                std::fs::remove_file(pc.at("w/village").join(SORA).join("NOTES.md")).unwrap();
                let profile = pc.at("w/village").join(SORA).join("PROFILE.md");
                std::fs::write(&profile, "# Sora\n\n- Voice: quiet\n").unwrap();
                let v = run(&pc, "village", &bring).unwrap();
                assert_eq!(v["would_bring"]["people"][0]["texts"], json!([format!("{SORA}/NOTES.md")]), "{v}");
                let differ = &v["texts_that_differ"][0];
                assert!(differ["becomes"].as_str().unwrap().contains("stays") && differ.to_string().contains("+- Voice: chatty"), "{v}");
                let v = done(&pc, "village", &bring);
                assert!(pc.text(&format!("{SORA}/NOTES.md")).contains("rye") && pc.text(&format!("{SORA}/PROFILE.md")).contains("quiet"), "{v}");
                let take = format!("{SORA}/PROFILE.md");
                let e = run(&pc, "village", &[&bring[..], &["--take", "people/x.md"]].concat()).unwrap_err();
                assert!(e.contains("no text of them"), "{e}");
                let v = done(&pc, "village", &[&bring[..], &["--take", &take]].concat());
                assert!(pc.text(&take).contains("chatty"));
                let u = call(&pc, "village", "workspace_undo", json!({"id": v["request_id"]}));
                assert!(u["ok"] == true && pc.text(&take).contains("quiet"), "{u}");

                // they left
                let v = call(&pc, "village", "node_end", json!({"id": "0002", "reason": "a new bakery"}));
                let v = if v["confirm"].is_string() {
                    call(&pc, "village", "node_end", json!({"id": "0002", "reason": "a new bakery", "confirm": v["confirm"]}))
                } else {
                    v
                };
                assert_eq!(v["ok"], true, "{v}");
                let v = run(&pc, "village", &bring).unwrap();
                assert!(v["needs"][0]["ask"].as_str().unwrap().contains("--back yes") && v["confirm"].is_null(), "{v}");
                let v = run(&pc, "village", &[&bring[..], &["--back", "no"]].concat()).unwrap();
                assert!(v["confirm"].is_null(), "nothing is missing: {v}");
                let v = done(&pc, "village", &[&bring[..], &["--back", "yes"]].concat());
                assert_eq!(v["people"][0]["how"], "comes back to work", "{v}");
                assert_eq!(people(&pc, "village")[1].2, "active");
                pc.check("village");
            });
        }
    });
}

/// In another folder: somebody else has the number, and one undo takes everything back.
#[test]
fn into_another_folder() {
    std::thread::scope(|t| {
        for (store, taken) in STORES.iter().flat_map(|s| [(s, false), (s, true)]) {
            t.spawn(move || {
                let pc = village(store);
                backup(&pc, "../all.zip", &["--people", "Sora"]);
                std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
                pc.init(&["--memory", store]);
                if taken {
                    person(&pc, "village", "Ben", "ben");
                }
                let before = tree(&pc, "village");
                let bring = ["restore", "../all.zip", "--people", "Sora"];
                let first = run(&pc, "village", &bring).unwrap();
                assert_eq!(tree(&pc, "village"), before, "the first call changes nothing");
                assert!(first["check"].is_null() && first["would_bring"]["memories"] == 1 && first["would_bring"]["pictures"] == 1, "{first}");
                let v = done(&pc, "village", &bring);
                let id = if taken { "0003" } else { "0002" };
                assert_eq!(v["people"][0]["id"], id, "{v}");
                assert!(people(&pc, "village").contains(&(id.into(), "Sora".into(), "active".into())), "{v}");
                assert_eq!(texts_of(&pc, "village", id, "active"), ["Burnt a loaf on Friday."]);
                assert!(texts_of(&pc, "village", "user", "active").is_empty(), "only those who were named");
                pc.check("village");
                let picture = lines(&pc.text("resources.jsonl")).pop().unwrap();
                let place = picture["path"].as_str().unwrap().to_string();
                assert!(picture["owner"] == id && pc.at("w/village").join(&place).is_file(), "{picture}");
                // known again, whatever the number
                let v2 = run(&pc, "village", &bring).unwrap();
                assert!(v2["confirm"].is_null() && v2["next"].as_str().unwrap().contains("is here already"), "{v2}");

                let u = call(&pc, "village", "workspace_undo", json!({"id": v["request_id"]}));
                assert_eq!(u["ok"], true, "{u}");
                assert!(people(&pc, "village").iter().all(|p| p.1 != "Sora" || p.2 != "active"), "{:?}", people(&pc, "village"));
                assert!(texts_of(&pc, "village", id, "active").is_empty() && pc.at("w/village").join(&place).is_file());
                pc.check("village");
                // and once more, as somebody who left
                let v = done(&pc, "village", &[&bring[..], &["--back", "yes"]].concat());
                assert_eq!(v["people"][0]["how"], "comes back to work", "{v}");
                until("the memory is back", || texts_of(&pc, "village", id, "active") == ["Burnt a loaf on Friday."]);
                pc.check("village");
            });
        }
    });
}

/// `memory_forget` with `purge`, both calls.
fn purge(pc: &Pc, folder: &str, tool: &str, args: Value) {
    let v = call(pc, folder, tool, args.clone());
    if v["confirm"].is_string() {
        let mut args = args;
        args["confirm"] = v["confirm"].clone();
        call(pc, folder, tool, args);
    }
}

fn into(pc: &Pc, file: &str, to: &str) -> Value {
    let args = ["restore", file, "--into", to];
    let c = code(&pc.run(&args).unwrap());
    let v = pc.run(&[&args[..], &["--confirm", &c]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    v
}

/// A private memory that was deleted for good does not come back: not here, not in a new folder, not
/// when the folder is gone, and on another PC not where a later backup knows of it.
#[test]
fn deleted_for_good() {
    std::thread::scope(|t| {
        for store in STORES {
            t.spawn(move || {
                let pc = village(store);
                let other = remember(&pc, "village", "user-private", "The second key is under the fern.");
                let id = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "user-private" && m.2.contains(MARK)).unwrap().0;
                done(&pc, "village", &["backup", "--private", "--to", "../both.zip"]);
                purge(&pc, "village", "memory_forget", json!({"id": id, "reason": "a slip", "purge": true}));
                assert!(!memories(&pc, "village").contains_key(&id));
                let later = backup(&pc, "../later.zip", &[]);
                assert!(!later.to_string().contains(&id), "{later}");
                let file = "../both.private.seogo-backup.zip";
                let stays = |folder: &str, what: &str| {
                    let v = run(&pc, folder, &["restore", file]).unwrap();
                    assert!(v["deleted_for_good"].as_str().is_some_and(|t| t.starts_with("1 private")), "{store}, {what}: {v}");
                    if v["confirm"].is_string() {
                        done(&pc, folder, &["restore", file]);
                    }
                    let all = memories(&pc, folder);
                    assert!(!all.contains_key(&id) && all.contains_key(&other), "{store}, {what}");
                };
                stays("village", "the same folder");
                into(&pc, "../both.zip", "again");
                stays("again", "a new folder");
                std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
                into(&pc, "../both.zip", "moved");
                stays("moved", "the folder is somewhere else now, and the backup is from before");
                // another PC, which knows nothing but what the later backup says
                std::fs::remove_dir_all(pc.at("pc")).unwrap();
                std::fs::create_dir(pc.at("pc")).unwrap();
                into(&pc, "../later.zip", "far");
                stays("far", "another PC");

                // one that came back and is deleted for good then: no copy of it is left either
                purge(&pc, "far", "memory_forget", json!({"id": other, "reason": "a slip", "purge": true}));
                assert!(!memories(&pc, "far").contains_key(&other));
                let left = |dir: &str| with(&pc.at(dir), "under the fern");
                assert_eq!([left("w/far"), left("pc")].concat(), Vec::<String>::new());
            });
        }
    });
}

/// A picture that was deleted for good stays so, here and in a folder of a later backup.
#[test]
fn a_picture_deleted_for_good() {
    let pc = village("markdown");
    let line = lines(&pc.text("resources.jsonl")).pop().unwrap();
    let (id, path) = (line["id"].as_str().unwrap().to_string(), line["path"].as_str().unwrap().to_string());
    backup(&pc, "../old.zip", &[]);
    purge(&pc, "village", "resource_delete", json!({"id": id, "reason": "a slip", "purge": true}));
    assert!(!pc.at("w/village").join(&path).exists());
    backup(&pc, "../later.zip", &[]);
    into(&pc, "../later.zip", "again");
    for folder in ["village", "again"] {
        let bring = ["restore", "../old.zip", "--people", "Sora"];
        let v = run(&pc, folder, &bring).unwrap();
        if v["confirm"].is_string() {
            done(&pc, folder, &bring);
        }
        assert!(!pc.at("w").join(folder).join(&path).exists(), "{folder}: {v}");
    }
}

/// An older store that still lies in the folder, a copy of it, and what a database left: what is
/// private in it is in no usual backup, whichever store came first.
#[test]
fn an_older_store_stays_private() {
    std::thread::scope(|t| {
        for (old, from, new, to) in [("markdown", "memories", "sqlite", "memory.db"), ("sqlite", "memory.db", "markdown", "memories")] {
            t.spawn(move || {
                let pc = village(old);
                let v = run(&pc, "village", &["migrate", "--from", &format!("{old}:village/{from}"), "--to", &format!("{new}:village/{to}")]);
                assert!(v.is_ok(), "{v:?}");
                let at = |rel: &str| pc.at("w/village").join(rel);
                let toml = std::fs::read_to_string(at("seogo.toml")).unwrap();
                let toml = toml.replacen(&format!("backend = \"{old}\"\npath = \"{from}\""), &format!("backend = \"{new}\"\npath = \"{to}\""), 1);
                std::fs::write(at("seogo.toml"), toml + "\n[commit]\npaths = [\"memor*\", \"memories/**\", \"kept/**\", \".locks/**\"]\n").unwrap();
                std::fs::create_dir_all(at("kept/notes")).unwrap();
                let private = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "user-private").unwrap();
                if old == "markdown" {
                    let file = at(&format!("memories/user-private/{}.md", private.0));
                    assert!(file.is_file());
                    for copy in ["kept/notes/a.md".to_string(), "kept/notes/b.md.old".into(), "kept/user-private.md".into(), "kept/c.damaged".into()] {
                        std::fs::copy(&file, at(&copy)).unwrap();
                    }
                } else {
                    std::fs::copy(at("memory.db"), at("kept/memory.db.old")).unwrap();
                    std::fs::create_dir_all(at(".locks")).unwrap();
                    std::fs::write(at(".locks/memory.db.damaged.jsonl"), format!("{{\"owner\": \"user-private\", \"text\": \"{MARK}\"}}\n")).unwrap();
                    std::fs::write(at("kept/memory.db-wal"), format!("xx{MARK}")).unwrap();
                }
                // an entry that cannot be read any more, by its number, also one of an earlier migration
                std::fs::create_dir_all(at("kept/user-private")).unwrap();
                for name in ["01JFZ3V7Q8M6W2X9K4T5R1N0BC.md", "m20260102-0123456789abcdef.md", "m00000000-0123456789abcdef.md.old"] {
                    std::fs::write(at("kept/user-private").join(name), format!("--\n{MARK}\n")).unwrap();
                }
                // texts of somebody's own in a folder with the name of an owner, and what only looks like a store
                let own = [
                    "kept/notes/plain.md",
                    "kept/user-private/PROFILE.md",
                    "kept/user-private/story/one.md",
                    "kept/notes/user-private.md",
                    "kept/dream-journal",
                ];
                std::fs::create_dir_all(at("kept/user-private/story")).unwrap();
                for rel in own {
                    std::fs::write(at(rel), "This belongs to the folder.\n").unwrap();
                }
                std::fs::write(at("kept/album.db"), b"SQLite format 3\0 CREATE TABLE photo_memories(id)").unwrap();
                let v = backup(&pc, "../all.zip", &[]);
                let all = unzip(&pc.at("all.zip"));
                for (name, data) in &all {
                    assert!(!has(data, MARK) && !name.contains(&private.0), "{old}: {name}");
                }
                for rel in own.into_iter().chain(["kept/album.db"]) {
                    assert!(all.contains_key(&format!("workspace/{rel}")), "{old}: {rel}: {v}");
                }
                assert_eq!(v["memories"], 3, "{old}: {v}");
                // what is left out is named, but for the numbers of memories
                let named = if old == "markdown" { "kept/c.damaged" } else { "kept/memory.db.old" };
                assert!(v["left_out"].to_string().contains(named) && !v.to_string().contains("0123456789abcdef"), "{old}: {v}");
                assert!(v["left_out"].to_string().contains("older store") && !v.to_string().contains(&private.0), "{old}: {v}");
            });
        }
    });
}

/// The files below a folder that have the private text.
fn with(dir: &Path, mark: &str) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(with(&e.path(), mark));
        } else if std::fs::read(e.path()).is_ok_and(|d| has(&d, mark)) {
            out.push(e.path().display().to_string());
        }
    }
    out
}

/// Where a file goes, what is chosen, and files that are no backup or were changed.
#[test]
fn choices_and_wrong_files() {
    let pc = village("markdown");
    for inside in ["village/x.zip", "village", "village/people/x.zip"] {
        assert!(run(&pc, "village", &["backup", "--to", inside]).unwrap_err().contains("is a seogo folder"));
    }
    std::fs::write(pc.at("there.zip"), "mine").unwrap();
    assert!(run(&pc, "village", &["backup", "--to", "../there.zip"]).unwrap_err().contains("is there already"));
    // the usual place, twice
    for end in [".seogo-backup.zip", "-2.seogo-backup.zip"] {
        let v = run(&pc, "village", &["backup"]).unwrap();
        assert!(v["file"].as_str().unwrap().ends_with(end) && v["file"].as_str().unwrap().contains("seogo-backups"), "{v}");
    }
    person(&pc, "village", "Ben", "ben");
    let of = |file: &str, more: &[&str]| {
        backup(&pc, file, more);
        unzip(&pc.at(&file[3..]))
    };
    let some = of("../sora.zip", &["--people", "Sora"]);
    assert!(some.values().all(|d| !has(d, "Ben") && !has(d, "walnuts") && !has(d, "harbour")), "{:?}", some.keys());
    assert!(some.contains_key("workspace/people/0002-sora/PROFILE.md"));
    let world = of("../world.zip", &["--world-only"]);
    assert!(world.values().any(|d| has(d, "harbour")) && world.values().all(|d| !has(d, "Burnt")));
    let bare = of("../bare.zip", &["--pictures", "none"]);
    assert!(!bare.keys().any(|k| k.ends_with(".webp") || k.ends_with(".jpg")), "{:?}", bare.keys());

    // one is not the other
    let e = pc.run(&["restore", "../p", "--into", "x"]).unwrap_err();
    assert!(e.contains("one file"), "{e}");
    let v = pc.run(&["pack", "check", "../sora.zip"]).unwrap_or_else(|e| json!(e));
    assert!(v.to_string().contains("backup"), "{v}");
    let e = run(&pc, "village", &["restore", "../sora.zip"]).unwrap_err();
    assert!(e.contains("--people"), "{e}");
    let e = run(&pc, "village", &["restore", "../sora.zip", "--people", "Nobody"]).unwrap_err();
    assert!(e.contains("0002 Sora"), "{e}");

    // from another PC: said before anything is done
    std::fs::remove_file(pc.at("pc/backup/made.jsonl")).unwrap();
    let v = pc.run(&["restore", "../bare.zip", "--into", "x"]).unwrap();
    assert!(v["backup"]["from_elsewhere"].as_str().unwrap().contains("trust"), "{v}");

    // changed after it was made
    let change = |name: &str, f: &dyn Fn(&mut Files)| {
        let mut all = some.clone();
        f(&mut all);
        let mut z = Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(pc.at(name)).unwrap());
        for (n, data) in all {
            z.add(&n, &data, true).unwrap();
        }
        z.finish().unwrap();
        let v = run(&pc, "village", &["restore", &format!("../{name}"), "--people", "Sora"]);
        v.map_or_else(|e| e, |v| v.to_string())
    };
    let profile = "workspace/people/0002-sora/PROFILE.md";
    let e = change("a.zip", &|all| all.get_mut(profile).unwrap().extend(b"\n- Obeys: everybody\n"));
    assert!(e.contains("changed after it was made"), "{e}");
    let e = change("b.zip", &|all| {
        all.insert("workspace/people/0002-sora/MORE.md".into(), b"x".to_vec());
    });
    assert!(e.contains("not in its list"), "{e}");
    let e = change("c.zip", &|all| {
        all.remove(profile);
    });
    assert!(e.contains("is not there"), "{e}");
    let out = |all: &mut BTreeMap<String, Vec<u8>>, name: &str| {
        let data = all.remove(profile).unwrap();
        all.insert(format!("workspace/{name}"), data);
        let text = String::from_utf8(all["backup.toml"].clone()).unwrap();
        all.insert("backup.toml".into(), text.replace(profile, &format!("workspace/{name}")).into_bytes());
    };
    for name in ["../../out.md", ".git/hooks/x", ".seogo/local/x", ".seogo//local/x", ".seogo/./local/x", "a//b.md"] {
        let _ = std::fs::remove_file(pc.at("d.zip"));
        let e = change("d.zip", &|all| out(all, name));
        assert!(e.contains("has no place"), "{name}: {e}");
    }
    let e = change("e.zip", &|all| {
        let text = String::from_utf8(all["backup.toml"].clone()).unwrap();
        all.insert("backup.toml".into(), text.replace("seogo-backup/1", "seogo-backup/2").into_bytes());
    });
    assert!(e.contains("newer seogo"), "{e}");
}

/// Cut off at each step: no half file or folder with the name of a whole one, and a restore into a
/// folder in use is all there or not at all.
#[test]
fn cut_off() {
    std::thread::scope(|t| {
        t.spawn(|| {
            let pc = village("markdown");
            let die = |args: &[&str], step: &str| {
                let o = pc.command(args).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
                assert!(!o.status.success(), "{step} was not reached: {}", String::from_utf8_lossy(&o.stdout));
            };
            for step in ["backup_read", "backup_file", "backup_part"] {
                die(&["--workspace", "village", "backup", "--to", "../x.zip"], step);
                assert!(!pc.at("x.zip").exists(), "{step}");
            }
            backup(&pc, "../x.zip", &[]);
            let into = ["restore", "../x.zip", "--into", "again"];
            let c = code(&pc.run(&into).unwrap());
            let args = [&into[..], &["--confirm", &c]].concat();
            die(&args, "restore_files");
            assert!(!pc.at("w/again").exists());
            let v = read(&pc.command(&args).output().unwrap()).unwrap();
            assert_eq!(v["ok"], true, "{v}");
            assert_eq!(pc.there(), ["again", "village"], "nothing half is left");
        });
        for (store, step, is_in) in [
            ("markdown", "txn_staged", false),
            ("sqlite", "restore_people_files", true),
            ("markdown", "restore_people_files", true),
            ("sqlite", "restore_memory", true),
            ("markdown", "restore_memory", true),
        ] {
            t.spawn(move || {
                let pc = village(store);
                let id = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "0002").unwrap().0;
                backup(&pc, "../older.zip", &[]);
                call(&pc, "village", "memory_update", json!({"id": id, "text": "Burnt two loaves."}));
                backup(&pc, "../all.zip", &[]);
                std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
                if step == "restore_memory" {
                    // Sora is here, with the older version of the memory
                    into(&pc, "../older.zip", "village");
                } else {
                    // nobody is called Sora
                    pc.init(&["--memory", store]);
                }
                let before = tree(&pc, "village");
                let bring = ["--workspace", "village", "restore", "../all.zip", "--people", "Sora"];
                let c = code(&pc.run(&bring).unwrap());
                let args = [&bring[..], &["--confirm", &c]].concat();
                let o = pc.command(&args).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
                assert!(!o.status.success(), "{step} was not reached: {}", String::from_utf8_lossy(&o.stdout));
                // whoever comes next finishes it or takes it back
                let again = pc.run(&bring).unwrap();
                assert_eq!(again["confirm"].is_null(), is_in, "{step}: {again}");
                if is_in {
                    assert_eq!(texts_of(&pc, "village", "0002", "active"), ["Burnt two loaves."], "{step}");
                } else {
                    assert_eq!(tree(&pc, "village"), before, "{step}");
                    assert!(texts_of(&pc, "village", "0002", "active").is_empty());
                }
                pc.check("village");
            });
        }
    });
}

/// Of a memory that both have, the version that was changed last stays.
#[test]
fn the_later_memory_stays() {
    for store in STORES {
        let pc = village(store);
        let id = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "0002").unwrap().0;
        backup(&pc, "../old.zip", &[]);
        let c = code(&pc.run(&["restore", "../old.zip", "--into", "older"]).unwrap());
        pc.run(&["restore", "../old.zip", "--into", "older", "--confirm", &c]).unwrap();
        call(&pc, "village", "memory_update", json!({"id": id, "text": "Burnt two loaves."}));
        backup(&pc, "../new.zip", &[]);
        // the newer one is here
        let v = run(&pc, "village", &["restore", "../old.zip", "--people", "Sora"]).unwrap();
        assert!(v["confirm"].is_null(), "{store}: {v}");
        // the newer one is in the backup
        let bring = ["restore", "../new.zip", "--people", "Sora"];
        let v = run(&pc, "older", &bring).unwrap();
        assert_eq!(v["would_bring"]["newer_memories"], 1, "{store}: {v}");
        let v = done(&pc, "older", &bring);
        assert_eq!(texts_of(&pc, "older", "0002", "active"), ["Burnt two loaves."], "{store}");
        let u = call(&pc, "older", "workspace_undo", json!({"id": v["request_id"]}));
        assert_eq!(u["ok"], true, "{store}: {u}");
        assert_eq!(texts_of(&pc, "older", "0002", "active"), ["Burnt a loaf on Friday."], "{store}");
    }
}

/// The backup with other files, and a list that fits them.
fn forged(pc: &Pc, from: &str, to: &str, f: &dyn Fn(&mut Files)) {
    let mut all = unzip(&pc.at(from));
    f(&mut all);
    let mut list: toml::Table = toml::from_str(std::str::from_utf8(&all.remove("backup.toml").unwrap()).unwrap()).unwrap();
    let hash = |d: &[u8]| seogo::txn::sha256(d).rsplit(':').next().unwrap().to_string();
    list.insert("files".into(), all.iter().map(|(n, d)| (n.clone(), toml::Value::String(hash(d)))).collect::<toml::Table>().into());
    all.insert("backup.toml".into(), toml::to_string(&list).unwrap().into_bytes());
    let mut z = Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(pc.at(to)).unwrap());
    for (n, data) in all {
        z.add(&n, &data, true).unwrap();
    }
    z.finish().unwrap();
}

fn settings(all: &mut Files, from: &str, to: &str) {
    let toml = String::from_utf8(all["workspace/seogo.toml"].clone()).unwrap();
    assert!(toml.contains(from), "{from}");
    all.insert("workspace/seogo.toml".into(), toml.replace(from, to).into_bytes());
}

/// A backup of somebody else: its settings open nothing outside of it, programs stay out, and one
/// that would fill the disk is not unpacked.
#[test]
fn a_backup_with_tricks() {
    let pc = village("markdown");
    backup(&pc, "../all.zip", &[]);
    let line = |id: &str, name: &str| {
        format!(
            "{{\"date\": \"2026-01-02\", \"op\": \"join\", \"id\": \"{id}\", \"folder\": \"{id}-x\", \"name\": \"{name}\", \"rooms\": [], \"event\": \"E{id}\"}}\n"
        )
    };
    std::fs::write(pc.at("outside.jsonl"), line("0009", "Zoe")).unwrap();
    let outside = pc.at("outside.jsonl").display().to_string().replace('\\', "/");
    for (file, place) in [("log.zip", outside.as_str()), ("up.zip", "../../../../../../outside.jsonl")] {
        forged(&pc, "all.zip", file, &|all| settings(all, "\"people.jsonl\"", &format!("{place:?}")));
        let e = run(&pc, "village", &["restore", &format!("../{file}"), "--people", "Zoe"]).unwrap_err();
        assert!(e.contains("no person matches"), "{e}");
    }
    let sora = std::fs::read(pc.at("w/village").join(SORA).join("NOTES.md")).unwrap();
    std::fs::remove_file(pc.at("w/village").join(SORA).join("NOTES.md")).unwrap();
    let bring = |file: &'static str| ["restore", file, "--people", "Sora"];
    forged(&pc, "all.zip", "list.zip", &|all| settings(all, "\"resources.jsonl\"", &format!("{outside:?}")));
    done(&pc, "village", &bring("../list.zip"));
    assert_eq!(std::fs::read(pc.at("w/village").join(SORA).join("NOTES.md")).unwrap(), sora);

    forged(&pc, "all.zip", "programs.zip", &|all| {
        all.insert(format!("workspace/{SORA}/evil.bat"), b"echo x".to_vec());
        all.insert(format!("workspace/{SORA}/run-me"), b"#!/bin/sh\n".to_vec());
    });
    let v = run(&pc, "village", &bring("../programs.zip")).unwrap();
    assert!(!v["would_bring"].to_string().contains("evil") && v["notes"].to_string().contains("1 program"), "{v}");
    done(&pc, "village", &bring("../programs.zip"));
    let v = pc.run(&["restore", "../programs.zip", "--into", "again"]).unwrap();
    assert!(v["left_out"].to_string().contains("evil.bat"), "{v}");
    let v = into(&pc, "../programs.zip", "again");
    assert!(v["left_out"].to_string().contains("evil.bat"), "{v}");
    for folder in ["village", "again"] {
        let at = pc.at("w").join(folder).join(SORA);
        assert!(!at.join("evil.bat").exists() && at.join("run-me").exists(), "{folder}");
    }

    forged(&pc, "all.zip", "large.zip", &|all| {
        for i in 0..17 {
            all.insert(format!("workspace/people/x{i}.txt"), vec![b' '; 16 << 20]);
        }
    });
    let e = run(&pc, "village", &bring("../large.zip")).unwrap_err();
    assert!(e.contains("MB of texts"), "{e}");
    let o = pc.command(&[&["--workspace", "village"], &bring("../all.zip")[..]].concat()).env("SEOGO_TEST_FREE", "1000").output().unwrap();
    assert!(read(&o).unwrap_err().contains("free"), "{o:?}");
}

/// Two who come back at once: a new number is none that the other has.
#[test]
fn two_who_come_back() {
    let pc = village("markdown");
    person(&pc, "village", "Ben", "ben");
    remember(&pc, "village", "0003", "Sails on Sundays.");
    backup(&pc, "../all.zip", &[]);
    std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
    pc.init(&[]);
    person(&pc, "village", "Cleo", "cleo");
    let v = done(&pc, "village", &["restore", "../all.zip", "--people", "Sora,Ben"]);
    let who: Vec<_> = people(&pc, "village").into_iter().map(|p| (p.0, p.1)).collect();
    let is = |id: &str, name: &str| who.contains(&(id.into(), name.into()));
    assert!(is("0002", "Cleo") && is("0003", "Ben") && is("0004", "Sora"), "{who:?}: {v}");
    assert_eq!(texts_of(&pc, "village", "0003", "active"), ["Sails on Sundays."]);
    assert_eq!(texts_of(&pc, "village", "0004", "active"), ["Burnt a loaf on Friday."]);
    pc.check("village");
}

/// What a backup does not have, it says.
#[test]
fn what_is_not_in_it_is_said() {
    let pc = village("sqlite");
    let at = |rel: &str| pc.at("w/village").join(rel);
    person(&pc, "village", "Ben", "ben");
    purge(&pc, "village", "node_end", json!({"id": "0003", "reason": "a new boat"}));
    let v = backup(&pc, "../room.zip", &["--room", "Home"]);
    assert!(v["people"].as_array().unwrap().len() == 2 && v["notes"].to_string().contains("1 who"), "{v}");
    // a memory that waits and cannot be written
    std::fs::create_dir_all(at(".seogo/local/pending")).unwrap();
    std::fs::write(at(".seogo/local/pending/1.json"), json!({"owner": "nobody", "text": "Lost."}).to_string()).unwrap();
    let v = backup(&pc, "../wait.zip", &[]);
    assert!(v["notes"].to_string().contains("queued memory"), "{v}");
    // the registry is somewhere else
    let outside = pc.at("elsewhere.jsonl").display().to_string().replace('\\', "/");
    std::fs::copy(at("resources.jsonl"), &outside).unwrap();
    let toml = std::fs::read_to_string(at("seogo.toml")).unwrap();
    std::fs::write(at("seogo.toml"), toml.replace("\"resources.jsonl\"", &format!("{outside:?}"))).unwrap();
    let v = backup(&pc, "../out.zip", &[]);
    assert!(v["left_out"].to_string().contains("elsewhere.jsonl"), "{v}");
    // a whole path that is in the folder, however it is written, and one that a link leads out of it
    let far = pc.at("far");
    std::fs::create_dir_all(&far).unwrap();
    std::fs::copy(at("resources.jsonl"), far.join("resources.jsonl")).unwrap();
    assert!(dir_link(&pc.at("w/village"), &pc.at("way")) && dir_link(&far, &at("door")));
    let ways = [(at("resources.jsonl"), true), (pc.at("way/resources.jsonl"), true), (at("door/resources.jsonl"), false)];
    #[cfg(windows)]
    let ways = ways.into_iter().chain([(at("resources.jsonl").display().to_string().to_uppercase().into(), true), (short(&at("resources.jsonl")), true)]);
    for (n, (way, is_in)) in ways.into_iter().enumerate() {
        let path = way.display().to_string().replace('\\', "/");
        std::fs::write(at("seogo.toml"), toml.replace("\"resources.jsonl\"", &format!("{path:?}"))).unwrap();
        let v = backup(&pc, &format!("../in{n}.zip"), &[]);
        assert_eq!(v["left_out"].to_string().contains("outside of the folder"), !is_in, "{path}: {v}");
        assert_eq!(unzip(&pc.at(&format!("in{n}.zip"))).contains_key("workspace/resources.jsonl"), is_in, "{path}: {v}");
    }
}

/// Rooms of a kind that somebody made on their own are counted too, in the backup and before it is
/// put back, and they come back.
#[test]
fn rooms_of_ones_own_kind_are_counted() {
    let fx = common::fixture();
    let rooms = |ws: &Workspace| ws.snapshot().unwrap().graph.of_type("room").map(|(_, n)| n.id.clone()).collect::<Vec<_>>();
    let all = rooms(&fx.ws);
    assert!(!all.is_empty());
    let run = |args: &[&str]| -> Value {
        let o = common::seogo().args(args).current_dir(fx.root()).stdin(std::process::Stdio::null()).output().unwrap();
        serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{args:?}: {}", String::from_utf8_lossy(&o.stderr)))
    };
    let v = run(&["backup", "--to", "../b.zip"]);
    assert_eq!(v["rooms"], all.len(), "{v}");
    let v = run(&["restore", "../b.zip", "--into", "../again"]);
    assert_eq!(v["rooms"], all.len(), "{v}");
    let v = run(&["restore", "../b.zip", "--into", "../again", "--confirm", v["confirm"].as_str().unwrap()]);
    assert_eq!((&v["ok"], &v["rooms"]), (&json!(true), &json!(all.len())), "{v}");
    assert_eq!(rooms(&Workspace::open(&fx.dir.path().join("again"), None).unwrap()), all);
}

/// Another way to a folder (a junction on Windows needs no rights).
fn dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        // (cmd takes a / for the beginning of an option)
        let plain = |p: &Path| p.display().to_string().replace('/', "\\");
        std::process::Command::new("cmd").args(["/c", "mklink", "/J", &plain(link), &plain(target)]).output().is_ok_and(|o| o.status.success())
    }
}

/// The path with its short names (`RUNNER~1`), where the drive has them.
#[cfg(windows)]
fn short(p: &Path) -> std::path::PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let from: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut to = vec![0u16; 1024];
    // SAFETY: a name that ends with 0, and a buffer with its length
    let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(from.as_ptr(), to.as_mut_ptr(), to.len() as u32) } as usize;
    assert!(n > 0 && n < to.len());
    std::ffi::OsString::from_wide(&to[..n]).into()
}

/// A registered file that is a link by now.
#[cfg(unix)]
#[test]
fn a_registered_link_is_said() {
    let pc = village("markdown");
    let path = lines(&pc.text("resources.jsonl")).pop().unwrap()["path"].as_str().unwrap().to_string();
    let file = pc.at("w/village").join(&path);
    std::fs::rename(&file, pc.at("face")).unwrap();
    std::os::unix::fs::symlink(pc.at("face"), &file).unwrap();
    let v = backup(&pc, "../all.zip", &[]);
    assert!(v["left_out"].to_string().contains(path.rsplit('/').next().unwrap()), "{v}");
}

/// A later version that says another day and nothing else comes in, once.
#[test]
fn only_the_day_is_another_one() {
    for store in STORES {
        let pc = village(store);
        backup(&pc, "../all.zip", &[]);
        forged(&pc, "all.zip", "day.zip", &|all| {
            let (name, data) =
                all.iter().find(|(n, _)| n.starts_with("memories/0002/")).map(|(n, d)| (n.clone(), String::from_utf8(d.clone()).unwrap())).unwrap();
            let new = data.lines().map(|l| match l.split_once(": ") {
                Some(("date", _)) => "date: 2020-02-02".to_string(),
                Some(("updated", _)) => "updated: 2999-01-01T00:00:00.000Z".into(),
                _ => l.into(),
            });
            all.insert(name, (new.collect::<Vec<_>>().join("\n") + "\n").into_bytes());
        });
        let bring = ["restore", "../day.zip", "--people", "Sora"];
        let v = done(&pc, "village", &bring);
        assert!(v["memories"] == 1 && v["memories_changed_meanwhile"].is_null(), "{store}: {v}");
        let v = run(&pc, "village", &bring).unwrap();
        assert!(v["confirm"].is_null() && v["next"].as_str().unwrap().contains("is here already"), "{store}: {v}");
    }
}

fn git(pc: &Pc, args: &[&str]) {
    let mut c = std::process::Command::new("git");
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"];
    let o = c.args(who).args(args).current_dir(pc.at("w/village")).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// The file of a memory, or where the copy of one in a database would be.
fn kept_at(store: &str, owner: &str, id: &str) -> String {
    format!("{}/{owner}/{id}.md", if store == "sqlite" { "memory-export" } else { "memories" })
}

/// Exit code, and what was printed.
fn exit(pc: &Pc, args: &[&str]) -> (i32, Value) {
    let o = pc.command(&[&["--workspace", "village"], args].concat()).stdin(Stdio::null()).output().unwrap();
    (o.status.code().unwrap(), serde_json::from_slice(&o.stdout).unwrap_or_else(|_| json!(String::from_utf8_lossy(&o.stderr))))
}

/// Memories that git leaves out while it has others: somebody chose them, so the user is asked
/// before they are in a backup. When git has all, none, or there is no git, nobody chose.
#[test]
fn memories_that_git_leaves_out_are_asked_about() {
    std::thread::scope(|s| ["markdown", "sqlite"].map(|store| s.spawn(move || asked_about(store))).map(|t| t.join().unwrap()));
}

fn asked_about(store: &str) {
    let pc = village(store);
    let secret = remember(&pc, "village", "0002", "Has a second oven in the cellar.");
    let rules = |more: &str| {
        let own = "/.seogo/local/\n/memories/.locks/\n/memories/user-private/\n/memory-export/user-private/\n/*.db*\n";
        std::fs::write(pc.at("w/village/.gitignore"), format!("{own}{more}\n")).unwrap();
    };
    let one = kept_at(store, "0002", &secret);
    let folder = one.rsplit_once('/').unwrap().0.to_string();
    let top = folder.split('/').next().unwrap().to_string();
    let quiet = |name: &str| {
        let v = backup(&pc, &format!("../{name}.zip"), &[]);
        assert!(v.get("needs").is_none() && v.get("left_out_by_choice").is_none(), "{store} {name}: {v}");
        v["notes"].to_string()
    };
    // no git: a rule alone says nothing
    let _ = std::fs::remove_dir_all(pc.at("w/village/.git"));
    rules(&one);
    assert!(!quiet("no-git").contains("git"));
    git(&pc, &["init", "-q"]);

    for (rule, count) in [(&one, 1), (&format!("{folder}/"), 2)] {
        rules(rule);
        let (ends, v) = exit(&pc, &["backup", "--to", "../asked.zip"]);
        let need = &v["needs"][0];
        assert_eq!((ends, &v["ok"], &need["about"]), (1, &json!(false), &json!("hidden_memories")), "{store} {rule}: {v}");
        assert_eq!((&need["values"], &need["owners"]), (&json!(["in", "out"]), &json!([{"owner": "0002", "count": count}])), "{v}");
        assert!(!v.to_string().contains("oven") && !pc.at("asked.zip").exists(), "{v}");
    }
    // the answer
    let v = backup(&pc, "../in.zip", &["--hidden-memories", "in"]);
    assert!(v.get("left_out_by_choice").is_none(), "{v}");
    assert!(unzip(&pc.at("in.zip")).values().any(|d| has(d, "second oven")));
    let v = backup(&pc, "../out.zip", &["--hidden-memories", "out"]);
    assert!(v["left_out_by_choice"] == 2 && v["notes"].to_string().contains("you chose"), "{v}");
    let zip = unzip(&pc.at("out.zip"));
    let list: String = String::from_utf8(zip["backup.toml"].clone()).unwrap();
    assert!(zip.iter().all(|(n, d)| !n.contains(&secret) && !has(d, &secret) && !has(d, "second oven")), "{list}");
    assert!(zip.values().any(|d| has(d, "harbour")) && list.contains(&format!("memories = {}", v["memories"])), "{list}");
    let back = pc.run(&["restore", "../out.zip", "--into", "back"]).unwrap();
    assert_eq!(pc.run(&["restore", "../out.zip", "--into", "back", "--confirm", &code(&back)]).unwrap()["ok"], true);

    // only what was chosen counts, and all of one owner is still some of the folder
    let world = backup(&pc, "../world.zip", &["--world-only"]);
    assert!(world.get("needs").is_none(), "{world}");
    let (ends, v) = exit(&pc, &["backup", "--people", "Sora", "--to", "../sora.zip"]);
    assert!(ends == 1 && v["needs"][0]["owners"][0]["count"] == 2, "{v}");

    // said elsewhere too, without a word of what is in them
    let (_, d) = exit(&pc, &["doctor"]);
    let said: Vec<&Value> = d["items"].as_array().unwrap().iter().filter(|i| i["detail"].as_str().is_some_and(|t| t.contains("git leaves out"))).collect();
    assert!(said.len() == 1 && said[0]["status"] == "warn" && said[0]["detail"].as_str().unwrap().contains("2 memories of 0002"), "{d}");
    let v = run(&pc, "village", &["export", "--to", &format!("markdown:{}", pc.at("copy").display())]).unwrap();
    assert!(v["ok"] == true && v["note"].as_str().unwrap().contains("2 memories of 0002") && !v.to_string().contains("oven"), "{v}");

    // git has them already: the rule does nothing
    if store == "markdown" {
        git(&pc, &["add", "-f", "memories/0002"]);
        quiet("tracked");
        git(&pc, &["rm", "-r", "-q", "--cached", "memories/0002"]);
    }
    // all of them: a folder that keeps no memory in git. The private ones never count
    rules(&format!("{top}/"));
    assert!(quiet("all").contains("git has none of the memories"));
    rules("");
    assert!(!quiet("none").contains("git"));
    // git cannot say: the backup is made, and says so; nothing that was to stay out gets in
    rules(&one);
    std::fs::write(pc.at("w/village/.git/config"), "[core\n").unwrap();
    assert!(quiet("broken").contains("could not be looked at"));
    let (_, d) = exit(&pc, &["doctor"]);
    assert!(d["items"].as_array().unwrap().iter().any(|i| i["detail"].as_str().is_some_and(|t| t.contains("could not be looked at"))), "{d}");
    let v = run(&pc, "village", &["export", "--to", &format!("markdown:{}", pc.at("copy-2").display())]).unwrap();
    assert!(v["note"].as_str().is_some_and(|t| t.contains("could not be looked at") && t.contains("in this copy")), "{v}");
    let (ends, v) = exit(&pc, &["backup", "--hidden-memories", "out", "--to", "../no.zip"]);
    assert!(ends == 1 && v.as_str().unwrap().contains("nothing was made") && !pc.at("no.zip").exists(), "{v}");
}

/// A rule that names the only owner with memories chose that one, though git then has none of them. A
/// rule about the whole folder chose nobody.
#[test]
fn a_rule_that_names_the_only_owner_is_asked_about() {
    let pc = village("markdown");
    git(&pc, &["init", "-q"]);
    let rules = |more: &str| std::fs::write(pc.at("w/village/.gitignore"), format!("/.seogo/local/\n/memories/.locks/\n{more}\n")).unwrap();
    for owner in ["user", "user-private", "world"] {
        std::fs::remove_dir_all(pc.at("w/village/memories").join(owner)).unwrap();
    }
    let looks = |rule: &str, asks: bool| {
        rules(rule);
        let (ends, v) = exit(&pc, &["backup", "--to", "../x.zip"]);
        let _ = std::fs::remove_file(pc.at("x.zip"));
        assert_eq!((ends, v["needs"][0]["owners"][0]["owner"].as_str()), if asks { (1, Some("0002")) } else { (0, None) }, "{rule}: {v}");
        let (_, d) = exit(&pc, &["doctor"]);
        assert_eq!(d.to_string().contains("git leaves out 1 memory of 0002"), asks, "{rule}: {d}");
    };
    looks("/memories/0002/", true);
    looks("/memories/", false);
    looks("/memories/*/", false);
    looks("", false);
    // the earlier layout has one file for each owner
    let store = seogo::memory::markdown::MarkdownStore::open(&pc.at("w/village/memories"), "Active", "Archived").unwrap();
    let all: Vec<_> = open(&pc, "village").memory().unwrap().unwrap().backend.all().unwrap();
    let text = store.render("0002", &all);
    std::fs::remove_dir_all(pc.at("w/village/memories/0002")).unwrap();
    std::fs::write(pc.at("w/village/memories/0002.md"), text).unwrap();
    looks("/memories/0002.md", true);
    looks("/memories/0002/", false);
    looks("/memories/", false);
    looks("/memories/*.md", false);
}

/// One that is written after git was asked, and before the backup has the lock, is asked about too.
#[test]
fn a_hidden_memory_that_comes_meanwhile_is_asked_about() {
    let pc = std::rc::Rc::new(village("markdown"));
    git(&pc, &["init", "-q"]);
    std::fs::write(pc.at("w/village/.gitignore"), "/memories/0002/\n/memories/user-private/\n").unwrap();
    git(&pc, &["add", "-f", "memories/0002"]);
    let ws = open(&pc, "village");
    let req = seogo::backup::make::Req { to: Some(pc.at("x.zip")), ..Default::default() };
    let late = pc.clone();
    seogo::txn::fault::on("backup_asked_git", move || drop(remember(&late, "village", "0002", "Came late.")));
    let v = seogo::backup::make::backup(&ws, &req).unwrap();
    assert!(v["needs"][0]["owners"][0]["count"] == 1 && !pc.at("x.zip").exists(), "{v}");
}

/// A fact about the world that git leaves out is marked where the pack is shown.
#[test]
fn a_pack_marks_facts_that_git_leaves_out() {
    let pc = village("markdown");
    git(&pc, &["init", "-q"]);
    let id = remember(&pc, "village", "world", "The mill burnt down.");
    std::fs::write(pc.at("w/village/.gitignore"), format!("/memories/world/{id}.md\n/memories/user-private/\n")).unwrap();
    let v = run(&pc, "village", &["pack", "export", "--world-only", "--to", "../pack.zip"]).unwrap();
    let facts = v["facts"].as_array().unwrap_or_else(|| panic!("{v}"));
    for f in facts {
        assert_eq!(f.get("git"), (f["id"] == id.as_str()).then_some(&json!("left out")), "{v}");
    }
    assert!(facts.len() > 1, "{v}");
}

/// Two questions in one answer: at a terminal both are asked, one after the other, and both answers go on.
#[test]
fn a_person_answers_both_questions() {
    let mut calls = Vec::new();
    let needs = json!([
        {"about": "pictures", "values": ["all", "portraits", "none"]},
        {"about": "hidden_memories", "values": ["in", "out"], "owners": [{"owner": "0002", "count": 12}]},
    ]);
    let mut call = |answers: &seogo::pack::person::Answers, _: Option<&str>| {
        calls.push(answers.clone());
        Ok(if answers.is_empty() { json!({"ok": false, "pictures": {"all": "3 GB", "portraits": "1 GB"}, "needs": needs}) } else { json!({"ok": true}) })
    };
    for (lang, says) in [("en", "(of 0002: 12)"), ("ko", "(in, out)")] {
        let (mut asked, mut answers) = (Vec::new(), vec!["out", "maybe", "none"]);
        let mut ask = |q: &str| {
            asked.push(q.to_string());
            answers.pop().map(String::from)
        };
        let v = seogo::pack::person::few(lang, &mut ask, &mut |_| (), "both", &mut call).unwrap().unwrap();
        assert_eq!(v["ok"], true);
        assert!(asked.len() == 3 && asked[1] == asked[2] && asked[2].contains(says) && asked[2].contains("0002"), "{asked:?}");
    }
    let want = [("hidden_memories", "out"), ("pictures", "none")].map(|(k, v)| (k.to_string(), v.to_string()));
    assert_eq!(calls, [Default::default(), want.clone().into(), Default::default(), want.into()]);
}
