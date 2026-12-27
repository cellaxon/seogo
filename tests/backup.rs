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

/// A private memory that was deleted for good does not come back, also not into a new folder.
#[test]
fn deleted_for_good() {
    for store in STORES {
        let pc = village(store);
        let id = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "user-private").unwrap().0;
        done(&pc, "village", &["backup", "--private", "--to", "../both.zip"]);
        let v = call(&pc, "village", "memory_forget", json!({"id": id, "reason": "a slip", "purge": true}));
        if v["confirm"].is_string() {
            call(&pc, "village", "memory_forget", json!({"id": id, "reason": "a slip", "purge": true, "confirm": v["confirm"]}));
        }
        assert!(!memories(&pc, "village").contains_key(&id), "{v}");
        let file = "../both.private.seogo-backup.zip";
        let v = run(&pc, "village", &["restore", file]).unwrap();
        assert!(v["confirm"].is_null() && v["deleted_for_good"].as_str().unwrap().starts_with("1 private"), "{v}");
        let c = code(&pc.run(&["restore", "../both.zip", "--into", "again"]).unwrap());
        pc.run(&["restore", "../both.zip", "--into", "again", "--confirm", &c]).unwrap();
        let v = run(&pc, "again", &["restore", file]).unwrap();
        assert!(v["confirm"].is_null() && v["deleted_for_good"].is_string(), "{v}");

        // one that came back and is deleted for good then: no copy of it is left either
        std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
        std::fs::remove_dir_all(pc.at("w/again")).unwrap();
        pc.run(&["restore", "../both.zip", "--into", "again", "--confirm", &code(&pc.run(&["restore", "../both.zip", "--into", "again"]).unwrap())]).unwrap();
        done(&pc, "again", &["restore", file]);
        assert!(memories(&pc, "again").contains_key(&id));
        let v = call(&pc, "again", "memory_forget", json!({"id": id, "reason": "a slip", "purge": true}));
        if v["confirm"].is_string() {
            call(&pc, "again", "memory_forget", json!({"id": id, "reason": "a slip", "purge": true, "confirm": v["confirm"]}));
        }
        assert!(!memories(&pc, "again").contains_key(&id), "{v}");
        // (undo keeps what it needs beside the folder until then)
        assert_eq!([with_mark(&pc.at("w/again")), with_mark(&pc.at("pc"))].concat(), Vec::<String>::new());
    }
}

/// The files below a folder that have the private text.
fn with_mark(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(with_mark(&e.path()));
        } else if std::fs::read(e.path()).is_ok_and(|d| has(&d, MARK)) {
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
    for name in ["../../out.md", ".git/hooks/x", ".seogo/local/x"] {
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
        ] {
            t.spawn(move || {
                let pc = village(store);
                let id = memories(&pc, "village").into_iter().find(|(_, m)| m.0 == "0002").unwrap().0;
                call(&pc, "village", "memory_update", json!({"id": id, "text": "Burnt two loaves."}));
                backup(&pc, "../all.zip", &[]);
                // an older version of the memory, and nobody who is called Sora
                std::fs::rename(pc.at("w/village"), pc.at("w/old")).unwrap();
                pc.init(&["--memory", store]);
                let before = tree(&pc, "village");
                let bring = ["--workspace", "village", "restore", "../all.zip", "--people", "Sora"];
                let c = code(&pc.run(&bring).unwrap());
                let args = [&bring[..], &["--confirm", &c]].concat();
                let o = pc.command(&args).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
                if step != "restore_memory" {
                    assert!(!o.status.success(), "{step} was not reached: {}", String::from_utf8_lossy(&o.stdout));
                }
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
