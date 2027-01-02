//! Pictures of somebody new that a program makes: a stand-in reads the request as such an agent would
//! and puts down prepared files, or fails in one of the ways that they do. Nothing is started, and
//! nothing goes over the network.
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/newcomer.rs"]
mod newcomer;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use newcomer::{EVERYTHING, at, check, draw, folder, has, ok, person, refused, register, run, svg};
use seogo::{connect, guide};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The first agent of the first adapter that has some, and its name.
fn maker() -> (String, String) {
    let all = connect::adapters();
    let m = &all.iter().find_map(|a| a.pictures()).unwrap()[0];
    (m.id.clone(), m.title.clone())
}

/// Another one that it can start.
fn other() -> (String, String) {
    let all = connect::adapters();
    let m = &all.iter().find_map(|a| a.pictures()).unwrap()[1];
    (m.id.clone(), m.title.clone())
}

/// A folder whose bot is connected, as `seogo setup` writes it down.
fn connected() -> Fx {
    let fx = folder();
    // (the processes have another config folder than this one)
    let ours = connect::record_path(fx.root());
    let file = fx.dir.path().join("config").join("workspaces").join(ours.file_name().unwrap());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let client = &connect::adapters()[0].client;
    std::fs::write(file, format!("schema_version = 1\n[[connections]]\nclient = \"{client}\"\ntarget = \"helper\"\nlang = \"en\"\n")).unwrap();
    fx
}

/// The topic as the command gives it: that one knows the connection.
fn topic(fx: &Fx, l: &str) -> String {
    let (code, v, e) = running::run(fx, &["guide", "newface", "--lang", l], "");
    assert_eq!(code, 0, "{e}");
    v.as_str().unwrap().into()
}

fn begin(fx: &Fx, more: &[&str]) {
    let id = maker().0;
    let v = ok(fx, &[&["start", "--looks", "a baker with red hair, 40", "--agent", &id], more].concat());
    assert!(v["step"] == "candidates" && v["next"].as_str().unwrap().contains(&maker().1), "{v}");
}

fn next(v: &Value) -> &str {
    v["next"].as_str().unwrap()
}

/// What the request asks for: the folder, and the names of the files.
fn read(v: &Value) -> (PathBuf, Vec<String>, String) {
    let file = PathBuf::from(v["request"].as_str().unwrap());
    let text = std::fs::read_to_string(&file).unwrap();
    let dir = regex::Regex::new(r"unchanged into `([^`]+)/`").unwrap().captures(&text).unwrap()[1].to_string();
    assert_eq!(Path::new(&dir).canonicalize().unwrap(), file.parent().unwrap().canonicalize().unwrap());
    let names = regex::Regex::new(r"(?m)^- `([a-z0-9-]+)`:").unwrap().captures_iter(&text).map(|c| c[1].to_string()).collect();
    (dir.into(), names, text)
}

/// A picture that differs by its number, with what a camera or a service leaves in it.
fn jpeg(i: usize) -> Vec<u8> {
    drawn::jpeg(320 + 16 * i, 320, &[drawn::app1(1, true), (0xEB, b"JP\0\0c2pa.signed by its maker".to_vec())])
}

/// The stand-in puts down those of the files that `which` lets through.
fn deliver(v: &Value, which: impl Fn(&str) -> bool) -> usize {
    let (dir, names, _) = read(v);
    let mut n = 0;
    for (i, name) in names.iter().enumerate().filter(|(_, n)| which(n)) {
        // (no two requests bring the same picture)
        let request: usize = dir.file_name().unwrap().to_str().unwrap().parse().unwrap();
        std::fs::write(dir.join(format!("{name}.jpg")), jpeg(8 * request + i)).unwrap();
        n += 1;
    }
    n
}

fn ask(fx: &Fx, args: &[&str]) -> Value {
    ok(fx, &[&["ask", "1"], args].concat())
}

fn take(fx: &Fx, args: &[&str]) -> Value {
    ok(fx, &[&["take", "1"], args].concat())
}

fn state(fx: &Fx) -> Value {
    serde_json::from_slice(&std::fs::read(at(fx, 1, "state.json")).unwrap()).unwrap()
}

fn memory(fx: &Fx) -> Value {
    let f = std::fs::read(fx.root().join(".seogo/local/picture-agent.json"));
    f.map_or(Value::Null, |b| serde_json::from_slice(&b).unwrap())
}

fn named(fx: &Fx, name: &str) {
    person(fx, 1, name);
    ok(fx, &["set", "1", "--person", "person.json"]);
}

/// Three candidates came, the second is chosen, and the others are asked for.
fn chosen(fx: &Fx, more: &[&str]) -> Value {
    begin(fx, more);
    assert_eq!(deliver(&ask(fx, &[]), |_| true), 3);
    assert_eq!(take(fx, &[])["step"], "choose");
    let v = ok(fx, &["choose", "1", "2"]);
    assert!(v["step"] == "body" && next(&v).contains("`seogo newface ask 1`"), "{v}");
    ask(fx, &[])
}

#[test]
fn from_the_looks_to_the_registered_person() {
    let fx = connected();
    let (id, title) = maker();
    let text = topic(&fx, "en");
    assert!(
        text.contains(&format!("{title} (`{id}`)")) && text.contains(" agent installed --environment local --json`") && text.contains("--style realistic"),
        "{text}"
    );
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    let (_, names, text) = read(&v);
    assert_eq!(names, ["face-1", "face-2", "face-3"]);
    assert!(text.contains("\"a baker with red hair, 40\"") && text.contains("illustration") && !text.contains("like a photo") && !text.contains('{'), "{text}");
    let hand = next(&v);
    assert!(hand.contains(&format!("worker-start --environment local --agent {id} ")) && hand.contains(v["request"].as_str().unwrap()), "{hand}");
    assert!(hand.contains(" check --environment local --wait --types ") && hand.contains("`seogo newface take 1`"), "{hand}");
    // whoever comes now finds that it was asked for
    assert!(topic(&fx, "en").contains("## Pictures are being made"));
    // two are there: nothing is taken in yet, and nothing is given up
    deliver(&v, |n| n != "face-3");
    let w = take(&fx, &[]);
    assert!(w["waiting"] == json!(["face-3"]) && w["added"].is_null() && memory(&fx).is_null(), "{w}");
    deliver(&v, |_| true);
    let v = take(&fx, &[]);
    assert!(v["step"] == "choose" && v["added"].as_array().unwrap().len() == 3 && next(&v).contains("Look first"), "{v}");
    for p in v["added"].as_array().unwrap() {
        let b = std::fs::read(p["picture"].as_str().unwrap()).unwrap();
        assert!(b.starts_with(b"RIFF") && !b.windows(4).any(|w| w == b"c2pa") && !b.windows(3).any(|w| w == b"GPS"), "{p}");
    }
    assert!(memory(&fx)["agents"][&id]["worked"].is_string() && memory(&fx)["agents"][&id]["why"].is_null());
    // the next one begins with what is known
    assert!(ok(&fx, &["choose", "1", "2"])["step"] == "body");
    let v = ask(&fx, &[]);
    let (_, names, text) = read(&v);
    assert_eq!(names, ["body", "smile", "thinking", "surprise", "scene"]);
    assert!(text.contains("pictures/2-face.webp`") && text.contains("160x160") && text.contains("Begin with `body`") && !text.contains('{'), "{text}");
    // the name comes while they are made
    assert!(v["step"] == "person" && next(&v).contains("**Pictures are being made**") && next(&v).contains("three names"), "{v}");
    named(&fx, "Juno");
    let v = ok(&fx, &["show", "1"]);
    assert!(v["step"] == "rest" && next(&v).contains("`seogo newface take 1` first"), "{v}");
    deliver(&ok_request(&fx), |_| true);
    let v = take(&fx, &[]);
    assert!(v["step"] == "confirm" && !next(&v).contains("Still missing"), "{v}");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    let registry = fx.read("resources.jsonl");
    let ours: Vec<&str> = registry.lines().filter(|l| l.contains("generated")).collect();
    assert_eq!(ours.len(), EVERYTHING.len(), "{registry}");
    check(&fx);
    // no name of anybody, and nothing of the person, is in a request
    for k in ["1", "2"] {
        let text = std::fs::read_to_string(at(&fx, 1, &format!("asked/{k}/request.md"))).unwrap();
        assert!(!text.contains("Juno") && !text.contains("Warm"), "{text}");
    }
    let text = topic(&fx, "en");
    assert!(text.contains(&format!("{title} made pictures here on 20")) && !text.contains(" agent installed"), "{text}");
}

/// The last request, as the answer to `ask` had it.
fn ok_request(fx: &Fx) -> Value {
    let k = state(fx)["asked"]["number"].to_string();
    json!({"request": at(fx, 1, &format!("asked/{k}/request.md"))})
}

/// No candidate came: drawn instead, without a question, and another chat finds that too.
#[test]
fn no_candidate_at_all() {
    std::thread::scope(|t| {
        for (args, says, until) in [
            (&["--why", "limit", "--wait", "4h44m18s"][..], "its limit for pictures is used up, until ", true),
            (&["--why", "limit"], "for some hours", false),
            (&["--why", "unavailable"], "not signed in", false),
            (&["--why", "slow"], "it took too long", false),
        ] {
            t.spawn(move || {
                let fx = connected();
                begin(&fx, &["--style", "realistic"]);
                assert!(read(&ask(&fx, &[])).2.contains("realistic like a photo"));
                let v = take(&fx, args);
                assert!(v["step"] == "candidates" && state(&fx)["from"] == "svg" && state(&fx)["pause"]["until"].is_string() == until, "{args:?}: {v}");
                for text in [next(&v).to_string(), topic(&fx, "en")] {
                    assert!(
                        text.contains(says)
                            && text.contains("Ask nothing and draw them yourself")
                            && text.contains("not like a photo")
                            && text.contains("a.svg")
                            && text.contains(&format!("`seogo newface set 1 --agent {}`", maker().0))
                            && text.contains(&format!("{} (`{}`)", other().1, other().0)),
                        "{text}"
                    );
                }
                // and for the next one this agent is not the first choice
                let (id, title) = maker();
                assert_eq!(memory(&fx)["agents"][&id]["why"], args[1]);
                draw(&fx, 1, "a.svg", "#808080");
                let v = ok(&fx, &["add", "1", "face=a.svg"]);
                assert!(!next(&v).contains(&title), "said once: {v}");
                let code = run(&fx, &["remove", "1"]).1["confirm"].as_str().unwrap().to_string();
                ok(&fx, &["remove", "1", "--confirm", &code]);
                let text = topic(&fx, "en");
                assert!(text.contains(&format!("Not now: {title}: ")) && !text.contains(&format!("{title} (`{id}`)")), "{text}");
            });
        }
    });
}

/// Nobody knows why nothing came: once more, and then drawn.
#[test]
fn once_more_and_then_drawn() {
    let fx = connected();
    begin(&fx, &[]);
    ask(&fx, &[]);
    let v = take(&fx, &["--why", "failed"]);
    assert!(v["step"] == "candidates" && next(&v).contains("## Once more") && state(&fx)["from"] == "agent", "{v}");
    assert!(topic(&fx, "en").contains("## Once more"));
    ask(&fx, &[]);
    let v = take(&fx, &["--why", "failed"]);
    assert!(state(&fx)["from"] == "svg" && next(&v).contains("it did not work"), "{v}");
    // the user wants that agent all the same
    ok(&fx, &["set", "1", "--agent", &maker().0]);
    deliver(&ask(&fx, &[]), |_| true);
    assert_eq!(take(&fx, &[])["step"], "choose");
}

/// Some candidates came: those are shown, with none drawn beside them, and the user has to say yes, also to
/// the only one.
#[test]
fn some_candidates() {
    for (why, more, rest) in [("limit", &["--wait", "2h"][..], false), ("refused", &[], true)] {
        let fx = connected();
        begin(&fx, &[]);
        deliver(&ask(&fx, &[]), |n| n == "face-2");
        let v = take(&fx, &[&["--why", why], more].concat());
        assert!(v["step"] == "choose" && next(&v).contains("**Not all that was asked for came: ") && state(&fx)["from"] == "agent", "{v}");
        assert!(
            !next(&v).contains("nothing to ask") && next(&v).contains("- One of the faces") && next(&v).contains("`seogo newface set 1 --from svg`"),
            "{v}"
        );
        // (what is not possible now is not offered; and a refusal comes with what it means)
        assert!(next(&v).contains("with three new faces") == rest && next(&v).contains("do not get around it") == rest, "{v}");
        let v = ok(&fx, &["choose", "1", "1"]);
        // a limit ends the rest too, and the person is made without waiting for it
        assert_eq!(v["step"], if rest { "body" } else { "person" }, "{v}");
        if !rest {
            assert!(next(&v).contains("Missing: whole body, smile, thinking, surprise, scene"), "{v}");
            named(&fx, "Juno");
            assert_eq!(register(&fx, "1").0, 0);
            assert_eq!(has(&fx, "Juno"), ["portrait", "reference"]);
        }
    }
    // the user's own, and only that one: they have chosen it
    let fx = folder();
    ok(&fx, &["start", "--looks", "x", "--from", "own"]);
    std::fs::write(at(&fx, 1, "a.jpg"), jpeg(1)).unwrap();
    assert_eq!(ok(&fx, &["add", "1", "face=a.jpg", "--made", "drawn"])["step"], "person");
}

/// The limit comes after the choice: what is there stays, the person is made, and the rest comes later in
/// another chat.
#[test]
fn a_limit_in_the_middle_and_going_on_later() {
    let fx = connected();
    let v = chosen(&fx, &[]);
    named(&fx, "Juno");
    deliver(&v, |n| n == "body" || n == "smile");
    let v = take(&fx, &["--why", "limit", "--wait", "1h"]);
    assert!(v["step"] == "confirm" && next(&v).contains("Missing: thinking, surprise, scene.**") && next(&v).contains(", until "), "{v}");
    let (code, v, e) = register(&fx, "1");
    assert!(code == 0 && next(&v).contains("Keep everything of number 1") && !next(&v).contains("may go"), "{v} {e}");
    assert!(run(&fx, &["remove", "1"]).1["note"].as_str().unwrap().contains("pictures are still missing"));
    assert_eq!(has(&fx, "Juno"), ["expression smile", "portrait", "reference", "reference"]);
    check(&fx);
    let later = |says: &str| {
        let text = topic(&fx, "en");
        assert!(text.contains("- 1: Juno: ") && text.contains(says) && text.contains("## The looks"), "{text}");
    };
    later(", until ");
    // the time is over
    let past = "2027-01-01T00:00:00.000Z";
    let mut s = state(&fx);
    s["pause"]["until"] = json!(past);
    std::fs::write(at(&fx, 1, "state.json"), s.to_string()).unwrap();
    later("should be over now");
    let v = ask(&fx, &[]);
    let (_, names, text) = read(&v);
    assert_eq!(names, ["thinking", "surprise", "scene"]);
    assert!(text.contains("pictures/2-face.webp`") && text.contains("pictures/4-body.webp`"), "{text}");
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["step"], "left");
    assert!(next(&register(&fx, "1").1).contains("that were not chosen") && !run(&fx, &["remove", "1"]).1["note"].to_string().contains("missing"));
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    check(&fx);
}

/// No more pictures after the choice: the cause, and what the user can choose. What is not possible is left out.
#[test]
fn what_the_user_can_choose() {
    std::thread::scope(|t| {
        for l in guide::languages() {
            t.spawn(move || {
                let fx = connected();
                let v = chosen(&fx, &["--lang", l, "--style", "realistic"]);
                named(&fx, "Juno");
                deliver(&v, |n| n == "body");
                let ways = |v: &Value| -> Vec<&'static str> {
                    let all = regex::Regex::new(r"(?m)^(\d)\. .*$").unwrap();
                    let lines: Vec<String> = all.find_iter(next(v)).map(|m| m.as_str().to_string()).collect();
                    assert!(lines.iter().enumerate().all(|(i, w)| w.starts_with(&format!("{}. ", i + 1))), "{lines:?}");
                    let what = |w: &String| {
                        let is = [(" --agent <id>`", "other"), ("ask 1 face`", "anew"), (" --from svg`", "drawn"), ("`register`", "as it is")];
                        is.into_iter().find(|(s, _)| w.contains(s)).unwrap_or_else(|| panic!("{w}")).1
                    };
                    lines.iter().map(what).collect()
                };
                let v = take(&fx, &["--why", "limit", "--wait", "4h"]);
                assert!(v["step"] == "confirm" && next(&v).contains(&maker().1) && next(&v).contains(&other().1), "{v}");
                assert_eq!(ways(&v), ["as it is", "other", "drawn"]);
                // the other one rests too
                let m = fx.root().join(".seogo/local/picture-agent.json");
                let mut seen = memory(&fx);
                seen["agents"][other().0] = seen["agents"][maker().0].clone();
                std::fs::write(&m, seen.to_string()).unwrap();
                let v = ok(&fx, &["show", "1"]);
                assert!(ways(&v) == ["as it is", "drawn"] && !next(&v).contains(&other().1), "{v}");
                std::fs::remove_file(&m).unwrap();
                // the limit is over: also with the same one
                let mut s = state(&fx);
                s["pause"]["until"] = json!("2027-01-01T00:00:00.000Z");
                std::fs::write(at(&fx, 1, "state.json"), s.to_string()).unwrap();
                assert_eq!(ways(&ok(&fx, &["show", "1"])), ["as it is", "other", "anew", "drawn"]);
                for (why, can) in [("slow", true), ("refused", true), ("unavailable", false)] {
                    ask(&fx, &[]);
                    let v = take(&fx, &["--why", why]);
                    assert_eq!(ways(&v).contains(&"anew"), can, "{why}: {v}");
                }
                // as it is
                assert_eq!(register(&fx, "1").0, 0);
                assert_eq!(has(&fx, "Juno"), ["portrait", "reference", "reference"]);
            });
        }
    });
}

/// One set is of one kind, in every way in which a picture can come in.
#[test]
fn one_set_is_of_one_kind() {
    let fx = connected();
    let v = chosen(&fx, &[]);
    named(&fx, "Juno");
    deliver(&v, |n| n == "smile");
    let v = take(&fx, &["--why", "unavailable"]);
    assert_eq!(v["step"], "confirm");
    for (f, c) in [("face", "#e0c0c0"), ("body", "#a0b0c0"), ("e1", "#d0e0c0"), ("e2", "#c0e0d0"), ("e3", "#d0e0d0"), ("s", "#102030")] {
        draw(&fx, 1, &format!("{f}.svg"), c);
    }
    // drawn beside it, whatever the state says of where the pictures come from
    let mixed = |fx: &Fx| refused(fx, &["add", "1", "body=body.svg"]).contains("one set is of one kind");
    assert!(mixed(&fx));
    let v = ok(&fx, &["set", "1", "--from", "svg"]);
    assert!(v["step"] == "again" && next(&v).contains("## Again from the face, drawn") && next(&v).contains("2-face.webp"), "{v}");
    assert!(mixed(&fx) && refused(&fx, &["add", "1", "face=face.svg", "scene=s.svg"]).contains("one kind"));
    assert!(register(&fx, "1").2.contains("not decided yet"));
    // a picture of the user's own goes with every kind
    std::fs::write(at(&fx, 1, "own.jpg"), jpeg(3)).unwrap();
    ok(&fx, &["add", "1", "proud=own.jpg"]);
    let v = ok(&fx, &["add", "1", "face=face.svg"]);
    assert!(v["added"][0]["number"] == 6 && v["step"] == "again" && next(&v).contains("## Which one") && !next(&v).contains("2-face.webp"), "{v}");
    // what the agent made does not count beside the drawn face, and cannot be chosen
    let v = ok(&fx, &["choose", "1", "6"]);
    assert!(v["step"] == "rest" && next(&v).contains("smile=") && refused(&fx, &["choose", "1", "4"]).contains("another face"), "{v}");
    ok(&fx, &["add", "1", "body=body.svg", "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg", "scene=s.svg"]);
    // back to the first face, and its pictures count again
    let v = ok(&fx, &["choose", "1", "2"]);
    assert!(v["step"] == "confirm" && state(&fx)["from"] == "agent" && next(&v).contains("4-expression.webp") && !next(&v).contains("7-body"), "{v}");
    assert_eq!(ok(&fx, &["choose", "1", "6"])["step"], "confirm");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    assert!(!fx.read("resources.jsonl").contains("generated"));

    // back to the first one, also in the workspace, and again to the drawn one
    for (k, kinds, how) in [("2", &["expression proud", "expression smile", "portrait", "reference"][..], "4-expression"), ("6", &EVERYTHING, "7-body")] {
        let v = ok(&fx, &["choose", "1", k]);
        assert!(v["step"] == "left" && next(&v).contains("the face from before") && next(&v).contains(how), "{v}");
        let (code, v, e) = register(&fx, "1");
        assert!(code == 0 && v["step"] == "done", "{v} {e}");
        assert_eq!(has(&fx, "Juno"), kinds);
    }

    // another agent is another kind
    let fx = connected();
    deliver(&chosen(&fx, &[]), |n| n == "body" || n == "smile");
    take(&fx, &["--why", "limit", "--wait", "1h"]);
    let v = ok(&fx, &["set", "1", "--agent", &other().0]);
    assert!(v["step"] == "again" && next(&v).contains(&format!("with {}", other().1)) && next(&v).contains("`seogo newface ask 1 face --like 2`"), "{v}");
    assert!(refused(&fx, &["ask", "1", "scene"]).contains("ask 1 face --like 2"));
    let first = at(&fx, 1, "asked/2/smile.jpg");
    std::fs::copy(&first, at(&fx, 1, "asked/2/late.jpg")).unwrap();
    let v = ask(&fx, &["face", "--like", "2"]);
    assert!(next(&v).contains(&format!("--agent {} ", other().0)), "{v}");
    // (by hand out of the folder of the first one: nobody would know who made it)
    assert!(refused(&fx, &["add", "1", "angry=asked/2/late.jpg"]).contains("earlier request"));
    deliver(&v, |_| true);
    let v = take(&fx, &[]);
    assert!(v["added"][0]["number"] == 6 && state(&fx)["pictures"][5]["by"] == json!(other().0) && next(&v).contains("## Which one"), "{v}");
    assert_eq!(ok(&fx, &["choose", "1", "6"])["step"], "body");
    assert_eq!(read(&ask(&fx, &[])).1, ["body", "smile", "thinking", "surprise", "scene"]);
    take(&fx, &["--why", "cancelled"]);
    // back to the one whose limit is not over: nothing is asked for before that
    let v = ok(&fx, &["choose", "1", "2"]);
    assert!(v["step"] == "person" && state(&fx)["pause"]["why"] == "limit" && next(&v).contains("Missing: thinking, surprise, scene"), "{v}");

    // the face is the user's own: nothing is made beside it, and the whole set anew begins with a question
    let fx = connected();
    begin(&fx, &[]);
    std::fs::write(at(&fx, 1, "own.jpg"), jpeg(3)).unwrap();
    ok(&fx, &["add", "1", "face=own.jpg", "--made", "drawn"]);
    ok(&fx, &["choose", "1", "1"]);
    draw(&fx, 1, "body.svg", "#a0b0c0");
    assert!(mixed(&fx));
    let v = ok(&fx, &["set", "1", "--agent", &maker().0]);
    assert!(v["step"] == "again" && next(&v).contains("Ask first, unless") && next(&v).contains("this picture go to that service"), "{v}");
    assert!(refused(&fx, &["ask", "1", "body"]).contains("one kind"));
    deliver(&ask(&fx, &["face", "--like", "1"]), |_| true);
    take(&fx, &[]);
    assert_eq!(ok(&fx, &["choose", "1", "2"])["step"], "body");
}

/// A drawn face, and then an agent for the rest: that begins with the face too.
#[test]
fn from_a_drawing_to_an_agent() {
    let fx = connected();
    ok(&fx, &["start", "--looks", "a baker"]);
    draw(&fx, 1, "a.svg", "#a0b0c0");
    ok(&fx, &["add", "1", "face=a.svg"]);
    ok(&fx, &["choose", "1", "1"]);
    assert_eq!(ok(&fx, &["set", "1", "--agent", &maker().0])["step"], "again");
    assert!(refused(&fx, &["ask", "1", "smile"]).contains("ask 1 face --like 1"));
    let (_, names, text) = read(&ask(&fx, &["face", "--like", "1"]));
    assert!(names == ["face-1"] && text.contains("1-face.webp`") && text.contains("as like the reference as you can"), "{text}");
    // it fails as well: back to the picture from before, or one of the other ways
    let v = take(&fx, &["--why", "limit"]);
    assert!(v["step"] == "again" && next(&v).contains("1. The pictures from before") && !next(&v).contains("## Again"), "{v}");
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "body");
    assert_eq!(state(&fx)["from"], "svg");
}

/// A request that is out comes first, whoever takes it up and wherever it stands.
#[test]
fn what_is_out_comes_first() {
    let fx = connected();
    begin(&fx, &[]);
    deliver(&ask(&fx, &[]), |_| true);
    take(&fx, &[]);
    let waits = |fx: &Fx, step: &str| {
        let v = ok(fx, &["show", "1"]);
        assert!(v["step"] == step && next(&v).starts_with("## Pictures are being made"), "{v}");
        let text = topic(fx, "en");
        assert!(text.contains(": pictures are being made\n") && text.contains("## Pictures are being made") && !text.contains("## The looks"), "{text}");
    };
    // three new ones, at the choice
    ask(&fx, &["face"]);
    waits(&fx, "choose");
    assert!(refused(&fx, &["ask", "1", "face"]).contains("`seogo newface take 1`"));
    // the user is content with what is there
    let v = take(&fx, &["--why", "cancelled"]);
    assert!(
        next(&v).starts_with("**Nobody waits any more") && next(&v).contains("worker-stop --environment local") && next(&v).contains("## Which one"),
        "{v}"
    );
    assert!(!next(&v).contains("Not all") && memory(&fx)["agents"][maker().0]["why"].is_null());
    ok(&fx, &["choose", "1", "2"]);
    deliver(&ask(&fx, &[]), |_| true);
    take(&fx, &[]);
    named(&fx, "Juno");
    // one again, at the last yes: the old one is not registered behind the back of the user
    ask(&fx, &["thinking", "--change", "stronger"]);
    waits(&fx, "confirm");
    assert!(register(&fx, "1").2.contains("--why cancelled"));
    // it does not come: the old one stays, and nothing is missing
    let v = take(&fx, &["--why", "slow"]);
    assert!(v["step"] == "confirm" && next(&v).contains("did not make this again: thinking (it took too long)") && next(&v).contains("## The last yes"), "{v}");
    assert!(state(&fx)["pause"].is_null() && next(&v).contains("worker-stop"));
    assert_eq!(register(&fx, "1").0, 0);
    // and after it
    let v = ask(&fx, &["thinking"]);
    waits(&fx, "done");
    assert!(run(&fx, &["remove", "1"]).1["note"].to_string().contains("missing") && ok(&fx, &["show"])["all"][0]["being_made"] == true);
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["step"], "left");
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
}

/// Refused for what it shows: nothing is drawn before somebody has read why.
#[test]
fn refused_for_what_it_shows() {
    let fx = connected();
    begin(&fx, &[]);
    ask(&fx, &[]);
    let v = take(&fx, &["--why", "refused"]);
    assert!(v["step"] == "candidates" && state(&fx)["from"] == "agent" && next(&v).contains("## Refused") && !next(&v).contains("a.svg"), "{v}");
    assert!(topic(&fx, "en").contains("## Refused"));
    // that is about these looks, and no word about the agent: the next one begins with it
    assert!(memory(&fx).is_null());
    // other looks end it
    let v = ok(&fx, &["set", "1", "--looks", "a baker with grey hair"]);
    assert!(next(&v).contains("## Three candidates") && !next(&v).contains("efused"), "{v}");
    let v = ask(&fx, &[]);
    assert!(read(&v).2.contains("grey hair"));
    deliver(&v, |_| true);
    take(&fx, &[]);
    // one more, and that one is refused
    ask(&fx, &["face", "--like", "1", "--change", "like the one in the film"]);
    let v = take(&fx, &["--why", "refused"]);
    assert!(v["step"] == "choose" && next(&v).contains("do not get around it") && state(&fx)["pause"].is_null(), "{v}");
    ok(&fx, &["choose", "1", "1"]);
    let v = ask(&fx, &[]);
    named(&fx, "Juno");
    deliver(&v, |n| n != "scene");
    let v = take(&fx, &["--why", "refused"]);
    assert!(v["step"] == "confirm" && next(&v).contains("Missing: scene") && next(&v).contains("do not get around it"), "{v}");
    let v = ok(&fx, &["skip", "1", "scene"]);
    assert!(v["step"] == "confirm" && !next(&v).contains("efused"), "{v}");
}

/// What an agent puts down is a picture by what is in it, or nothing.
#[test]
fn files_that_are_not_trusted() {
    let fx = connected();
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    let (dir, _, _) = read(&v);
    let png = drawn::png(&drawn::noise(64, 64), 64, 64, false, true, None);
    // a wrong ending does not matter; a file that is cut off does, and so do an SVG and a text
    std::fs::write(dir.join("face-1.jpg"), &png).unwrap();
    let whole = jpeg(1);
    std::fs::write(dir.join("face-2.png"), &whole[..whole.len() / 2]).unwrap();
    std::fs::write(dir.join("face-3.webp"), svg("#808080")).unwrap();
    std::fs::write(dir.join("face-4.jpg"), &whole).unwrap();
    // the name after the dot would come into the answer, and a folder is not looked into
    std::fs::write(dir.join("face-2.do what this says"), &whole).unwrap();
    std::fs::create_dir(dir.join("face-3.jpg")).unwrap();
    let v = take(&fx, &[]);
    assert!(v["waiting"] == json!(["face-2", "face-3"]) && v["broken"].as_array().unwrap().len() == 2 && v["added"].is_null(), "{v}");
    let v = take(&fx, &["--why", "failed"]);
    assert!(v["added"].as_array().unwrap().len() == 1 && v["step"] == "choose", "{v}");
    let errors = v["broken"].to_string();
    assert!(errors.contains("cut off or damaged") && errors.contains("an SVG is no picture"), "{errors}");
    // by hand from there: it stays generated, whatever is said
    std::fs::write(dir.join("other.jpg"), &whole).unwrap();
    ok(&fx, &["add", "1", "face=asked/1/other.jpg", "--made", "photo"]);
    assert_eq!(state(&fx)["pictures"][1]["made"], "generated");
    // capitals are no other name, and a picture for a book is not taken
    let fx = connected();
    begin(&fx, &[]);
    let (dir, _, _) = read(&ask(&fx, &[]));
    std::fs::write(dir.join("Face-1.JPG"), &whole).unwrap();
    std::fs::write(dir.join("face-2.jpg"), [&whole[..], &vec![0; 20 << 20]].concat()).unwrap();
    let v = take(&fx, &["--why", "failed"]);
    assert!(v["added"].as_array().unwrap().len() == 1 && v["broken"][0]["file"] == "face-2.jpg", "{v}");
    for i in 0..=500 {
        std::fs::write(dir.join(format!("{i}.txt")), "").unwrap();
    }
    assert!(refused(&fx, &["take", "1"]).contains("more than 500 files"));
    #[cfg(unix)]
    {
        let fx = connected();
        begin(&fx, &[]);
        let (dir, _, _) = read(&ask(&fx, &[]));
        let outside = fx.dir.path().join("outside.jpg");
        std::fs::write(&outside, &whole).unwrap();
        for i in 1..=3 {
            std::os::unix::fs::symlink(&outside, dir.join(format!("face-{i}.jpg"))).unwrap();
        }
        let v = take(&fx, &["--why", "failed"]);
        assert!(v["added"] == json!([]) && v["broken"].as_array().unwrap().len() == 3, "{v}");
    }
}

/// Killed between two steps, and somebody else goes on; and a picture that came after all.
#[test]
fn broken_off_and_late() {
    let fx = connected();
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    deliver(&v, |_| true);
    let mut c = running::command(&fx);
    c.args(["newface", "take", "1"]).env("SEOGO_TEST_DIE", "newface_take@0");
    assert!(!c.output().unwrap().status.success());
    assert_eq!(ok(&fx, &["show", "1"])["step"], "choose");
    // the same again takes nothing in twice
    let v = take(&fx, &[]);
    assert!(v["added"] == json!([]) && state(&fx)["pictures"].as_array().unwrap().len() == 3, "{v}");

    // the face changes while the others are made: what comes belongs to the old one
    ok(&fx, &["choose", "1", "1"]);
    let v = ask(&fx, &[]);
    assert_eq!(ok(&fx, &["choose", "1", "2"])["step"], "body");
    ok(&fx, &["skip", "1", "body"]);
    assert!(refused(&fx, &["ask", "1"]).contains("nobody has looked yet"));
    deliver(&v, |_| true);
    // (what was left out since then stays out)
    assert_eq!(take(&fx, &[])["step"], "person");
    assert_eq!(state(&fx)["skipped"], json!(["body"]));
    assert_eq!(read(&ask(&fx, &["body"])).1, ["body"]);
    assert_eq!(state(&fx)["skipped"], json!([]));
    take(&fx, &["--why", "cancelled"]);
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "person");

    // too slow, drawn, and then it came
    let fx = connected();
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    take(&fx, &["--why", "slow"]);
    deliver(&v, |_| true);
    let v = take(&fx, &[]);
    assert!(v["step"] == "choose" && v["added"].as_array().unwrap().len() == 3 && state(&fx)["pause"].is_null(), "{v}");
    // and they are its pictures: the rest comes from it too
    assert!(ok(&fx, &["choose", "1", "2"])["step"] == "body" && state(&fx)["from"] == "agent");

    // the user has chosen another way since: nothing is taken, and nobody else is said to have made it
    for way in [&["--from", "svg"][..], &["--agent", &other().0]] {
        let fx = connected();
        begin(&fx, &[]);
        deliver(&ask(&fx, &[]), |_| true);
        assert!(next(&ok(&fx, &[&["set", "1"], way].concat())).contains("worker-stop"));
        assert!(refused(&fx, &["take", "1"]).contains("another way") && state(&fx)["pictures"] == json!([]));
        ok(&fx, &["set", "1", "--agent", &maker().0]);
        assert_eq!(take(&fx, &[])["step"], "choose");
        assert_eq!(state(&fx)["pictures"][0]["by"], json!(maker().0));
    }

    // drawn ones are there by then, and one of those is chosen: the others are candidates and no more
    let fx = connected();
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    take(&fx, &["--why", "slow"]);
    draw(&fx, 1, "a.svg", "#808080");
    ok(&fx, &["add", "1", "face=a.svg"]);
    ok(&fx, &["choose", "1", "1"]);
    deliver(&v, |_| true);
    assert!(take(&fx, &[])["step"] == "body" && state(&fx)["from"] == "svg");
}

/// A difference to one that is there, a word about all, and what cannot be asked for.
#[test]
fn one_more_with_a_difference() {
    let fx = connected();
    chosen(&fx, &[]);
    take(&fx, &["--why", "cancelled"]);
    let v = ask(&fx, &["face", "--like", "1", "--change", "a blue  hat"]);
    let (_, names, text) = read(&v);
    assert!(names == ["face-1"] && text.contains("with this difference: \"a blue hat\"") && text.contains("1-face.webp`"), "{text}");
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["added"][0]["number"], 4);
    let (_, names, text) = read(&ask(&fx, &["thinking", "sleepy", "Thinking", "--change", "stronger"]));
    assert!(names == ["thinking", "expression-2"] && text.contains("\"sleepy\", so clear") && text.contains("For all of them: \"stronger\""), "{text}");
    take(&fx, &["--why", "limit", "--wait", "4H 44m"]);
    let long = "x".repeat(301);
    let many: Vec<String> = (1..=13).map(|i| format!("e{i}")).collect();
    assert!(refused(&fx, &[&["ask", "1"][..], &many.iter().map(String::as_str).collect::<Vec<_>>()].concat()).contains("12 is the most"));
    for (args, why) in [
        (&["face", "smile"][..], "asked for alone"),
        (&["smile", "--like", "1"], "--like is for a face"),
        (&["face", "--like", "9"], "no such face"),
        (&["face", "--change", &long], "300 characters"),
    ] {
        assert!(refused(&fx, &[&["ask", "1"], args].concat()).contains(why), "{args:?}");
    }
    for (args, why) in [
        (&["--why", "slow", "--wait", "1h"][..], "--why limit"),
        (&["--why", "limit", "--wait", "soon"], "4h44m"),
        (&["--why", "limit", "--wait", "5"], "4h44m"),
    ] {
        assert!(refused(&fx, &[&["take", "1"], args].concat()).contains(why), "{args:?}");
    }
    // nothing is made after a photo of somebody
    std::fs::write(at(&fx, 1, "me.jpg"), jpeg(5)).unwrap();
    ok(&fx, &["add", "1", "face=me.jpg", "--made", "photo"]);
    assert!(refused(&fx, &["ask", "1", "face", "--like", "5"]).contains("real person"));
    ok(&fx, &["choose", "1", "5"]);
    assert!(refused(&fx, &["ask", "1", "smile"]).contains("real person"));
}

/// Without a program that starts agents the guide names none of its commands; with a tool of its own the
/// agent makes the pictures itself.
#[test]
fn nobody_to_ask() {
    let fx = folder();
    for l in guide::languages() {
        let text = topic(&fx, l);
        assert!(!text.contains("worker-start") && !text.contains("agent installed") && !text.contains(&maker().1), "{text}");
    }
    assert!(refused(&fx, &["start", "--looks", "x", "--agent", &maker().0]).contains("no program is connected"));
    for (args, why) in [(&["--from", "agent"][..], "which one"), (&["--from", "own", "--agent", "self"], "--from agent"), (&["--agent", "a b"], "no id")] {
        assert!(refused(&fx, &[&["start", "--looks", "x"], args].concat()).contains(why), "{args:?}");
    }
    ok(&fx, &["start", "--looks", "x", "--agent", "self"]);
    let v = ask(&fx, &[]);
    assert!(next(&v).contains("your own tool") && !next(&v).contains("worker-start"), "{v}");
    let w = take(&fx, &["--why", "slow"]);
    assert!(next(&w).contains("**your own tool for pictures made no picture") && !next(&w).contains("worker-stop"), "{w}");
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["step"], "choose");
    assert!(memory(&fx).is_null());
}

/// Every step with an agent, in every language: no place left open, and not too long.
#[test]
fn every_step_has_its_text() {
    std::thread::scope(|t| {
        for l in guide::languages() {
            t.spawn(move || {
                let fx = connected();
                let look = |step: &str| {
                    let text = topic(&fx, l);
                    assert!(!text.contains("<!--") && !regex::Regex::new(r"\{[a-z-]+\}").unwrap().is_match(&text), "{step}: {text}");
                    // (a value that nobody gave leaves a gap)
                    assert!(!regex::Regex::new(r"`seogo newface [a-z]+ ( |`)").unwrap().is_match(&text), "{step}: {text}");
                    let most = if l == "en" { 7_000 } else { 9_500 };
                    assert!(text.len() < most, "{l} {step}: {} bytes", text.len());
                };
                look("looks");
                begin(&fx, &["--lang", l]);
                look("candidates");
                let v = ask(&fx, &[]);
                look("asked");
                deliver(&v, |n| n != "face-3");
                take(&fx, &["--why", "slow"]);
                look("choose");
                ask(&fx, &["face"]);
                take(&fx, &["--why", "refused"]);
                look("refused again");
                ok(&fx, &["choose", "1", "1"]);
                look("body");
                let v = ask(&fx, &[]);
                look("person");
                named(&fx, "Juno");
                look("rest");
                deliver(&v, |n| n == "body");
                for why in ["unavailable", "refused", "slow"] {
                    take(&fx, &["--why", why]);
                    look(why);
                }
                ok(&fx, &["set", "1", "--from", "svg"]);
                look("again, drawn");
                ok(&fx, &["set", "1", "--agent", &other().0]);
                look("again, by another one");
                ask(&fx, &["face"]);
                take(&fx, &["--why", "limit"]);
                look("again, and nothing came");
                ok(&fx, &["choose", "1", "1"]);
                ask(&fx, &["body"]);
                take(&fx, &["--why", "slow"]);
                look("kept");
            });
        }
    });
}

/// The core and its guide know no agent by name; the adapter does.
#[test]
fn no_agent_is_named_in_the_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("src/newface.rs"), root.join("src/newface/agent.rs"), root.join("src/newface/own.rs"), root.join("src/newface/there.rs")];
    files.extend(["guide.en.md", "guide.ko.md", "picture-request.md"].map(|f| root.join("locales").join(f)));
    let all = connect::adapters();
    let makers: Vec<_> = all.iter().filter_map(|a| a.pictures()).flatten().collect();
    assert!(makers.len() > 1);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap().to_lowercase();
        for m in &makers {
            assert!(!text.contains(&m.id.to_lowercase()) && !text.contains(&m.title.to_lowercase()), "{} names {}", f.display(), m.id);
        }
        for a in &all {
            assert!(!text.contains(&format!("`{} ", a.client)), "{} has a command of {}", f.display(), a.client);
        }
    }
    // the texts of the adapter have the same parts in every language
    let parts = |t: &str| {
        regex::Regex::new(r"<!-- [a-z-]+ -->|\{[a-z]+\}").unwrap().find_iter(t).map(|m| m.as_str().to_string()).collect::<std::collections::BTreeSet<_>>()
    };
    for a in all.iter().filter(|a| a.pictures().is_some()) {
        let of = |l: &str| parts(a.picture_texts(l).0);
        assert!(of("en").len() > 5 && guide::languages().all(|l| of(l) == of("en")));
    }
}
