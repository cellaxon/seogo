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
    assert!(text.contains(&format!("{title} (`{id}`)")) && text.contains(" agent installed --json`") && text.contains("--style realistic"), "{text}");
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    let (_, names, text) = read(&v);
    assert_eq!(names, ["face-1", "face-2", "face-3"]);
    assert!(text.contains("\"a baker with red hair, 40\"") && text.contains("illustration") && !text.contains("like a photo") && !text.contains('{'), "{text}");
    let hand = next(&v);
    assert!(hand.contains(&format!("worker-start --environment local --agent {id} ")) && hand.contains(v["request"].as_str().unwrap()), "{hand}");
    assert!(hand.contains("--wait --timeout-ms") && hand.contains("`seogo newface take 1`"), "{hand}");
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
    assert!(v["step"] == "person" && next(&v).contains("**Pictures are being made.**") && next(&v).contains("three names"), "{v}");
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
                            && text.contains("a.svg"),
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

/// Some candidates came: those are shown, with none drawn beside them.
#[test]
fn some_candidates() {
    for (why, more, rest) in [("limit", &["--wait", "2h"][..], false), ("refused", &[], true)] {
        let fx = connected();
        begin(&fx, &[]);
        deliver(&ask(&fx, &[]), |n| n == "face-2");
        let v = take(&fx, &[&["--why", why], more].concat());
        assert!(v["step"] == "choose" && next(&v).contains("Not all candidates came") && state(&fx)["from"] == "agent", "{v}");
        let v = ok(&fx, &["choose", "1", "1"]);
        // a limit ends the rest too, and the person is made without waiting for it
        assert_eq!(v["step"], if rest { "body" } else { "person" }, "{v}");
        if !rest {
            assert!(next(&v).contains("Still missing: whole body, smile, thinking, surprise, scene"), "{v}");
            named(&fx, "Juno");
            assert_eq!(register(&fx, "1").0, 0);
            assert_eq!(has(&fx, "Juno"), ["portrait", "reference"]);
        }
    }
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
    assert!(v["step"] == "confirm" && next(&v).contains("**Still missing: thinking, surprise, scene**") && next(&v).contains(", until "), "{v}");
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

/// The agent is gone after the choice: never a drawing beside its pictures without a yes.
#[test]
fn the_whole_set_drawn_again() {
    let fx = connected();
    let v = chosen(&fx, &[]);
    named(&fx, "Juno");
    deliver(&v, |n| n == "smile");
    let v = take(&fx, &["--why", "unavailable"]);
    assert!(v["step"] == "confirm" && next(&v).contains("never mix without a yes"), "{v}");
    let v = ok(&fx, &["set", "1", "--from", "svg"]);
    assert!(v["step"] == "rest" && next(&v).contains("## The whole set again") && next(&v).contains("2-face.webp"), "{v}");
    for (f, c) in [("face", "#e0c0c0"), ("body", "#a0b0c0"), ("e1", "#d0e0c0"), ("e2", "#c0e0d0"), ("e3", "#d0e0d0"), ("s", "#102030")] {
        draw(&fx, 1, &format!("{f}.svg"), c);
    }
    assert!(refused(&fx, &["add", "1", "body=body.svg"]).contains("--mixed"));
    assert_eq!(ok(&fx, &["add", "1", "face=face.svg"])["added"][0]["number"], 5);
    // what the agent made for the old face does not count beside the new one
    let v = ok(&fx, &["choose", "1", "5"]);
    assert!(v["step"] == "rest" && next(&v).contains("smile="), "{v}");
    ok(&fx, &["add", "1", "body=body.svg", "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg", "scene=s.svg"]);
    assert_eq!(register(&fx, "1").0, 0);
    assert_eq!(has(&fx, "Juno"), EVERYTHING);
    assert!(!fx.read("resources.jsonl").contains("generated"));
    // and with the yes
    let fx = connected();
    chosen(&fx, &[]);
    take(&fx, &["--why", "unavailable"]);
    ok(&fx, &["set", "1", "--from", "svg"]);
    draw(&fx, 1, "body.svg", "#a0b0c0");
    ok(&fx, &["add", "1", "body=body.svg", "--mixed"]);
    // the other way round: pictures of an agent after a drawing
    ok(&fx, &["add", "1", "face=body.svg"]);
    ok(&fx, &["choose", "1", "5"]);
    ok(&fx, &["set", "1", "--agent", &maker().0]);
    assert!(refused(&fx, &["ask", "1"]).contains("ask 1 face --like 5"));
    let (_, names, text) = read(&ask(&fx, &["face", "--like", "5"]));
    assert!(names == ["face-1"] && text.contains("5-face.webp`") && text.contains("as like the reference as you can"), "{text}");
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
    // other looks
    ok(&fx, &["set", "1", "--looks", "a baker with grey hair"]);
    let v = ask(&fx, &[]);
    assert!(read(&v).2.contains("grey hair"));
    deliver(&v, |_| true);
    take(&fx, &[]);
    ok(&fx, &["choose", "1", "1"]);
    let v = ask(&fx, &[]);
    named(&fx, "Juno");
    deliver(&v, |n| n != "scene");
    let v = take(&fx, &["--why", "refused"]);
    assert!(v["step"] == "confirm" && next(&v).contains("refused scene"), "{v}");
    let v = ok(&fx, &["skip", "1", "scene"]);
    assert!(v["step"] == "confirm" && !next(&v).contains("refused"), "{v}");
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
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["step"], "body");
    assert_eq!(ok(&fx, &["choose", "1", "1"])["step"], "person");

    // too slow, drawn, and then it came
    let fx = connected();
    begin(&fx, &[]);
    let v = ask(&fx, &[]);
    take(&fx, &["--why", "slow"]);
    deliver(&v, |_| true);
    let v = take(&fx, &[]);
    assert!(v["step"] == "choose" && v["added"].as_array().unwrap().len() == 3 && state(&fx)["pause"].is_null(), "{v}");
}

/// A difference to one that is there, a word about all, and what cannot be asked for.
#[test]
fn one_more_with_a_difference() {
    let fx = connected();
    chosen(&fx, &[]);
    let v = ask(&fx, &["face", "--like", "1", "--change", "a blue  hat"]);
    let (_, names, text) = read(&v);
    assert!(names == ["face-1"] && text.contains("with this difference: \"a blue hat\"") && text.contains("1-face.webp`"), "{text}");
    deliver(&v, |_| true);
    assert_eq!(take(&fx, &[])["added"][0]["number"], 4);
    let (_, names, text) = read(&ask(&fx, &["thinking", "sleepy", "--change", "stronger"]));
    assert!(names == ["thinking", "expression-2"] && text.contains("\"sleepy\", so clear") && text.contains("For all of them: \"stronger\""), "{text}");
    let long = "x".repeat(301);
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
                look("redraw");
            });
        }
    });
}

/// The core and its guide know no agent by name; the adapter does.
#[test]
fn no_agent_is_named_in_the_core() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("src/newface.rs"), root.join("src/newface/agent.rs")];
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
