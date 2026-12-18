//! Event logs merged from several PCs (Fable M13): event ids, recorded
//! time, replay order, effective dates and id collisions.

mod common;

use seogo::perms::Caller;
use seogo::{tools, write};
use serde_json::{Map, Value, json};

fn opts<'a>(c: &'a Caller, tool: &'a str, date: Option<&'a str>) -> write::Opts<'a> {
    write::Opts { caller: c, tool, dry_run: false, confirm: None, date }
}

fn set_config(fx: &common::Fx, from: &str, to: &str) {
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains(from), "{from}");
    fx.write("seogo.toml", &cfg.replacen(from, to, 1));
    fx.ws.invalidate();
}

fn with_event_ids(fx: &common::Fx) {
    set_config(fx, "exclude_fields = [\"reason\"]\n", "exclude_fields = [\"reason\"]\nevent_id = \"event_id\"\nrecorded = \"recorded\"\n");
}

fn fields(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn note_of(fx: &common::Fx, id: &str) -> Value {
    tools::get(&fx.ws, id, Some("person"), &["note".into()], &[]).unwrap()["fields"]["note"].clone()
}

fn last_event(fx: &common::Fx) -> Value {
    serde_json::from_str(fx.read("people.jsonl").lines().last().unwrap()).unwrap()
}

#[test]
fn writes_carry_an_event_id_and_recorded_time_that_stay_off_the_node() {
    let fx = common::fixture();
    with_event_ids(&fx);
    let c = common::hr();
    write::node_update(&fx.ws, "0001", None, fields(json!({"note": "x"})), Map::new(), &opts(&c, "node_update", None)).unwrap();
    let e = last_event(&fx);
    assert!(seogo::util::is_ulid(e["event_id"].as_str().unwrap()), "{e}");
    assert!(e["recorded"].as_str().unwrap().ends_with('Z'), "{e}");
    let n = tools::get(&fx.ws, "0001", Some("person"), &[], &[]).unwrap();
    assert!(n["fields"].get("event_id").is_none() && n["fields"].get("recorded").is_none(), "{n}");
    // callers cannot set them
    for k in ["event_id", "recorded"] {
        let err = write::node_update(&fx.ws, "0001", None, fields(json!({ k: "x" })), Map::new(), &opts(&c, "node_update", None)).unwrap_err();
        assert!(err.contains("set by seogo"), "{err}");
    }
}

#[test]
fn replay_sorts_by_date_then_recorded_then_event_id() {
    let fx = common::fixture();
    with_event_ids(&fx);
    let base = fx.read("people.jsonl");
    // two PCs changed the same person on the same day; after a merge the
    // lines may come in either order, the result must not depend on it
    let a = r#"{"date": "2026-02-01", "op": "change", "id": "0001", "note": "a", "recorded": "2026-02-01T09:00:00.000Z", "event_id": "01J0000000000000000000000A"}"#;
    let b = r#"{"date": "2026-02-01", "op": "change", "id": "0001", "note": "b", "recorded": "2026-02-01T10:00:00.000Z", "event_id": "01J0000000000000000000000B"}"#;
    // and an earlier-dated change recorded later
    let early = r#"{"date": "2026-01-20", "op": "change", "id": "0001", "note": "early"}"#;
    for lines in [[a, b, early], [b, early, a], [early, b, a]] {
        fx.write("people.jsonl", &format!("{base}{}\n", lines.join("\n")));
        fx.ws.invalidate();
        assert_eq!(note_of(&fx, "0001"), "b", "{lines:?}");
    }
    // the same event twice is an error, not a silent double apply
    fx.write("people.jsonl", &format!("{base}{a}\n{a}\n"));
    fx.ws.invalidate();
    let err = tools::check(&fx.ws).map(|v| v.to_string()).unwrap_or_else(|e| e);
    assert!(err.contains("the same event twice"), "{err}");
}

#[test]
fn an_id_created_on_two_pcs_is_reported_clearly() {
    let fx = common::fixture();
    let base = fx.read("people.jsonl");
    let dup =
        r#"{"date": "2026-01-05", "op": "hire", "id": "0003", "folder": "0003-zed", "team": "01", "lead": false, "tag": "Z [Dev·Eng] Zed", "name": "Zed"}"#;
    fx.write("people.jsonl", &format!("{base}{dup}\n"));
    fx.ws.invalidate();
    let err = tools::check(&fx.ws).map(|v| v.to_string()).unwrap_or_else(|e| e);
    assert!(err.contains("0003 is created again (first at people.jsonl:3)") && err.contains("two PCs"), "{err}");
}

#[test]
fn writes_take_an_effective_date() {
    let fx = common::fixture();
    let c = common::hr();
    write::node_update(&fx.ws, "0001", None, fields(json!({"note": "x"})), Map::new(), &opts(&c, "node_update", Some("2026-01-15"))).unwrap();
    assert_eq!(last_event(&fx)["date"], "2026-01-15");
    for (d, want) in [("2026-1-5", "YYYY-MM-DD"), ("2999-01-01", "in the future")] {
        let err = write::node_update(&fx.ws, "0001", None, fields(json!({"note": "y"})), Map::new(), &opts(&c, "node_update", Some(d))).unwrap_err();
        assert!(err.contains(want), "{d}: {err}");
    }
}

#[test]
fn new_ids_are_ulids_unless_numbered() {
    let fx = common::fixture();
    let c = common::hr();
    let f = json!({"team": "01", "lead": false, "tag": "Z [Dev·Eng] Zed Doe", "name": "Zed Doe", "slug": "zed"});
    let r = write::node_create(&fx.ws, "person", fields(f.clone()), Map::new(), &opts(&c, "node_create", None)).unwrap();
    assert_eq!(r["id"], "0005", "id_width keeps numbered ids");
    set_config(&fx, "id_width = 4\n", "");
    set_config(
        &fx,
        "pattern = \"people/[0-9]*-*\"\nid = { from = \"name\", pattern = '^(\\d{4})-' }",
        "pattern = \"people/*-*\"\nid = { from = \"name\", pattern = '^([0-9A-Z]+)-' }",
    );
    let f = json!({"team": "01", "lead": false, "tag": "Y [Dev·Eng] Yan Doe", "name": "Yan Doe", "slug": "yan"});
    let r = write::node_create(&fx.ws, "person", fields(f), Map::new(), &opts(&c, "node_create", None)).unwrap();
    assert!(seogo::util::is_ulid(r["id"].as_str().unwrap()), "{r}");
}

#[test]
fn section_anchors_are_stable_ids() {
    let fx = common::fixture();
    fx.write("GUIDE.md", "# Guide\n\n## Photo requests {#photos}\n\nUse the index.\n\n## Plain title\n\nText.\n");
    let cfg = fx.read("seogo.toml");
    fx.write(
        "seogo.toml",
        &format!("{cfg}\n[[types]]\nname = \"rule\"\naliases = [\"heading\"]\n[[types.sources]]\nkind = \"sections\"\npath = \"GUIDE.md\"\n"),
    );
    fx.ws.invalidate();
    let r = tools::get(&fx.ws, "photos", Some("rule"), &[], &["body".into()]).unwrap();
    assert_eq!(r["id"], "photos", "{r}");
    assert_eq!(r["fields"]["heading"], "Photo requests");
    assert!(r["text"]["body"].as_str().unwrap().starts_with("## Photo requests\n"), "{r}");
    // the title still finds it; a section without an anchor keeps its title as id
    assert_eq!(tools::get(&fx.ws, "Photo requests", Some("rule"), &[], &[]).unwrap()["id"], "photos");
    assert_eq!(tools::get(&fx.ws, "Plain title", Some("rule"), &[], &[]).unwrap()["id"], "Plain title");
}
