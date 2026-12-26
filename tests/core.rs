//! Core graph, lookup, search, relations and bundles.
mod common;
use seogo::{tools, util};

#[test]
fn check_passes_on_fixture() {
    let fx = common::fixture();
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["wiki_lint_findings"].as_u64().unwrap() > 0);
}

#[test]
fn lookup_by_alias_and_korean_name() {
    let fx = common::fixture();
    let v = tools::get(&fx.ws, "Ada Lovelace", Some("person"), &[], &[]).unwrap();
    assert_eq!(v["id"], "0001");
    let v = tools::get(&fx.ws, "\u{AE40}\u{BCF4}\u{B77C}", None, &[], &[]).unwrap();
    assert_eq!(v["id"], "0002");
    let v = tools::get(&fx.ws, "0004", None, &[], &[]).unwrap();
    assert_eq!(v["fields"]["status"], "left");
}

#[test]
fn search_finds_passages() {
    let fx = common::fixture();
    let v = tools::search(&fx.ws, "analytical engine", None, None, 5).unwrap();
    let s = v.to_string();
    assert!(s.contains("0001"), "{s}");
}

/// Nothing found and nothing of that kind to look in are two answers.
#[test]
fn search_in_a_type_that_there_is_not() {
    let fx = common::fixture();
    let e = tools::search(&fx.ws, "analytical engine", Some("persons"), None, 5).unwrap_err();
    assert!(e.contains("unknown type \"persons\"") && e.contains("person, "), "{e}");
    // every one that the settings name can be asked, also one without a node
    let known: Vec<String> = fx.ws.config().unwrap().types.iter().map(|t| t.name.clone()).chain(["memory".into(), "resource".into()]).collect();
    for t in known {
        assert!(tools::search(&fx.ws, "no such words", Some(&t), None, 5).unwrap()["count"] == 0, "{t}");
    }
}

#[test]
fn room_bundle_has_active_members_only() {
    let fx = common::fixture();
    let out = tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap();
    assert!(out.starts_with("# Room card: Dev\n") && out.contains("\n\n# Dev room\n"), "{out}");
    assert!(out.contains("# 🦊 [Dev·Lead] Ada Lovelace (0001-ada)"));
    assert!(out.contains("Likes tea."));
    assert!(out.trim_end().ends_with("room ready"));
    let ops = tools::bundle(&fx.ws, "room", "Ops", &[], &[]).unwrap();
    assert!(ops.contains("Cy Young") && !ops.contains("(0004-dee)"));
    let home = tools::bundle(&fx.ws, "room", "Home", &[], &[]).unwrap();
    assert!(home.contains("# 0001") && home.contains("home ready"));
}

#[test]
fn bundle_refuses_when_room_file_disagrees() {
    let fx = common::fixture();
    let t = fx.read("rooms/01-dev.md").lines().filter(|l| !l.contains("0002-bora")).map(|l| format!("{l}\n")).collect::<String>();
    fx.write("rooms/01-dev.md", &t);
    let e = tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap_err();
    assert!(e.contains("regenerate"), "{e}");
}

#[test]
fn refreshes_after_file_change() {
    let fx = common::fixture();
    let a = tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.write("people/0001-ada/NOTES.md", "# Notes\n\nLikes coffee now, a longer line.\n");
    let b = tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap();
    assert_ne!(a, b);
    assert!(b.contains("Likes coffee now"));
}

#[test]
fn related_follows_relations() {
    let fx = common::fixture();
    let v = tools::related(&fx.ws, "0001", None, Some("in_room"), 1).unwrap();
    assert!(v.to_string().contains("\"01\""), "{v}");
}

/// Leaving out [write] or [permissions] gives the documented defaults, not
/// empty strings.
#[test]
fn omitted_tables_get_their_documented_defaults() {
    let cfg: seogo::config::Config = toml::from_str("schema_version = 1\n").unwrap();
    assert_eq!(cfg.write.audit_log, ".seogo/local/audit.jsonl");
    assert_eq!(cfg.permissions.default_role, "reader");
    assert_eq!(cfg.permissions.approval, "terminal");
    let d = seogo::config::Config::default();
    assert_eq!(d.write.audit_log, ".seogo/local/audit.jsonl");
    assert_eq!(d.permissions.approval, "terminal");
}

#[test]
fn civil_dates_round_trip() {
    for days in [-800_000i64, -1, 0, 59, 60, 11_016, 20_000, 2_932_896] {
        let (y, m, d) = seogo::util::civil(days);
        assert_eq!(seogo::util::days_from_civil(y, m as i64, d as i64), days, "{y}-{m}-{d}");
    }
}

/// workspaces with the same folder name get different autostart tasks.
#[test]
fn task_names_differ_for_same_folder_names() {
    let a = seogo::util::task_name(std::path::Path::new("/a/team ws"));
    let b = seogo::util::task_name(std::path::Path::new("/b/team ws"));
    assert_ne!(a, b);
    assert!(a.starts_with("seogo-team_ws-") && a.len() == "seogo-team_ws-".len() + 6, "{a}");
}

/// Dates are real calendar days (leap years included).
#[test]
fn dates_are_calendar_days() {
    for ok in ["2026-01-31", "2024-02-29", "2000-02-29", "2026-12-31"] {
        assert!(seogo::util::is_date(ok), "{ok}");
    }
    for bad in ["2026-02-31", "2026-02-29", "1900-02-29", "2026-04-31", "2026-13-01", "2026-00-10", "2026-1-01"] {
        assert!(!seogo::util::is_date(bad), "{bad}");
    }
}

/// A new id in a file path (`people/{id}/`) is masked like the id in the
/// content, so the dry run and the confirmed call get the same code.
#[test]
fn confirmation_codes_ignore_new_ids_in_paths() {
    let dir = tempfile::tempdir().unwrap();
    let code = |id: &str| {
        let mut p = seogo::txn::Plan::default();
        p.put(dir.path(), &format!("people/{id}/PROFILE.md"), Some(format!("id: {id}\n").into_bytes())).unwrap();
        p.volatile(id);
        p.confirm_token()
    };
    assert_eq!(code("01AAAAAAAAAAAAAAAAAAAAAAAA"), code("01BBBBBBBBBBBBBBBBBBBBBBBB"));
}

/// client.toml is looked up only inside the repository, and a token file
/// must hold a token (never arbitrary text).
#[test]
fn client_lookup_stops_at_the_repository_and_tokens_are_checked() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join(".seogo")).unwrap();
    std::fs::write(d.path().join(".seogo/client.toml"), "workspace = \".\"\n").unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    assert!(seogo::client::find(&repo.join("sub")).unwrap().is_none(), "a file above the repository is ignored");
    let t = d.path().join("tok");
    std::fs::write(&t, "0123456789abcdef0123\n").unwrap();
    assert_eq!(seogo::client::read_token(t.to_str().unwrap()).as_deref(), Some("0123456789abcdef0123"));
    std::fs::write(&t, "[remote]\nurl = https://example.com\n").unwrap();
    assert!(seogo::client::read_token(t.to_str().unwrap()).is_none());
}

/// The managed block is replaced in place: lines outside it, their line
/// ends and blank lines stay byte for byte.
#[test]
fn managed_block_leaves_the_rest_of_the_file_alone() {
    use seogo::gitfiles::{BEGIN, END, with_block};
    let lines = vec!["/a merge=union".to_string()];
    let crlf = format!("*.psd binary\r\n\r\n\r\n{BEGIN}\r\n/old\r\n{END}\r\n# tail\r\n\r\n");
    let out = with_block(&crlf, &lines).unwrap();
    assert_eq!(out, format!("*.psd binary\r\n\r\n\r\n{BEGIN}\r\n/a merge=union\r\n{END}\r\n# tail\r\n\r\n"));
    assert_eq!(with_block(&out, &lines).unwrap(), out, "stable");
    let appended = with_block("x\n", &lines).unwrap();
    assert_eq!(appended, format!("x\n\n{BEGIN}\n/a merge=union\n{END}\n"));
    assert_eq!(with_block(&appended, &[]).unwrap(), "x\n");
    assert_eq!(with_block("", &lines).unwrap(), format!("{BEGIN}\n/a merge=union\n{END}\n"));
}

/// The fixture plus a `team` type read from the same room files, so team 01
/// and room 01 share an id and a title ("Dev room"), and an `in_team` relation.
fn fixture_with_teams() -> (common::Fx, seogo::store::Workspace) {
    let fx = common::fixture();
    let team = r#"[[types]]
name = "team"
label = "{team_name}"
aliases = ["team_name", "title"]
[[types.sources]]
kind = "files"
pattern = "rooms/*.md"
id = { from = "stem", pattern = '^(\d\d)-' }
extract = [{ field = "team_name", pattern = '^- Room name:\s*(.+)$' }, { field = "title", pattern = '\A# (.+)$' }]

[[relations]]
kind = "field"
name = "in_team"
from = "person"
to = "team"
field = "team"
from_where = { field = "status", eq = "active" }

"#;
    let room_extract = r#"extract = [{ field = "room_name", pattern = '^- Room name:\s*(.+)$' }]"#;
    let cfg = fx
        .read("seogo.toml")
        .replacen("[[relations]]\n", &format!("{team}[[relations]]\n"), 1)
        .replacen("aliases = [\"room_name\"]", "aliases = [\"room_name\", \"title\"]", 1)
        .replacen(room_extract, &room_extract.replace("]", r#", { field = "title", pattern = '\A# (.+)$' }]"#), 1);
    fx.write("seogo.toml", &cfg);
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    (fx, ws)
}

/// An id or a name two types share is an error that lists both candidates
/// and asks for `type`; with `type` the lookup is exact.
#[test]
fn shared_id_or_name_needs_a_type() {
    let (_fx, ws) = fixture_with_teams();
    for key in ["01", "Dev room", "dev room"] {
        let e = tools::get(&ws, key, None, &[], &[]).unwrap_err();
        assert!(e.message.contains("is ambiguous") && e.message.contains("give type (room or team)"), "{}", e.message);
        assert_eq!(e.hint.as_deref(), Some("call again with type set to one of: room, team"));
        let c: Vec<(&str, &str)> = e.candidates.iter().map(|c| (c["type"].as_str().unwrap(), c["id"].as_str().unwrap())).collect();
        assert_eq!(c, [("room", "01"), ("team", "01")], "{key}");
        for ty in ["room", "team"] {
            let v = tools::get(&ws, key, Some(ty), &[], &[]).unwrap();
            assert_eq!((v["type"].as_str(), v["id"].as_str()), (Some(ty), Some("01")), "{key} {ty}");
        }
    }
    // several ids, and node_related, refuse the same way
    let e = tools::get_many(&ws, &["01".into()], None, None, &[], &[], 10).unwrap_err();
    assert_eq!(e.candidates.len(), 2, "{}", e.message);
    let e = tools::related(&ws, "Dev room", None, None, 1).unwrap_err();
    assert_eq!(e.candidates.len(), 2, "{}", e.message);
    assert_eq!(tools::related(&ws, "Dev room", Some("team"), None, 1).unwrap()["from"]["type"], "team");
    // a write target is refused the same way (it takes `type` too)
    let e = seogo::bundle::resolve_exact(&ws.snapshot().unwrap().graph, "01", &[]).unwrap_err();
    assert!(e.contains("give type (room or team)"), "{e}");
    // ids only one type has still resolve without a type
    assert_eq!(tools::get(&ws, "home", None, &[], &[]).unwrap()["type"], "room");
    assert_eq!(tools::get(&ws, "0001", None, &[], &[]).unwrap()["type"], "person");
}

/// An exact id shared by two types is ambiguous even when only one of them
/// also has it as an alias (a resource has no aliases).
#[test]
fn shared_exact_id_does_not_fall_through() {
    let fx = common::fixture();
    fx.write(
        "resources.jsonl",
        "{\"date\": \"2026-01-01\", \"op\": \"register\", \"id\": \"01\", \"owner\": \"0001\", \"owner_type\": \"person\", \"kind\": \"avatar\", \"path\": \"media/a.jpg\", \"sha256\": \"x\", \"bytes\": 1, \"mime\": \"image/jpeg\", \"description\": \"\", \"mode\": \"link\"}\n",
    );
    let e = tools::get(&fx.ws, "01", None, &[], &[]).unwrap_err();
    let c: Vec<&str> = e.candidates.iter().map(|c| c["type"].as_str().unwrap()).collect();
    assert_eq!(c, ["room", "resource"], "{}", e.message);
    assert_eq!(tools::get(&fx.ws, "01", Some("resource"), &[], &[]).unwrap()["type"], "resource");
}

/// A partial name several nodes of one type match asks for an id, not a type.
#[test]
fn partial_name_of_one_type_asks_for_an_id() {
    let fx = common::fixture();
    let e = tools::get(&fx.ws, "o", Some("person"), &[], &[]).unwrap_err();
    assert!(e.candidates.len() > 1 && e.candidates.iter().all(|c| c["type"] == "person"), "{}", e.message);
    assert_eq!(e.hint.as_deref(), Some("call again with the id of one candidate"));
    assert!(e.message.contains("use the id of one"), "{}", e.message);
}

/// `related_type` keeps only nodes of that type; the walk still passes
/// through others. Without it the answer is unchanged.
#[test]
fn related_type_filters_the_answer() {
    let (_fx, ws) = fixture_with_teams();
    let all = tools::related(&ws, "0001", None, None, 1).unwrap();
    let types: std::collections::BTreeSet<&str> = all["related"].as_array().unwrap().iter().map(|r| r["type"].as_str().unwrap()).collect();
    assert!(types.contains("room") && types.contains("team"), "{all}");
    assert_eq!(all, tools::related_of_type(&ws, "0001", None, None, 1, None).unwrap());

    let teams = tools::related_of_type(&ws, "0001", None, None, 1, Some("team")).unwrap();
    let r = teams["related"].as_array().unwrap();
    assert_eq!(teams["count"], 1, "{teams}");
    assert_eq!((r[0]["type"].as_str(), r[0]["id"].as_str(), r[0]["via_type"].as_str()), (Some("team"), Some("01"), Some("person")));

    // depth 2: other people reached through rooms and teams, and only people
    let people = tools::related_of_type(&ws, "0001", None, None, 2, Some("person")).unwrap();
    let r = people["related"].as_array().unwrap();
    assert!(!r.is_empty() && r.iter().all(|x| x["type"] == "person" && x["depth"] == 2), "{people}");
    assert!(r.iter().any(|x| x["id"] == "0002"), "{people}");
    assert!(r.iter().all(|x| x["id"] != "0001"), "{people}");

    let e = tools::related_of_type(&ws, "0001", None, None, 1, Some("nope")).unwrap_err();
    assert!(e.message.contains("unknown type \"nope\""), "{}", e.message);
}

/// A kept regex is the one its pattern makes, and a bad pattern says the same.
#[test]
fn a_kept_regex_finds_what_a_new_one_finds() {
    let text = "a1 b22\n- Emoji: x\n**wide** [l](t.md)\nteams/01-dev.md";
    let patterns = [r"^(\S+) ", r"(?m)^- Emoji:\s*(.+)$", r"\d+", r"\[[^\]]*\]\(([^)\s]+)\)", "", "(", r"[z-a]", r"(?i)WIDE"];
    // twice: made, then kept
    for p in patterns.iter().chain(&patterns) {
        match (util::regex(p), regex::Regex::new(p)) {
            (Ok(kept), Ok(new)) => {
                let all = |r: &regex::Regex| r.captures_iter(text).map(|c| c.iter().map(|m| m.map(|m| m.range())).collect()).collect::<Vec<Vec<_>>>();
                assert_eq!((kept.as_str(), all(&kept)), (new.as_str(), all(&new)), "{p}");
            }
            (Err(kept), Err(new)) => assert_eq!(kept.to_string(), new.to_string()),
            (kept, new) => panic!("{p}: {kept:?} {new:?}"),
        }
    }
    // more patterns than are kept, and one from before that
    for n in 0..1100 {
        assert!(util::regex(&format!("^x{n}$")).unwrap().is_match(&format!("x{n}")));
    }
    assert!(util::regex(r"^(\S+) ").unwrap().is_match("a b"));
    for g in ["teams/0[1-8]-*.md", "a/**/b?.md", "x[!0-9].md", "a.b"] {
        assert_eq!(util::glob(g).unwrap().as_str(), util::glob_regex(g).unwrap().as_str());
    }
    assert!(!util::glob("a.b").unwrap().is_match("axb") && util::glob("a/**/b?.md").unwrap().is_match("a/c/d/b1.md"));
}

/// Patterns come from the settings: a changed one counts at once, and so does
/// the old one when it comes back.
#[test]
fn a_changed_pattern_in_the_settings_counts_at_once() {
    let fx = common::fixture();
    let emoji = || {
        let s = fx.ws.snapshot().unwrap();
        let n = &s.graph.nodes[s.graph.node("person", "0001").unwrap()];
        n.get_str("emoji")
    };
    let (cfg, before) = (fx.read("seogo.toml"), emoji());
    let old = r"'^- Emoji:\s*(.+)$'";
    assert!(!before.is_empty() && cfg.contains(old));
    fx.write("seogo.toml", &cfg.replace(old, r"'^- (Emoji:.+)$'"));
    assert_eq!(emoji(), format!("Emoji: {before}"));
    fx.write("seogo.toml", &cfg);
    assert_eq!(emoji(), before);
}
