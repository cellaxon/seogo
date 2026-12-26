//! Bundle sizes (`warn_bytes`, `--size`) and rules and docs read when needed.
//! `fixtures/bundles.golden.md` was written by the version before both.
mod common;
use common::Fx;
use seogo::{bundle, setup, tools};
use serde_json::{Value, json};

/// The team fixture with rule sections, a wrapping bundle and a pick bundle.
fn fx() -> Fx {
    fx_with(|c| c)
}

fn fx_with(edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    fx.write("memories/0001/m1.md", "---\nformat: seogo-memory/1\nid: m1\nowner: person:0001\ndate: 2026-01-05\ntags: [\"decisions\"]\nstatus: active\ncreated: 2026-01-05T00:00:00.000Z\nupdated: 2026-01-05T00:00:00.000Z\nsource: \"test\"\n---\nKeeps files plain.\n");
    let mut cfg = fx.read("seogo.toml") + include_str!("fixtures/bundles.toml");
    // the texts as they were before the card; tests/room_card.rs has the others
    for b in ["room", "session", "lounge"] {
        cfg = bundle_line(cfg, b, "layout = \"plain\"");
    }
    let cfg = edit(cfg);
    fx.write("seogo.toml", &cfg);
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

/// Add a line to the first case of the bundle `name`.
fn case_line(cfg: String, name: &str, line: &str) -> String {
    let at = cfg.find(&format!("[[bundles]]\nname = \"{name}\"")).unwrap();
    let head = "[[bundles.cases]]\n";
    let i = at + cfg[at..].find(head).unwrap() + head.len();
    format!("{}{line}\n{}", &cfg[..i], &cfg[i..])
}

/// Add a line to the bundle `name` itself.
fn bundle_line(cfg: String, name: &str, line: &str) -> String {
    let head = format!("[[bundles]]\nname = \"{name}\"\n");
    cfg.replace(&head, &format!("{head}{line}\n"))
}

fn text(fx: &Fx, name: &str, target: &str, people: &[&str], include: &[&str]) -> Result<String, String> {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    tools::bundle(&fx.ws, name, target, &own(people), &own(include))
}

fn sizes(fx: &Fx, name: &str, target: Option<&str>) -> Value {
    let req = bundle::Request { name, target: "", people: &[], include: &[], ..Default::default() };
    tools::bundle_sizes(&fx.ws, name, target, &req).unwrap()
}

/// The bytes of one part of the first target.
fn part(v: &Value, name: &str) -> u64 {
    v["targets"][0]["parts"].as_array().unwrap().iter().find(|p| p["part"] == name).map_or(0, |p| p["bytes"].as_u64().unwrap())
}

fn large(v: &Value) -> Vec<String> {
    v["large_bundles"].as_array().into_iter().flatten().map(|w| w.as_str().unwrap().to_string()).collect()
}

#[test]
fn without_the_new_settings_the_text_is_byte_for_byte_the_same() {
    let fx = fx();
    let mut all = String::new();
    for (name, target, people, include) in [
        ("room", "01", &[][..], &[][..]),
        ("room", "02", &[], &["MEMORY.md"]),
        ("room", "home", &[], &[]),
        ("session", "01", &[], &[]),
        ("session", "home", &[], &[]),
        ("lounge", "01", &[], &[]),
        ("lounge", "01", &["0002", "0001"], &["PROFILE.md"]),
    ] {
        all.push_str(&format!("=== {name} {target}\n{}", text(&fx, name, target, people, include).unwrap_or_else(|e| format!("error: {e}\n"))));
    }
    assert_eq!(all, include_str!("fixtures/bundles.golden.md"));
}

#[test]
fn parts_add_up_to_the_whole_text() {
    let fx = fx_with(|c| case_line(c, "session", "rules_on_demand = [\"House rules\"]").replace("path = \"RULES.md\"", "path = \"RULES.md\"\nlevels = [1, 2]"));
    for (name, target) in [("room", "01"), ("room", "home"), ("session", "01"), ("lounge", "01")] {
        let t = text(&fx, name, target, &[], &[]).unwrap();
        let v = sizes(&fx, name, Some(target));
        let one = &v["targets"][0];
        assert_eq!(one["bytes"], t.len(), "{name} {target}");
        assert_eq!(one["chars"], t.chars().count(), "{name} {target}");
        for unit in ["bytes", "chars"] {
            let sum = |ps: &Value| ps.as_array().unwrap().iter().map(|p| p[unit].as_u64().unwrap()).sum::<u64>();
            assert_eq!(sum(&one["parts"]), one[unit].as_u64().unwrap(), "{name} {target} {unit}: {one}");
            for p in one["parts"].as_array().unwrap().iter().filter(|p| p.get("items").is_some()) {
                assert_eq!(sum(&p["items"]), p[unit].as_u64().unwrap(), "{p}");
            }
        }
    }
    let v = sizes(&fx, "session", Some("01"));
    for p in ["rules", "target", "docs", "memories", "on_demand", "layout"] {
        assert!(part(&v, p) > 0, "{p}: {v}");
    }
    assert!(part(&sizes(&fx, "lounge", Some("01")), "pick_docs") > 0);
    // without a target: every target the bundle has a case for
    let v = sizes(&fx, "room", None);
    let ids: Vec<&str> = v["targets"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"01") && ids.contains(&"02") && ids.contains(&"home"), "{v}");
}

#[test]
fn korean_text_counts_three_bytes_and_one_character() {
    let fx = fx();
    let before = sizes(&fx, "room", Some("01"));
    let mut notes = fx.read("people/0001-ada/NOTES.md");
    notes.push_str(&"\u{AC00}".repeat(100));
    fx.write("people/0001-ada/NOTES.md", &notes);
    let fx = Fx { ws: seogo::store::Workspace::open(fx.root(), None).unwrap(), ..fx };
    let after = sizes(&fx, "room", Some("01"));
    let grew = |unit: &str| after["targets"][0][unit].as_u64().unwrap() - before["targets"][0][unit].as_u64().unwrap();
    assert_eq!((grew("bytes"), grew("chars")), (300, 100));
}

#[test]
fn a_text_over_warn_bytes_is_a_warning_and_never_an_error() {
    // no limit: nothing new in the answer
    let fx = fx();
    let v = tools::check(&fx.ws).unwrap();
    assert!(v.get("large_bundles").is_none(), "{v}");
    let len = text(&fx, "session", "01", &[], &[]).unwrap().len();
    // exactly at the limit: no warning
    let fx = fx_with(|c| bundle_line(c, "session", &format!("warn_bytes = {len}")));
    let v = tools::check(&fx.ws).unwrap();
    assert!(!large(&v).iter().any(|w| w.starts_with("bundle session 01 ")), "{v}");
    assert_eq!(sizes(&fx, "session", Some("01"))["targets"][0]["over"], false);
    // one byte over
    let fx = fx_with(|c| bundle_line(c, "session", &format!("warn_bytes = {}", len - 1)));
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let w = large(&v).into_iter().find(|w| w.starts_with("bundle session 01 ")).unwrap();
    assert!(w.contains(&format!("{len} bytes")) && w.contains(&format!("warn_bytes = {}", len - 1)) && w.contains("--size"), "{w}");
    assert!(v["warnings"].as_array().unwrap().contains(&json!(w)), "{v}");
    let d = setup::doctor(&fx.ws);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "bundle size").unwrap();
    assert_eq!(item["status"], "warn", "{d}");
    // a case has its own limit
    let fx = fx_with(|c| case_line(bundle_line(c, "session", "warn_bytes = 1"), "session", "warn_bytes = 1000000"));
    assert_eq!(large(&tools::check(&fx.ws).unwrap()), Vec::<String>::new());
}

#[test]
fn a_rule_on_demand_is_a_line_that_says_how_to_read_it() {
    let full = text(&fx(), "session", "01", &[], &[]).unwrap();
    let edit = |line: &'static str| fx_with(move |c| case_line(c.replace("rules = [\"talk\", \"Photos\"]", "rules = [\"talk\"]"), "session", line));
    let fx = edit("rules_on_demand = [\"Photos\"]");
    let t = text(&fx, "session", "01", &[], &[]).unwrap();
    assert!(t.contains("Speak one at a time.") && !t.contains("Never change a face."), "{t}");
    // without `about`: the first line that says something (not the table)
    assert!(t.contains("- Photos: Ask before you use a photo of a person. Read: `node_get(id=\"Photos\", type=\"rule\", docs=[\"body\"])`"), "{t}");
    // the call it names gives the whole section
    let v = tools::get(&fx.ws, "Photos", Some("rule"), &[], &["body".into()]).unwrap();
    assert!(v["text"]["body"].as_str().unwrap().contains("Never change a face."), "{v}");
    // everything after the rules is as before
    let room = text(&fx, "room", "01", &[], &[]).unwrap();
    assert!(full.ends_with(&room) && t.ends_with(&room));
    // with `about`, and by anchor: the title stays the heading
    let fx = fx_with(|c| {
        let c = c.replace("rules = [\"talk\", \"Photos\"]", "rules = [\"Photos\"]");
        case_line(c, "session", "rules_on_demand = [{ name = \"talk\", about = \"When two people speak.\" }]")
    });
    let t = text(&fx, "session", "01", &[], &[]).unwrap();
    assert!(t.contains("- Talking: When two people speak. Read: `node_get(id=\"talk\", type=\"rule\", docs=[\"body\"])`"), "{t}");
}

#[test]
fn a_doc_on_demand_is_a_line_per_member_and_include_loads_it() {
    let fx = fx_with(|c| case_line(c.replace("docs = [\"PROFILE.md\", \"NOTES.md\"]", "docs = [\"PROFILE.md\"]"), "room", "docs_on_demand = [\"NOTES.md\"]"));
    let t = text(&fx, "room", "01", &[], &[]).unwrap();
    assert!(!t.contains("## NOTES.md"), "{t}");
    assert!(t.contains("- NOTES.md: Likes tea. Read: `node_get(id=\"0001\", type=\"person\", docs=[\"NOTES.md\"])`"), "{t}");
    assert!(t.contains("node_get(id=\"0002\""), "{t}");
    let t = text(&fx, "room", "01", &["0001"], &["NOTES.md"]).unwrap();
    assert!(t.contains("## NOTES.md\n\n# Notes") && !t.contains("Read when needed"), "{t}");
    let e = text(&fx, "room", "01", &[], &["OTHER.md"]).unwrap_err();
    assert!(e.contains("MEMORY.md, NOTES.md"), "{e}");
    // `require_docs` looks at a doc that is only named too
    fx.write("people/0001-ada/NOTES.md", "\n");
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let t = tools::bundle(&ws, "room", "01", &[], &[]).unwrap();
    assert!(t.contains("## Read when needed\n\n- (NOTES.md of this person is missing or empty)"), "{t}");
}

#[test]
fn wrong_settings_are_refused() {
    for (line, want) in [
        ("warn_bytes = 0", "more than 0"),
        ("rules_on_demand = [\"talk\"]", "both rules and rules_on_demand"),
        ("rules_on_demand = [{ name = \"x\", when = \"y\" }]", "unknown field `when`"),
        ("rules_on_demand = [1]", "a name or a table"),
    ] {
        let fx = common::fixture();
        let cfg = case_line(fx.read("seogo.toml") + include_str!("fixtures/bundles.toml"), "session", line);
        fx.write("seogo.toml", &cfg);
        let e = seogo::store::Workspace::open(fx.root(), None).and_then(|w| w.config().map(|_| ())).unwrap_err();
        assert!(e.contains(want), "{line}: {e}");
    }
    // a rule that does not exist fails like one in `rules`
    let fx = fx_with(|c| case_line(c, "session", "rules_on_demand = [\"nothing here\"]"));
    assert!(text(&fx, "session", "01", &[], &[]).unwrap_err().contains("nothing here"));
}

fn unlisted(fx: &Fx) -> Vec<String> {
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let w: Vec<String> = v["unlisted_rules"].as_array().into_iter().flatten().map(|w| w.as_str().unwrap().to_string()).collect();
    for x in &w {
        assert!(v["warnings"].as_array().unwrap().contains(&json!(x)), "{v}");
    }
    w
}

#[test]
fn a_rule_with_an_anchor_that_no_bundle_shows_is_named() {
    // every section with an anchor is shown; one without an anchor is never named
    let only_talk = |c: String| c.replace("rules = [\"talk\", \"Photos\"]", "rules = [\"talk\"]");
    assert_eq!(unlisted(&fx_with(only_talk)), Vec::<String>::new());
    let only_photos = |c: String| c.replace("rules = [\"talk\", \"Photos\"]", "rules = [\"Photos\"]");
    let fx = fx_with(only_photos);
    let w = unlisted(&fx);
    assert!(w.len() == 1 && w[0].starts_with("RULES.md: ") && w[0].contains("\"talk\" (line 5)") && !w[0].contains("Photos"), "{w:?}");
    let d = setup::doctor(&fx.ws);
    assert!(d["items"].as_array().unwrap().iter().any(|i| i["check"] == "unlisted rules" && i["status"] == "warn"), "{d}");
    // named to be read when needed is enough
    let fx = fx_with(|c| case_line(only_photos(c), "session", "rules_on_demand = [\"talk\"]"));
    assert_eq!(unlisted(&fx), Vec::<String>::new());
    // left out on purpose
    let skip = |c: String, ids: &str| c.replace("path = \"RULES.md\"", &format!("path = \"RULES.md\"\nnot_in_bundles = [{ids}]"));
    assert_eq!(unlisted(&fx_with(|c| skip(only_photos(c), "\"talk\""))), Vec::<String>::new());
    // a list that is out of date says so
    let w = unlisted(&fx_with(|c| skip(only_photos(c), "\"talk\", \"Photos\", \"gone\"")));
    assert!(w.len() == 2 && w[0].contains("\"Photos\", but a bundle shows it") && w[1].contains("\"gone\", but RULES.md has no such section"), "{w:?}");
    // no bundle shows any section of the type: these are not rules of bundles
    assert_eq!(unlisted(&fx_with(|c| c.replace("rules = [\"talk\", \"Photos\"]", "rules = []"))), Vec::<String>::new());
}

#[test]
fn a_new_file_of_rules_is_named_and_the_sections_of_seogo_are_not() {
    // a second file of the type "rule", from which no bundle takes anything yet
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    fx.write(
        "AGENTS.md",
        &format!("{}\n## Our words {{#words}}\n\nPlain ones.\n\n## Our dates {{#dates}}\n\nWith the year.\n", seogo::agents::render_template()),
    );
    let source = "path = \"RULES.md\"\n[[types.sources]]\nkind = \"sections\"\npath = \"AGENTS.md\"";
    let base = fx.read("seogo.toml") + &include_str!("fixtures/bundles.toml").replace("path = \"RULES.md\"", source);
    let open = |rules: &str| {
        fx.write("seogo.toml", &base.replace("rules = [\"talk\", \"Photos\"]", rules));
        let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
        let v = tools::check(&ws).unwrap();
        v["unlisted_rules"].as_array().into_iter().flatten().map(|w| w.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let w = open("rules = [\"talk\", \"Photos\"]");
    assert!(w.len() == 1 && w[0].contains("\"words\"") && w[0].contains("\"dates\"") && !w[0].contains("seogo-"), "{w:?}");
    let w = open("rules = [\"talk\", \"Photos\", \"words\"]");
    assert!(w.len() == 1 && w[0].starts_with("AGENTS.md: ") && w[0].contains("\"dates\"") && !w[0].contains("words") && !w[0].contains("seogo-"), "{w:?}");
}

#[test]
fn a_section_inside_a_shown_one_is_shown_with_it() {
    let fx = fx_with(|c| {
        c.replace("rules = [\"talk\", \"Photos\"]", "rules = [\"House rules\"]").replace("path = \"RULES.md\"", "path = \"RULES.md\"\nlevels = [1, 2]")
    });
    assert!(text(&fx, "session", "01", &[], &[]).unwrap().contains("Speak one at a time."));
    assert_eq!(unlisted(&fx), Vec::<String>::new());
}

/// A bundle that is not meant for a node is no error of `seogo check`, also when a bundle around it is.
#[test]
fn a_room_that_a_bundle_has_no_case_for_is_left_out() {
    let some = "\n[[bundles]]\nname = \"some\"\ntarget = \"room\"\n[[bundles.cases]]\nwhen = { id = \"01\" }\nfooter = \"x\"\n";
    let around = "\n[[bundles]]\nname = \"around\"\ntarget = \"room\"\nwrap = \"some\"\n[[bundles.cases]]\nfooter = \"y\"\n";
    let fx = fx_with(|c| c + some + around);
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v:#}");
    for name in ["some", "around"] {
        let v = sizes(&fx, name, None);
        assert_eq!(v["targets"].as_array().unwrap().len(), 1, "{v:#}");
        assert!(text(&fx, name, "02", &[], &[]).unwrap_err().contains("no case for room"), "{name}");
    }
}
