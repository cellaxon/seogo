//! `seogo newface`: somebody new, from the looks to the registered person. Every command is a
//! process of its own here, as it is for an agent. Everybody is made up.
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use seogo::store::Workspace;
use seogo::{guide, tools};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;

/// "smile" in Korean.
const SMILE: &str = "\u{BBF8}\u{C18C}";

/// A new folder as `seogo init` makes it. `cfg`: what becomes of its seogo.toml.
fn folder_with(cfg: impl Fn(String) -> String) -> Fx {
    common::isolate_state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("one"),
        lang: some("en"),
        access: some("full"),
        personal: some("ask"),
        ..Default::default()
    };
    seogo::server::init_options(&root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
    let file = root.join("seogo.toml");
    // (the processes of a test have another config folder than the test)
    let token = format!("[server]\ntoken_file = \"{}\"\n", dir.path().join("token").to_string_lossy().replace('\\', "/"));
    let text = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n").replace("[server]\n", &token);
    assert!(text.contains(&token));
    std::fs::write(&file, cfg(text)).unwrap();
    Fx { ws: Workspace::open(&root, None).unwrap(), dir }
}

fn folder() -> Fx {
    folder_with(|c| c)
}

/// The exit code, the answer, and the error.
fn run(fx: &Fx, args: &[&str]) -> (i32, Value, String) {
    running::run(fx, &[&["newface"], args].concat(), "")
}

fn ok(fx: &Fx, args: &[&str]) -> Value {
    let (code, v, e) = run(fx, args);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{args:?}: {v} {e}");
    v
}

fn refused(fx: &Fx, args: &[&str]) -> String {
    let (code, v, e) = run(fx, args);
    assert!(code == 1 && v == "", "{args:?}: {code} {v} {e}");
    e
}

fn at(fx: &Fx, n: u32, file: &str) -> PathBuf {
    fx.root().join(format!(".seogo/local/newface/{n}/{file}"))
}

/// A face in this colour.
fn svg(colour: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000"><rect width="1000" height="1000" fill="{colour}"/><g id="eyes"><circle cx="420" cy="330" r="30"/><circle cx="580" cy="330" r="30"/></g></svg>"##
    )
}

fn draw(fx: &Fx, n: u32, name: &str, colour: &str) {
    std::fs::write(at(fx, n, name), svg(colour)).unwrap();
}

fn start(fx: &Fx) -> u32 {
    ok(fx, &["start", "--looks", "a baker with red hair"])["number"].as_u64().unwrap() as u32
}

fn person(fx: &Fx, n: u32, name: &str) {
    let slug = name.to_lowercase();
    let p = json!({"fields": {"name": name, "emoji": "\u{1F35E}", "role": "baker", "slug": slug}, "docs": {"PROFILE.md": format!("# {name}\n\nWarm.\n")}});
    std::fs::write(at(fx, n, "person.json"), p.to_string()).unwrap();
}

const ACTOR: [&str; 2] = ["--actor", "Seorangi"];

fn register(fx: &Fx, n: &str) -> (i32, Value, String) {
    run(fx, &[&["register", n], &ACTOR[..]].concat())
}

/// Everything up to the last yes: three candidates, of which the second is chosen.
fn ready(fx: &Fx, name: &str) -> u32 {
    let n = start(fx);
    let s = n.to_string();
    for (f, c) in
        [("a", "#e0c0c0"), ("b", "#c0e0c0"), ("c", "#c0c0e0"), ("body", "#a0b0c0"), ("e1", "#d0e0c0"), ("e2", "#c0e0d0"), ("e3", "#d0e0d0"), ("s", "#102030")]
    {
        draw(fx, n, &format!("{f}.svg"), c);
    }
    let v = ok(fx, &["add", &s, "face=a.svg", "face=b.svg", "face=c.svg", "--face", "250,90,500", "--text", "a", "--text", "b", "--text", "c"]);
    assert_eq!(v["step"], "choose");
    assert_eq!(ok(fx, &["choose", &s, "2"])["step"], "body");
    assert_eq!(ok(fx, &["add", &s, "body=body.svg"])["step"], "person");
    person(fx, n, name);
    assert_eq!(ok(fx, &["set", &s, "--person", "person.json"])["step"], "rest");
    assert_eq!(ok(fx, &["add", &s, "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg"])["step"], "rest");
    assert_eq!(ok(fx, &["add", &s, "scene=s.svg", "--text", "in the bakery"])["step"], "confirm");
    n
}

fn all(fx: &Fx, ty: &str) -> Vec<Value> {
    let fields = ["kind", "owner", "status", "path", "description", "expression", "name"].map(String::from);
    let ws = Workspace::open(fx.root(), None).unwrap();
    let v = tools::query(&ws, ty, None, &fields, 200).unwrap();
    v["nodes"].as_array().or(v["results"].as_array()).unwrap_or_else(|| panic!("{v}")).clone()
}

fn get(v: &Value, k: &str) -> String {
    let v = if v[k].is_null() { &v["fields"][k] } else { &v[k] };
    v.as_str().unwrap_or_default().into()
}

/// Kinds and expressions of the files that are in use, of the one with this name; and that there is one of them.
fn has(fx: &Fx, name: &str) -> Vec<String> {
    let people: Vec<Value> = all(fx, "person").into_iter().filter(|p| get(p, "name") == name).collect();
    assert_eq!(people.len(), 1, "{people:?}");
    let id = get(&people[0], "id");
    let files = all(fx, "resource").into_iter().filter(|f| get(f, "owner") == id && get(f, "status") == "active");
    let mut out: Vec<String> = files.map(|f| format!("{} {}", get(&f, "kind"), get(&f, "expression")).trim().to_string()).collect();
    out.sort();
    out
}

const EVERYTHING: [&str; 7] = ["expression smile", "expression surprise", "expression thinking", "photo", "portrait", "reference", "reference"];

fn check(fx: &Fx) {
    let v = tools::check(&Workspace::open(fx.root(), None).unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

fn topic(fx: &Fx, l: &str) -> String {
    guide::guide(&Workspace::open(fx.root(), None).unwrap(), Some("newface"), Some(l)).unwrap()
}

#[test]
fn from_the_looks_to_the_registered_person() {
    let fx = folder();
    let (people, pictures) = (all(&fx, "person").len(), all(&fx, "resource").len());
    let text = topic(&fx, "en");
    assert!(text.contains("## The looks") && text.contains("`seogo newface start --lang en --looks") && !text.contains("no place for"), "{text}");
    let n = ready(&fx, "Juno");
    // nothing of it is in the workspace before the yes
    assert!(all(&fx, "person").len() == people && all(&fx, "resource").len() == pictures);
    let v = ok(&fx, &["show", "1"]);
    let pictures = v["pictures"].as_array().unwrap();
    assert_eq!(pictures.iter().map(|p| p["number"].as_u64().unwrap()).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
    assert_eq!(pictures.iter().filter(|p| p["counts"] == true).count(), 6, "{v}");
    for p in pictures {
        let webp = std::fs::read(p["picture"].as_str().unwrap()).unwrap();
        assert!(webp.starts_with(b"RIFF") && p["show"].as_str().unwrap().contains(".webp)"), "{p}");
        let what = p["what"].as_str().unwrap();
        assert_eq!(p["small_face"].is_string(), !["body", "scene"].contains(&what), "{p}");
    }
    let next = v["next"].as_str().unwrap();
    assert!(next.contains("Juno") && next.contains("2-face.webp") && !next.contains("1-face.webp") && !next.contains(".svg"), "{next}");
    assert!(topic(&fx, "en").contains("`seogo newface register 1 --actor"));

    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && v["step"] == "done" && v["registered"].as_array().unwrap().len() == 8, "{v} {e}");
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    assert!(v["next"].as_str().unwrap().contains("2 pictures that were not chosen"), "{v}");
    check(&fx);
    // their small pictures are there before the first answer asks for them
    let small = || std::fs::read_dir(fx.root().join(".seogo/local/faces")).unwrap().flatten().filter(|f| f.metadata().unwrap().len() > 0);
    for e in ["smile", "thinking", "surprise"] {
        let is = |name: &str| name.contains("juno") && name.ends_with(&format!(".{e}.webp"));
        assert!(small().any(|f| is(&f.file_name().to_string_lossy())), "{e}");
    }
    // (the starter folder has a picture of its own)
    let files: Vec<Value> = all(&fx, "resource").into_iter().filter(|f| !get(f, "path").contains("0001-guide")).collect();
    for f in &files {
        let path = get(f, "path");
        assert!(path.ends_with(".webp") && fx.root().join(path.replace(".webp", ".svg")).is_file(), "{path}");
    }
    let of = |kind: &str| files.iter().filter(|f| get(f, "kind") == kind).map(|f| get(f, "description")).collect::<Vec<_>>();
    assert_eq!((of("portrait"), of("photo")), (vec!["b".to_string()], vec!["in the bakery".to_string()]));
    let registry = fx.read("resources.jsonl");
    assert!(registry.contains("[250,90,500]") && registry.contains("drawn"), "{registry}");
    // finished: the topic begins with somebody else, and doctor says what lies there
    assert!(topic(&fx, "en").contains("## The looks"));
    let doctor = running::run(&fx, &["doctor"], "").1.to_string();
    assert!(doctor.contains("1 begun with `seogo newface`, 0 of them not finished"), "{doctor}");

    // the same again writes nothing
    let (code, v, _) = register(&fx, "1");
    assert!(code == 0 && v["registered"] == json!([]), "{v}");
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    // later there is one more, and another smile
    draw(&fx, n, "proud.svg", "#ffe0c0");
    draw(&fx, n, "e1.svg", "#ffffc0");
    let v = ok(&fx, &["add", "1", "proud=proud.svg", "Smile=e1.svg"]);
    assert!(v["step"] == "left" && v["next"].as_str().unwrap().contains("expression-smile"), "{v}");
    let (_, v, _) = register(&fx, "1");
    assert_eq!(v["registered"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(has(&fx, "Juno").len(), 8);
    // the person is changed where they are now
    assert!(refused(&fx, &["set", "1", "--person", "person.json"]).contains("in the workspace already"));
}

/// The steps hold in every language, and no answer is too long for a model that has read much already.
#[test]
fn every_step_has_its_text() {
    for l in guide::languages() {
        let fx = folder();
        let n = ok(&fx, &["start", "--lang", l, "--looks", "x"])["number"].as_u64().unwrap() as u32;
        let s = n.to_string();
        let look = |step: &str| {
            let text = topic(&fx, l);
            assert!(!text.contains("<!--") && !regex::Regex::new(r"\{[a-z]+\}").unwrap().is_match(&text), "{step}: {text}");
            // (the path of a test is long, and bytes of Korean are three for a letter)
            let most = if l == "en" { 6_500 } else { 9_000 };
            assert!(text.len() < most, "{l} {step}: {} bytes", text.len());
            assert_eq!(ok(&fx, &["show", &s])["step"], step);
        };
        look("candidates");
        draw(&fx, n, "a.svg", "#808080");
        ok(&fx, &["add", &s, "face=a.svg"]);
        look("choose");
        ok(&fx, &["choose", &s, "1"]);
        look("body");
        ok(&fx, &["skip", &s, "body"]);
        look("person");
        person(&fx, n, "Juno");
        ok(&fx, &["set", &s, "--person", "person.json"]);
        look("rest");
        // the words of the language do for the slots
        let scene = guide::guide(&fx.ws, Some("newface"), Some(l)).unwrap();
        assert!(scene.contains("scene=scene.svg"));
        ok(&fx, &["skip", &s, "expressions"]);
        ok(&fx, &["skip", &s, if l == "ko" { "\u{C7A5}\u{BA74}" } else { "scene" }]);
        look("confirm");
        ok(&fx, &["register", &s, "--actor", "Seorangi"]);
        look("done");
        assert_eq!(has(&fx, "Juno"), ["portrait", "reference"]);
    }
}

/// Killed at each of these places: somebody else goes on, in another chat, and nothing is there twice.
fn broken_off(points: &[&str]) {
    std::thread::scope(|t| {
        for point in points {
            t.spawn(move || {
                let fx = folder();
                ready(&fx, "Juno");
                let mut c = running::command(&fx);
                c.args(["newface", "register", "1"]).args(ACTOR).env("SEOGO_TEST_DIE", format!("{point}@0"));
                assert!(!c.output().unwrap().status.success(), "{point} is not reached");
                let v = ok(&fx, &["show", "1"]);
                assert_eq!(v["step"], "left", "{point}: {v}");
                assert!(topic(&fx, "en").contains("goes on where it stopped"));
                let (code, v, e) = run(&fx, &["register", "1", "--actor", "Bori"]);
                assert!(code == 0 && v["step"] == "done", "{point}: {v} {e}");
                assert_eq!(has(&fx, "Juno"), EVERYTHING, "{point}");
                check(&fx);
            });
        }
    });
}

#[test]
fn broken_off_at_the_person() {
    broken_off(&["looked", "txn_staged", "txn_committed", "newface_person"]);
}

#[test]
fn broken_off_at_a_picture() {
    broken_off(&["txn_staged#2", "txn_committed#2", "newface_picture#3"]);
}

/// Broken off before anything was written: another name can be taken.
#[test]
fn broken_off_and_called_something_else() {
    let fx = folder();
    let n = ready(&fx, "Juno");
    let mut c = running::command(&fx);
    c.args(["newface", "register", "1"]).args(ACTOR).env("SEOGO_TEST_DIE", "looked@0");
    assert!(!c.output().unwrap().status.success());
    person(&fx, n, "Luna");
    assert_eq!(ok(&fx, &["set", "1", "--person", "person.json"])["step"], "confirm");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Luna"), EVERYTHING);
    assert!(!all(&fx, "person").iter().any(|p| get(p, "name") == "Juno"));
}

/// `add` that is killed, or cannot read one of its files, took nothing in.
#[test]
fn what_cannot_be_read_is_not_taken() {
    let fx = folder();
    let n = start(&fx);
    draw(&fx, n, "a.svg", "#808080");
    let put = |name: &str, b: &[u8]| std::fs::write(at(&fx, n, name), b).unwrap();
    let jpeg = drawn::jpeg(320, 240, &[drawn::app1(1, true)]);
    put("half.jpg", &jpeg[..jpeg.len() / 2]);
    put("whole.jpg", &jpeg);
    put("moves.gif", &drawn::gif());
    put("phone.heic", &drawn::heic());
    put("text.webp", b"no picture");
    // (its parts are all there, and what is in them is no picture)
    draw(&fx, n, "b.svg", "#123456");
    ok(&fx, &["add", "1", "body=b.svg"]);
    let mut webp = std::fs::read(at(&fx, n, "pictures/1-body.webp")).unwrap();
    let middle = webp.len() / 3;
    webp[30..middle].fill(0xff);
    put("broken.webp", &webp);
    put("script.svg", svg("#fff").replace("<g ", "<script>1</script><g ").as_bytes());
    std::fs::write(fx.dir.path().join("outside.jpg"), &jpeg).unwrap();
    let outside = fx.dir.path().join("outside.jpg").to_string_lossy().into_owned();
    for (file, why) in [
        ("half.jpg", "cut off or damaged"),
        ("moves.gif", "do not move"),
        ("phone.heic", "PNG and JPEG"),
        ("text.webp", "no picture"),
        ("broken.webp", "damaged"),
        ("script.svg", "script"),
        ("none.svg", "none.svg"),
        ("../../../../seogo.toml", "not allowed"),
        ("state.json", "no picture"),
        (&outside, "copy it into .seogo/local/newface/1/"),
        ("whole.jpg", "say with --made"),
    ] {
        let e = refused(&fx, &["add", "1", "face=a.svg", &format!("face={file}")]);
        assert!(e.contains(why), "{file}: {e}");
    }
    for (args, why) in [
        (vec!["face"], "what it is for"),
        (vec!["3=a.svg"], "name of one expression"),
        (vec!["face=a.svg", "--face", "600,90,500"], "right edge"),
        (vec!["face=a.svg", "--face", "1,2"], "x,y,side"),
        (vec!["face=a.svg", "--made", "photo"], "no photo"),
        (vec!["face=a.svg", "face=a.svg", "face=a.svg", "--text", "a", "--text", "b"], "2 times --text for 3 files"),
    ] {
        let (code, _, e) = run(&fx, &[&["add", "1"], &args[..]].concat());
        assert!(code != 0 && e.contains(why), "{args:?}: {e}");
    }
    let mut c = running::command(&fx);
    c.args(["newface", "add", "1", "face=a.svg"]).env("SEOGO_TEST_DIE", "newface_add@0");
    assert!(!c.output().unwrap().status.success());
    let v = ok(&fx, &["show", "1"]);
    assert!(v["pictures"].as_array().unwrap().len() == 1 && v["step"] == "candidates", "{v}");
    assert_eq!(ok(&fx, &["add", "1", "face=a.svg"])["added"][0]["number"], 2);
    assert_eq!(ok(&fx, &["add", "1", "face=.seogo/local/newface/1/a.svg"])["added"][0]["number"], 3);
}

/// Pictures of the user: always a webp with nothing of the camera in it, and of a real person nothing is drawn.
#[test]
fn own_pictures() {
    let fx = folder();
    let n = ok(&fx, &["start", "--looks", "as in the photo", "--from", "own"])["number"].as_u64().unwrap() as u32;
    let photo = drawn::jpeg_steps(&drawn::noise(96, 64), 96, 64, &[drawn::app1(6, true), drawn::xmp()], false, 60.0);
    std::fs::write(at(&fx, n, "me.jpg"), &photo).unwrap();
    // one that lies in the folder, and one that is a webp already
    std::fs::create_dir_all(fx.root().join("photos")).unwrap();
    std::fs::write(fx.root().join("photos/me.png"), drawn::png(&drawn::noise(64, 64), 64, 64, false, true, None)).unwrap();
    let v = ok(&fx, &["add", "1", "face=me.jpg", "face=photos/me.png", "--made", "photo"]);
    for p in v["added"].as_array().unwrap() {
        let b = std::fs::read(p["picture"].as_str().unwrap()).unwrap();
        assert!(b.starts_with(b"RIFF") && !b.windows(3).any(|w| w == b"GPS" || w == b"CAM"), "{p}");
    }
    let webp = at(&fx, n, "pictures/1-face.webp").to_string_lossy().replace('\\', "/");
    assert_eq!(ok(&fx, &["add", "1", &format!("face={webp}"), "--made", "photo"])["added"][0]["number"], 3);
    assert_eq!(ok(&fx, &["choose", "1", "1", "--face", "0,0,900"])["step"], "person");
    person(&fx, n, "Juno");
    assert_eq!(ok(&fx, &["set", "1", "--person", "person.json"])["step"], "confirm", "nothing else is asked for");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), ["portrait"]);
}

/// The user has one expression of their own: leaving out "expressions" is about the others.
#[test]
fn one_own_expression() {
    let fx = folder();
    let n = ok(&fx, &["start", "--looks", "x", "--from", "own"])["number"].as_u64().unwrap() as u32;
    for (f, c) in [("a.svg", "#808080"), ("b.svg", "#808890"), ("e.svg", "#908080")] {
        draw(&fx, n, f, c);
    }
    // given along with the faces, before one is chosen
    ok(&fx, &["add", "1", "face=a.svg", "face=b.svg", "smile=e.svg"]);
    for _ in 0..2 {
        let v = ok(&fx, &["skip", "1", "expressions"]);
        assert!(v["note"].as_str().unwrap().contains("`seogo newface skip 1 smile`"), "{v}");
    }
    ok(&fx, &["choose", "1", "1"]);
    ok(&fx, &["skip", "1", "body", "scene"]);
    person(&fx, n, "Juno");
    assert_eq!(ok(&fx, &["set", "1", "--person", "person.json"])["step"], "confirm");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), ["expression smile", "portrait", "reference"]);
}

/// Without pictures, decided when a face is chosen and nothing else is there.
#[test]
fn no_pictures_after_all() {
    let fx = folder();
    let n = start(&fx);
    draw(&fx, n, "a.svg", "#808080");
    ok(&fx, &["add", "1", "face=a.svg"]);
    ok(&fx, &["choose", "1", "1"]);
    assert_eq!(ok(&fx, &["skip", "1", "face"])["step"], "person");
    person(&fx, n, "Juno");
    let v = ok(&fx, &["set", "1", "--person", "person.json"]);
    assert!(v["step"] == "confirm" && !v["next"].as_str().unwrap().contains(".webp"), "{v}");
    // and wanted again
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "rest");
    ok(&fx, &["skip", "1", "face"]);
    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && v["step"] == "done", "{v} {e}");
    assert!(has(&fx, "Juno").is_empty());
}

/// Without pictures, and with another face in the middle of it.
#[test]
fn changes_of_mind() {
    let fx = folder();
    let n = ready(&fx, "Juno");
    // another face: what was made after the old one does not count any more
    let v = ok(&fx, &["choose", "1", "3"]);
    assert_eq!(v["step"], "rest", "{v}");
    let next = v["next"].as_str().unwrap().to_string();
    assert!(next.contains("smile=e1.svg thinking=e2.svg surprise=e3.svg") && next.contains("body=body.svg") && next.contains("scene=scene.svg"), "{next}");
    // and back
    assert_eq!(ok(&fx, &["choose", "1", "2"])["step"], "confirm");
    // a second try counts, and the first one when it is chosen
    draw(&fx, n, "body2.svg", "#123456");
    let now = |fx: &Fx| {
        let v = ok(fx, &["show", "1"]);
        v["pictures"].as_array().unwrap().iter().filter(|p| p["counts"] == true).map(|p| p["number"].as_u64().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(ok(&fx, &["add", "1", "body=body2.svg"])["added"][0]["number"], 9);
    assert_eq!(now(&fx), [2, 5, 6, 7, 8, 9]);
    ok(&fx, &["choose", "1", "4"]);
    assert_eq!(now(&fx), [2, 4, 5, 6, 7, 8]);
    // left out, and wanted again
    assert_eq!(ok(&fx, &["skip", "1", "smile", "thinking", "surprise"])["step"], "confirm");
    assert_eq!(now(&fx), [2, 4, 8]);
    ok(&fx, &["choose", "1", "5"]);
    assert_eq!(now(&fx), [2, 4, 5, 8]);
    // no pictures at all
    assert_eq!(ok(&fx, &["skip", "1", "face"])["step"], "confirm");
    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && v["step"] == "done", "{v} {e}");
    assert!(has(&fx, "Juno").is_empty());
}

/// What the agent corrects before it shows it keeps its number: the user counts what they see.
#[test]
fn corrected_before_anybody_saw_it() {
    let fx = folder();
    let n = start(&fx);
    draw(&fx, n, "a.svg", "#808080");
    draw(&fx, n, "b.svg", "#708080");
    ok(&fx, &["add", "1", "face=a.svg", "face=a.svg"]);
    let first = std::fs::read(at(&fx, n, "pictures/2-face.webp")).unwrap();
    let v = ok(&fx, &["add", "1", "face=b.svg", "--instead", "2"]);
    assert!(v["added"][0]["number"] == 2 && v["added"][0]["picture"].as_str().unwrap().ends_with("2-face-2.webp"), "{v}");
    assert!(std::fs::read(at(&fx, n, "pictures/2-face.webp")).unwrap() == first, "the one before is not deleted");
    assert_eq!(ok(&fx, &["add", "1", "face=a.svg"])["added"][0]["number"], 3);
    for (args, why) in [
        (vec!["body=b.svg", "--instead", "2"], "no such picture of body"),
        (vec!["face=b.svg", "--instead", "9"], "no such picture"),
        (vec!["face=b.svg", "face=b.svg", "--instead", "2"], "for one picture"),
    ] {
        assert!(refused(&fx, &[&["add", "1"], &args[..]].concat()).contains(why), "{args:?}");
    }
    ok(&fx, &["choose", "1", "2"]);
    assert!(refused(&fx, &["add", "1", "face=a.svg", "--instead", "2"]).contains("somebody chose that one"));
    // the small faces go with the rest
    let small = || {
        std::fs::read_dir(fx.root().join(".seogo/local/faces")).map_or(0, |d| d.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("1-")).count())
    };
    assert!(small() > 0);
    let code = run(&fx, &["remove", "1"]).1["confirm"].as_str().unwrap().to_string();
    ok(&fx, &["remove", "1", "--confirm", &code]);
    assert_eq!(small(), 0);
}

/// Several at once, each with a number of its own, also of processes at the same moment.
#[test]
fn several_at_once() {
    let fx = folder();
    let spawn = |args: &[&str]| running::command(&fx).arg("newface").args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let ended = |all: Vec<std::process::Child>| -> Vec<Value> {
        let read = |c: std::process::Child| {
            let o = c.wait_with_output().unwrap();
            serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr)))
        };
        all.into_iter().map(read).collect()
    };
    let begun = ended((0..4).map(|i| spawn(&["start", "--looks", &format!("number {i}")])).collect());
    let numbers: BTreeSet<u64> = begun.iter().map(|v| v["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, (1..=4).collect());
    let text = topic(&fx, "en");
    assert!(text.contains("**Several are not finished**") && text.contains("`seogo newface show <n>`") && text.contains("number 2"), "{text}");
    draw(&fx, 1, "a.svg", "#808080");
    let added = ended((0..4).map(|_| spawn(&["add", "1", "face=a.svg"])).collect());
    let pictures: BTreeSet<u64> = added.iter().map(|v| v["added"][0]["number"].as_u64().unwrap()).collect();
    assert_eq!(pictures, (1..=4).collect());

    // the same one is registered by two
    let n = ready(&fx, "Juno").to_string();
    let args = ["register", &n, "--actor", "Seorangi"];
    let both = ended(vec![spawn(&args), spawn(&args)]);
    assert!(both.iter().all(|v| v["ok"] == true), "{both:?}");
    assert_eq!(both.iter().map(|v| v["registered"].as_array().unwrap().len()).sum::<usize>(), 8);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);

    // a number is not given again, also when its folder is gone
    let v = run(&fx, &["remove", &n]).1;
    assert!(v["would_delete"].as_u64().unwrap() > 8 && v["note"].as_str().unwrap().contains("stays"), "{v}");
    assert!(at(&fx, 5, "state.json").is_file(), "only asked");
    draw(&fx, 5, "more.svg", "#808080");
    let old = v["confirm"].as_str().unwrap().to_string();
    let v = run(&fx, &["remove", &n, "--confirm", &old]).1;
    assert!(v["ok"] == false && v["note"].as_str().unwrap().contains("something else"), "{v}");
    ok(&fx, &["remove", &n, "--confirm", v["confirm"].as_str().unwrap()]);
    assert!(!at(&fx, 5, "").exists() && has(&fx, "Juno") == EVERYTHING);
    assert_eq!(start(&fx), 6);
    assert!(refused(&fx, &["show", &n]).contains("there is no 5"));
}

#[test]
fn a_name_that_is_taken() {
    let fx = folder();
    let n = start(&fx);
    let here = get(&all(&fx, "person")[0], "name");
    person(&fx, n, &here.to_uppercase());
    assert!(refused(&fx, &["set", "1", "--person", "person.json"]).contains("is called"));
    std::fs::write(at(&fx, n, "person.json"), "{\"fields\": {\"name\": \"Juno\"}}").unwrap();
    assert!(refused(&fx, &["set", "1", "--person", "person.json"]).contains("missing field"));
    std::fs::write(at(&fx, n, "person.json"), "{\"name\": \"Juno\"}").unwrap();
    assert!(refused(&fx, &["set", "1", "--person", "person.json"]).contains("It has the form"));
    // taken while the pictures were made
    let n = ready(&fx, "Juno").to_string();
    let other = json!({"type": "person", "actor": "x", "fields": {"name": "Juno", "emoji": "x", "role": "x", "slug": "juno"}});
    assert_eq!(running::call(&fx, "node_create", &other, &[]).0, 0);
    let (code, v, e) = register(&fx, &n);
    assert!(code == 1 && e.contains("is called Juno already"), "{v} {e}");
    person(&fx, 2, "Luna");
    assert_eq!(ok(&fx, &["set", &n, "--person", "person.json"])["step"], "confirm");
    assert_eq!(register(&fx, &n).0, 0);
    assert_eq!(has(&fx, "Luna"), EVERYTHING);
}

/// The rights of the room are those of the tools, and who may not hears it before anything is drawn.
#[test]
fn who_may_not_write() {
    let fx = folder_with(|c| c.replace("enabled = true", "enabled = false"));
    assert!(refused(&fx, &["start", "--looks", "x"]).contains("writes are disabled"));
    assert!(topic(&fx, "en").contains("This does not work here"));

    // a room that only reads, one that may write only rooms, and one that needs its token
    let fx = folder_with(|c| {
        permissions(
            &c,
            r#"default_role = "reader"
room_tokens_file = "{tokens}"
roles = [
  { name = "reader", groups = ["read"] },
  { name = "builder", groups = ["read", "persona", "resource"], types = ["room"] },
  { name = "writer", groups = ["read", "persona", "resource"] },
]
rooms = [{ room = "Works", role = "builder" }, { room = "HR", role = "writer" }]
"#,
        )
    });
    for room in ["Nowhere", "Works"] {
        let e = refused(&fx, &["start", "--looks", "x", "--room", room]);
        assert!(e.contains(&format!("the room {room} may not add people and pictures; these rooms may: HR")), "{e}");
    }
    assert!(topic(&fx, "en").contains("in one line>\" --room \"<the name of this room>\"`"));
    let n = ready(&fx, "Juno");
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    for (more, why) in [(&["--room", "HR"][..], "must send its room_token"), (&["--room", "HR", "--room-token", "wrong"], "does not match")] {
        let (code, v, _) = run(&fx, &[&["register", "1", "--actor", "x"], more].concat());
        assert!(code == 1 && v["stopped_at"] == "person" && v["error"].as_str().unwrap().contains(why) && v["step"] == "confirm", "{v}");
    }
    assert!(!all(&fx, "person").iter().any(|p| get(p, "name") == "Juno"));
    let (code, v, e) = run(&fx, &["register", &n.to_string(), "--actor", "x", "--room", "HR", "--room-token", &token]);
    assert!(code == 0 && v["step"] == "done", "{v} {e}");
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
}

/// A seogo.toml with these permissions. `{tokens}`: a file for the tokens of its rooms.
fn permissions(cfg: &str, these: &str) -> String {
    let all = regex::Regex::new(r"(?ms)^\[permissions\]\n.*?(^\[server\])").unwrap();
    assert!(all.is_match(cfg), "{cfg}");
    let file = regex::Regex::new("token_file = \"(.*)/token\"").unwrap().captures(cfg).unwrap()[1].to_string();
    all.replace(cfg, |c: &regex::Captures| format!("[permissions]\n{}\n{}", these.replace("{tokens}", &format!("{file}/rooms.toml")), &c[1])).into_owned()
}

/// A call that needs a word of a person is passed on, and goes on with the code.
#[test]
fn a_folder_that_asks_back() {
    let asks = |how: &str| {
        let how = format!("approval = \"{how}\"\nconfirm = [\"node_create\", ");
        folder_with(move |c| {
            let (a, b) = c.split_once("\nconfirm = [").expect("what needs a word of a person");
            format!("{a}\n{how}{b}")
        })
    };
    // a look at the card asks nobody for anything
    let fx = asks("terminal");
    let n = start(&fx);
    person(&fx, n, "Juno");
    ok(&fx, &["set", "1", "--person", "person.json"]);
    assert!(!fx.root().join(".seogo/local/approvals").exists());

    let fx = asks("code");
    ready(&fx, "Juno");
    let (code, v, e) = register(&fx, "1");
    assert!(code == 1 && v["stopped_at"] == "person" && v["waits"]["confirmation_required"].is_string(), "{v} {e}");
    assert_eq!(v["step"], "confirm", "nothing is written yet");
    let code = v["waits"]["confirm"].as_str().unwrap().to_string();
    let mut c = running::command(&fx);
    c.args(["newface", "register", "1", "--confirm", &code]).args(ACTOR).env("SEOGO_TEST_DIE", "newface_person@0");
    assert!(!c.output().unwrap().status.success());
    // (the code was for the person, who is there)
    let (c, v, e) = register(&fx, "1");
    assert!(c == 0, "{v} {e}");
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
}

/// With a server that answers before the files are written.
#[test]
fn through_the_server() {
    let fx = folder();
    ready(&fx, "Juno");
    let (_server, _) = running::serve(&fx);
    let mut c = running::command(&fx);
    c.args(["newface", "register", "1"]).args(ACTOR).env("SEOGO_TEST_DIE", "newface_picture@0");
    assert!(!c.output().unwrap().status.success());
    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && v["step"] == "done", "{v} {e}");
    drop(_server);
    assert_eq!(running::run(&fx, &["check"], "").0, 0);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
}

/// The server answers first and writes later, and ends before, between and after the two. Somebody else
/// goes on without it.
#[test]
fn through_a_server_that_ends() {
    std::thread::scope(|t| {
        for point in ["accept", "accepted", "save_files", "txn_committed"] {
            t.spawn(move || {
                let fx = folder();
                ready(&fx, "Juno");
                let start = |c: &mut std::process::Command| c.env("SEOGO_ACCEPT_MODE", "async").env("SEOGO_TEST_DIE", format!("{point}@0")).spawn().unwrap();
                let (mut server, _) = running::serve_as(&fx, "state", start);
                register(&fx, "1");
                assert!(!server.0.wait().unwrap().success(), "{point} is not reached");
                let (code, v, e) = run(&fx, &["register", "1", "--actor", "Bori"]);
                assert!(code == 0 && v["step"] == "done", "{point}: {v} {e}");
                assert_eq!(has(&fx, "Juno"), EVERYTHING, "{point}");
                check(&fx);
            });
        }
    });
}

/// What became of them in the folder since: another name is said, and who left gets no pictures.
#[test]
fn renamed_and_gone() {
    let fx = folder_with(|c| c.replacen("\nconfirm = [", "\napproval = \"code\"\nconfirm = [", 1));
    let n = ready(&fx, "Juno");
    let id = register(&fx, "1").1["id"].as_str().unwrap().to_string();
    let confirmed = |tool: &str, mut args: Value| {
        let (_, v, e) = running::call(&fx, tool, &args, &[]);
        args["confirm"] = v["confirm"].as_str().unwrap_or_else(|| panic!("{v} {e}")).into();
        let (code, v, e) = running::call(&fx, tool, &args, &[]);
        assert_eq!(code, 0, "{v} {e}");
    };
    confirmed("node_rename", json!({"changes": [{"id": id, "name": "Nova", "slug": "nova"}], "actor": "x"}));
    let next = ok(&fx, &["show", "1"])["next"].as_str().unwrap().to_string();
    assert!(next.contains("Nova") && !next.contains("Juno"), "{next}");
    draw(&fx, n, "p.svg", "#ffe0c0");
    ok(&fx, &["add", "1", "proud=p.svg"]);
    confirmed("node_end", json!({"id": id, "reason": "moved away", "actor": "x"}));
    let had = has(&fx, "Nova").len();
    assert!(refused(&fx, &["register", "1", "--actor", "x"]).contains("is not here any more"));
    assert_eq!(has(&fx, "Nova").len(), had);
}

/// What a folder has no place for is left out, and said at the beginning.
#[test]
fn a_folder_without_some_of_the_kinds() {
    let without = |names: &'static [&'static str]| {
        folder_with(move |c| c.lines().filter(|l| !names.iter().any(|n| l.contains(&format!("{{ name = \"{n}\"")))).map(|l| format!("{l}\n")).collect())
    };
    let fx = without(&["reference", "expression", "photo"]);
    let v = ok(&fx, &["start", "--looks", "x"]);
    assert!(v["note"].as_str().unwrap().contains("whole body, expressions, scene"), "{v}");
    draw(&fx, 1, "a.svg", "#808080");
    ok(&fx, &["add", "1", "face=a.svg"]);
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "person");
    assert!(refused(&fx, &["add", "1", "smile=a.svg"]).contains("no place for"));
    person(&fx, 1, "Juno");
    assert_eq!(ok(&fx, &["set", "1", "--person", "person.json"])["step"], "confirm");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), ["portrait"]);
    let fx = without(&["portrait"]);
    assert!(refused(&fx, &["start", "--looks", "x"]).contains("no place for portraits"));
}

/// Only the pictures that `add` took in may be registered out of seogo's own folder.
#[test]
fn the_door_is_narrow() {
    let fx = folder();
    let n = start(&fx);
    draw(&fx, n, "a.svg", "#808080");
    ok(&fx, &["add", "1", "face=a.svg"]);
    std::fs::write(at(&fx, n, "pictures/other.svg"), svg("#808080")).unwrap();
    let register = |source: &str| {
        let a = json!({"id": "0001", "kind": "portrait", "source": source, "actor": "x"});
        running::call(&fx, "resource_register", &a, &[])
    };
    for source in ["1/a.svg", "1/state.json", "1/pictures/other.svg", "1/pictures/../a.svg", "next", "lock"] {
        let (code, v, _) = register(&format!(".seogo/local/newface/{source}"));
        assert!(code == 1 && (v.to_string().contains("protected") || v.to_string().contains("..")), "{source}: {v}");
    }
    assert_eq!(register(".seogo/local/newface/1/pictures/1-face.svg").0, 0);
}

/// What a later seogo wrote is kept, and what it wrote in another form is not touched.
#[test]
fn a_state_of_another_version() {
    let fx = folder();
    let n = start(&fx);
    let file = at(&fx, n, "state.json");
    let change = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        f(&mut v);
        std::fs::write(&file, v.to_string()).unwrap();
    };
    // another way to get pictures, and more about everything that is stored
    person(&fx, n, "Juno");
    ok(&fx, &["set", "1", "--person", "person.json"]);
    draw(&fx, n, "a.svg", "#808080");
    change(&|v| {
        v["from"] = json!("later");
        v["agent"] = json!({"name": "in the state"});
        v["person"]["later"] = json!("in the person");
        v["done"]["face-of-later"] = json!({"id": "x", "later": "in what is done"});
    });
    let v = ok(&fx, &["add", "1", "face=a.svg"]);
    let next = v["next"].as_str().unwrap();
    assert!(next.contains("(`later`) is not known") && next.contains("copy the file of the nearest one"), "{next}");
    let text = std::fs::read_to_string(&file).unwrap();
    for kept in ["\"from\": \"later\"", "in the state", "in the person", "in what is done"] {
        assert!(text.contains(kept), "{kept}: {text}");
    }
    // the number of another folder: nothing is written there
    change(&|v| v["number"] = json!(9));
    assert!(refused(&fx, &["set", "1", "--looks", "x"]).contains("it says that it is number 9"));
    assert!(!at(&fx, 9, "").exists());
    change(&|v| v["number"] = json!(1));
    change(&|v| v["v"] = json!(2));
    assert!(refused(&fx, &["skip", "1", "body"]).contains("newer seogo"));
    let (list, text) = (ok(&fx, &["show"]), topic(&fx, "en"));
    assert!(list["all"][0]["error"].as_str().unwrap().contains("newer seogo") && text.contains("newer seogo"), "{list} {text}");
    assert_eq!(start(&fx), 2);
}

/// The agent's own word for an expression in another language is a name as any other.
#[test]
fn names_of_other_languages() {
    let fx = folder();
    let n = ok(&fx, &["start", "--lang", "ko", "--looks", "x"])["number"].as_u64().unwrap() as u32;
    draw(&fx, n, "a.svg", "#808080");
    draw(&fx, n, "b.svg", "#807080");
    draw(&fx, n, "e.svg", "#908080");
    // "face", "whole body"
    ok(&fx, &["add", "1", "\u{C5BC}\u{AD74}=a.svg"]);
    ok(&fx, &["choose", "1", "1"]);
    ok(&fx, &["add", "1", "\u{C804}\u{C2E0}=b.svg", &format!("{SMILE}=e.svg")]);
    person(&fx, n, "Juno");
    let v = ok(&fx, &["set", "1", "--person", "person.json"]);
    assert!(v["step"] == "rest" && !v["next"].as_str().unwrap().contains(&format!("{SMILE}=")), "{v}");
    ok(&fx, &["skip", "1", "\u{D45C}\u{C815}"]);
    ok(&fx, &["add", "1", &format!("{SMILE}=e.svg")]);
    ok(&fx, &["skip", "1", "scene"]);
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), [&format!("expression {SMILE}"), "portrait", "reference", "reference"].map(String::from));
}
