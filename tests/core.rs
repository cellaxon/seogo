//! Core graph, lookup, search, relations and bundles.
mod common;
use seogo::tools;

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

#[test]
fn room_bundle_has_active_members_only() {
    let fx = common::fixture();
    let out = tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap();
    assert!(out.starts_with("# Dev room"));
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
