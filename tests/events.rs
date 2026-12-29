//! Event logs merged from several PCs: event ids, recorded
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

/// Two files of one source whose names give the same id are one node. Nothing
/// is lost on disk, but one hides the other: `check` names both. Several
/// sources that make one node are how a type is meant to be put together.
#[test]
fn two_files_of_one_source_with_the_same_name_are_told() {
    let fx = common::fixture();
    let dups = |fx: &common::Fx| {
        tools::check(&fx.ws).unwrap()["duplicate_ids"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(dups(&fx), [""; 0], "the people come from a log and from folders");
    let cfg = fx.read("seogo.toml");
    let of = |source: &str| {
        fx.write("seogo.toml", &format!("{cfg}\n[[types]]\nname = \"topic\"\n[[types.sources]]\n{source}\n"));
        fx.ws.invalidate();
    };
    fx.write("topics/a/tea.md", "Green.\n");
    fx.write("topics/b/tea.md", "Black.\n");
    fx.write("topics/b/milk.md", "White.\n");
    // a file that two patterns find is one file
    of("kind = \"files\"\npattern = [\"topics/*/*.md\", \"topics/a/*.md\"]\nid = { from = \"stem\" }");
    let d = dups(&fx);
    assert!(d.len() == 1 && d[0].contains("topic \"tea\"") && d[0].contains("topics/a/tea.md") && d[0].contains("topics/b/tea.md"), "{d:?}");
    let c = tools::check(&fx.ws).unwrap();
    assert!(c["ok"] == true && c["warnings"].to_string().contains("topics/b/tea.md"), "{c}");
    assert!(tools::get(&fx.ws, "tea", Some("topic"), &[], &[]).unwrap()["warning"].as_str().unwrap().contains("topics/b/tea.md"));
    // folders too
    fx.write("groups/x/red/ABOUT.md", "1\n");
    fx.write("groups/y/red/ABOUT.md", "2\n");
    of("kind = \"dirs\"\npattern = \"groups/*/*\"\ndocs = [\"ABOUT.md\"]");
    let d = dups(&fx);
    assert!(d.len() == 1 && d[0].contains("groups/x/red") && d[0].contains("groups/y/red"), "{d:?}");
    // of many a few are named
    for i in 0..9 {
        fx.write(&format!("topics/a/t{i}.md"), "x\n");
        fx.write(&format!("topics/b/t{i}.md"), "x\n");
    }
    of("kind = \"files\"\npattern = \"topics/*/*.md\"\nid = { from = \"stem\" }");
    let c = tools::check(&fx.ws).unwrap();
    assert!(c["duplicate_ids"].as_array().unwrap().len() == 5 && c["warnings"].to_string().contains("5 more files or folders"), "{c}");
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
    assert!(err.contains("0003 is created again (first at people.jsonl:3)") && err.contains("two computers"), "{err}");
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

#[test]
fn repeated_section_ids_are_kept_apart_and_reported() {
    let fx = common::fixture();
    // two sections share {#tools}; two others share a plain title; the third
    // {#tools} is nested inside a section, so it closes before its parent
    fx.write(
        "GUIDE.md",
        "# Guide\n\n## Tools {#tools}\n\nFirst text.\n\n## Notes\n\nNote one.\n\n## Tools again {#tools}\n\nSecond text.\n\n## Notes\n\nNote two.\n\n## Outer\n\n### Inner {#tools}\n\nThird text.\n",
    );
    let cfg = fx.read("seogo.toml");
    fx.write(
        "seogo.toml",
        &format!("{cfg}\n[[types]]\nname = \"rule\"\naliases = [\"heading\"]\n[[types.sources]]\nkind = \"sections\"\npath = \"GUIDE.md\"\nlevels = [2, 3]\n"),
    );
    fx.ws.invalidate();
    let body = |id: &str| {
        let r = tools::get(&fx.ws, id, Some("rule"), &[], &["body".into()]).unwrap();
        assert_eq!(r["id"], id, "{r}");
        (r["text"]["body"].as_str().unwrap().to_string(), r["warning"].as_str().unwrap_or_default().to_string())
    };
    // the first section keeps the id and only its own text
    let (first, note) = body("tools");
    assert!(first.contains("First text.") && !first.contains("Second text."), "{first}");
    assert!(note.contains("GUIDE.md:11 repeats the anchor \"tools\" of GUIDE.md:3"), "{note}");
    assert!(note.contains("GUIDE.md:21"), "{note}");
    // the later ones are their own nodes, named by their heading line
    let (second, note) = body("tools@11");
    assert!(second.contains("Second text.") && !second.contains("First text."), "{second}");
    assert!(note.contains("rule \"tools@11\""), "{note}");
    assert!(body("tools@21").0.contains("Third text."));
    assert!(body("Notes@15").0.contains("Note two."));
    assert!(body("Notes").0.contains("Note one."));
    // workspace_check and doctor warn with both places; nothing is an error
    let c = tools::check(&fx.ws).unwrap();
    let dups = c["duplicate_ids"].as_array().unwrap();
    assert_eq!(dups.len(), 3, "{c}");
    assert!(dups.iter().any(|d| d.as_str().unwrap().contains("GUIDE.md:15 repeats the title \"Notes\" of GUIDE.md:7")), "{c}");
    assert!(c["warnings"].to_string().contains("GUIDE.md:11 repeats the anchor"), "{c}");
    assert_eq!(c["ok"], true, "{c}");
    let d = seogo::setup::doctor(&fx.ws);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "duplicate ids").cloned().unwrap_or_default();
    assert_eq!(item["status"], "warn", "{d}");
    assert!(item["detail"].as_str().unwrap().contains("GUIDE.md:11"), "{item}");
    // unique anchors: no warning, no note
    fx.write("GUIDE.md", "# Guide\n\n## Tools {#tools}\n\nFirst text.\n\n## Tools again {#tools-2}\n\nSecond text.\n");
    fx.ws.invalidate();
    assert!(tools::check(&fx.ws).unwrap()["duplicate_ids"].as_array().unwrap().is_empty());
    assert!(tools::get(&fx.ws, "tools", Some("rule"), &[], &[]).unwrap().get("warning").is_none());
}
