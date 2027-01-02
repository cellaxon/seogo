//! Pictures for somebody who is in the folder already, and pictures of the user's own, put in all at once.
//! Every command is a process of its own here, as it is for an agent. Everybody is made up.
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

/// Somebody with a card, made by the tools.
fn ben(fx: &Fx) -> String {
    let v = call(
        fx,
        "node_create",
        json!({"type": "person", "fields": {"name": "Ben", "emoji": "\u{1F35E}", "role": "baker", "slug": "ben"}, "docs": {"PROFILE.md": "# Ben\n\nWarm, red hair.\n"}}),
    );
    v["id"].as_str().unwrap().into()
}

/// A picture that differs by its number.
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

fn drawn_portrait(fx: &Fx, id: &str) -> String {
    give(fx, id, "portrait", "ben.svg", svg("#c0c0e0").as_bytes(), json!({"face": [250, 90, 500]}))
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

/// Everybody who is active, by kind and path: to compare what somebody had with what they have.
fn files(fx: &Fx, id: &str) -> Vec<String> {
    let mut all: Vec<String> = all(fx, "resource").iter().filter(|f| get(f, "owner") == id && get(f, "status") == "active").map(|f| get(f, "path")).collect();
    all.sort();
    all
}

/// What is missing for a drawn set, drawn.
fn rest(fx: &Fx, tint: &str) {
    for (i, f) in ["body", "e1", "e2", "e3", "s"].iter().enumerate() {
        draw(fx, 1, &format!("{f}.svg"), &format!("#{tint}{}0", i + 1));
    }
    ok(fx, &["add", "1", "body=body.svg", "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg", "scene=s.svg"]);
}

/// A portrait that was drawn here: the rest is drawn after it, nothing is asked about the person, and a
/// second time there is nothing to do.
#[test]
fn only_what_is_missing() {
    let fx = folder();
    let id = ben(&fx);
    let portrait = drawn_portrait(&fx, &id);
    let people = ok(&fx, &["show"])["people"].clone();
    let is = people.as_array().unwrap().iter().find(|p| p["id"] == json!(id)).unwrap();
    assert!(is["portrait"] == "drawn here" && is["whole_body"] == false && is["expressions"] == json!([]), "{people}");
    assert!(topic(&fx, "en").contains("seogo newface start --id <id>"));
    let v = begin(&fx, &id, &[]);
    assert!(v["step"] == "rest" && v["has"][0]["counts"] == true, "{v}");
    for w in ["body.svg", "smile, thinking, surprise", "scene.svg", "pictures/1-face.svg"] {
        assert!(next(&v).contains(w), "{w}: {v}");
    }
    assert!(refused(&fx, &["set", "1", "--person", "person.json"]).contains("in the workspace already"));
    rest(&fx, "a0b0");
    let v = ok(&fx, &["show", "1"]);
    assert!(v["step"] == "left" && next(&v).contains("have not seen yet") && !next(&v).contains("1-face.webp"), "{v}");
    let v = done(&fx);
    assert!(next(&v).contains("The pictures of Ben are there") && !next(&v).contains("no room yet"), "{v}");
    assert_eq!(has(&fx, "Ben"), EVERYTHING);
    assert!(all(&fx, "resource").iter().any(|f| get(f, "id") == portrait && get(f, "status") == "active"), "the portrait is the one from before");
    // somebody with everything, also where nobody kept the record of it
    let v = begin(&fx, &id, &[]);
    assert!(v["step"] == "done" && v["number"] == 1, "one person has one record: {v}");
    std::fs::remove_dir_all(at(&fx, 1, "")).unwrap();
    let v = begin(&fx, &id, &[]);
    assert!(v["step"] == "done" && v["number"] == 2 && v["has"].as_array().unwrap().len() == 6, "{v}");
    let (code, v, _) = register(&fx, "2");
    assert!(code == 0 && v["registered"] == json!([]), "{v}");
}

/// Without a portrait it is the way of somebody new, without the name.
#[test]
fn with_nothing() {
    let fx = folder();
    let id = ben(&fx);
    let v = begin(&fx, &id, &[]);
    assert!(v["step"] == "candidates" && next(&v).contains("a.svg"), "{v}");
    draw(&fx, 1, "a.svg", "#808080");
    draw(&fx, 1, "b.svg", "#909080");
    ok(&fx, &["add", "1", "face=a.svg", "face=b.svg"]);
    assert_eq!(ok(&fx, &["choose", "1", "2"])["step"], "rest");
    rest(&fx, "b0b0");
    done(&fx);
    assert_eq!(has(&fx, "Ben"), EVERYTHING);
}

/// Nobody wrote down how the portrait was made: that is asked once. Of a photo nothing is made; of any other
/// picture a whole set can be made, and nothing beside it.
#[test]
fn a_portrait_that_was_not_drawn_here() {
    std::thread::scope(|t| {
        for made in ["photo", "generated"] {
            t.spawn(move || {
                let fx = folder();
                let id = ben(&fx);
                let p = give(&fx, &id, "portrait", "ben.jpg", &jpeg(0, 640, 640), json!({}));
                let v = begin(&fx, &id, &[]);
                assert!(v["step"] == "origin" && next(&v).contains(&format!("`id=\"{p}\"`")) && next(&v).contains(&format!("start --id {id}")), "{v}");
                assert!(topic(&fx, "en").contains("How was the portrait of Ben made?"));
                call(&fx, "resource_update", json!({"id": p, "made": made}));
                let v = ok(&fx, &["start", "--id", &id]);
                draw(&fx, 1, "smile.svg", "#808080");
                if made == "photo" {
                    assert!(next(&v).contains("photo of a real person") && next(&v).contains("--suggested"), "{v}");
                    for way in [&["add", "1", "smile=smile.svg"][..], &["add", "1", "face=smile.svg"]] {
                        assert!(refused(&fx, way).contains("photo of a real person"));
                    }
                    assert!(refused(&fx, &["set", "1", "--agent", "self"]).contains("photo of a real person"));
                } else {
                    assert!(v["step"] == "done" && next(&v).contains("Missing: whole body, smile, thinking, surprise, scene"), "{v}");
                    assert!(refused(&fx, &["add", "1", "smile=smile.svg"]).contains("one set is of one kind"));
                    let v = ok(&fx, &["set", "1", "--agent", "self"]);
                    assert!(v["step"] == "again" && next(&v).contains("2. It stays as it is") && next(&v).contains("ask 1 face --like 1"), "{v}");
                    // as it is
                    let v = ok(&fx, &["choose", "1", "1"]);
                    assert!(v["step"] == "done" && state(&fx)["from"] == "own", "{v}");
                }
                assert_eq!(has(&fx, "Ben"), ["portrait"]);
            });
        }
    });
}

/// Who left gets no pictures; who got another name is called by that one.
#[test]
fn ended_and_renamed() {
    let fx = folder_with(|c| c.replacen("\nconfirm = [", "\napproval = \"code\"\nconfirm = [", 1));
    let id = ben(&fx);
    drawn_portrait(&fx, &id);
    begin(&fx, &id, &[]);
    let confirmed = |tool: &str, args: Value| {
        let code = call(&fx, tool, args.clone())["confirm"].clone();
        let mut args = args;
        args["confirm"] = code;
        call(&fx, tool, args);
    };
    confirmed("node_rename", json!({"changes": [{"id": id, "name": "Nova", "slug": "nova"}]}));
    rest(&fx, "a0b0");
    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && next(&v).contains("Nova") && !next(&v).contains("Ben"), "{v} {e}");
    assert_eq!(has(&fx, "Nova"), EVERYTHING);
    let other = ben(&fx);
    confirmed("node_end", json!({"id": other, "reason": "moved away"}));
    assert!(refused(&fx, &["start", "--id", &other, "--looks", "x"]).contains("left, so they get no pictures"));
    assert!(!ok(&fx, &["show"])["people"].to_string().contains(&format!("\"{other}\"")));
    assert!(refused(&fx, &["start", "--id", "0099", "--looks", "x"]).contains("0099"));
}

/// A folder where somebody has a whole drawn set from outside, and a new one is ready up to the last yes.
fn two_sets() -> (Fx, String, Vec<String>) {
    let fx = folder();
    let id = ben(&fx);
    drawn_portrait(&fx, &id);
    begin(&fx, &id, &[]);
    rest(&fx, "a0b0");
    done(&fx);
    let old = files(&fx, &id);
    assert_eq!(old.len(), EVERYTHING.len());
    // (as on another computer: what the folder has is all that is known)
    std::fs::remove_dir_all(at(&fx, 1, "")).unwrap();
    std::fs::remove_file(fx.root().join(".seogo/local/newface/next")).unwrap();
    let v = begin(&fx, &id, &["--agent", "self"]);
    assert!(v["step"] == "again" && next(&v).contains("face --like 1") && next(&v).contains("Ask first, unless"), "{v}");
    let request = |v: &Value, from: usize| {
        let dir = std::path::PathBuf::from(v["request"].as_str().unwrap());
        let text = std::fs::read_to_string(&dir).unwrap();
        for (i, c) in regex::Regex::new(r"(?m)^- `([a-z0-9-]+)`:").unwrap().captures_iter(&text).enumerate() {
            std::fs::write(dir.with_file_name(format!("{}.jpg", &c[1])), jpeg(from + i, 640, 640)).unwrap();
        }
        text
    };
    // the drawing is the reference, as a webp
    assert!(request(&ok(&fx, &["ask", "1", "face", "--like", "1"]), 1).contains("pictures/1-face.webp`"));
    let v = ok(&fx, &["take", "1"]);
    let k = v["added"][0]["number"].to_string();
    assert!(files(&fx, &id) == old && ok(&fx, &["choose", "1", &k])["step"] == "rest");
    request(&ok(&fx, &["ask", "1"]), 2);
    let v = ok(&fx, &["take", "1"]);
    assert!(v["step"] == "left" && next(&v).contains("the face from before") && !next(&v).contains("at the moment"), "{v}");
    assert!(files(&fx, &id) == old, "until the yes they have the old one");
    (fx, id, old)
}

/// A whole set takes the place of another one, and the one before comes back.
#[test]
fn another_set_and_back() {
    let (fx, id, old) = two_sets();
    let v = done(&fx);
    assert!(next(&v).contains("`seogo newface choose 1 1`") && !next(&v).contains("may go"), "{v}");
    assert_eq!(has(&fx, "Ben"), EVERYTHING);
    let new = files(&fx, &id);
    assert!(new.iter().all(|f| !old.contains(f)), "{new:?}");
    let v = ok(&fx, &["choose", "1", "1"]);
    assert!(v["step"] == "left", "{v}");
    done(&fx);
    assert_eq!(files(&fx, &id), old, "the very same files");
    // and the new one once more
    ok(&fx, &["choose", "1", &state(&fx)["pictures"][6]["n"].to_string()]);
    done(&fx);
    assert_eq!(files(&fx, &id), new);
}

/// What was left out of the new set comes back with the old one.
#[test]
fn back_to_more_than_the_new_one_has() {
    let (fx, id, old) = two_sets();
    ok(&fx, &["skip", "1", "scene", "smile"]);
    done(&fx);
    assert_eq!(files(&fx, &id).len(), old.len() - 2);
    ok(&fx, &["choose", "1", "1"]);
    done(&fx);
    assert_eq!(files(&fx, &id), old);
}

/// Broken off in the middle: that is said, and the same command goes on, whoever gives it.
#[test]
fn another_set_broken_off() {
    std::thread::scope(|t| {
        for (point, mixed) in [("txn_staged", false), ("txn_committed", true), ("newface_picture#2", true), ("txn_committed#5", true)] {
            t.spawn(move || {
                let (fx, id, old) = two_sets();
                let mut c = running::command(&fx);
                c.args(["newface", "register", "1"]).args(ACTOR).env("SEOGO_TEST_DIE", format!("{point}@0"));
                assert!(!c.output().unwrap().status.success(), "{point} is not reached");
                let text = topic(&fx, "en");
                assert!(text.contains("goes on where it stopped"), "{point}: {text}");
                assert!(!mixed || text.contains("pictures of the new set and of the old one at the moment"), "{point}: {text}");
                // (somebody begins with them again instead)
                assert_eq!(ok(&fx, &["start", "--id", &id])["step"], "left", "{point}");
                let (code, v, e) = run(&fx, &["register", "1", "--actor", "Seorangi"]);
                assert!(code == 0 && v["step"] == "done", "{point}: {v} {e}");
                assert!(has(&fx, "Ben") == EVERYTHING && files(&fx, &id).iter().all(|f| !old.contains(f)), "{point}");
                check(&fx);
            });
        }
    });
}

/// The same with a server that answers first and writes later, and ends in between.
#[test]
fn another_set_through_a_server_that_ends() {
    std::thread::scope(|t| {
        for point in ["accepted", "txn_committed"] {
            t.spawn(move || {
                let (fx, id, old) = two_sets();
                let start = |c: &mut std::process::Command| c.env("SEOGO_ACCEPT_MODE", "async").env("SEOGO_TEST_DIE", format!("{point}#3@0")).spawn().unwrap();
                let (mut server, _) = running::serve_as(&fx, "state", start);
                let first = register(&fx, "1");
                assert!(first.0 != 0, "{point} is not reached: {first:?}");
                assert!(!server.0.wait().unwrap().success(), "{point}");
                let (code, v, e) = run(&fx, &["register", "1", "--actor", "Seorangi"]);
                assert!(code == 0 && v["step"] == "done", "{point}: {v} {e}");
                assert!(has(&fx, "Ben") == EVERYTHING && files(&fx, &id).iter().all(|f| !old.contains(f)), "{point}");
                check(&fx);
            });
        }
    });
}

// ------------------------------------------------------------------ pictures of the user's own

/// Put these files where the agent copies them to: names that say nothing.
fn bring(fx: &Fx, all: &[(usize, usize, usize)]) {
    for (i, (k, w, h)) in all.iter().enumerate() {
        std::fs::write(at(fx, 1, &format!("image-{}.png", i + 1)), jpeg(*k, *w, *h)).unwrap();
    }
}

/// A whole set for somebody new, sorted by the agent: nothing counts before the yes, and after it nothing
/// of it is asked again.
#[test]
fn a_whole_set_at_once() {
    let fx = folder();
    let v = ok(&fx, &["start", "--looks", "a baker", "--from", "own"]);
    assert!(next(&v).contains("--suggested") && next(&v).contains("as an extra photo"), "{v}");
    bring(&fx, &[(0, 640, 640), (1, 500, 900), (2, 640, 640), (3, 640, 640), (4, 640, 640), (5, 800, 600), (6, 800, 600)]);
    let set = ["add", "1", "face=image-1.png", "body=image-2.png", "smile=image-3.png", "thinking=image-4.png", "surprise=image-5.png", "scene=image-6.png"];
    let more = ["photo=image-7.png", "--suggested", "--made", "generated", "--face", "250,90,500"];
    let v = ok(&fx, &[&set[..], &more].concat());
    assert!(v["step"] == "places" && v["added"][0]["size"] == "640x640" && v["added"][0]["face_pixels"] == 320, "{v}");
    assert!(v["added"].as_array().unwrap().iter().all(|p| p["counts"].is_null() && p["too_small"].is_null()), "{v}");
    assert!(next(&v).contains("- 3, smile (672x640): `") && next(&v).contains("**weak**"), "{v}");
    // the chat ends here; in the next one the list is there again
    assert!(topic(&fx, "en").contains("- 3, smile (672x640): `"));
    assert!(register(&fx, "1").2.contains("not said yes to the places"));
    let v = ok(&fx, &["place", "1"]);
    assert!(v["step"] == "person" && state(&fx)["chosen"]["face"] == 1, "{v}");
    person(&fx, 1, "Juno");
    let v = ok(&fx, &["set", "1", "--person", "person.json"]);
    assert!(v["step"] == "confirm" && !next(&v).contains("Not there:"), "{v}");
    done(&fx);
    let mut all = EVERYTHING.to_vec();
    all.insert(3, "photo");
    assert_eq!(has(&fx, "Juno"), all);
    assert!(fx.read("resources.jsonl").contains("generated"));
}

/// The user changes the list in one go: another place, left out, two for one face.
#[test]
fn the_list_is_changed() {
    let fx = folder();
    ok(&fx, &["start", "--looks", "a baker", "--from", "own"]);
    bring(&fx, &[(0, 640, 640), (1, 640, 640), (2, 640, 640), (3, 640, 640)]);
    let args = ["add", "1", "--suggested", "face=image-1.png", "none=image-2.png", "smile=image-3.png", "thinking=image-4.png", "--made"];
    let v = ok(&fx, &[&args[..], &["drawn", "--made", "generated", "--made", "drawn", "--made", "drawn"]].concat());
    assert!(next(&v).contains("- 2, aside") && state(&fx)["pictures"][1]["made"] == "generated", "{v}");
    assert!(refused(&fx, &["place", "1", "9=smile"]).contains("no picture 9") && refused(&fx, &["choose", "1", "1"]).contains("no yes yet"));
    let v = ok(&fx, &["place", "1", "2=face", "1=none", "3=surprise", "4=none", "--made", "generated"]);
    assert!(state(&fx)["pictures"].as_array().unwrap().iter().all(|p| p["made"] == "generated"), "one answer for all");
    assert!(v["step"] == "person" && state(&fx)["chosen"] == json!({"face": 2, "surprise": 3}), "{v} {}", state(&fx));
    person(&fx, 1, "Juno");
    // said once, and nothing is offered to be made beside the user's own
    let v = ok(&fx, &["set", "1", "--person", "person.json"]);
    assert!(v["step"] == "confirm" && next(&v).contains("Not there: whole body, smile, thinking."), "{v}");
    done(&fx);
    assert_eq!(has(&fx, "Juno"), ["expression surprise", "portrait", "reference"]);
    // one that is registered stays what it is, and one that was left out is still here
    assert!(refused(&fx, &["place", "1", "3=smile"]).contains("registered as surprise"));
    assert_eq!(ok(&fx, &["place", "1", "4=smile"])["step"], "left");
    done(&fx);
    assert_eq!(has(&fx, "Juno").len(), 4);
}

/// Somebody who is here: the user said what each is for, a place that is taken, and small avatars.
#[test]
fn own_pictures_for_somebody_who_is_here() {
    let fx = folder();
    let id = ben(&fx);
    give(&fx, &id, "portrait", "ben.jpg", &jpeg(0, 640, 640), json!({"made": "drawn"}));
    let smile = give(&fx, &id, "expression", "smile.jpg", &jpeg(9, 640, 640), json!({"made": "drawn", "fields": {"expression": "smile"}}));
    let v = begin(&fx, &id, &["--from", "own"]);
    assert!(v["has"].as_array().unwrap().len() == 2 && next(&v).contains("--suggested"), "{v}");
    // with their places: no list and no grade
    bring(&fx, &[(1, 160, 160), (2, 160, 160), (3, 300, 300), (4, 640, 640)]);
    let v = ok(&fx, &["add", "1", "sad=image-1.png", "--made", "drawn"]);
    assert_eq!(v["step"], "left");
    // sorted: one that replaces another, and one that is small
    let v = ok(&fx, &["add", "1", "--suggested", "smile=image-2.png", "face=image-3.png", "--made", "drawn"]);
    let added = &v["added"];
    assert!(added[0]["replaces"] == 2 && added[0]["too_small"].is_null() && added[0]["size"] == "192x160", "an avatar is as it is: {v}");
    assert!(added[1]["replaces"] == 1 && added[1]["too_small"].as_str().unwrap().contains("at least 512"), "{v}");
    assert!(next(&v).contains("replaces 2") && next(&v).contains("There is a new face"), "{v}");
    // the smile as well, and not that face
    let v = ok(&fx, &["place", "1", "5=none"]);
    assert!(v["step"] == "left" && next(&v).contains("Not there: whole body"), "{v}");
    done(&fx);
    assert_eq!(has(&fx, "Ben"), ["expression sad", "expression smile", "portrait", "reference"]);
    let old = all(&fx, "resource").into_iter().find(|f| get(f, "id") == smile).unwrap();
    assert!(get(&old, "status") != "active" && fx.root().join(get(&old, "path")).is_file(), "the one before is kept: {old}");
    // another face, by their word: with it what goes along, and one expression that stays
    let v = ok(&fx, &["add", "1", "face=image-4.png", "--made", "drawn"]);
    assert!(v["step"] == "left" && next(&v).contains("the face from before"), "{v}");
    assert_eq!(ok(&fx, &["place", "1", "4=smile"])["step"], "left");
    done(&fx);
    assert_eq!(has(&fx, "Ben"), ["expression smile", "portrait", "reference"]);
}

/// The record of the first set was deleted, so the numbers begin again: the files of both sets have room.
#[test]
fn another_set_after_the_record_is_gone() {
    let (fx, id, before) = two_sets();
    done(&fx);
    std::fs::remove_dir_all(fx.root().join(".seogo/local/newface")).unwrap();
    begin(&fx, &id, &["--from", "svg"]);
    let k = state(&fx)["next"].as_u64().unwrap();
    draw(&fx, 1, "again.svg", "#204060");
    ok(&fx, &["add", "1", "face=again.svg"]);
    ok(&fx, &["choose", "1", &k.to_string()]);
    rest(&fx, "2040");
    done(&fx);
    assert_eq!(has(&fx, "Ben").len(), before.len());
}

/// All of them or none, whatever is among them.
#[test]
fn a_file_that_cannot_be_read() {
    let fx = folder();
    ok(&fx, &["start", "--looks", "a baker", "--from", "own"]);
    bring(&fx, &[(0, 640, 640)]);
    let whole = jpeg(1, 640, 640);
    std::fs::write(at(&fx, 1, "half.jpg"), &whole[..whole.len() / 2]).unwrap();
    std::fs::write(at(&fx, 1, "notes.png"), "no picture").unwrap();
    draw(&fx, 1, "a.svg", "#808080");
    for (file, why) in [("half.jpg", "cut off or damaged"), ("notes.png", "no picture"), ("a.svg", "pictures of the user's own")] {
        let e = refused(&fx, &["add", "1", "--suggested", "face=image-1.png", &format!("smile={file}"), "--made", "drawn"]);
        assert!(e.contains(why) && e.contains(file), "{file}: {e}");
    }
    let s = state(&fx);
    assert!(s["pictures"] == json!([]) && s["list"].is_null(), "{s}");
}

/// The texts of these steps in every language, with nothing left open in them and not too long.
#[test]
fn every_step_has_its_text() {
    for l in seogo::guide::languages() {
        let fx = folder();
        let id = ben(&fx);
        let p = give(&fx, &id, "portrait", "ben.jpg", &jpeg(0, 640, 640), json!({}));
        let good = |step: &str, text: &str| {
            assert!(!text.contains("<!--") && !regex::Regex::new(r"\{[a-z]+\}").unwrap().is_match(text), "{l} {step}: {text}");
            assert!(text.len() < if l == "en" { 7_000 } else { 9_500 }, "{l} {step}: {} bytes", text.len());
        };
        let v = begin(&fx, &id, &["--lang", l]);
        good("origin", next(&v));
        good("topic", &topic(&fx, l));
        call(&fx, "resource_update", json!({"id": p, "made": "drawn"}));
        good("other", next(&ok(&fx, &["start", "--id", &id])));
        good("again", next(&ok(&fx, &["set", "1", "--from", "svg"])));
        good("own", next(&ok(&fx, &["set", "1", "--from", "own"])));
        bring(&fx, &[(1, 160, 160), (2, 640, 640)]);
        good("places", next(&ok(&fx, &["add", "1", "--suggested", "smile=image-1.png", "face=image-2.png", "--made", "drawn"])));
        good("places", &topic(&fx, l));
        good("left", next(&ok(&fx, &["place", "1"])));
        good("done", next(&done(&fx)));
    }
}
