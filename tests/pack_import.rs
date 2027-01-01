//! A pack in a folder that is in use: `seogo pack import`.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/pack_pc.rs"]
mod pack_pc;

use bad_pack::Pack;
use pack_pc::{FITS, Pc, lines, memories, read};
use seogo::store::Workspace;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

const STORES: [&str; 2] = ["markdown", "sqlite"];

/// In the folder `village`.
fn run(pc: &Pc, args: &[&str]) -> Result<Value, String> {
    pc.run(&[&["--workspace", "village"], args].concat())
}

fn import(pc: &Pc, more: &[&str]) -> Result<Value, String> {
    run(pc, &[&["pack", "import", "../p"], more].concat())
}

fn code(v: &Value) -> String {
    v["confirm"].as_str().unwrap_or_else(|| panic!("no code: {v}")).to_string()
}

/// Both calls.
fn done(pc: &Pc, more: &[&str]) -> Value {
    let code = code(&import(pc, more).unwrap());
    let v = import(pc, &[more, &["--confirm", &code]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn call(pc: &Pc, tool: &str, args: Value) -> Value {
    let mut args = args;
    (args["room"], args["actor"]) = (json!("Home"), json!("tester"));
    run(pc, &["call", tool, "--json", &args.to_string()]).unwrap_or_else(|e| panic!("{tool}: {e}"))
}

fn ws(pc: &Pc) -> Workspace {
    Workspace::open(&pc.at("w/village"), None).unwrap()
}

/// Everything that belongs to the folder, without what is only of this PC.
fn tree(pc: &Pc) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == ".seogo/local" || rel.ends_with(".locks") || rel.starts_with("memory.db") {
                continue;
            }
            if e.path().is_dir() { walk(root, &e.path(), out) } else { out.push((rel, std::fs::read(e.path()).unwrap())) }
        }
    }
    let mut out = Vec::new();
    walk(&pc.at("w/village"), &pc.at("w/village"), &mut out);
    out.sort();
    out
}

/// A server answers a memory before others see it in the store.
fn until(pc: &Pc, is: impl Fn(&[String]) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let world = memories(&ws(pc), "world");
        if is(&world) {
            return;
        }
        assert!(Instant::now() < end, "{world:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn people(pc: &Pc) -> Vec<(String, String)> {
    let s = ws(pc).snapshot().unwrap();
    let mut all: Vec<_> = s.graph.of_type("person").map(|(_, n)| (n.id.clone(), n.get_str("name"))).collect();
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

fn serve(pc: &Pc, die: Option<&str>) -> Server {
    // (the port of the folder was free when it was made: meanwhile another program may have it, and the
    // server ends)
    let free = || TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let one = |_| {
        let port = free();
        serve_on(pc, die, port)
    };
    (0..5).find_map(one).expect("the server did not start")
}

fn serve_on(pc: &Pc, die: Option<&str>, port: u16) -> Option<Server> {
    let mut c = pc.command(&["--workspace", "village", "serve", "--http", "--port", &port.to_string()]);
    if let Some(d) = die {
        c.env("SEOGO_TEST_DIE", format!("{d}@0"));
    }
    c.env("SEOGO_TEST_ENDS_WITH", std::process::id().to_string());
    let mut s = Server(c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < until, "the server did not start in time");
        if s.0.try_wait().unwrap().is_some() {
            return None;
        }
        // (one that still starts is in `last_start`, and a command does its work without it)
        if run(pc, &["status"]).is_ok_and(|v| v["pid"] == s.0.id()) {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// In, out and in again, in each store, with a server and without one.
#[test]
fn in_and_back() {
    std::thread::scope(|t| {
        for (store, server) in STORES.iter().flat_map(|s| [(s, false), (s, true)]) {
            t.spawn(move || {
                let pc = Pc::new(&Pack::good());
                pc.init(&["--memory", store]);
                let _server = server.then(|| serve(&pc, None));
                let before = tree(&pc);
                let first = import(&pc, &FITS).unwrap();
                assert_eq!(tree(&pc), before, "the first call changes nothing");
                assert!(!first.to_string().contains("rye"), "no text of the pack: {first}");
                assert_eq!((first["would_add"]["facts_about_the_world"].clone(), first["check"].clone()), (json!(2), Value::Null), "{first}");
                let v = import(&pc, &[&FITS[..], &["--confirm", &code(&first)]].concat()).unwrap();
                assert_eq!((v["ok"].clone(), v["people"].clone(), v["memories"].clone()), (json!(true), first["would_add"]["people"].clone(), json!(2)), "{v}");
                assert!(v["notice"].is_null(), "{v}");
                pc.check("village");
                assert_eq!(people(&pc), [("0001".into(), "Seorangi".into()), ("0002".into(), "Sora".into())]);
                let line = lines(&pc.text("people.jsonl")).pop().unwrap();
                assert_eq!(
                    (line["_from_pack"]["key"].as_str(), line["rooms"].clone(), line["folder"].as_str()),
                    (Some("sora"), json!(["02"]), Some("0002-person"))
                );
                until(&pc, |world| world.contains(&"It rains on Mondays.".to_string()));
                // there already
                let again = import(&pc, &FITS[..2]).unwrap();
                assert!(again["confirm"].is_null() && again["stays_out"].to_string().contains("here already as 0002 Sora"), "{again}");

                // one undo takes all of it: whoever came in is somebody who left
                let u = call(&pc, "workspace_undo", json!({"id": v["request_id"]}));
                assert_eq!((u["ok"].clone(), u["memories"].clone()), (json!(true), json!(2)), "{u}");
                until(&pc, |world| world.is_empty());
                pc.check("village");
                let events: Vec<String> = lines(&pc.text("people.jsonl")).iter().map(|l| l["op"].as_str().unwrap().to_string()).collect();
                assert_eq!(events, ["join", "join", "leave"]);
                assert!(pc.text("people/0002-person/NOTES.md").contains("rye"), "the files stay");
                let after = import(&pc, &FITS[..2]).unwrap();
                assert!(after["stays_out"].to_string().contains("node_restore"), "{after}");
                // the world comes in again, and what the answer says is there
                let v = done(&pc, &FITS[..2]);
                assert_eq!(v["memories"], 2, "{v}");
                until(&pc, |world| world.len() == 2);
            });
        }
    });
}

/// What somebody wrote after the pack came in is not taken back with it.
#[test]
fn undo_leaves_what_was_changed_since() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let v = done(&pc, &FITS);
    let notes = pc.at("w/village/people/0002-person/PROFILE.md");
    std::fs::write(&notes, "# Sora\n\n- Voice: mine\n").unwrap();
    let args = json!({"id": v["request_id"], "room": "Home", "actor": "tester"}).to_string();
    let u = run(&pc, &["call", "workspace_undo", "--json", &args]);
    assert!(u.as_ref().is_ok_and(|v| v["error"]["message"].as_str().is_some_and(|e| e.contains("PROFILE.md was changed again"))), "{u:?}");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "# Sora\n\n- Voice: mine\n");
    assert_eq!(people(&pc).len(), 2);
    pc.check("village");
}

#[test]
fn names_that_are_taken() {
    let pc = Pc::new(&Pack::good().change("role = \"Baker\"", "role = \"Baker\"\naliases = [\"Seorangi\", \"Soso\"]\nemoji = \"\u{1F35E}\""));
    pc.init(&[]);
    call(
        &pc,
        "node_create",
        json!({"type": "person", "fields": {"name": "Mina", "aliases": ["SORA"], "emoji": "x", "role": "Guest", "slug": "mina", "rooms": ["01"]}}),
    );
    let v = import(&pc, &["--without", "room:home"]).unwrap();
    assert!(v["confirm"].is_null() && v["needs"][0]["taken_by"].as_str().unwrap().contains("Mina"), "a name counts in any capitals: {v}");
    // nor can the new name be one that is here
    let v = import(&pc, &["--without", "room:home", "--set", "sora.name=mina"]).unwrap();
    assert!(v["confirm"].is_null(), "{v}");
    for wrong in [&["--set", "ben.name=A"][..], &["--without", "ben"], &["--set", "sora"], &["--set", "sora.name=A", "--set", "sora.folder=x"]] {
        assert!(import(&pc, wrong).is_err(), "{wrong:?}");
    }
    let v = done(&pc, &["--without", "room:home", "--set", "sora.name=Sora Kim"]);
    assert_eq!((v["people"][0]["name"].as_str(), v["people"][0]["name_in_pack"].as_str()), (Some("Sora Kim"), Some("Sora")), "{v}");
    assert!(v["old_names"].to_string().contains("# Sora"), "the lines with the old name are shown: {v}");
    assert!(v["notes"].to_string().contains("Seorangi"), "{v}");
    let line = lines(&pc.text("people.jsonl")).pop().unwrap();
    assert_eq!((line["aliases"].clone(), line["id"].as_str()), (json!(["Soso"]), Some("0003")));
    pc.check("village");
}

/// Somebody who was called so before is still found by that name.
#[test]
fn a_former_name() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let mina = json!({"type": "person", "fields": {"name": "Sora", "emoji": "x", "role": "Guest", "slug": "sora", "rooms": ["01"]}});
    call(&pc, "node_create", mina);
    let to = ["rename", "0002", "--name", "Mina", "--slug", "mina"];
    let v = run(&pc, &to).unwrap();
    let v = run(&pc, &[&to[..], &["--confirm", &code(&v)]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let v = import(&pc, &FITS).unwrap();
    assert!(v["needs"][0]["taken_by"].as_str().is_some_and(|w| w.contains("Mina")), "{v}");
}

/// The room of a name that the settings give something to is not one that a pack can bring.
#[test]
fn a_name_with_rights() {
    let pc = Pc::new(&Pack::good().change("name = \"Home\"", "name = \"Office\""));
    pc.init(&["--rooms", "Office"]);
    let v = import(&pc, &FITS[..2]).unwrap();
    assert!(v["needs"][0]["taken_by"].as_str().unwrap().contains("[permissions]"), "{v}");
}

#[test]
fn another_edition_of_the_same_pack() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    done(&pc, &FITS);
    let ben = "\n[[people]]\nkey = \"ben\"\nname = \"Ben\"\nrole = \"Boatbuilder\"\nemoji = \"\u{1FA9A}\"\nrooms = [\"home\"]\n";
    let newer = |by: &str| {
        let list = format!("{}{ben}", bad_pack::LIST.replacen("version = \"1\"", "version = \"1.10\"", 1).replacen("Little Lighthouse", by, 1));
        Pack::good().with("pack.toml", list).write(&pc.at("p"));
    };
    newer("Little Lighthouse");
    let v = done(&pc, &[]);
    assert_eq!((v["people"].as_array().unwrap().len(), v["people"][0]["name"].as_str()), (1, Some("Ben")), "{v}");
    assert!(v["stays_out"].to_string().contains("from version 1, and this is the newer 1.10"), "{v}");
    // the new one is in the room that came with the first edition
    assert_eq!(lines(&pc.text("people.jsonl")).pop().unwrap()["rooms"], json!(["02"]));
    // the same id by somebody else is another pack
    newer("Somebody Else");
    let v = import(&pc, &[]).unwrap();
    assert!(v["stays_out"].is_null() && v["needs"].as_array().unwrap().len() >= 2, "{v}");
}

#[test]
fn worlds_are_not_mixed() {
    std::thread::scope(|t| {
        // another world: people and rooms come, its facts do not
        t.spawn(|| {
            let pc = Pc::new(&Pack::good().profile("# Sora\n\n- Character: knows a street well\n- Voice: chatty\n"));
            pc.init(&["--world", "ship"]);
            let before = memories(&ws(&pc), "world");
            let v = import(&pc, &FITS).unwrap();
            assert!(v["world"]["comes_in"] == false && v["world"]["why"].as_str().unwrap().contains("--into"), "{v}");
            assert!(v["old_names"].to_string().contains("knows a street"), "{v}");
            assert!(import(&pc, &[&FITS[..], &["--world", "add"]].concat()).is_err());
            assert_eq!(done(&pc, &FITS)["memories"], 0);
            assert_eq!(memories(&ws(&pc), "world"), before);
        });
        // the same name: nobody but the user knows whether it is the same world
        t.spawn(|| {
            let pc = Pc::new(&Pack::good().change("facts =", "name = \"Tidewater\"\nuser = \"the mayor\"\ncall = \"boss\"\nfacts ="));
            pc.init(&["--world", "a street", "--world-name", "Tidewater", "--world-facts", "It never rains.", "--call", "captain"]);
            let v = import(&pc, &FITS).unwrap();
            assert!(v["confirm"].is_null() && v["needs"][0]["about"] == "world", "{v}");
            let skip = import(&pc, &[&FITS[..], &["--world", "skip"]].concat()).unwrap();
            assert_eq!(skip["would_add"]["facts_about_the_world"], 0);
            let v = done(&pc, &[&FITS[..], &["--world", "add"]].concat());
            let ws = ws(&pc);
            assert!(memories(&ws, "world").iter().any(|m| m == "It rains on Mondays.") && memories(&ws, "world").iter().any(|m| m == "It never rains."), "{v}");
            let user = memories(&ws, "user");
            assert!(user.iter().any(|m| m.contains("captain")) && !user.iter().any(|m| m.contains("boss")), "what is known about the user stays: {user:?}");
        });
        // people without a world, where no memories are written
        t.spawn(|| {
            let pc = Pc::new(&Pack::good());
            pc.init(&["--world", "skip-me"]);
            let settings = pc.at("w/village/seogo.toml");
            let text = std::fs::read_to_string(&settings).unwrap();
            std::fs::write(&settings, text.replacen("read_only = false", "read_only = true", 1)).unwrap();
            let v = done(&pc, &FITS);
            assert!(v["world"]["comes_in"] == false && v["memories"] == 0, "{v}");
        });
    });
}

#[test]
fn a_code_is_for_one_thing_and_once() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let old = code(&import(&pc, &FITS).unwrap());
    let with = |c: &str, more: &[&str]| import(&pc, &[more, &["--confirm", c]].concat());
    let not_yet = |v: Value| {
        assert!(v["ok"].is_null() && v["confirm"].is_string() && v["next"].as_str().unwrap().contains("changed"), "{v}");
        assert_eq!(people(&pc).iter().filter(|p| p.1.starts_with("Sora")).count(), 0);
        code(&v)
    };
    not_yet(with("0123456789abcdef", &FITS).unwrap());
    not_yet(with(&old, &["--set", "sora.emoji=x", "--set", "room:home.name=Cellar"]).unwrap());
    Pack::good().with("people/sora/NOTES.md", "Likes oats.\n").write(&pc.at("p"));
    not_yet(with(&old, &FITS).unwrap());
    Pack::good().write(&pc.at("p"));
    // somebody else came in between
    call(&pc, "node_create", json!({"type": "person", "fields": {"name": "Mina", "emoji": "x", "role": "Guest", "slug": "mina", "rooms": ["01"]}}));
    let new = not_yet(with(&old, &FITS).unwrap());
    assert_ne!(new, old);
    // too late
    let file = pc.at(&format!("w/village/.seogo/local/approvals/{new}.json"));
    let mut p: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    p["expires_at"] = json!(1);
    std::fs::write(&file, p.to_string()).unwrap();
    assert!(with(&new, &FITS).unwrap_err().contains("expired"));
    assert_eq!(code(&import(&pc, &FITS).unwrap()), new);
    let v = with(&new, &FITS).unwrap();
    assert_eq!((v["ok"].clone(), v["people"][0]["id"].as_str()), (json!(true), Some("0003")), "{v}");
    let again = with(&new, &FITS).unwrap();
    assert!(again["ok"].is_null() && people(&pc).len() == 3, "{again}");
}

/// Only a folder that says so itself wants the yes in a terminal.
#[test]
fn approval_in_a_terminal() {
    let pc = Pc::new(&Pack::good());
    pc.init(&["--confirm", "yes"]);
    let settings = pc.at("w/village/seogo.toml");
    let text = std::fs::read_to_string(&settings).unwrap();
    std::fs::write(&settings, text.replacen("[permissions]\n", "[permissions]\napproval = \"terminal\"\n", 1)).unwrap();
    let v = import(&pc, &FITS).unwrap();
    assert!(v["confirmation_required"].as_str().unwrap().contains("seogo approve"), "{v}");
    let shown = code(&v);
    let with = [&FITS[..], &["--confirm", &shown]].concat();
    assert!(import(&pc, &with).unwrap_err().contains("not approved yet"));
    assert_eq!(people(&pc).len(), 1);
    seogo::approval::approve(&ws(&pc).root, &code(&v)).unwrap();
    assert_eq!(import(&pc, &with).unwrap()["ok"], true);
    // a code from before the line is there is no way around it
    let other = Pc::new(&Pack::good());
    other.init(&[]);
    let early = code(&import(&other, &FITS).unwrap());
    let settings_of = other.at("w/village/seogo.toml");
    let plain = std::fs::read_to_string(&settings_of).unwrap();
    std::fs::write(&settings_of, plain.replacen("[permissions]\n", "[permissions]\napproval = \"terminal\"\n", 1)).unwrap();
    let v = import(&other, &[&FITS[..], &["--confirm", &early]].concat()).unwrap();
    assert!(v["ok"].is_null() && v["confirmation_required"].as_str().unwrap().contains("seogo approve"), "{v}");
    assert_eq!(people(&other).len(), 1);
    // without the line a chat is enough, whatever else the folder asks for
    std::fs::write(&settings, text).unwrap();
    Pack::good().change("id = \"sora\"", "id = \"other\"").write(&pc.at("p"));
    let v = done(&pc, &["--set", "sora.emoji=x", "--set", "sora.name=Rosa", "--set", "room:home.name=Cellar", "--world", "skip"]);
    // to take it back is what it always is: the end of somebody, which this folder asks about
    let u = call(&pc, "workspace_undo", json!({"id": v["request_id"]}));
    assert!(u["ok"].is_null() && u["confirm"].is_string(), "{u}");
}

#[test]
fn what_is_refused_changes_nothing() {
    let pc = Pc::new(&Pack::good().with("people/sora/run.exe", "MZ\u{0}\u{0}"));
    pc.init(&[]);
    let before = tree(&pc);
    let o = pc.command(&["--workspace", "village", "pack", "import", "../p"]).output().unwrap();
    let v = read(&o).unwrap();
    assert!(o.status.code() == Some(1) && v["ok"] == false && v["confirm"].is_null(), "{v}");
    assert_eq!(tree(&pc), before);
}

/// Wherever it ends, the next command finds all of it or nothing.
#[test]
fn ended_at_every_step() {
    // (step, whether it is in then)
    let steps = [
        ("txn_staging", false),
        ("txn_staged", false),
        ("txn_replace#1", false),
        ("txn_replace#4", false),
        ("txn_committed", true),
        ("pack_files", true),
        ("pack_fact#1", true),
        ("pack_fact#2", true),
    ];
    std::thread::scope(|t| {
        for (store, half) in STORES.iter().flat_map(|s| [(s, 0), (s, 1)]) {
            t.spawn(move || {
                for (step, is_in) in steps.iter().skip(half * 4).take(4) {
                    let pc = Pc::new(&Pack::good());
                    pc.init(&["--memory", store]);
                    let before = tree(&pc);
                    let code = code(&import(&pc, &FITS).unwrap());
                    let args = [&["--workspace", "village", "pack", "import", "../p"], &FITS[..], &["--confirm", &code]].concat();
                    let o = pc.command(&args).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
                    assert!(!o.status.success(), "{store} {step} is no step: {}", String::from_utf8_lossy(&o.stdout));
                    all_or_nothing(&pc, &before, *is_in, step);
                }
            });
        }
    });
}

fn all_or_nothing(pc: &Pc, before: &[(String, Vec<u8>)], is_in: bool, step: &str) {
    // the next write finishes it or finds nothing
    call(pc, "memory_add", json!({"id": "0001", "text": "Next."}));
    pc.check("village");
    assert_eq!(people(pc).len(), if is_in { 2 } else { 1 }, "{step}");
    until(pc, |world| world.len() == if is_in { 2 } else { 0 });
    let facts = memories(&ws(pc), "world");
    if is_in {
        // whose command ended there never saw the number
        let writes = call(pc, "workspace_undo", json!({}))["writes"].clone();
        let of_pack = writes.as_array().unwrap().iter().find(|w| w["tool"] == "pack_import");
        assert!(of_pack.is_some_and(|w| w["can_undo"] == true), "{step}: {writes}");
        assert_eq!(facts.iter().filter(|m| *m == "It rains on Mondays.").count(), 1, "{step}: {facts:?}");
        assert_eq!(facts.len(), 2, "{step}: {facts:?}");
    } else {
        assert_eq!(facts, [""; 0], "{step}");
        let now: Vec<_> = tree(pc).into_iter().filter(|(p, _)| !p.starts_with("memories/")).collect();
        assert!(now.iter().map(|x| &x.0).eq(before.iter().filter(|(p, _)| !p.starts_with("memories/")).map(|x| &x.0)), "{step}");
        done(pc, &FITS);
    }
    let rest = std::fs::read_dir(pc.at("w/village/.seogo/local")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("rename-"));
    assert_eq!(rest.count(), 0, "{step}");
}

/// The server does the work where one runs: it ends in the middle, and the next one finishes.
#[test]
fn a_server_ended_at_every_step() {
    std::thread::scope(|t| {
        for (store, step, is_in) in [("markdown", "txn_staged", false), ("sqlite", "pack_files", true), ("markdown", "pack_fact#2", true)] {
            t.spawn(move || {
                let pc = Pc::new(&Pack::good());
                pc.init(&["--memory", store]);
                let before = tree(&pc);
                let first = code(&import(&pc, &FITS).unwrap());
                let mut s = serve(&pc, Some(step));
                let e = import(&pc, &[&FITS[..], &["--confirm", &first]].concat()).unwrap_err();
                assert!(e.contains("did not say what became of it"), "{e}");
                assert!(!s.0.wait().unwrap().success());
                let _s = serve(&pc, None);
                all_or_nothing(&pc, &before, is_in, step);
            });
        }
    });
}

/// A folder that somebody made themselves, with fields of its own.
#[test]
fn a_folder_with_its_own_fields() {
    let pc = Pc::new(&Pack::good());
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/team");
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(e.file_name());
            if e.path().is_dir() { copy(&e.path(), &to) } else { std::fs::copy(e.path(), to).map(|_| ()).unwrap() }
        }
    }
    copy(&from, &pc.at("w/village"));
    // the folder says what a tag looks like, and nobody but the user can know that
    let mut set: Vec<String> = vec!["sora.team=01".into(), "sora.tag=Baker".into()];
    let e = import(&pc, &["--set", &set[0], "--set", &set[1]]);
    assert!(e.as_ref().is_ok_and(|v| v["needs"].is_array()) || e.as_ref().is_err_and(|e| e.contains("does not fit")), "{e:?}");
    set[1] = "sora.tag=[Build/Baker]".into();
    for _ in 0..12 {
        let args: Vec<&str> = set.iter().flat_map(|s| ["--set", s.as_str()]).collect();
        let v = import(&pc, &args).unwrap();
        let Some(needs) = v["needs"].as_array() else {
            // a list that a script of this folder makes: it has to be made again, and that is said first
            assert!(v["check"]["new_errors"].to_string().contains("regenerate"), "{v}");
            let v = import(&pc, &[&args[..], &["--confirm", "0123456789abcdef"]].concat()).unwrap();
            assert!(v["ok"].is_null() && v["check"]["new_errors"].to_string().contains("regenerate"), "{v}");
            assert_eq!(done(&pc, &args)["people"].as_array().unwrap().len(), 1);
            assert!(people(&pc).contains(&("0005".into(), "Sora".into())));
            return;
        };
        for n in needs {
            let value = match n["value"].as_str() {
                Some("true or false") => "false",
                Some(v) => v.strip_prefix("one of: ").map_or("New", |v| v.split(", ").next().unwrap()),
                None => "New",
            };
            set.push(format!("{}.{}={value}", n["about"].as_str().unwrap(), n["field"].as_str().unwrap_or("name")));
        }
    }
    panic!("it goes on asking: {set:?}");
}

/// Only the world of the pack `good`.
fn world_only() -> Pack {
    let list = bad_pack::LIST.split("[[people]]").next().unwrap();
    Pack(vec![("pack.toml".into(), list.into())])
}

fn undo(pc: &Pc, v: &Value) -> Value {
    let u = call(pc, "workspace_undo", json!({"id": v["request_id"]}));
    assert_eq!(u["ok"], true, "{u}");
    u
}

fn world(pc: &Pc) -> Vec<String> {
    let mut all = memories(&ws(pc), "world");
    all.sort();
    all
}

/// Facts are written after the files, and are something to do even when there is no file.
#[test]
fn a_world_alone_comes_goes_and_comes_back() {
    std::thread::scope(|t| {
        for store in STORES {
            t.spawn(move || {
                let pc = Pc::new(&world_only());
                pc.init(&["--memory", store]);
                let v = done(&pc, &[]);
                let all = world(&pc);
                assert_eq!((v["memories"].clone(), all.len()), (json!(2), 2), "{v} {all:?}");
                let gone = undo(&pc, &v);
                assert_eq!((gone["memories"].clone(), world(&pc).len()), (json!(2), 0), "{gone}");
                let back = undo(&pc, &gone);
                assert_eq!((back["memories"].clone(), world(&pc)), (json!(2), all.clone()), "{back}");

                // out, the pack once more, and then the first undo is undone: each fact is there once
                let gone = undo(&pc, &back);
                assert_eq!(done(&pc, &[])["memories"], 2);
                let back = undo(&pc, &gone);
                assert_eq!((back["memories"].clone(), world(&pc)), (json!(0), all), "{back}");
                pc.check("village");
            });
        }
    });
}

/// A fact that the user corrected is theirs: an undo leaves it, counts only what it took, and undoing
/// that does not bring back what it said before.
#[test]
fn a_corrected_fact_stays_corrected() {
    std::thread::scope(|t| {
        for store in STORES {
            t.spawn(move || {
                let pc = Pc::new(&world_only());
                pc.init(&["--memory", store]);
                let v = done(&pc, &[]);
                let active = seogo::memory::ListFilter { status: Some("active".into()), ..Default::default() };
                let items = ws(&pc).memory().unwrap().unwrap().list(Some("world"), &active).unwrap();
                let id = &items.iter().find(|i| i.text.contains("Mondays")).unwrap().id;
                call(&pc, "memory_update", json!({"id": id, "text": "It rains on Tuesdays."}));
                let gone = undo(&pc, &v);
                assert_eq!((gone["memories"].clone(), world(&pc)), (json!(1), vec!["It rains on Tuesdays.".to_string()]), "{gone}");
                let back = undo(&pc, &gone);
                let now = world(&pc);
                assert!(back["memories"] == 1 && now.len() == 2 && now.contains(&"It rains on Tuesdays.".into()), "{back} {now:?}");
                assert!(!now.iter().any(|t| t.contains("Mondays")), "{now:?}");
            });
        }
    });
}

/// Ids that are made anew each time are no difference between two calls.
#[test]
fn a_folder_with_long_ids_takes_a_pack_with_a_picture() {
    let pc = Pc::new(&Pack::good());
    copy_example(&pc);
    pc.init(&[]);
    let settings = pc.at("w/village/seogo.toml");
    let text = std::fs::read_to_string(&settings).unwrap();
    let long = text.replacen("id_width = 4\n", "", 1).replace("'^\\d{4}$'", "'^\\w+$'").replace("'^(\\d{4})-'", "'^(\\w+)-'");
    assert_eq!(text.matches("\\d{4}").count(), 2);
    std::fs::write(&settings, long).unwrap();
    let v = done(&pc, &["--world", "skip"]);
    assert!(v["pictures"].as_u64().unwrap() > 0 && v["people"][0]["id"].as_str().unwrap().len() == 26, "{v}");
}

/// The pack of the repository in the place of `p`.
fn copy_example(pc: &Pc) {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack");
    std::fs::remove_dir_all(pc.at("p")).unwrap();
    for rel in ["pack.toml", "people/sora/PROFILE.md", "people/sora/NOTES.md", "people/sora/portrait.webp", "people/ben/PROFILE.md"] {
        std::fs::create_dir_all(pc.at("p").join(rel).parent().unwrap()).unwrap();
        std::fs::copy(from.join(rel), pc.at("p").join(rel)).unwrap();
    }
}

/// Two people whose texts would be one file.
#[test]
fn a_folder_for_two_people_is_refused() {
    let pc = Pc::new(&Pack::good());
    copy_example(&pc);
    pc.init(&[]);
    let settings = pc.at("w/village/seogo.toml");
    let text = std::fs::read_to_string(&settings).unwrap();
    let text = text.replacen("folder = \"{id}-{slug}\"", "folder = \"{slug}\"", 1).replacen("require_all_sources = true", "require_all_sources = false", 1);
    std::fs::write(&settings, text).unwrap();
    let before = tree(&pc);
    let e = import(&pc, &[]).map(|v| v.to_string()).unwrap_err();
    assert!(e.contains("for two of the pack") && e.contains("{id}"), "{e}");
    assert_eq!(tree(&pc), before);
}

#[test]
fn a_folder_that_is_only_read_gets_nothing() {
    let pc = Pc::new(&Pack::good());
    let args = ["init", "village", "--preset", "personas", "--lang", "en", "--access", "read-only", "--port", "47999"];
    assert!(pc.command(&args).output().unwrap().status.success());
    assert!(import(&pc, &FITS).is_err());
    assert!(!pc.at("w/village/.seogo/local/pack").exists());
}

/// A person and a room may have one key: the way to take a room in again names the room.
#[test]
fn the_way_in_again_names_the_room() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    done(&pc, &FITS);
    let v = import(&pc, &[]).unwrap();
    let out = v["stays_out"].to_string();
    assert!(out.contains("--set room:home.name=") && out.contains("--set sora.name="), "{out}");
}

/// The calls that the server did for the command are in its log, with no name and no text.
#[test]
fn the_server_logs_the_calls() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let _s = serve(&pc, None);
    done(&pc, &FITS);
    run(&pc, &["pack", "import", "../nothing"]).unwrap_err();
    let logs = || {
        let files = std::fs::read_dir(pc.at("pc")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("calls-"));
        files.map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<String>()
    };
    let calls = || lines(&logs()).into_iter().filter(|l| l["tool"] == "pack_import").map(|l| (l["ok"].clone(), l["wrote"].clone())).collect::<Vec<_>>();
    let end = Instant::now() + Duration::from_secs(20);
    while calls().len() < 3 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(calls(), [(json!(true), json!(false)), (json!(true), json!(true)), (json!(false), json!(false))]);
    assert!(!logs().contains("Attic") && !logs().contains("nothing"), "{}", logs());
}

/// What a folder does not take is said with the reason: a picture that is too large, a fact that is
/// too long.
#[test]
fn too_much_for_this_folder() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let toml = pc.text("seogo.toml");
    assert!(toml.contains("\n[memory]\n"), "{toml}");
    std::fs::write(pc.at("w/village/seogo.toml"), toml.replacen("\n[memory]\n", "\n[memory]\nmax_chars = 15\n", 1)).unwrap();
    let e = import(&pc, &FITS).unwrap_err();
    assert!(e.contains("longer than 15") && e.contains("--world skip"), "{e}");
    assert!(import(&pc, &[&FITS[..], &["--world", "skip"]].concat()).unwrap()["confirm"].is_string());
}

/// A pack that was fetched from an address says so, with the commit.
#[test]
fn where_it_was_fetched() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let from = "https://github.com/sora/oven/tree/0123456789abcdef0123456789abcdef01234567/pack";
    std::fs::create_dir_all(pc.at("pc/pack/github")).unwrap();
    let zip = pc.at("pc/pack/github/x.zip");
    let mut w = seogo::pack::zip::Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(&zip).unwrap());
    Pack::good().0.iter().for_each(|(n, d)| w.add(n, d, true).unwrap());
    w.finish().unwrap();
    std::fs::write(zip.with_extension("txt"), from).unwrap();
    let args = [&["pack", "import", zip.to_str().unwrap()], &FITS[..]].concat();
    let v = run(&pc, &args).unwrap();
    assert_eq!(v["pack"]["source"], from, "{v}");
    let v = run(&pc, &[&args[..], &["--confirm", &code(&v)]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(lines(&pc.text("people.jsonl")).pop().unwrap()["_from_pack"]["source"], from);
    // an address that is none of a public repository there: nothing is asked of the network
    let e = run(&pc, &["pack", "import", "https://example.com/x.zip"]).unwrap_err();
    assert!(e.contains("only the address of a public repository"), "{e}");
}
