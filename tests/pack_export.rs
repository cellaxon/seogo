//! A pack out of a folder: `seogo pack export`. Everything here is made up.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/pack_pc.rs"]
mod pack_pc;

use bad_pack::Pack;
use pack_pc::{Pc, read};
use seogo::pack::{check::Use, files, manifest};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// What every pack needs to be told.
const SAYS: [&str; 4] = ["--author", "Little Lighthouse", "--license", "CC-BY-4.0"];

fn run(pc: &Pc, folder: &str, args: &[&str]) -> Result<Value, String> {
    pc.run(&[&["--workspace", folder], args].concat())
}

fn export(pc: &Pc, folder: &str, more: &[&str]) -> Result<Value, String> {
    run(pc, folder, &[&["pack", "export"], &SAYS[..], more].concat())
}

fn code(v: &Value) -> String {
    v["confirm"].as_str().unwrap_or_else(|| panic!("no code: {v}")).to_string()
}

/// Both calls.
fn done(pc: &Pc, folder: &str, more: &[&str]) -> Value {
    let code = code(&export(pc, folder, more).unwrap());
    let v = export(pc, folder, &[more, &["--confirm", &code]].concat()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn call(pc: &Pc, folder: &str, tool: &str, args: Value) -> Value {
    let mut args = args;
    (args["room"], args["actor"]) = (json!("Home"), json!("tester"));
    run(pc, folder, &["call", tool, "--json", &args.to_string()]).unwrap_or_else(|e| panic!("{tool}: {e}"))
}

fn remember(pc: &Pc, folder: &str, owner: &str, text: &str) {
    run(pc, folder, &["memory", "add", "--owner", owner, &format!("--text={text}"), "--room", "Home", "--actor", "tester"]).unwrap();
}

/// The files of a finished pack, looked through as an import does it.
fn opened(file: &str) -> BTreeMap<String, Vec<u8>> {
    common::isolate_state();
    let o = seogo::pack::open(Path::new(file), Use::Import, &Default::default()).unwrap();
    assert!(o.pack.is_some(), "{}", o.json());
    let read = files::from_zip(std::fs::File::open(file).unwrap());
    assert!(read.found.is_empty());
    read.files.into_iter().map(|f| (f.path, f.data)).collect()
}

fn list(all: &BTreeMap<String, Vec<u8>>) -> manifest::Manifest {
    let r = manifest::read(std::str::from_utf8(&all["pack.toml"]).unwrap());
    assert!(r.found.is_empty(), "{:?}", r.found);
    r.manifest.unwrap()
}

fn example() -> Pack {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack");
    let files = ["pack.toml", "people/ben/PROFILE.md", "people/sora/NOTES.md", "people/sora/portrait.webp", "people/sora/PROFILE.md"];
    Pack(files.iter().map(|f| (f.to_string(), std::fs::read(root.join(f)).unwrap())).collect())
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        if e.path().is_dir() { copy(&e.path(), &to) } else { std::fs::copy(e.path(), to).map(|_| ()).unwrap() }
    }
}

/// Out of one folder, into another one, and out again: the same pack, in both stores.
#[test]
fn out_in_and_out_again() {
    let pc = Pc::new(&example());
    pc.done(&["--memory", "sqlite"]);
    let more = ["--name", "Tidewater Lane", "--to", "../first.zip"];
    let shown = export(&pc, "village", &more).unwrap();
    assert_eq!(shown["facts"].as_array().unwrap().len(), 3, "each fact is shown: {shown}");
    assert_eq!(shown["taken_from"]["PROFILE.md"], "PROFILE.md");
    assert!(shown["notes"].to_string().contains("Dduktak came with seogo"), "{shown}");
    let v = done(&pc, "village", &more);
    let first = opened(v["file"].as_str().unwrap());
    let (was, is) = (list(&example().0.into_iter().collect()), list(&first));
    assert_eq!((&is.id, &is.name, &is.language), (&was.id, &was.name, &was.language));
    let world = |m: &manifest::Manifest| m.world.clone().map(|w| (w.kind, w.name, w.line, w.facts)).unwrap();
    assert_eq!(world(&is), world(&was));
    assert_eq!(is.world.as_ref().unwrap().call, "", "who the user is stays in the folder");
    let people = |m: &manifest::Manifest| {
        let mut all = m.people.clone();
        all.iter_mut().for_each(|p| p.rooms.sort());
        // (the text of a person says more of it than the list, and the text counts)
        all.iter_mut().for_each(|p| p.voice.truncate(16));
        all
    };
    assert_eq!(people(&is), people(&was));
    assert_eq!((is.rooms, is.pictures.clone()), (was.rooms, was.pictures));
    assert!(is.credits.is_empty(), "its own author: {:?}", is.credits);
    for f in ["people/ben/PROFILE.md", "people/sora/NOTES.md", "people/sora/PROFILE.md"] {
        assert_eq!(String::from_utf8_lossy(&first[f]).trim_end(), pc_text(&example(), f).trim_end(), "{f}");
    }

    // and into a folder with the other store
    let file = v["file"].as_str().unwrap();
    let into = ["pack", "import", file, "--into", "town"];
    let c = code(&pc.run(&into).unwrap());
    pc.run(&[&into[..], &["--confirm", &c]].concat()).unwrap();
    let v = done(&pc, "town", &["--name", "Tidewater Lane", "--to", "../second.zip"]);
    assert_eq!(opened(v["file"].as_str().unwrap()), first);
}

fn pc_text(p: &Pack, path: &str) -> String {
    let (_, d) = p.0.iter().find(|(x, _)| x == path).unwrap();
    String::from_utf8(d.clone()).unwrap().replace("\r\n", "\n")
}

/// From a folder whose types and fields have other names, and back into it.
#[test]
fn out_of_a_team() {
    let pc = Pc::new(&Pack::good());
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/team"), &pc.at("w/team"));
    let first = export(&pc, "team", &[]).unwrap();
    assert!(first["confirm"].is_null(), "{first}");
    let asks = first["needs"].to_string();
    assert!(asks.contains("--set room:r01.purpose=") && !asks.contains("author.name"), "{asks}");
    let sets = ["--set", "room:r01.purpose=building", "--set", "room:r02.purpose=helping", "--name", "Kites", "--to", "../kites.zip"];
    let shown = export(&pc, "team", &sets).unwrap();
    assert_eq!(shown["stays_here"]["fields"], json!(["lead", "tag", "team"]), "{shown}");
    let v = done(&pc, "team", &sets);
    let all = opened(v["file"].as_str().unwrap());
    let m = list(&all);
    let people: Vec<_> = m.people.iter().map(|p| (p.key.as_str(), p.name.as_str(), p.role.as_str(), p.emoji.is_empty())).collect();
    assert_eq!(
        people,
        [("ada", "Ada Example", "team lead", false), ("ben", "Ben Sample", "senior engineer", false), ("cleo", "Cleo Placeholder", "team lead", false)]
    );
    assert_eq!(m.rooms[0].first, ["ada"]);
    assert_eq!(m.world.unwrap().facts.len(), 1);
    assert!(!String::from_utf8_lossy(&all["pack.toml"]).contains("Dan"), "somebody who left is in no pack");

    pc.init(&[]);
    let into = ["--workspace", "village", "pack", "import", v["file"].as_str().unwrap()];
    let c = code(&pc.run(&into).unwrap());
    assert_eq!(pc.run(&[&into[..], &["--confirm", &c]].concat()).unwrap()["people"].as_array().unwrap().len(), 3);
    pc.check("village");
    let again = done(&pc, "village", &["--people", "Ben Sample", "--no-world", "--to", "../ben.zip"]);
    assert_eq!(list(&opened(again["file"].as_str().unwrap())).people[0].role, "senior engineer");
}

/// Markers in every kind of memory and in a photo: none is in a byte of the pack.
#[test]
fn nothing_of_the_folder_gets_out() {
    for store in ["markdown", "sqlite"] {
        let pc = Pc::new(&Pack::good());
        pc.init(&["--memory", store]);
        let new = json!({"type": "person", "fields": {"name": "Sora", "emoji": "\u{1F35E}", "role": "Baker", "slug": "sora", "rooms": ["01"]},
            "docs": {"PROFILE.md": "# Sora\n\n- Voice: chatty\n<!-- seogo:faces -->\n", "NOTES.md": "Likes rye.\n"}});
        call(&pc, "village", "node_create", new);
        let marks =
            [("user", "zqx-user allergic to walnuts"), ("user-private", "zqx-private the number of the safe"), ("0002", "zqx-person burnt a loaf on Friday")];
        for (owner, text) in marks {
            remember(&pc, "village", owner, text);
        }
        remember(&pc, "village", "world", "The harbour freezes in January.");
        // a photo with its place as the portrait
        let photo = drawn::jpeg_with(&drawn::colours(64, 48), 64, 48, &[drawn::app1(1, true)], false);
        std::fs::write(pc.at("w/village/face.jpg"), &photo).unwrap();
        let args = json!({"id": "0002", "kind": "portrait", "source": "face.jpg", "text": "Sora at the oven"});
        let v = call(&pc, "village", "resource_register", args);
        assert_eq!(v["ok"], true, "{v}");

        let first = export(&pc, "village", &["--name", "Sora", "--set", "world.name=Lane"]).unwrap();
        assert!(first["needs"].to_string().contains("pictures.made"), "{first}");
        let sets = ["--name", "Sora", "--set", "world.name=Lane", "--set", "pictures.made=drawn", "--set", "pictures.by=Sora", "--to", "../sora.zip"];
        let shown = export(&pc, "village", &sets).unwrap();
        assert_eq!(shown["stays_here"]["memories_of_these_people"], 1, "{shown}");
        assert_eq!(shown["stays_here"]["private_memories"], 1, "{shown}");
        assert!(shown["left_out"].to_string().contains("seogo:faces"), "{shown}");
        assert!(!shown.to_string().contains("zqx"), "{shown}");
        let v = done(&pc, "village", &sets);
        let bytes = std::fs::read(v["file"].as_str().unwrap()).unwrap();
        let all = opened(v["file"].as_str().unwrap());
        assert_eq!(
            all.keys().map(String::as_str).collect::<Vec<_>>(),
            ["checksums.json", "pack.toml", "people/sora/NOTES.md", "people/sora/PROFILE.md", "people/sora/portrait.webp"]
        );
        for data in all.values().chain([&bytes]) {
            for mark in ["zqx", "seogo:faces", "Exif", "walnuts", "GPS"] {
                assert!(!data.windows(mark.len()).any(|w| w == mark.as_bytes()), "{store}: {mark}");
            }
        }
        assert_eq!(list(&all).world.unwrap().facts, ["The harbour freezes in January."]);

        // the same words in a text of a person
        let profile = |t: &str| {
            let now = std::fs::read_to_string(pc.at("w/village/people/0002-sora/PROFILE.md")).unwrap();
            std::fs::write(pc.at("w/village/people/0002-sora/PROFILE.md"), format!("# Sora\n\n- Voice: chatty\n\n{t}\n")).unwrap();
            let v = export(&pc, "village", &sets[..8]).unwrap();
            std::fs::write(pc.at("w/village/people/0002-sora/PROFILE.md"), now).unwrap();
            v
        };
        for t in ["Knows: ZQX-user  allergic\nto walnuts.", "zqx-private the number of the safe", "see user-private"] {
            let v = profile(t);
            assert!(v["confirm"].is_null() && v["refused"][0]["code"] == "about_user", "{t}: {v}");
            assert!(!v.to_string().contains("walnuts") && !v.to_string().contains("safe"), "it is not said which: {v}");
        }
        let v = profile("- zqx-person burnt a loaf on Friday");
        assert!(v["ask"][0]["code"] == "memory_of_person" && v["ask"][0]["line"] == 5 && v["confirm"].is_string(), "{v}");
        let v = profile("Seorangi helps her.");
        assert!(v["ask"][0]["code"] == "name_of_somebody_else" && v["about_names"].is_string(), "{v}");
        let token = format!("gh{}_{}", "p", "aB3xaB3xaB3xaB3xaB3xaB3xaB3xaB3xaB3x");
        let v = profile(&format!("key {token}"));
        assert!(v["refused"][0]["code"] == "secret" && v["confirm"].is_null() && !v.to_string().contains(&token), "{v}");
    }
}

/// The place of the file, the code, and a call that is cut off.
#[test]
fn where_it_goes() {
    let pc = Pc::new(&Pack::good());
    pc.done(&["--set", "sora.emoji=\u{1F35E}", "--set", "room:home.name=Attic"]);
    let sets = ["--name", "Sora"];
    let to = |to: &str| export(&pc, "village", &[&sets[..], &["--to", to]].concat());
    for inside in ["village/sora.zip", "village", "village/people/x.zip"] {
        let e = to(inside).unwrap_err();
        assert!(e.contains("is a seogo folder"), "{inside}: {e}");
    }
    assert!(to("../sora.txt").unwrap_err().contains("ends with .zip"));
    std::fs::write(pc.at("there.zip"), "mine").unwrap();
    assert!(to("../there.zip").unwrap_err().contains("is there already"));

    // at the usual place: never over one that is there
    let a = done(&pc, "village", &sets);
    let b = done(&pc, "village", &sets);
    let name = |v: &Value| Path::new(v["file"].as_str().unwrap()).file_name().unwrap().to_string_lossy().to_string();
    assert_eq!((name(&a), name(&b)), ("sora.seogo-pack.zip".into(), "sora-2.seogo-pack.zip".into()));

    // a code is for this pack at this place, and works once
    let c = code(&to("../x.zip").unwrap());
    let with = |to: &str, more: &[&str]| export(&pc, "village", &[&sets[..], &["--to", to, "--confirm", &c], more].concat());
    for v in [with("../y.zip", &[]).unwrap(), with("../x.zip", &["--no-world"]).unwrap()] {
        assert!(v["ok"].is_null() && v["next"].as_str().unwrap().contains("changed since that code"), "{v}");
    }
    remember(&pc, "village", "world", "The harbour freezes in January.");
    assert!(with("../x.zip", &[]).unwrap()["ok"].is_null(), "the folder is another one now");
    assert!(!pc.at("x.zip").exists());

    // cut off: no file has the name of a whole one
    let c = code(&to("../x.zip").unwrap());
    let args = [&["--workspace", "village", "pack", "export"], &SAYS[..], &sets, &["--to", "../x.zip", "--confirm", &c]].concat();
    let o = pc.command(&args).env("SEOGO_TEST_DIE", "pack_export_part@0").output().unwrap();
    assert!(!o.status.success() && !pc.at("x.zip").exists());
    let v = read(&pc.command(&args).output().unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(with("../x.zip", &[]).unwrap_err().contains("is there already"));

    // a folder that wants a yes in a terminal
    let toml = std::fs::read_to_string(pc.at("w/village/seogo.toml")).unwrap();
    std::fs::write(
        pc.at("w/village/seogo.toml"),
        toml.replacen("[permissions]", "[permissions]\napproval = \"terminal\"", 1).replacen("approval = \"code\"\n", "", 1),
    )
    .unwrap();
    let first = to("../z.zip").unwrap();
    assert!(first["confirmation_required"].as_str().unwrap().contains("seogo approve"), "{first}");
    let e = export(&pc, "village", &[&sets[..], &["--to", "../z.zip", "--confirm", &code(&first)]].concat()).unwrap_err();
    assert!(e.contains("not approved yet"), "{e}");
}

/// Whoever came in a pack of somebody else is named with that one; photos are asked for one by one.
#[test]
fn what_others_made() {
    let pc = Pc::new(&example());
    pc.done(&[]);
    let mine = ["pack", "export", "--author", "Somebody", "--license", "CC-BY-4.0", "--people", "Sora", "--no-world", "--id", "my-sora"];
    let shown = run(&pc, "village", &mine).unwrap();
    assert_eq!(shown["credits"][0]["by"], "Little Lighthouse", "{shown}");
    assert_eq!(shown["pictures"][0]["by"], "Little Lighthouse", "{shown}");
    assert!(shown["rooms"].as_array().unwrap().is_empty() && shown["notes"].to_string().contains("license"), "{shown}");
    let id = shown["pictures"][0]["id"].as_str().unwrap();
    let is_one = format!("picture:{id}.made=photo");
    let photo = [&mine[..], &["--set", &is_one]].concat();
    let v = run(&pc, "village", &photo).unwrap();
    assert!(v["pictures"].as_array().unwrap().is_empty() && v["notes"].to_string().contains("one by one"), "{v}");
    let v = run(&pc, "village", &[&photo[..], &["--photos", id]].concat()).unwrap();
    assert_eq!(v["pictures"][0]["made"], "photo", "{v}");
    let e = run(&pc, "village", &[&mine[..], &["--set", "nobody.role=x"]].concat()).unwrap_err();
    assert!(e.contains("nothing in this pack has that"), "{e}");
}

/// However a memory is written down in a text of the pack: as a line of a list, in bold, in a comment.
/// A short one is asked about, and what is private is never said.
#[test]
fn a_memory_in_another_form() {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let new = json!({"type": "person", "fields": {"name": "Sora", "emoji": "\u{1F35E}", "role": "Baker", "slug": "sora", "rooms": ["01"]},
        "docs": {"PROFILE.md": "# Sora\n\n- Voice: chatty\n", "NOTES.md": "Likes rye.\n"}});
    call(&pc, "village", "node_create", new.clone());
    let mut ben = new;
    (ben["fields"]["name"], ben["fields"]["slug"]) = (json!("Ben"), json!("ben"));
    call(&pc, "village", "node_create", ben);
    remember(&pc, "village", "0003", "Burnt a loaf on Friday");
    // a person whose memory is private by now
    let toml =
        pc.text("seogo.toml").replacen("id = \"user-private\",", "id = \"0003\", name = \"Ben\", memory = \"private\" },\n  { id = \"user-private\",", 1);
    std::fs::write(pc.at("w/village/seogo.toml"), toml).unwrap();
    for (owner, text) in [
        ("user-private", "- Secret vault code is 987654"),
        ("user", "About music:\n- plays the old cello\n- hates the new drum"),
        ("user", "Is allergic to walnuts and rye"),
        ("user-private", "PIN is 4829"),
        ("user", "Likes tea"),
        ("user", "Baker"),
    ] {
        remember(&pc, "village", owner, text);
    }
    let file = pc.at("w/village/people/0002-sora/PROFILE.md");
    let profile = |t: &str| {
        std::fs::write(&file, format!("# Sora\n\n- Voice: chatty\n\n{t}\n")).unwrap();
        export(&pc, "village", &["--people", "Sora", "--no-world", "--name", "Sora", "--to", "../sora.zip"]).unwrap()
    };
    let v = profile("Bakes bread.");
    assert!(v["confirm"].is_string() && v["ask"].is_null(), "{v}");
    for t in [
        "Secret vault code is 987654",
        "1. Secret vault code is 987654",
        "She plays the old cello.",
        "* plays the old **cello**",
        "Is allergic to **walnuts** and _rye_.",
        "Burnt a loaf on Friday",
    ] {
        let v = profile(t);
        assert!(v["confirm"].is_null() && v["refused"][0]["code"] == "about_user", "{t}: {v}");
    }
    for (t, code) in [("- PIN is 4829.", "PIN"), ("Sora likes tea!", "likes tea")] {
        let v = profile(t);
        assert!(v["ask"][0]["code"] == "short_memory" && v["ask"][0]["line"] == 5 && v["confirm"].is_string(), "{t}: {v}");
        assert!(!v.to_string().contains(code), "{v}");
    }
    for t in ["PIN is 48291", "Dislikes teapots"] {
        let v = profile(t);
        assert!(v["ask"].is_null() && v["confirm"].is_string(), "{t}: {v}");
    }
    for t in ["<!-- Secret vault code is 987654 -->", "a <!-- the PIN is 4829 --> b", "Ben knows: PIN is 4829"] {
        let v = profile(t);
        assert!(!v.to_string().contains("987654") && !v.to_string().contains("4829"), "{t}: {v}");
        // (to name whose memories are private is refused)
        assert_eq!(v["confirm"].is_string(), !t.starts_with("Ben"), "{t}: {v}");
    }
}
