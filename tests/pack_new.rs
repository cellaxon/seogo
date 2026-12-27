//! A pack in a new folder: `seogo pack import --into` and `seogo init --pack`.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/pack_pc.rs"]
mod pack_pc;

use bad_pack::Pack;
use pack_pc::{FITS, Pc, lines, memories, read};
use seogo::store::Workspace;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Every world that comes with seogo makes a folder that the check has nothing against.
#[test]
fn the_worlds_of_init() {
    std::thread::scope(|t| {
        for lang in seogo::starter::languages() {
            t.spawn(move || {
                let pc = Pc::new(&Pack(Vec::new()));
                for w in seogo::starter::worlds(lang).unwrap() {
                    let from = format!("{}/locales/init/{lang}/worlds/{}", env!("CARGO_MANIFEST_DIR"), w.id);
                    let memory = if w.id == "ship" { "sqlite" } else { "markdown" };
                    let args = ["pack", "import", &from, "--into", &w.id, "--memory", memory];
                    let first = pc.run(&args).unwrap();
                    let code = first["confirm"].as_str().unwrap_or_else(|| panic!("{first}"));
                    let v = pc.run(&[&args[..], &["--confirm", code]].concat()).unwrap();
                    assert_eq!((v["ok"].clone(), v["people"].as_array().unwrap().len()), (json!(true), w.people.len()), "{v}");
                    pc.check(&w.id);
                    let ws = Workspace::open(&pc.at("w").join(&w.id), None).unwrap();
                    let world = memories(&ws, "world");
                    assert!(world.iter().any(|t| t.contains(&w.name)) && w.facts.iter().all(|f| world.contains(f)), "{world:?}");
                    assert_eq!(json!(world.len() + memories(&ws, "user").len()), v["memories"]);
                    // the language of the rules is that of the pack
                    let rule = std::fs::read_to_string(ws.root.join("rules/common/RULE.md")).unwrap();
                    assert_eq!(rule, std::fs::read_to_string(format!("{}/locales/init/{lang}/rules/common.md", env!("CARGO_MANIFEST_DIR"))).unwrap());
                }
            });
        }
    });
}

#[test]
fn what_is_in_the_folder() {
    let pc = Pc::new(&Pack(Vec::new()));
    let from = format!("{}/examples/pack", env!("CARGO_MANIFEST_DIR"));
    let args = ["pack", "import", &from, "--into", "village"];
    let first = pc.run(&args).unwrap();
    assert_eq!(pc.there(), [""; 0], "the first call makes nothing");
    let whole = std::fs::read_to_string(first["whole_text"].as_str().unwrap()).unwrap();
    assert!(whole.contains("measures twice"));
    assert!(!first.to_string().contains("measures twice"), "an answer has no text of the pack: {first}");
    let v = pc.run(&[&args[..], &["--confirm", first["confirm"].as_str().unwrap()]].concat()).unwrap();
    assert_eq!(v["people"], first["would_make"]["people"]);
    assert_eq!(pc.there(), ["village"]);
    pc.check("village");
    // (the pictures of the first three are not from the pack)
    let (people, rooms, pictures) = (lines(&pc.text("people.jsonl")), lines(&pc.text("rooms.jsonl")), lines(&pc.text("resources.jsonl")));
    let folders = |all: &[Value]| all.iter().map(|l| l["folder"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(folders(&people), ["0001-guide", "0002-bori", "0003-dduktak", "0004-person", "0005-person"], "no name of a pack is in a path");
    assert_eq!(folders(&rooms), ["01-home", "02-room", "03-room"]);
    for l in people.iter().chain(&rooms) {
        let from = &l["_from_pack"];
        if ["0001", "0002", "0003", "01"].contains(&l["id"].as_str().unwrap()) {
            assert!(from.is_null());
            continue;
        }
        assert_eq!((from["id"].as_str(), from["author"].as_str(), from["language"].as_str()), (Some("tidewater-lane"), Some("Little Lighthouse"), Some("en")));
        assert!(from["key"].is_string() && from["version"] == "1" && from["fingerprint"] == first["pack"]["fingerprint"], "{from}");
    }
    assert_eq!(pictures[3]["_from_pack"]["by"], "Little Lighthouse");
    assert!(pc.at("w/village").join(pictures[3]["path"].as_str().unwrap()).exists());
    // a rule is seogo's: what the pack says about its world is only in the memories
    let rules: String = ["common", "personal", "records", "talk", "work", "world"].iter().map(|r| pc.text(&format!("rules/{r}/RULE.md"))).collect();
    let settings = pc.text("seogo.toml") + &pc.text(".seogo/setup.toml");
    for word in ["Tidewater", "Sora", "Ben", "Lighthouse"] {
        assert!(!rules.contains(word) && !settings.contains(word), "{word}");
    }
    assert!(!pc.at("w/village/.seogo/local").exists());
}

#[test]
fn the_code_is_for_what_was_shown() {
    let pc = Pc::new(&Pack::good());
    let v = pc.import(&[]).unwrap();
    assert_eq!(v["needs"].as_array().unwrap().iter().map(|n| n["about"].as_str().unwrap()).collect::<Vec<_>>(), ["room:home", "sora"], "{v}");
    assert!(v["confirm"].is_null(), "no code before all is known");
    let v = pc.import(&FITS[2..]).unwrap();
    assert!(v["confirm"].is_null() && v["needs"].as_array().unwrap().len() == 1 && v["needs"][0]["field"] == "emoji", "{v}");

    let first = pc.import(&FITS).unwrap();
    assert_eq!(first["would_make"]["with_them"], json!(["Bori", "Dduktak"]));
    let code = first["confirm"].as_str().unwrap();
    let with = |more: &[&str]| pc.import(&[more, &["--confirm", code]].concat()).unwrap();
    let not_yet = |v: Value| {
        assert!(v["ok"].is_null() && v["confirm"].is_string() && v["confirm"] != code && v["next"].as_str().unwrap().contains("changed"), "{v}");
        assert_eq!(pc.there(), [""; 0]);
    };
    // other choices, another place, another pack
    not_yet(with(&["--set", "sora.emoji=\u{1F35E}", "--set", "room:home.name=Cellar"]));
    not_yet(with(&[&FITS[..], &["--access", "memory"]].concat()));
    not_yet(pc.run(&[&["pack", "import", "../p", "--into", "town", "--confirm", code], &FITS[..]].concat()).unwrap());
    Pack::good().with("people/sora/NOTES.md", "Likes oats.\n").write(&pc.at("p"));
    not_yet(with(&FITS));
    // the pack as it was: the code is good, once
    Pack::good().write(&pc.at("p"));
    assert_eq!(with(&FITS)["ok"], true);
    assert_eq!(pc.there(), ["village"]);
    pc.check("village");
    assert!(pc.text("people/0004-person/NOTES.md").contains("rye"));
    std::fs::remove_dir_all(pc.at("w/village")).unwrap();
    let again = pc.import(&[&FITS[..], &["--confirm", code]].concat()).unwrap_err();
    assert!(again.contains("no pending approval"), "{again}");
}

/// A pack in a language that seogo does not have: the first person speaks the one of the PC, and that is part of what was shown.
#[test]
fn the_code_is_for_the_first_person_too() {
    let pc = Pc::new(&Pack::good().change("language = \"en\"", "language = \"ja\""));
    let run = |lang: &str, more: &[&str]| {
        let args = [&["pack", "import", "../p", "--into", "village"], &FITS[..], more].concat();
        read(&pc.command(&args).env("SEOGO_LANG", lang).output().unwrap()).unwrap()
    };
    let first = run("en", &[]);
    let code = first["confirm"].as_str().unwrap_or_else(|| panic!("{first}"));
    let v = run("ko", &["--confirm", code]);
    assert!(v["ok"].is_null() && v["confirm"].is_string() && v["would_make"]["first_person"] != first["would_make"]["first_person"], "{v}");
    assert_eq!(run("en", &["--confirm", code])["ok"], true);
}

#[test]
fn what_is_refused_gets_no_code() {
    let pc = Pc::new(&Pack::good().with("people/sora/run.exe", "MZ\u{0}\u{0}"));
    let o = pc.command(&["pack", "import", "../p", "--into", "village"]).output().unwrap();
    let v = read(&o).unwrap();
    assert_eq!((o.status.code(), v["ok"].clone()), (Some(1), json!(false)));
    assert!(v["confirm"].is_null() && v["refused"].is_array() && v["whole_text"].is_null(), "{v}");
}

#[test]
fn where_a_new_folder_can_be() {
    let pc = Pc::new(&Pack::good());
    let to = |into: &str| pc.run(&["pack", "import", "../p", "--into", into]);
    std::fs::create_dir_all(pc.at("w/full")).unwrap();
    std::fs::write(pc.at("w/full/mine.txt"), "mine").unwrap();
    std::fs::create_dir_all(pc.at("w/team")).unwrap();
    std::fs::write(pc.at("w/team/seogo.toml"), "schema_version = 1\n").unwrap();
    std::fs::write(pc.at("w/file"), "mine").unwrap();
    for (into, why) in [
        ("full", "not empty"),
        ("team", "without --into"),
        ("team/inside", "outside of it"),
        ("file", "no folder"),
        ("not/there", "make it first"),
        (".", "not empty"),
    ] {
        let e = to(into).unwrap_err();
        assert!(e.contains(why), "{into}: {e}");
    }
    // (as a path it has another form on each system)
    assert!(to("..").is_err());
    assert_eq!(std::fs::read_to_string(pc.at("w/full/mine.txt")).unwrap(), "mine");
    // an empty one is fine, but not the one that the command runs in
    std::fs::create_dir(pc.at("w/village")).unwrap();
    let here = pc.command(&["pack", "import", "../../p", "--into", "."]).current_dir(pc.at("w/village")).output().unwrap();
    assert!(read(&here).unwrap_err().contains("the folder you are in"));
    #[cfg(windows)]
    {
        let here = pc.command(&["pack", "import", "../../p", "--into", "../VILLAGE"]).current_dir(pc.at("w/village")).output().unwrap();
        assert!(read(&here).unwrap_err().contains("the folder you are in"));
    }
    pc.done(&FITS);
    pc.check("village");
    assert!(pc.import(&FITS).unwrap_err().contains("without --into"));
}

#[test]
fn who_stays_out_and_who_may_write() {
    let pc = Pc::new(&Pack::good());
    let v = pc.done(&["--without", "sora,room:home", "--access", "memory", "--world", "skip"]);
    assert_eq!((v["people"].clone(), v["rooms"].clone(), v["memories"].clone()), (json!([]), json!([]), json!(0)));
    assert_eq!(v["stays_out"].as_array().unwrap().len(), 2, "{v}");
    assert!(pc.text("rules/world/RULE.md").contains("not chosen yet"));
    pc.check("village");
    // where nothing can be written down the facts stay out, and that is said
    let v = pc.run(&[&["pack", "import", "../p", "--into", "town", "--access", "read-only"], &FITS[..]].concat()).unwrap();
    assert!(v["world"]["comes_in"] == false && v["world"]["why"].as_str().unwrap().contains("read-only"), "{v}");
}

/// Wherever it ends, the folder is there as a whole or not at all, and the next call takes away what
/// was left beside it.
#[test]
fn ended_at_every_step() {
    std::thread::scope(|t| {
        for memory in ["markdown", "sqlite"] {
            t.spawn(move || {
                for step in ["pack_new_files", "txn_staged", "pack_new_ready", "pack_new_named"] {
                    let pc = Pc::new(&Pack::good());
                    let more = [&FITS[..], &["--memory", memory]].concat();
                    let code = pc.import(&more).unwrap()["confirm"].as_str().unwrap().to_string();
                    let args = [&["pack", "import", "../p", "--into", "village"], &more[..], &["--confirm", &code]].concat();
                    let o = pc.command(&args).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
                    if step == "txn_staged" && o.status.success() {
                        continue; // (not every store has this step)
                    }
                    assert!(!o.status.success(), "{step} was not reached");
                    let there = pc.there();
                    let named = there.contains(&"village".to_string());
                    assert_eq!(named, step == "pack_new_named", "{step}: {there:?}");
                    if named {
                        pc.check("village");
                        continue;
                    }
                    assert!(there.len() == 1 && there[0].starts_with(".village.seogo-new-"), "{there:?}");
                    // the yes still counts: nothing came of it
                    let v = pc.import(&[&more[..], &["--confirm", &code]].concat()).unwrap();
                    assert_eq!(v["ok"], true, "{step}: {v}");
                    assert_eq!(pc.there(), ["village"]);
                    pc.check("village");
                }
            });
        }
    });
}

/// What another call is making at this moment is not taken for something that was left.
#[test]
fn a_folder_that_is_being_made_stays() {
    let pc = Pc::new(&Pack::good());
    let notes = pc.at("pc/pack/.seogo/local/new");
    std::fs::create_dir_all(&notes).unwrap();
    let dir = pc.at("w/.town.seogo-new-0123456789abcdef");
    std::fs::create_dir(&dir).unwrap();
    // (as an absolute path of somebody's own folder would be: only names of this kind go)
    let mine = pc.at("w/mine");
    std::fs::create_dir(&mine).unwrap();
    std::fs::write(notes.join("b.txt"), mine.to_string_lossy().as_bytes()).unwrap();
    let lock = seogo::txn::lock_file(&notes.join("a.txt"), std::time::Duration::from_secs(1)).unwrap();
    std::io::Write::write_all(&mut &*lock, dir.to_string_lossy().as_bytes()).unwrap();
    pc.import(&[]).unwrap();
    assert!(dir.exists() && mine.exists());
    drop(lock);
    pc.import(&[]).unwrap();
    assert!(!dir.exists() && mine.exists());
}

#[test]
fn init_takes_a_pack() {
    let pc = Pc::new(&Pack::good());
    let args = [&["init", "village", "--pack", "../p", "--user", "the lamplighter", "--port", "47999"], &FITS[..]].concat();
    let v = pc.run(&args).unwrap();
    assert_eq!(pc.there(), [""; 0]);
    assert!(v["confirmation_required"].as_str().unwrap().contains("--pack-code"), "{v}");
    let one = pc.run(&[&args[..], &["--starter", "one"]].concat()).unwrap();
    assert_eq!(one["would_make"]["with_them"], json!([]), "{one}");
    let v = pc.run(&[&args[..], &["--pack-code", v["confirm"].as_str().unwrap()]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    pc.check("village");
    assert!(pc.text("seogo.toml").contains("port = 47999"));
    let ws = Workspace::open(&pc.at("w/village"), None).unwrap();
    assert!(memories(&ws, "user").iter().any(|t| t.contains("the lamplighter")));
    assert!(pc.run(&["init", "b", "--pack", "../p", "--world", "ship"]).unwrap_err().contains("cannot be used with"));
    assert!(pc.run(&["init", "b", "--set", "sora.name=A"]).unwrap_err().contains("--pack"));
}

fn asked(dir: &Path, answers: &str) -> (Result<PathBuf, String>, String) {
    let o = seogo::server::InitOptions { lang: Some("en".into()), port: Some("47999".into()), ..Default::default() };
    let mut out = Vec::new();
    let r = seogo::server::init_options(dir, &o, &mut answers.as_bytes(), &mut out);
    (r, String::from_utf8(out).unwrap())
}

/// The questions of `seogo init` have the pack after the worlds to choose from.
#[test]
fn init_asks_for_a_pack() {
    let pc = Pc::new(&Pack::good());
    let dir = pc.at("w/village");
    std::fs::create_dir(&dir).unwrap();
    // personas, the first person, full, now; the world: 6, a wrong place and the right one; the
    // personal details and what stays here; then what the pack asks, and the yes
    let to = |yes: &str| format!("\n\n\nnow\n6\nnowhere\n{}\n\n\nHome\n\u{1F35E}\nAttic\n{yes}\n", pc.at("p").display());
    let (r, said) = asked(&dir, &to("n"));
    assert!(r.is_err() && said.contains("6. From a pack") && said.contains("nowhere is not there") && said.contains("Nothing was changed"), "{r:?} {said}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let (r, said) = asked(&dir, &to("yes"));
    r.unwrap_or_else(|e| panic!("{e}: {said}"));
    pc.check("village");
    assert!(pc.text("people.jsonl").contains("Sora") && pc.text("rooms.jsonl").contains("Attic"));
    // a folder with something in it cannot be put in its place, so it is not offered
    let dir = pc.at("w/other");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "mine").unwrap();
    let (_, said) = asked(&dir, "\n\n\nnow\n");
    assert!(said.contains("5. ") && !said.contains("6. "), "{said}");
}
