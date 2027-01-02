//! What the state of `seogo newface` says and what is registered stay the same thing, what the user says about a
//! place wins, and nothing is made for a real person or beside the user's own face. Everybody is made up.
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/newcomer.rs"]
mod newcomer;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use newcomer::*;
use serde_json::{Value, json};

fn call(fx: &Fx, tool: &str, mut args: Value) -> Value {
    args["actor"] = json!("Bori");
    let (code, v, e) = running::call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool} {args}: {v} {e}");
    v
}

fn ben(fx: &Fx) -> String {
    let fields = json!({"name": "Ben", "emoji": "\u{1F35E}", "role": "baker", "slug": "ben"});
    call(fx, "node_create", json!({"type": "person", "fields": fields, "docs": {"PROFILE.md": "# Ben\n\nRed hair.\n"}}))["id"].as_str().unwrap().into()
}

fn jpeg(i: usize, w: usize, h: usize) -> Vec<u8> {
    drawn::jpeg(w + 16 * i, h, &[])
}

/// Register a file for somebody, outside of `newface`.
fn give(fx: &Fx, id: &str, kind: &str, file: &str, b: &[u8], more: Value) -> String {
    std::fs::create_dir_all(fx.root().join("inbox")).unwrap();
    std::fs::write(fx.root().join("inbox").join(file), b).unwrap();
    let mut a = json!({"id": id, "kind": kind, "source": format!("inbox/{file}"), "text": kind});
    more.as_object().unwrap().iter().for_each(|(k, v)| a[k] = v.clone());
    call(fx, "resource_register", a)["id"].as_str().unwrap().into()
}

fn begin(fx: &Fx, id: &str, more: &[&str]) -> Value {
    ok(fx, &[&["start", "--id", id, "--looks", "a baker with red hair"], more].concat())
}

fn next(v: &Value) -> &str {
    v["next"].as_str().unwrap()
}

fn state(fx: &Fx) -> Value {
    serde_json::from_str(&std::fs::read_to_string(at(fx, 1, "state.json")).unwrap()).unwrap()
}

fn done(fx: &Fx) -> Value {
    let (code, v, e) = register(fx, "1");
    assert!(code == 0 && v["step"] == "done", "{v} {e}");
    check(fx);
    v
}

/// image-1.png and so on, each another picture.
fn bring(fx: &Fx, from: usize, all: &[(usize, usize)]) {
    for (i, (w, h)) in all.iter().enumerate() {
        std::fs::write(at(fx, 1, &format!("image-{}.png", from + i)), jpeg(from + i, *w, *h)).unwrap();
    }
}

fn with_own() -> Fx {
    let fx = folder();
    ok(&fx, &["start", "--looks", "a baker", "--from", "own"]);
    bring(&fx, 1, &[(640, 640), (500, 900), (640, 640), (640, 640), (800, 600)]);
    fx
}

fn active(fx: &Fx, id: &str) -> bool {
    all(fx, "resource").iter().any(|f| get(f, "id") == id && get(f, "status") == "active")
}

fn archive(fx: &Fx, id: &str) {
    let v = call(fx, "resource_delete", json!({"id": id, "reason": "not this one"}));
    if let Some(code) = v["confirm"].as_str() {
        call(fx, "resource_delete", json!({"id": id, "reason": "not this one", "confirm": code}));
    }
    assert!(!active(fx, id));
}

/// Only what changes is named: it takes the place, and the one that had it goes aside, which the answer says.
#[test]
fn what_the_user_says_wins() {
    let set = ["add", "1", "--suggested", "--made", "drawn", "face=image-1.png", "none=image-2.png", "thinking=image-3.png", "surprise=image-4.png"];
    let fx = with_own();
    ok(&fx, &set);
    for two in [["3=surprise", "4=surprise"], ["3=surprise", "3=smile"]] {
        assert!(refused(&fx, &["place", "1", two[0], two[1]]).contains("3"), "{two:?}");
    }
    let v = ok(&fx, &["place", "1", "3=surprise", "2=face"]);
    assert_eq!(state(&fx)["chosen"], json!({"face": 2, "surprise": 3}), "{v}");
    assert!(v["step"] == "person" && v["aside"] == json!([1, 4]), "{v}");
    assert!(next(&v).contains("1, 4") && state(&fx)["pictures"][3]["what"] == "none", "{v}");
    // what was placed is named, also what another chat had put on the list
    assert_eq!(v["placed"], json!([{"number": 2, "what": "face"}, {"number": 3, "what": "surprise"}]), "{v}");
    // and after the yes as well
    let v = ok(&fx, &["place", "1", "4=surprise"]);
    assert!(v["aside"] == json!([3]) && state(&fx)["chosen"]["surprise"] == 4, "{v}");
    // two for one place, and nobody said which
    let fx = with_own();
    ok(&fx, &["add", "1", "--suggested", "--made", "drawn", "face=image-1.png", "smile=image-3.png"]);
    let v = ok(&fx, &["add", "1", "--suggested", "--made", "drawn", "smile=image-4.png"]);
    assert!(next(&v).contains("- 1, face") && next(&v).contains("- 3, smile"), "the list is whole: {v}");
    assert!(refused(&fx, &["place", "1"]).contains("2 and 3"));
    assert_eq!(ok(&fx, &["place", "1", "3=smile"])["aside"], json!([2]));
}

/// A face has a word about how it was made, whichever command makes it one, and nothing unsaid goes to an agent.
#[test]
fn a_face_without_a_word() {
    let fx = with_own();
    ok(&fx, &["add", "1", "--suggested", "body=image-1.png", "smile=image-3.png"]);
    assert!(refused(&fx, &["place", "1", "1=face"]).contains("--made"));
    assert_eq!(state(&fx)["list"], json!([1, 2]), "nothing changed");
    assert_eq!(ok(&fx, &["place", "1", "1=face", "--made", "photo"])["step"], "person");
    for to in [["--from", "svg"], ["--agent", "self"]] {
        assert!(refused(&fx, &["set", "1", to[0], to[1]]).contains("photo of a real person"), "{to:?}");
    }
    // a whole body of which nobody said it is no reference, and holds nothing up
    let fx = folder();
    ok(&fx, &["start", "--looks", "a baker", "--agent", "self"]);
    let v = ok(&fx, &["ask", "1", "face"]);
    let dir = std::path::PathBuf::from(v["request"].as_str().unwrap());
    (1..=3).for_each(|i| std::fs::write(dir.with_file_name(format!("face-{i}.jpg")), jpeg(i, 640, 640)).unwrap());
    ok(&fx, &["take", "1"]);
    ok(&fx, &["choose", "1", "1"]);
    bring(&fx, 7, &[(500, 900)]);
    ok(&fx, &["add", "1", "body=image-7.png"]);
    let v = ok(&fx, &["ask", "1", "scene"]);
    let text = std::fs::read_to_string(v["request"].as_str().unwrap()).unwrap();
    assert!(text.contains("1-face.webp") && !text.contains("4-body"), "{text}");
}

/// Of a real person nothing is drawn or made, and whoever asks for it hears that, and not that all is there.
#[test]
fn a_real_person() {
    let fx = folder();
    let id = ben(&fx);
    let p = give(&fx, &id, "portrait", "ben.jpg", &jpeg(0, 640, 640), json!({}));
    assert_eq!(begin(&fx, &id, &["--agent", "self"])["step"], "origin");
    call(&fx, "resource_update", json!({"id": p, "made": "photo"}));
    let v = ok(&fx, &["start", "--id", &id]);
    assert!(next(&v).contains("photo of a real person") && state(&fx)["from"] == "own", "{v}");
    for to in [["--from", "svg"], ["--agent", "self"]] {
        assert!(refused(&fx, &["start", "--id", &id, to[0], to[1]]).contains("photo of a real person"), "{to:?}");
        assert!(refused(&fx, &["set", "1", to[0], to[1]]).contains("photo of a real person"), "{to:?}");
    }
    assert_eq!(has(&fx, "Ben"), ["portrait"]);
}

/// The face is the user's own: beside it nothing is drawn or made, and who wants that is asked first.
#[test]
fn nothing_beside_the_own_face() {
    let fx = with_own();
    ok(&fx, &["add", "1", "face=image-1.png", "--made", "generated"]);
    draw(&fx, 1, "e1.svg", "#808080");
    assert!(refused(&fx, &["add", "1", "smile=e1.svg"]).contains("one kind"));
    for to in [["--from", "svg"], ["--agent", "self"]] {
        let v = ok(&fx, &["set", "1", to[0], to[1]]);
        assert_eq!(v["step"], "again", "{v}");
        for choice in ["1. ", "2. ", "3. ", "`seogo newface choose 1 1`", "--from own"] {
            assert!(next(&v).contains(choice), "{choice}: {v}");
        }
        assert!(refused(&fx, &["add", "1", "smile=e1.svg"]).contains("one kind"));
    }
    // as it is, and more of their own go along
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "person");
    let v = ok(&fx, &["add", "1", "smile=image-3.png", "--made", "generated"]);
    assert!(state(&fx)["from"] == "own" && v["added"][0]["counts"] == true && v["added"][0]["size"].is_string(), "{v}");
    // a whole new set
    ok(&fx, &["set", "1", "--from", "svg"]);
    draw(&fx, 1, "face.svg", "#a0b0c0");
    ok(&fx, &["add", "1", "face=face.svg"]);
    assert_eq!(ok(&fx, &["choose", "1", "3"])["step"], "body");
}

/// Juno with a whole drawn set, by `newface`.
fn juno() -> (Fx, String) {
    let fx = folder();
    ready(&fx, "Juno");
    let id = done(&fx)["id"].as_str().unwrap().to_string();
    (fx, id)
}

fn id_of(fx: &Fx, key: &str) -> String {
    state(fx)["done"][key]["id"].as_str().unwrap().into()
}

/// A new whole body and a new scene for the same face: the ones before go into the archive. What was given to them
/// for something else stays, whatever becomes of the set.
#[test]
fn one_for_each_place() {
    let (fx, id) = juno();
    let coat = give(&fx, &id, "reference", "coat.jpg", &jpeg(3, 640, 640), json!({"text": "her blue coat", "made": "generated"}));
    let tall = give(&fx, &id, "reference", "coat-2.jpg", &jpeg(4, 500, 900), json!({"text": "the coat from behind", "made": "generated"}));
    let other = give(&fx, &id, "photo", "cat.jpg", &jpeg(5, 640, 640), json!({"text": "her cat", "made": "generated"}));
    let (body, scene) = (id_of(&fx, "reference-body"), id_of(&fx, "scene"));
    begin(&fx, &id, &["--from", "own"]);
    bring(&fx, 1, &[(500, 900), (800, 600)]);
    ok(&fx, &["add", "1", "body=image-1.png", "scene=image-2.png", "--made", "drawn"]);
    done(&fx);
    assert!(!active(&fx, &body) && !active(&fx, &scene));
    assert!([&coat, &tall, &other].into_iter().all(|k| active(&fx, k)));
    // a whole new set, also where nobody kept the record
    std::fs::remove_dir_all(at(&fx, 1, "")).unwrap();
    std::fs::remove_file(fx.root().join(".seogo/local/newface/next")).unwrap();
    begin(&fx, &id, &["--from", "svg"]);
    draw(&fx, 1, "n.svg", "#204060");
    let v = ok(&fx, &["add", "1", "face=n.svg"]);
    ok(&fx, &["choose", "1", &v["added"][0]["number"].to_string()]);
    for f in ["body", "e1", "e2", "e3", "s"] {
        draw(&fx, 1, &format!("{f}.svg"), &format!("#2040{}0", f.len() + f.bytes().last().unwrap() as usize % 8));
    }
    ok(&fx, &["skip", "1", "scene"]);
    ok(&fx, &["add", "1", "body=body.svg", "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg"]);
    done(&fx);
    assert!([&coat, &tall, &other].into_iter().all(|k| active(&fx, k)), "{:?}", has(&fx, "Juno"));
}

/// Somebody took a picture out of use without `newface`: then it is missing, and can be made again.
#[test]
fn archived_elsewhere() {
    let (fx, id) = juno();
    let smile = id_of(&fx, "expression-smile");
    archive(&fx, &smile);
    for v in [ok(&fx, &["show", "1"]), begin(&fx, &id, &[])] {
        assert!(v["step"] == "rest" && next(&v).contains("smile") && !next(&v).contains("thinking="), "{v}");
    }
    // that very one again, by its number
    let k = state(&fx)["pictures"].as_array().unwrap().iter().find(|p| p["what"] == "smile").unwrap()["n"].to_string();
    assert_eq!(ok(&fx, &["choose", "1", &k])["step"], "left");
    done(&fx);
    assert!(active(&fx, &smile));
    // without a portrait it begins with a face
    archive(&fx, &id_of(&fx, "portrait"));
    let v = begin(&fx, &id, &[]);
    assert!(["candidates", "choose"].contains(&v["step"].as_str().unwrap()), "{v}");
}

/// The record of an older seogo does not know what was registered before, and the way back is not lost.
#[test]
fn a_record_from_before() {
    let (fx, id) = juno();
    let old = id_of(&fx, "portrait");
    let mut s = state(&fx);
    s.as_object_mut().unwrap().remove("was");
    std::fs::write(at(&fx, 1, "state.json"), s.to_string()).unwrap();
    let face = s["chosen"]["face"].to_string();
    draw(&fx, 1, "n.svg", "#204060");
    let v = ok(&fx, &["add", "1", "face=n.svg"]);
    ok(&fx, &["choose", "1", &v["added"][0]["number"].to_string()]);
    ok(&fx, &["skip", "1", "expressions", "body", "scene"]);
    let v = done(&fx);
    assert!(next(&v).contains(&format!("`seogo newface choose 1 {face}`")) && !next(&v).contains("newface remove"), "{v}");
    ok(&fx, &["choose", "1", &face]);
    done(&fx);
    assert!(active(&fx, &old));
    // whoever may only write pictures can go on with somebody who is here
    let file = fx.root().join("seogo.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let only = "[permissions]\ndefault_role = \"pictures\"\nroles = [{ name = \"pictures\", groups = [\"read\", \"resource\"] }]\n\n[server]\n";
    let all = regex::Regex::new(r"(?ms)^\[permissions\]\n.*?^\[server\]\n").unwrap();
    std::fs::write(&file, all.replace(&text, only).as_ref()).unwrap();
    let v = begin(&fx, &id, &["--from", "own"]);
    assert!(v["ok"] == true, "{v}");
    bring(&fx, 1, &[(640, 640)]);
    ok(&fx, &["add", "1", "sad=image-1.png", "--made", "drawn"]);
    let v = done(&fx);
    assert!(next(&v).contains("The pictures of Juno are there"), "{v}");
}

/// One file is one expression, and a file that was there before comes back.
#[test]
fn the_same_file() {
    let fx = with_own();
    let e = refused(&fx, &["add", "1", "face=image-1.png", "smile=image-3.png", "thinking=image-3.png", "--made", "drawn"]);
    assert!(e.contains("smile") && e.contains("thinking"), "{e}");
    assert_eq!(state(&fx)["pictures"], json!([]));
    ok(&fx, &["add", "1", "--suggested", "face=image-1.png", "smile=image-3.png", "--made", "drawn"]);
    assert!(refused(&fx, &["add", "1", "--suggested", "sad=image-3.png", "--made", "drawn"]).contains("smile"));

    let (fx, id) = juno();
    begin(&fx, &id, &["--from", "own"]);
    bring(&fx, 1, &[(640, 640), (640, 640)]);
    for i in [1, 2] {
        ok(&fx, &["add", "1", &format!("sad=image-{i}.png"), "--made", "drawn"]);
        done(&fx);
    }
    // (the record is gone, and the user gives the first one again)
    let file = std::fs::read(at(&fx, 1, "image-1.png")).unwrap();
    std::fs::remove_dir_all(at(&fx, 1, "")).unwrap();
    std::fs::remove_file(fx.root().join(".seogo/local/newface/next")).unwrap();
    begin(&fx, &id, &["--from", "own"]);
    std::fs::write(at(&fx, 1, "image-1.png"), file).unwrap();
    ok(&fx, &["add", "1", "sad=image-1.png", "--made", "drawn"]);
    done(&fx);
    let sad: Vec<Value> = all(&fx, "resource").into_iter().filter(|f| get(f, "expression") == "sad").collect();
    assert!(sad.len() == 2 && sad.iter().filter(|f| get(f, "status") == "active").count() == 1, "{sad:?}");
}

/// The file of a picture from before was deleted for good: going back to it registers the copy that is still here.
#[test]
fn back_to_one_that_was_deleted() {
    let (fx, id) = juno();
    begin(&fx, &id, &["--from", "own"]);
    bring(&fx, 1, &[(640, 640)]);
    let (first, old) = (state(&fx)["done"]["expression-smile"]["n"].to_string(), id_of(&fx, "expression-smile"));
    ok(&fx, &["add", "1", "smile=image-1.png", "--made", "drawn"]);
    done(&fx);
    let file = fx.root().join("resources.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    for l in text.lines() {
        let v: Value = serde_json::from_str(l).unwrap();
        if v["id"] == json!(old) && v["op"] == "register" {
            let path = fx.root().join(v["path"].as_str().unwrap());
            std::fs::remove_file(&path).unwrap();
            std::fs::remove_file(path.with_extension("svg")).unwrap();
        }
    }
    text += &format!("{}\n", json!({"date": "2099-01-02", "recorded": "2099-01-02T00:00:00.000Z", "op": "purge", "id": old, "reason": "x"}));
    std::fs::write(&file, text).unwrap();
    assert_eq!(ok(&fx, &["choose", "1", &first])["step"], "left");
    done(&fx);
    let new = id_of(&fx, "expression-smile");
    assert!(new != old && active(&fx, &new), "{old} {new} {}", std::fs::read_to_string(&file).unwrap());
}

/// Three expressions are a set, also when one was here before; and a place that is too small says so in words of the user.
#[test]
fn what_is_missing_and_what_is_small() {
    let fx = folder();
    let id = ben(&fx);
    give(&fx, &id, "portrait", "ben.jpg", &jpeg(0, 640, 640), json!({"made": "drawn"}));
    give(&fx, &id, "expression", "sad.jpg", &jpeg(9, 640, 640), json!({"made": "drawn", "fields": {"expression": "sad"}}));
    begin(&fx, &id, &["--from", "own", "--lang", "ko"]);
    bring(&fx, 1, &[(640, 640), (640, 640), (240, 320)]);
    let v = ok(&fx, &["add", "1", "--suggested", "angry=image-1.png", "proud=image-2.png", "body=image-3.png", "--made", "drawn"]);
    let small = v["added"][2]["too_small"].as_str().unwrap();
    assert!(!small.contains("at least") && small.contains("480"), "{small}");
    let line = next(&v).lines().find(|l| l.starts_with("- 5, ")).unwrap();
    assert_eq!(line.matches("288x320").count(), 1, "{line}");
    let v = ok(&fx, &["place", "1"]);
    assert!(v["step"] == "left" && !next(&v).contains("thinking") && !next(&v).contains("\u{C5C6}\u{B294} \u{AC83}"), "{v}");
}

/// A folder where no tool makes people still takes pictures of those who are there.
#[test]
fn where_nobody_can_be_added() {
    let fx = folder();
    ben(&fx);
    let file = fx.root().join("seogo.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let at_write = text.find("[types.sources.write]").unwrap();
    let end = at_write + text[at_write..].find("[[types.sources]]").unwrap();
    std::fs::write(&file, format!("{}{}", &text[..at_write], &text[end..])).unwrap();
    let t = topic(&fx, "en");
    assert!(t.contains("no tool can make a person") && t.contains("seogo newface start --id <id>"), "{t}");
}
