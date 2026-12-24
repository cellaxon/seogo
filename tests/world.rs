//! A world: the background everybody in a workspace shares (docs/config.md,
//! "A world"). It is made of what seogo has already, so these tests hold the
//! recipe: the rule of the example and the call it names.
mod common;
#[path = "common/running.rs"]
mod running;
use common::Fx;
use seogo::store::Workspace;
use seogo::{bundle, persona, speaker, tools};
use serde_json::{Value, json};

const EXAMPLE: &str = "Paper Kite, a studio that makes kites";

/// The section "World" of the example.
fn rule() -> String {
    let text = include_str!("../examples/team/RULES.md").replace("\r\n", "\n");
    let s = &text[text.find("## World {#world}").unwrap()..];
    s[..s[1..].find("\n## ").map_or(s.len(), |i| i + 1)].to_string()
}

/// The arguments of the reading call as the rule writes them.
fn call() -> Value {
    let r = rule();
    let s = &r[r.find("node_get(").unwrap() + 9..];
    let args = s[..s.find(")`").unwrap()].replace("type=", "\"type\": ").replace("filter=", "\"filter\": ").replace("docs=", "\"docs\": ");
    serde_json::from_str(&format!("{{{args}}}")).unwrap()
}

/// The team fixture with a card and a world of this name.
fn fx(name: &str, edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", &format!("{}\n\n{}", include_str!("fixtures/RULES.md"), rule().replace(EXAMPLE, name)));
    let team = fx.read("seogo.toml").replace("people = \"full\"\n", "").replacen(
        "owner_types = [\"person\"]\nallowed_tags",
        "owner_types = [\"person\", \"world\"]\nallowed_tags",
        1,
    );
    let bundles = include_str!("fixtures/bundles.toml").replacen("rules = [\"talk\", \"Photos\"]", "rules = [\"talk\", \"Photos\", \"world\"]", 1);
    let world = format!(
        "\n[[types]]\nname = \"world\"\nlabel = \"{{name}}\"\n[[types.sources]]\nkind = \"inline\"\nrecords = [{{ id = \"world\", name = \"{name}\" }}, {{ id = \"user\", name = \"The user\" }}]\n"
    );
    fx.write("seogo.toml", &edit(team + &bundles + &world));
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

fn add(ws: &Workspace, owner: &str, text: &str) -> String {
    let v = tools::memory_add(ws, tools::NewMemory { owner, text, source: "test", ..Default::default() }).unwrap();
    v["item"]["id"].as_str().unwrap().to_string()
}

/// What the call of the rule gives an agent.
fn read(fx: &Fx) -> Value {
    let (code, v, err) = running::call(fx, "node_get", &call(), &["--direct"]);
    assert_eq!(code, 0, "{v} {err}");
    v
}

fn session(fx: &Fx, room: &str, message: Option<&str>) -> tools::Chosen {
    let req = bundle::Request { name: "session", target: room, ..Default::default() };
    tools::bundle_chosen(&fx.ws, &req, &speaker::Ask { message, pick: None }).unwrap()
}

fn facts_change(fx: &Fx) {
    assert_eq!(read(fx)["count"], 0);
    let before = session(fx, "01", None).text;
    assert!(before.contains("node_get(type=\"memory\", filter="), "{before}");
    let old = add(&fx.ws, "world", "The boat comes every ten days.");
    add(&fx.ws, "user", "Is a traveller.");
    add(&fx.ws, "0001", "Likes chess.");
    let v = read(fx).to_string();
    assert!(v.contains("every ten days") && v.contains("a traveller") && !v.contains("chess"), "one call reads all items and nobody's memories: {v}");
    // what changed comes alone, what was archived not at all
    let v = tools::memory_update(&fx.ws, &old, "The boat comes every day.", false, None).unwrap();
    let new = v["item"]["id"].as_str().unwrap().to_string();
    let v = read(fx).to_string();
    assert!(v.contains("every day") && !v.contains("ten days"), "{v}");
    tools::memory_forget(&fx.ws, &new, "wrong", false, None).unwrap();
    let v = read(fx);
    assert!(v["count"] == 1 && !v.to_string().contains("boat"), "{v}");
    // the text of a room has no facts, so it is the same as before
    let after = session(fx, "01", None).text;
    assert_eq!(after, before);
}

#[test]
fn a_fact_told_once_is_there_for_every_room() {
    facts_change(&fx("Reedwater, a village of glass houses", |c| c));
}

#[test]
fn the_same_with_sqlite_and_a_company() {
    let fx = fx(EXAMPLE, |c| c.replacen("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"memory.db\"", 1));
    assert!(fx.read("seogo.toml").contains("\"sqlite\""));
    facts_change(&fx);
}

#[test]
fn many_facts_come_in_parts_that_say_so() {
    let fx = fx("Reedwater", |c| c);
    for n in 0..60 {
        add(&fx.ws, "world", &format!("House {n} is made of glass."));
    }
    let v = read(&fx);
    assert!(v["nodes"].as_array().unwrap().len() < 60 && !v["next"].is_null(), "{v}");
}

#[test]
fn the_items_are_no_people() {
    let fx = fx("Reedwater", |c| c);
    add(&fx.ws, "world", "The boat comes every ten days.");
    let s = fx.ws.snapshot().unwrap();
    assert_eq!(persona::types(&s.cfg), ["person"]);
    for m in ["@Reedwater hello", "@world hello", "The user, hello"] {
        let c = session(&fx, "01", Some(m));
        assert!(!c.ids.unwrap().iter().any(|i| i == "world" || i == "user"), "{m}: {}", c.text);
    }
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(!v.to_string().contains("no bundle has the section"), "{v}");
}

/// A rule nobody gets would leave the world unread: the check says so.
#[test]
fn a_rule_that_no_bundle_shows_is_named() {
    let fx = fx("Reedwater", |c| c.replacen(", \"world\"]\n[[bundles]]", "]\n[[bundles]]", 1).replacen("\"Photos\", \"world\"]", "\"Photos\"]", 1));
    let v = tools::check(&fx.ws).unwrap();
    assert!(v["unlisted_rules"].to_string().contains("\\\"world\\\""), "{v}");
}

/// The example has a world with a fact, and the document names what it uses.
#[test]
fn the_example_and_the_document_agree() {
    let doc = include_str!("../docs/config.md").replace("\r\n", "\n");
    let start = rule().find("node_get(").unwrap();
    let r = rule();
    let shown = &r[start..start + r[start..].find('`').unwrap()];
    assert!(doc.contains(shown), "docs/config.md has another call than the rule: {shown}");
    let cfg = include_str!("../examples/team/seogo.toml");
    assert!(rule().contains(EXAMPLE) && cfg.contains(EXAMPLE), "the rule and the item have the same name");
    assert_eq!(call(), json!({"type": "memory", "filter": {"owner": ["world", "user"], "status": "active"}, "docs": ["text"]}));
}
