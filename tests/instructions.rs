//! What agents are told in a workspace with people: the server instructions
//! and the answers of the calls that come before a room is prepared.
mod common;
use common::Fx;
use seogo::{persona, server, setup, store::Workspace, tools};

fn reopen(fx: Fx) -> Fx {
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

/// The team fixture with an edited config.
fn fx_with(edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    let cfg = edit(fx.read("seogo.toml"));
    fx.write("seogo.toml", &cfg);
    reopen(fx)
}

fn instructions(fx: &Fx) -> String {
    let s = fx.ws.snapshot().unwrap();
    server::instructions(&s.cfg, Some(&s.graph))
}

fn prepare(fx: &Fx, room: Option<&str>) -> Option<String> {
    let s = fx.ws.snapshot().unwrap();
    persona::prepare(&s.cfg, Some(&s.graph), room)
}

/// The detail of the doctor item with this name.
fn doctor(fx: &Fx, check: &str) -> Option<String> {
    let d = setup::doctor(&fx.ws);
    d["items"].as_array().unwrap().iter().find(|i| i["check"] == check).map(|i| i["detail"].as_str().unwrap().to_string())
}

const RULE: &str = "This workspace has people (personas).";
/// Whom neither the rule nor `prepare` is for.
const NOT_FOR: &str = "Not for texts to other agents, nor for agents given only a coding task.";

/// The fixture with other instructions of its own.
fn own(c: String, text: &str) -> String {
    let old = "instructions = \"fixture\"";
    assert!(c.contains(old));
    c.replacen(old, &format!("instructions = \"{text}\""), 1)
}

fn with_own_text(c: String) -> String {
    own(c, "Own text.")
}

#[test]
fn the_rule_comes_first_and_is_short() {
    let fx = fx_with(with_own_text);
    let t = instructions(&fx);
    let (rule, rest) = t.split_once('\n').unwrap();
    assert!(rule.starts_with(RULE) && rule.contains("context_bundle(name=\"room\", id=<this room's name>, for=<the whole message>)"), "{t}");
    assert!(rule.ends_with(NOT_FOR) && rule.contains("The room's rules win"), "{t}");
    // a client may read only the first 512 characters
    assert!(rule.chars().count() <= 500, "{} characters", rule.chars().count());
    assert!(rest.starts_with("Own text.\nseogo: "), "{t}");
    assert!(persona::long_instructions(&t).is_none());
    // without a loaded graph the config decides
    assert!(server::instructions(&fx.ws.config().unwrap(), None).starts_with(RULE));
}

#[test]
fn without_people_nothing_is_said() {
    let off = "\n[persona]\nenabled = false\n";
    // turned off; nobody owns memories and is a member
    for edit in [
        |c: String| with_own_text(c) + "\n[persona]\nenabled = false\n",
        |c: String| with_own_text(c).replace("owner_types = [\"person\"]", "owner_types = [\"room\"]"),
    ] {
        let fx = fx_with(edit);
        let t = instructions(&fx);
        assert!(t.starts_with("seogo: ") && t.ends_with("\nOwn text."), "{t}");
        assert_eq!(prepare(&fx, None), None);
        let v = tools::list_types(&fx.ws).unwrap();
        assert!(v.get("prepare").is_none() && v.get("rooms").is_none(), "{v}");
    }
    // everybody left
    let fx = common::fixture();
    let mut log = fx.read("people.jsonl");
    for id in ["0001", "0002", "0003"] {
        log.push_str(&format!("{{\"date\": \"2026-01-04\", \"op\": \"leave\", \"id\": \"{id}\", \"reason\": \"x\"}}\n"));
    }
    fx.write("people.jsonl", &log);
    assert!(instructions(&reopen(fx)).starts_with("seogo: "));
    // doctor asks only when nobody decided
    let not_owners = |c: String| c.replace("owner_types = [\"person\"]", "owner_types = [\"room\"]");
    let d = doctor(&fx_with(not_owners), "persona").unwrap();
    assert!(d.contains("types = [\"person\"]") && d.contains("enabled = false"), "{d}");
    assert_eq!(doctor(&fx_with(|c| not_owners(c) + off), "persona"), None);
    // types it took by itself are named, not asked for
    let d = doctor(&common::fixture(), "persona").unwrap();
    assert!(d.contains("answer as one of the people: person;") && d.contains("enabled = false"), "{d}");
}

#[test]
fn settings_name_the_people_and_the_rule() {
    let fx = fx_with(|c| c.replace("owner_types = [\"person\"]", "owner_types = [\"room\"]") + "\n[persona]\ntypes = [\"person\"]\nrule = \"Be {bundles}.\"\n");
    assert!(instructions(&fx).starts_with("Be name=\"room\".\nfixture\nseogo: "), "{}", instructions(&fx));
    assert_eq!(doctor(&fx, "persona"), None);
    let fx = common::fixture();
    fx.write("seogo.toml", &(fx.read("seogo.toml") + "\n[persona]\ntypes = [\"nobody\"]\n"));
    let e = Workspace::open(fx.root(), None).and_then(|w| w.config().map(|_| ())).unwrap_err();
    assert!(e.contains("persona.types: unknown type nobody"), "{e}");
}

#[test]
fn a_bundle_that_wraps_is_the_one_to_call() {
    let fx = fx_with(|c| c + "\n[[bundles]]\nname = \"session\"\ntarget = \"room\"\nwrap = \"room\"\n[[bundles.cases]]\n");
    assert!(instructions(&fx).contains("context_bundle(name=\"session\", id="), "{}", instructions(&fx));
}

#[test]
fn the_first_calls_say_how_to_prepare() {
    let fx = common::fixture();
    let p = prepare(&fx, None).unwrap();
    assert!(p.contains("context_bundle(name=\"room\", id=<this room's name>, for=<the whole message>)"), "{p}");
    assert!(p.contains(NOT_FOR) && p.contains("The room's rules win"), "{p}");
    // the room the connection is bound to, when it can be prepared
    assert!(prepare(&fx, Some("Dev")).unwrap().contains("id=\"Dev\", for="));
    assert!(prepare(&fx, Some("HR")).unwrap().contains("id=<this room's name>, for=<the whole message>)"));
    let v = tools::list_types(&fx.ws).unwrap();
    assert_eq!(v["prepare"], p.as_str(), "{v}");
    let rooms: Vec<&str> = v["rooms"].as_array().unwrap().iter().map(|r| r["label"].as_str().unwrap()).collect();
    assert!(rooms.contains(&"Dev") && rooms.contains(&"Ops"), "{v}");
    // rooms that are not named are counted
    assert!(v["rooms_more"].is_null());
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("^0[1-9]$", "^[0-9]+$"));
    for i in 10..60 {
        fx.write(&format!("rooms/{i}-more.md"), &fx.read("rooms/02-ops.md").replace("Ops", &format!("More {i}")));
    }
    let v = tools::list_types(&Workspace::open(fx.root(), None).unwrap()).unwrap();
    assert_eq!((v["rooms"].as_array().unwrap().len(), v["rooms_more"].as_u64()), (50, Some(3)), "{v}");
}

#[test]
fn a_workspace_that_is_not_loaded_is_not_read() {
    let fx = common::fixture();
    let ws = Workspace::open(fx.root(), None).unwrap();
    assert!(ws.loaded().is_none());
    ws.snapshot().unwrap();
    assert!(ws.loaded().is_some());
}

#[test]
fn long_instructions_are_a_warning() {
    let fx = fx_with(|c| own(c, &"x".repeat(2000)));
    let v = tools::check(&fx.ws).unwrap();
    assert!(v["ok"] == true && v["long_instructions"].as_str().unwrap().contains("2048"), "{v}");
    assert!(doctor(&fx, "instructions").is_some());
    let v = tools::check(&common::fixture().ws).unwrap();
    assert!(v.get("long_instructions").is_none(), "{v}");
}
