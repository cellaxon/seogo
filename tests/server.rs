//! Server: init, HTTP health/bundle, duplicate start, scheduler, commit.
mod common;
use seogo::{client, schedule, server, tools, write};
use std::process::Command;
use std::time::Duration;

#[test]
fn init_generates_valid_configs() {
    for (preset, access, rooms) in [("notes", "read-only", ""), ("personas", "memory", ""), ("personas", "full", "Ops, HR"), ("wiki", "full", "")] {
        let d = tempfile::tempdir().unwrap();
        // for people: the language, and no first person (tests/first_use.rs has one)
        let person = if preset == "personas" { "en\nno\n" } else { "" };
        let mut answers = format!("{preset}\n{person}{access}\n");
        if access == "full" {
            answers.push_str(&format!("{rooms}\nyes\n"));
        }
        if access != "read-only" && preset != "wiki" {
            answers.push_str("sqlite\n");
        }
        answers.push_str("47999\n");
        let mut input = std::io::Cursor::new(answers.into_bytes());
        let mut out = Vec::new();
        let p = server::init_with(d.path(), &mut input, &mut out).unwrap_or_else(|e| panic!("{preset}/{access}: {e}"));
        let cfg = seogo::config::Config::load(&p).unwrap();
        assert_eq!(cfg.server.port, 47999);
        assert_eq!(cfg.persona.types, if preset == "personas" { vec!["person"] } else { vec![] });
        match access {
            "read-only" => assert!(cfg.memory.is_none() && !cfg.write.enabled),
            "memory" => assert!(!cfg.memory.as_ref().unwrap().read_only && !cfg.write.enabled),
            _ => assert!(cfg.write.enabled || preset == "wiki"),
        }
        if !rooms.is_empty() {
            assert_eq!(cfg.permissions.rooms.len(), 2);
            assert!(cfg.permissions.require_room && cfg.permissions.confirm.contains(&"node_end".to_string()));
        }
        assert_eq!(cfg.schema_version, Some(seogo::config::SCHEMA_VERSION));
        // `seogo setup` works right after `seogo init`
        let s = seogo::setup::load(d.path()).unwrap().expect("init writes .seogo/setup.toml");
        assert!(s.server.autostart && s.server.port == Some(47999) && s.agents.is_some());
        assert_eq!(s.rooms, cfg.permissions.rooms.iter().map(|r| r.room.clone()).collect::<Vec<_>>(), "each room that writes gets a token");
        assert!(std::fs::read_to_string(d.path().join(".gitignore")).unwrap().contains("/.seogo/local/"), "per-PC state is ignored");
        assert!(server::init_with(d.path(), &mut std::io::Cursor::new(Vec::new()), &mut Vec::new()).is_err(), "never overwrites");
    }
}

/// A setup.toml that is already there (a folder taken over from another PC) is kept.
#[test]
fn init_keeps_a_setup_file() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join(".seogo")).unwrap();
    std::fs::write(d.path().join(".seogo/setup.toml"), "schema_version = 1\n").unwrap();
    server::init_with(d.path(), &mut std::io::Cursor::new(Vec::new()), &mut Vec::new()).unwrap();
    assert_eq!(std::fs::read_to_string(d.path().join(".seogo/setup.toml")).unwrap(), "schema_version = 1\n");
}

#[test]
fn scheduler_due_window() {
    let at = schedule::parse_hhmm("23:30").unwrap();
    assert!(schedule::parse_hhmm("24:00").is_err());
    // 2026-01-01 14:31 UTC = 23:31 at UTC+9
    let t = 1_767_277_860;
    assert_eq!(schedule::due(t, 9, at, 120, None).as_deref(), Some("2026-01-01"));
    assert_eq!(schedule::due(t, 9, at, 120, Some("2026-01-01")), None, "once a day");
    assert_eq!(schedule::due(t - 3600, 9, at, 120, None), None, "not yet");
    assert_eq!(schedule::due(t, 0, at, 120, None), None, "other time zone");
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn git_repo(fx: &common::Fx) {
    let r = fx.root();
    git(r, &["init", "-q", "-b", "work"]);
    git(r, &["config", "user.name", "Test"]);
    git(r, &["config", "user.email", "test@example.com"]);
    git(r, &["config", "core.autocrlf", "false"]);
    std::fs::write(r.join(".gitignore"), ".seogo/\n").unwrap();
    git(r, &["add", "-A"]);
    git(r, &["commit", "-q", "-m", "init"]);
}

#[test]
fn commit_only_seogo_changes_and_skips_hand_edits() {
    let fx = common::fixture();
    git_repo(&fx);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({"NOTES.md": "# Notes\n\nseogo wrote this.\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    let docs = serde_json::json!({"NOTES.md": "# Notes\n\nseogo wrote this too.\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0003", None, serde_json::Map::new(), docs, &o).unwrap();
    let m = tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "0002", text: "Prefers mornings.", source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(&fx.ws, &c, "memory_add", "0002", &[m["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
    // a person edits one of the files afterwards, and an unrelated file
    fx.write("people/0003-cy/NOTES.md", "# Notes\n\nedited by hand\n");
    fx.write("rooms/02-ops.md", &(fx.read("rooms/02-ops.md") + "\nhand note\n"));
    let dry = write::commit(&fx.ws, true).unwrap();
    let mem = format!("memories/0002/{}.md", m["item"]["id"].as_str().unwrap());
    assert_eq!(dry["files"], serde_json::json!([mem, "people/0001-ada/NOTES.md"]), "{dry}");
    assert_eq!(dry["skipped"][0]["path"], "people/0003-cy/NOTES.md");
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["commit"].is_string(), "{r}");
    assert_eq!(r["pushed"], false);
    let files = git(fx.root(), &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files.lines().collect::<Vec<_>>(), vec![mem.as_str(), "people/0001-ada/NOTES.md"]);
    let msg = git(fx.root(), &["log", "-1", "--format=%B"]);
    assert!(msg.contains("Co-Authored-By: seogo") && msg.contains("node_update"), "{msg}");
    // hand edits stay uncommitted
    let st = git(fx.root(), &["status", "--porcelain"]);
    assert!(st.contains("people/0003-cy/NOTES.md") && st.contains("rooms/02-ops.md"), "{st}");
    // nothing new -> no commit
    assert!(write::commit(&fx.ws, false).unwrap()["commit"].is_null());
}

#[test]
fn commit_refuses_during_merge_or_detached_head() {
    let fx = common::fixture();
    git_repo(&fx);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({"NOTES.md": "x\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    git(fx.root(), &["checkout", "-q", "--detach", &head]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("detached"));
}

#[test]
fn scheduled_commit_runs_once_and_logs() {
    let fx = common::fixture();
    git_repo(&fx);
    assert!(schedule::tick(&fx.ws, seogo::util::now_secs()).is_none(), "off; turned on below while the workspace is open");
    let cfg = fx.read("seogo.toml").replace("[commit]\n", "[commit]\nschedule = { enabled = true, at = \"00:00\", window_minutes = 1440 }\n");
    fx.write("seogo.toml", &cfg);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({"NOTES.md": "scheduled\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    let now = seogo::util::now_secs();
    let r = schedule::tick(&fx.ws, now).expect("due");
    assert!(r["commit"].is_string(), "{r}");
    assert!(schedule::tick(&fx.ws, now).is_none(), "only once per day");
    assert!(fx.read(".seogo/local/audit.jsonl").contains("scheduled_commit"));
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
fn http_server_health_bundle_and_single_instance() {
    let fx = common::fixture();
    // instance locks go to the test's own state folder (common::isolate_state)
    let cfg = fx.ws.config().unwrap();
    let start = || {
        let (port, root) = (free_port(), fx.root().to_path_buf());
        let server = std::thread::spawn(move || server::run(seogo::store::Workspace::open(&root, None).unwrap(), true, Some(port)));
        while !server.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
            // only this server knows the token
            if let Some(t) = client::read_token(&cfg.server.token_file)
                && let Ok((200, _)) = client::get(port, &format!("/health/{t}"), Duration::from_millis(200), Duration::from_secs(5))
            {
                return Some((port, t));
            }
        }
        None
    };
    // another test may take the free port first: then this server ends
    let (port, token) = (0..5).find_map(|_| start()).expect("server did not start");
    let (code, body) = client::get(port, &format!("/health/{token}"), Duration::from_secs(1), Duration::from_secs(5)).unwrap();
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"ok\":true"), "{body}");
    let (code, _) = client::get(port, "/health/wrong-token", Duration::from_secs(1), Duration::from_secs(5)).unwrap();
    assert_eq!(code, 404);
    // the server returns exactly what the files give
    let q = client::BundleQuery { name: "room", target: "Dev", people: &[], include: &[] };
    let from_server = client::bundle_from_server(port, &token, fx.root(), &q).unwrap();
    assert_eq!(from_server, tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap());
    // another workspace is refused (the CLI then reads files itself)
    assert!(client::bundle_from_server(port, &token, fx.dir.path(), &q).is_err());
    // a second server for the same workspace refuses to start
    let ws2 = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let e = server::run(ws2, true, Some(free_port())).unwrap_err();
    assert!(e.contains("already running"), "{e}");
}

// ------------------------------------------------------------------ commit safety

fn notes(fx: &common::Fx, id: &str, text: &str) {
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({ "NOTES.md": text }).as_object().unwrap().clone();
    write::node_update(&fx.ws, id, None, serde_json::Map::new(), docs, &o).unwrap();
}

#[test]
fn commit_never_takes_earlier_hand_changes() {
    let fx = common::fixture();
    git_repo(&fx);
    // a person adds an event by hand and does not commit it
    let hand = r#"{"date": "2026-01-03", "op": "change", "id": "0001", "name": "Ada King"}"#;
    fx.write("people.jsonl", &(fx.read("people.jsonl") + hand + "\n"));
    // seogo then appends its own event to the same file
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_suspend", dry_run: false, confirm: None, date: None };
    write::node_suspend(&fx.ws, "0003", None, "leave of absence", false, &o).unwrap();
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["files"].as_array().unwrap().is_empty(), "{r}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("before seogo"), "{r}");
    assert!(git(fx.root(), &["status", "--porcelain"]).contains("people.jsonl"));
}

#[test]
fn skipped_files_are_retried_later() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    notes(&fx, "0003", "other\n");
    fx.write("people/0001-ada/NOTES.md", "hand\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0003-cy/NOTES.md"]), "{r}");
    assert_eq!(r["skipped"].as_array().unwrap().len(), 1, "{r}");
    // the person puts seogo's text back: the next run commits it
    fx.write("people/0001-ada/NOTES.md", "seogo\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
}

#[test]
fn failed_commit_leaves_the_index_clean() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    let m = tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "0002", text: "Prefers mornings.", source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0002", &[m["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
    let hooks = fx.root().join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(hooks.join("pre-commit"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let e = write::commit(&fx.ws, false).unwrap_err();
    assert!(e.contains("failed (exit 1)"), "git's exit code is reported: {e}");
    assert_eq!(git(fx.root(), &["diff", "--cached", "--name-only"]), "", "index untouched");
    // after the hook is fixed the same changes are committed
    std::fs::remove_file(hooks.join("pre-commit")).unwrap();
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
}

#[test]
fn replaced_audit_log_is_read_from_the_start() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "one\n");
    notes(&fx, "0003", "two\n");
    write::commit(&fx.ws, false).unwrap();
    // the log is rotated: a fresh file with one new entry
    std::fs::remove_file(fx.root().join(".seogo/local/audit.jsonl")).unwrap();
    notes(&fx, "0001", "three\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
}

#[test]
fn rolled_back_writes_are_not_reported() {
    let fx = common::fixture();
    git_repo(&fx);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    // a second lead breaks a check -> rolled back
    seogo::txn::fault::set("check_after_write");
    let f = serde_json::json!({"lead": true}).as_object().unwrap().clone();
    assert!(write::node_update(&fx.ws, "0002", None, f, serde_json::Map::new(), &o).is_err());
    let r = write::commit(&fx.ws, true).unwrap();
    assert_eq!(r["skipped"], serde_json::json!([]), "{r}");
}

/// positions are remembered by audit entry id; files someone already
/// committed are not candidates; state lives in .seogo/local.
#[test]
fn commit_tracks_audit_ids_and_git_status() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "one\n");
    let log = fx.read(".seogo/local/audit.jsonl");
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    let id = last["id"].as_str().unwrap().to_string();
    assert!(seogo::util::is_ulid(&id), "{id}");
    write::commit(&fx.ws, false).unwrap();
    let st: serde_json::Value = serde_json::from_str(&fx.read(".seogo/local/commit-state.json")).unwrap();
    assert_eq!(st["last_id"], id.as_str());
    // seogo writes, then a person commits that file by hand: nothing to do, no error
    notes(&fx, "0003", "two\n");
    git(fx.root(), &["add", "-A", "people/0003-cy/NOTES.md"]);
    git(fx.root(), &["commit", "-q", "-m", "by hand"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 0, "{r}");
    assert!(r.get("commit").is_none(), "{r}");
    // the remembered entry disappears (log replaced): read from the start, with a note
    fx.write(".seogo/local/audit.jsonl", "");
    notes(&fx, "0001", "three\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["notes"].to_string().contains("no longer has the last entry"), "{r}");
    assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
}

/// A newer config is refused; check warns when the version is missing
/// or per-PC state is not ignored by git.
#[test]
fn schema_version_and_ignored_local_state() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml");
    fx.write("seogo.toml", &cfg.replacen("schema_version = 1", "schema_version = 99", 1));
    let e = seogo::config::Config::load(&fx.root().join("seogo.toml")).unwrap_err();
    assert!(e.contains("upgrade seogo"), "{e}");
    fx.write("seogo.toml", &cfg.replacen("schema_version = 1\n", "", 1));
    git_repo(&fx);
    std::fs::write(fx.root().join(".gitignore"), "").unwrap();
    let w = tools::check(&fx.ws).unwrap()["warnings"].to_string();
    assert!(w.contains("schema_version") && w.contains("/.seogo/local/"), "{w}");
    assert!(server::ensure_gitignore(fx.root()).unwrap());
    assert!(!server::ensure_gitignore(fx.root()).unwrap(), "added once");
    let w = tools::check(&fx.ws).unwrap()["warnings"].to_string();
    assert!(!w.contains(".gitignore"), "{w}");
}

/// A limit smaller than one character still moves on, so paging always ends
///.
#[test]
fn text_parts_always_advance_on_multibyte_text() {
    // Korean text: three bytes per character
    let text = "\u{d55c}\u{ae00} \u{d14c}\u{c2a4}\u{d2b8} \u{bb38}\u{c11c}\u{c785}\u{b2c8}\u{b2e4}.";
    for max in [1, 2, 3, 4, 5] {
        let mut offset = 0;
        let mut rebuilt = String::new();
        for _ in 0..100 {
            let (part, next) = server::text_part(text, offset, max);
            rebuilt.push_str(part);
            match next {
                Some(n) => {
                    assert!(n > offset, "max {max}: offset {offset} did not advance");
                    offset = n;
                }
                None => break,
            }
        }
        assert_eq!(rebuilt, text, "max {max}");
    }
}

/// What `seogo init` generates can actually be used: full access without
/// rooms lets the single user write nodes, resources and the wiki; the wiki
/// preset has no memory-only level.
#[test]
fn init_full_access_without_rooms_can_write() {
    let d = tempfile::tempdir().unwrap();
    let mut input = std::io::Cursor::new(b"wiki\nfull\n\nyes\n47998\n".to_vec());
    let p = server::init_with(d.path(), &mut input, &mut Vec::new()).unwrap();
    let ws = seogo::store::Workspace::open(d.path(), Some(&p)).unwrap();
    let cfg = ws.config().unwrap();
    let c =
        seogo::perms::authorize(&cfg, &seogo::perms::Request { group: "wiki", node_type: None, room: None, room_token: None, actor: Some("me"), write: true })
            .unwrap();
    let r = seogo::wiki::page_create(&ws, "First page", "Hello.", None, &seogo::wiki::WriteOpts { caller: &c, dry_run: false, confirm: None }).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    for g in ["persona", "resource", "memory"] {
        seogo::perms::authorize(&cfg, &seogo::perms::Request { group: g, node_type: None, room: None, room_token: None, actor: Some("me"), write: true })
            .unwrap();
    }
    // with rooms, the default role only adds memories
    let d = tempfile::tempdir().unwrap();
    let mut input = std::io::Cursor::new(b"personas\nen\nno\nfull\nHR\nyes\nmarkdown\n47998\n".to_vec());
    let p = server::init_with(d.path(), &mut input, &mut Vec::new()).unwrap();
    let cfg = seogo::config::Config::load(&p).unwrap();
    assert_eq!(cfg.permissions.default_role, "member");
    // wiki + memory-only is refused with a reason
    let d = tempfile::tempdir().unwrap();
    let e = server::init_with(d.path(), &mut std::io::Cursor::new(b"wiki\nmemory\n".to_vec()), &mut Vec::new()).unwrap_err();
    assert!(e.contains("no memory store"), "{e}");
}

/// `seogo init` writes no shared token path: each workspace gets its own
/// token file in the per-user config folder, so two workspaces never share
/// a token, and nothing is written to %APPDATA%/seogo/token.
#[test]
fn token_files_are_per_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let conf = tmp.path().join("conf");
    let appdata = tmp.path().join("appdata");
    std::fs::create_dir_all(&appdata).unwrap();
    let mut urls = Vec::new();
    for name in ["a", "b"] {
        let ws = tmp.path().join(name).join("same-name");
        std::fs::create_dir_all(&ws).unwrap();
        let answers = "notes\nmemory\nmarkdown\n47998\n";
        let p = server::init_with(&ws, &mut std::io::Cursor::new(answers.as_bytes().to_vec()), &mut Vec::new()).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("token_file") && !text.contains("seogo/rooms.toml"), "{text}");
        let o = Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(["--workspace", ws.to_str().unwrap(), "token"])
            .env("SEOGO_CONFIG_DIR", &conf)
            .env("APPDATA", &appdata)
            .env("XDG_CONFIG_HOME", &appdata)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        urls.push(String::from_utf8_lossy(&o.stdout).trim().to_string());
    }
    assert_ne!(urls[0], urls[1], "two workspaces, two tokens");
    let files: Vec<String> = std::fs::read_dir(conf.join("workspaces")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(files.iter().filter(|f| f.starts_with("same-name-") && f.ends_with(".token")).count(), 2, "{files:?}");
    assert!(!appdata.join("seogo").exists(), "nothing in the shared folder");
}

/// H5: a person's edit between two seogo writes of the same file is not
/// swept into the commit, even though the last write starts from it.
#[test]
fn commit_skips_files_a_person_changed_between_two_seogo_writes() {
    let fx = common::fixture();
    git_repo(&fx);
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let upd = |text: &str| {
        let docs = serde_json::json!({"NOTES.md": text}).as_object().unwrap().clone();
        write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    };
    upd("# Notes\n\nfirst seogo write\n");
    fx.write("people/0001-ada/NOTES.md", "# Notes\n\nfirst seogo write\nand a person's private line\n");
    upd("# Notes\n\nfirst seogo write\nand a person's private line\nsecond seogo write\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["files"].as_array().unwrap().is_empty(), "{r}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("between two seogo writes"), "{r}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);
    // still held on the next run
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("between two seogo writes"), "{r}");
    // once the person commits the file it is no longer pending
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    git(fx.root(), &["commit", "-q", "-m", "by hand"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["skipped"].as_array().unwrap().is_empty(), "{r}");
}

/// Once a person has committed a page, their edits from before are no reason to
/// leave out what seogo writes to it later, also when no `seogo commit` ran in
/// between, and also with the notes of an older version. Edits they have not
/// committed still are.
#[test]
fn a_page_is_committed_again_after_the_person_committed_it() {
    let page = "people/0001-ada/NOTES.md";
    // they had only the content before seogo's first write, also when somebody
    // else changed the file after that
    let old_notes = |fx: &common::Fx, first: &str| {
        let mut st: serde_json::Value = serde_json::from_str(&fx.read(".seogo/local/commit-state.json")).unwrap();
        for v in st["pending"].as_object_mut().unwrap().values_mut() {
            v.as_object_mut().unwrap().remove("starts");
            if v["gap"] == true {
                v["before"] = first.into();
            }
        }
        fx.write(".seogo/local/commit-state.json", &st.to_string());
    };
    // the person's edit is there before seogo's first write, or between two
    for between in [false, true] {
        for older in [false, true] {
            let fx = common::fixture();
            git_repo(&fx);
            let first = seogo::txn::sha256(fx.read(page).as_bytes());
            let run = || write::commit(&fx.ws, false).unwrap();
            let skipped = |why: &str| {
                let r = run();
                assert!(r["commit"].is_null() && r["skipped"][0]["path"] == page, "{why}: {r}");
            };
            if between {
                notes(&fx, "0001", "one\n");
            }
            fx.write(page, "one\nmine\n");
            notes(&fx, "0001", "one\nmine\ntwo\n");
            skipped("the person's edit is not committed");
            if older {
                // what they say about the time before the person's edit is not enough
                old_notes(&fx, &first);
                skipped("still not committed");
                old_notes(&fx, &first);
            }
            git(fx.root(), &["commit", "-q", "-m", "by hand", "--", page]);
            notes(&fx, "0001", "one\nmine\ntwo\nthree\n");
            notes(&fx, "0001", "one\nmine\ntwo\nthree\nfour\n");
            let r = run();
            assert_eq!((&r["files"], &r["skipped"]), (&serde_json::json!([page]), &serde_json::json!([])), "{r}");
            let d = git(fx.root(), &["show", "--format=", "HEAD"]);
            assert!(d.contains("+three") && d.contains("+four") && !d.contains("+mine"), "{d}");
            // and again: a new edit, committed only in part
            fx.write(page, "one\nmine\ntwo\nthree\nfour\nprivate\n");
            notes(&fx, "0001", "one\nmine\ntwo\nthree\nfour\nprivate\nfive\n");
            skipped("a new edit");
            let now = fx.read(page);
            fx.write(page, "one\nmine\ntwo\nthree\nfour\nfive\n");
            git(fx.root(), &["commit", "-q", "-m", "a part", "--", page]);
            fx.write(page, &now);
            notes(&fx, "0001", &(now + "six\n"));
            skipped("their line is not in HEAD");
            assert!(!git(fx.root(), &["log", "-p"]).contains("private"));
        }
    }
}

/// Thousands of writes between two commits: the notes stay small, a file only
/// seogo wrote is committed, and one with a person's edit once they commit it.
#[test]
fn many_writes_between_two_commits() {
    let page = "people/0001-ada/NOTES.md";
    for edit in [false, true] {
        let fx = common::fixture();
        git_repo(&fx);
        let writes = |fx: &common::Fx, from: usize, to: usize| {
            let text = |n: usize| if n == 0 { fx.read(page) } else { format!("write {n}\n") };
            let mut log = String::new();
            let mut before = seogo::txn::sha256(text(from).as_bytes());
            for n in from + 1..=to {
                let after = seogo::txn::sha256(text(n).as_bytes());
                let files = serde_json::json!([{"path": page, "before": before, "after": after}]);
                let e =
                    serde_json::json!({"id": format!("e{n}"), "time": "2026-01-01T00:00:00Z", "txn": format!("t{n}"), "tool": "node_update", "files": files});
                log += &format!("{e}\n");
                before = after;
            }
            let p = fx.root().join(".seogo/local/audit.jsonl");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            fx.write(".seogo/local/audit.jsonl", &(std::fs::read_to_string(&p).unwrap_or_default() + &log));
            fx.write(page, &text(to));
        };
        if edit {
            fx.write(page, "a person's\n");
        }
        writes(&fx, 0, 2500);
        let r = write::commit(&fx.ws, false).unwrap();
        if edit {
            assert_eq!(r["skipped"][0]["path"], page, "{r}");
            let st: serde_json::Value = serde_json::from_str(&fx.read(".seogo/local/commit-state.json")).unwrap();
            assert_eq!(st["pending"][page]["starts"].as_array().unwrap().len(), 1000);
            git(fx.root(), &["commit", "-q", "-m", "by hand", "--", page]);
            writes(&fx, 2500, 2501);
            let r = write::commit(&fx.ws, false).unwrap();
            assert_eq!(r["files"], serde_json::json!([page]), "{r}");
        } else {
            assert_eq!(r["files"], serde_json::json!([page]), "{r}");
        }
        assert_eq!(git(fx.root(), &["status", "--porcelain"]), "");
    }
}

/// The person commits what they had staged, while seogo wrote on: HEAD is what
/// one of the writes that already were left out started from.
#[test]
fn a_page_is_committed_after_the_person_committed_an_earlier_state() {
    let fx = common::fixture();
    git_repo(&fx);
    let page = "people/0001-ada/NOTES.md";
    fx.write(page, "mine\n");
    notes(&fx, "0001", "mine\none\n");
    git(fx.root(), &["add", page]);
    notes(&fx, "0001", "mine\none\ntwo\n");
    assert_eq!(write::commit(&fx.ws, false).unwrap()["skipped"][0]["path"], page);
    git(fx.root(), &["commit", "-q", "-m", "by hand"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([page]), "{r}");
    let d = git(fx.root(), &["show", "--format=", "HEAD"]);
    assert!(d.contains("+two") && !d.contains("+mine") && !d.contains("+one"), "{d}");
}

/// H5: different content staged in the real index for a seogo file is
/// neither committed nor thrown away by the index reset.
#[test]
fn commit_keeps_other_content_staged_in_the_index() {
    let fx = common::fixture();
    git_repo(&fx);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let seogo_text = "# Notes\n\nseogo wrote this.\n";
    let docs = serde_json::json!({"NOTES.md": seogo_text}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    // a person stages other content, then puts seogo's back in the working tree
    fx.write("people/0001-ada/NOTES.md", "staged by a person\n");
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    fx.write("people/0001-ada/NOTES.md", seogo_text);
    let staged = git(fx.root(), &["ls-files", "-s", "people/0001-ada/NOTES.md"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["files"].as_array().unwrap().is_empty(), "{r}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("staged"), "{r}");
    assert_eq!(git(fx.root(), &["ls-files", "-s", "people/0001-ada/NOTES.md"]), staged, "the index is untouched");
    // seogo's own content staged by a person is fine to commit
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    assert_eq!(git(fx.root(), &["status", "--porcelain", "--", "people/0001-ada/NOTES.md"]), "");
}

/// H5: an edit that lands after the content check and before `git add` is
/// not committed: what git added must be what was checked.
#[test]
fn commit_refuses_content_changed_while_committing() {
    let fx = common::fixture();
    git_repo(&fx);
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({"NOTES.md": "seogo\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    let p = fx.root().join("people/0001-ada/NOTES.md");
    seogo::txn::fault::on("commit_before_add", move || std::fs::write(&p, "a person, just in time\n").unwrap());
    let e = write::commit(&fx.ws, false).unwrap_err();
    assert!(e.contains("changed while it was being committed"), "{e}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);
    assert_eq!(fx.read("people/0001-ada/NOTES.md"), "a person, just in time\n");
}

/// Re-review C: computing blob ids and passing the commit message write no
/// file in `.seogo/local`: a plain file or a hard link at the old fixed
/// names (`expect-blob`, `commit-msg.txt`) is kept as it was, in a dry run
/// and in a real commit.
#[test]
fn commit_does_not_write_through_files_at_fixed_names() {
    let fx = common::fixture();
    git_repo(&fx);
    let out = tempfile::tempdir().unwrap();
    let outside = out.path().join("outside.txt");
    std::fs::write(&outside, "keep\n").unwrap();
    let local = fx.root().join(".seogo/local");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::hard_link(&outside, local.join("expect-blob")).unwrap();
    std::fs::write(local.join("commit-msg.txt"), "a person's file\n").unwrap();
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let seogo_text = "# Notes\n\nseogo wrote this.\n";
    let docs = serde_json::json!({"NOTES.md": seogo_text}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    // other content staged, so the candidate check computes a blob id
    fx.write("people/0001-ada/NOTES.md", "staged by a person\n");
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    fx.write("people/0001-ada/NOTES.md", seogo_text);
    let r = write::commit(&fx.ws, true).unwrap();
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("staged"), "{r}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n", "dry run");
    assert!(local.join("expect-blob").exists());
    // a real commit (seogo's content staged) computes blob ids and passes a message
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(local.join("expect-blob")).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(local.join("commit-msg.txt")).unwrap(), "a person's file\n");
    assert!(git(fx.root(), &["log", "-1", "--format=%s"]).starts_with("seogo"), "the message reached git");
}

/// Re-review F: a person who changes only the mode of a seogo file in the
/// real index while the commit runs keeps that change (the index reset
/// compares mode and blob).
#[test]
fn commit_keeps_a_mode_only_change_staged_meanwhile() {
    let fx = common::fixture();
    git_repo(&fx);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = serde_json::json!({"NOTES.md": "seogo\n"}).as_object().unwrap().clone();
    write::node_update(&fx.ws, "0001", None, serde_json::Map::new(), docs, &o).unwrap();
    git(fx.root(), &["add", "people/0001-ada/NOTES.md"]);
    let root = fx.root().to_path_buf();
    seogo::txn::fault::on("commit_before_add", move || {
        git(&root, &["update-index", "--chmod=+x", "people/0001-ada/NOTES.md"]);
    });
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    let staged = git(fx.root(), &["ls-files", "-s", "people/0001-ada/NOTES.md"]);
    assert!(staged.starts_with("100755"), "the person's mode change is kept: {staged}");
}

/// Re-review F: a file seogo deleted that becomes a folder before `git add`
/// does not bring the files inside it into the commit.
#[test]
fn commit_refuses_paths_that_appear_under_a_deleted_file() {
    let fx = common::fixture();
    git_repo(&fx);
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let cfg = fx.ws.config().unwrap();
    let rel = "people/0001-ada/NOTES.md";
    let mut plan = seogo::txn::Plan::default();
    plan.put(fx.root(), rel, None).unwrap();
    let ctx = seogo::txn::Context { root: fx.root(), audit_log: &cfg.write.audit_log, actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] };
    plan.apply(&ctx, || Ok(())).unwrap();
    let p = fx.root().join(rel);
    seogo::txn::fault::on("commit_before_add", move || {
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("smuggled.md"), "not checked\n").unwrap();
    });
    let e = write::commit(&fx.ws, false).unwrap_err();
    assert!(e.contains("appeared while the commit was built"), "{e}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);
}

// ------------------------------------------------------------------ 0.1.1: review round 4

/// A repository one folder above the workspace (the workspace is `ws/`),
/// with a README outside the workspace.
fn parent_repo(fx: &common::Fx) -> std::path::PathBuf {
    let r = fx.dir.path().to_path_buf();
    git(&r, &["init", "-q", "-b", "work"]);
    git(&r, &["config", "user.name", "Test"]);
    git(&r, &["config", "user.email", "test@example.com"]);
    git(&r, &["config", "core.autocrlf", "false"]);
    std::fs::write(r.join(".gitignore"), ".seogo/\nsecrets/\n").unwrap();
    std::fs::write(r.join("README.md"), "outside the workspace\n").unwrap();
    git(&r, &["add", "-A"]);
    git(&r, &["commit", "-q", "-m", "init"]);
    r
}

/// Review 4, M4: in a workspace that is a subfolder of the repository, a
/// change outside the workspace in the temporary index is not committed
/// (the check covers the whole repository).
#[test]
fn commit_in_a_subfolder_checks_the_whole_repository() {
    let fx = common::fixture();
    let repo = parent_repo(&fx);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    notes(&fx, "0001", "seogo\n");
    let root = fx.root().to_path_buf();
    let remove = move || {
        let o = Command::new("git")
            .args(["update-index", "--force-remove", "--", "../README.md"])
            .env("GIT_INDEX_FILE", seogo::util::display_path(&common::own_indexes(&root)[0]))
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    // in both tries: with a copy of the index, and from HEAD alone
    seogo::txn::fault::on("commit_before_add", remove.clone());
    seogo::txn::fault::on("commit_before_add", remove);
    let e = write::commit(&fx.ws, false).unwrap_err();
    assert!(e.contains("README.md") && e.contains("appeared while the commit was built"), "{e}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    // without the interference the same change is committed, from the subfolder
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    assert_eq!(git(&repo, &["show", "--name-only", "--format=", "HEAD"]), "ws/people/0001-ada/NOTES.md");
    assert_eq!(git(&repo, &["show", "HEAD:README.md"]), "outside the workspace");
}

/// Review 4, M4: a commit that lands while seogo builds its own (another
/// process, any path) is never undone: seogo's tree was built on the older
/// HEAD, so seogo commits nothing and the other commit stays.
#[test]
fn commit_never_undoes_a_commit_made_meanwhile() {
    for point in ["commit_before_add", "commit_before_commit"] {
        let fx = common::fixture();
        let repo = parent_repo(&fx);
        notes(&fx, "0001", "seogo\n");
        let r2 = repo.clone();
        seogo::txn::fault::on(point, move || {
            std::fs::write(r2.join("README.md"), "changed by someone else\n").unwrap();
            git(&r2, &["commit", "-q", "-m", "someone else", "--", "README.md"]);
        });
        let e = write::commit(&fx.ws, false).unwrap_err();
        assert!(e.contains("HEAD moved"), "{point}: {e}");
        assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "someone else", "{point}");
        assert_eq!(git(&repo, &["show", "HEAD:README.md"]), "changed by someone else", "{point}");
        // the next run commits seogo's change on top
        let r = write::commit(&fx.ws, false).unwrap();
        assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{point}: {r}");
        assert_eq!(git(&repo, &["show", "HEAD:README.md"]), "changed by someone else", "{point}");
        assert_eq!(git(&repo, &["rev-parse", "HEAD^"]), git(&repo, &["rev-parse", "HEAD~1"]));
    }
}

/// Review 0.1.1, M1: a commit that lands right after seogo's own (on top of
/// it) stays on the branch; seogo's commit counts and is remembered.
#[test]
fn commit_keeps_a_commit_made_right_after() {
    let fx = common::fixture();
    let repo = parent_repo(&fx);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    notes(&fx, "0001", "seogo\n");
    let r2 = repo.clone();
    seogo::txn::fault::on("commit_after_commit", move || {
        std::fs::write(r2.join("README.md"), "changed by someone else\n").unwrap();
        git(&r2, &["commit", "-q", "-m", "someone else, right after", "--", "README.md"]);
    });
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "someone else, right after");
    assert_eq!(git(&repo, &["show", "HEAD:README.md"]), "changed by someone else");
    assert_eq!(git(&repo, &["show", "HEAD:ws/people/0001-ada/NOTES.md"]), "seogo");
    // seogo reports its own commit, made on the HEAD it started from
    let ours = git(&repo, &["rev-parse", "HEAD~1"]);
    assert!(ours.starts_with(r["commit"].as_str().unwrap()), "{r}");
    assert_eq!(git(&repo, &["rev-parse", "HEAD~2"]), head);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    // nothing is left to commit or skipped on the next run
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([]), "{r}");
    assert_eq!(r["skipped"], serde_json::json!([]), "{r}");
}

/// Review 0.1.1, M1: a commit landed just before seogo's (so seogo's would
/// undo it) and another one right after: the branch is not rewritten, both
/// other commits stay, and the error says what to check.
#[test]
fn commit_never_drops_commits_on_both_sides() {
    let fx = common::fixture();
    let repo = parent_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    let r2 = repo.clone();
    seogo::txn::fault::on("commit_before_commit", move || {
        std::fs::write(r2.join("README.md"), "before\n").unwrap();
        git(&r2, &["commit", "-q", "-m", "someone else, before", "--", "README.md"]);
    });
    let r3 = repo.clone();
    seogo::txn::fault::on("commit_after_commit", move || {
        std::fs::write(r3.join("other.md"), "after\n").unwrap();
        git(&r3, &["add", "other.md"]);
        git(&r3, &["commit", "-q", "-m", "someone else, after", "--", "other.md"]);
    });
    let e = write::commit(&fx.ws, false).unwrap_err();
    assert!(e.contains("left as it is") && e.contains("git revert"), "{e}");
    let log = git(&repo, &["log", "--format=%s"]);
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(subjects[0], "someone else, after", "{log}");
    assert!(subjects[1].starts_with("seogo: "), "{log}");
    assert_eq!(subjects[2], "someone else, before", "{log}");
    assert_eq!(git(&repo, &["show", "HEAD:other.md"]), "after");
}

/// Review 0.1.1, L1: the index replacement is retried; if it keeps failing
/// (another program holds the index open), the commit still counts and the
/// index is reported as kept, not as an error.
#[test]
fn commit_survives_an_index_that_cannot_be_replaced() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    seogo::txn::fault::set("index_rename");
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r.get("index_kept").is_none(), "one failure is retried: {r}");
    assert_eq!(git(fx.root(), &["status", "--porcelain", "--", "people/0001-ada/NOTES.md"]), "");
    notes(&fx, "0003", "seogo again\n");
    for _ in 0..21 {
        seogo::txn::fault::set("index_rename");
    }
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["commit"].is_string(), "{r}");
    assert_eq!(r["files"], serde_json::json!(["people/0003-cy/NOTES.md"]), "{r}");
    assert_eq!(r["index_kept"], serde_json::json!(["people/0003-cy/NOTES.md"]), "{r}");
    assert!(!fx.root().join(".git/index.lock").exists());
    assert!(git(fx.root(), &["show", "HEAD:people/0003-cy/NOTES.md"]).contains("seogo again"));
    // the commit was remembered: the next run has nothing to do
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([]), "{r}");
}

/// Review 0.1.1, L4: a finished write whose folder could not be removed
/// does not stop `commit --dry-run` (nor a real commit).
#[test]
fn commit_dry_run_ignores_a_folder_left_only_for_cleanup() {
    let fx = common::fixture();
    git_repo(&fx);
    seogo::txn::fault::set("cleanup");
    notes(&fx, "0001", "seogo\n");
    assert_eq!(seogo::txn::leftovers(fx.root()).len(), 1, "the folder is left");
    let r = write::commit(&fx.ws, true).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["commit"].is_string(), "{r}");
}

/// Review 4, low: a deletion seogo made that a person already staged
/// (`git add -A`) is committed, not held as "other content staged".
#[test]
fn commit_takes_a_deletion_that_is_already_staged() {
    let fx = common::fixture();
    git_repo(&fx);
    let cfg = fx.ws.config().unwrap();
    let rel = "people/0001-ada/NOTES.md";
    let mut plan = seogo::txn::Plan::default();
    plan.put(fx.root(), rel, None).unwrap();
    let ctx = seogo::txn::Context { root: fx.root(), audit_log: &cfg.write.audit_log, actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] };
    plan.apply(&ctx, || Ok(())).unwrap();
    git(fx.root(), &["add", "-A", "--", rel]);
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([rel]), "{r}");
    assert!(r["skipped"].as_array().unwrap().is_empty(), "{r}");
    assert_eq!(git(fx.root(), &["status", "--porcelain", "--", rel]), "");
    assert!(git(fx.root(), &["ls-tree", "HEAD", "--", rel]).is_empty());
}

/// Review 4, M4: the real index is checked and reset while seogo holds
/// git's index lock, so a `git add` cannot land in between (it fails on the
/// lock instead of being overwritten).
#[test]
fn the_real_index_is_reset_under_the_index_lock() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    let root = fx.root().to_path_buf();
    seogo::txn::fault::on("index_locked", move || {
        std::fs::write(root.join("people/0001-ada/NOTES.md"), "a person\n").unwrap();
        let o = Command::new("git").args(["add", "people/0001-ada/NOTES.md"]).current_dir(&root).output().unwrap();
        assert!(!o.status.success(), "git add waits for the lock");
        assert!(String::from_utf8_lossy(&o.stderr).contains("index.lock"), "{}", String::from_utf8_lossy(&o.stderr));
    });
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!(["people/0001-ada/NOTES.md"]), "{r}");
    assert!(!fx.root().join(".git/index.lock").exists(), "the lock is released");
    assert_eq!(common::own_indexes(fx.root()), Vec::<std::path::PathBuf>::new());
    // the index follows the new HEAD for that path; the person's edit stays in the working tree
    assert_eq!(git(fx.root(), &["diff", "--cached", "--name-only"]), "");
    assert_eq!(fx.read("people/0001-ada/NOTES.md"), "a person\n");
    // someone else holding the lock: the commit is made, the index is left alone
    notes(&fx, "0003", "seogo again\n");
    std::fs::write(fx.root().join(".git/index.lock"), "").unwrap();
    let r = write::commit(&fx.ws, false).unwrap();
    assert!(r["commit"].is_string(), "{r}");
    assert_eq!(r["index_kept"], serde_json::json!(["people/0003-cy/NOTES.md"]), "{r}");
    assert!(fx.root().join(".git/index.lock").exists(), "not ours to remove");
}

/// A tracked file whose entry in the index is not new: its time is long past.
fn tracked(fx: &common::Fx, rel: &str, text: &str) {
    fx.write(rel, text);
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(fx.root().join(rel)).unwrap().set_modified(old).unwrap();
    git(fx.root(), &["add", rel]);
}

/// The index without the entry of the file seogo commits: marks, modes, blobs, stages.
fn others_staged(fx: &common::Fx) -> Vec<String> {
    let all = git(fx.root(), &["ls-files", "-s", "-v"]);
    all.lines().filter(|l| !l.ends_with("0001-ada/NOTES.md")).map(String::from).collect()
}

/// What the last commit changed.
fn committed(fx: &common::Fx) -> String {
    git(fx.root(), &["show", "--format=", "--name-status", "--no-renames", "HEAD"])
}

const NOTES: &str = "people/0001-ada/NOTES.md";

/// A commit reads the files it is about, not every file of the repository: on a
/// busy hard disk that took longer than a git command may.
#[test]
fn commit_reads_only_the_files_it_commits() {
    let fx = common::fixture();
    git_repo(&fx);
    // git runs this filter for each file whose content it reads
    git(fx.root(), &["config", "filter.log.clean", "echo read >> .git/reads; cat"]);
    fx.write(".gitattributes", "*.big filter=log\n");
    tracked(&fx, "a.big", "a\n");
    tracked(&fx, "docs/b.big", "b\n");
    git(fx.root(), &["add", ".gitattributes"]);
    git(fx.root(), &["commit", "-q", "-m", "two big files"]);
    let reads = fx.root().join(".git/reads");
    assert!(reads.exists(), "the filter runs");
    std::fs::remove_file(&reads).unwrap();
    notes(&fx, "0001", "seogo\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert!(r.get("index_from_head").is_none(), "{r}");
    assert!(!reads.exists(), "read: {}", std::fs::read_to_string(&reads).unwrap());
    assert_eq!(git(fx.root(), &["status", "--porcelain"]), "");
}

/// What a person staged is not in seogo's commit, and stays staged.
#[test]
fn commit_leaves_what_a_person_staged() {
    let fx = common::fixture();
    git_repo(&fx);
    for f in ["changed.md", "gone.md", "unstaged.md", "mode.sh", "empty.md"] {
        tracked(&fx, f, if f == "empty.md" { "" } else { "before\n" });
    }
    git(fx.root(), &["commit", "-q", "-m", "files"]);
    fx.write("changed.md", "a person\n");
    fx.write("new.md", "a person\n");
    git(fx.root(), &["add", "changed.md", "new.md"]);
    git(fx.root(), &["rm", "-q", "gone.md"]);
    git(fx.root(), &["update-index", "--chmod=+x", "mode.sh"]);
    fx.write("later.md", "a person\n");
    git(fx.root(), &["add", "-N", "later.md"]);
    // its entry has the content HEAD has, and still it is not staged
    git(fx.root(), &["rm", "-q", "--cached", "empty.md"]);
    git(fx.root(), &["add", "-N", "empty.md"]);
    fx.write("unstaged.md", "a person\n");
    let state = || (others_staged(&fx), git(fx.root(), &["diff", "--cached", "--name-status"]), git(fx.root(), &["status", "--porcelain"]));
    let before = state();
    notes(&fx, "0001", "seogo\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert_eq!(committed(&fx), format!("M\t{NOTES}"));
    assert_eq!(state(), before);
}

/// Conflicts someone left in the index (no merge is in progress) are not
/// committed, and stay.
#[test]
fn commit_leaves_conflicts_in_the_index() {
    let fx = common::fixture();
    git_repo(&fx);
    tracked(&fx, "both.md", "before\n");
    git(fx.root(), &["commit", "-q", "-m", "file"]);
    git(fx.root(), &["checkout", "-q", "-b", "other"]);
    fx.write("both.md", "theirs\n");
    git(fx.root(), &["commit", "-q", "-am", "theirs"]);
    git(fx.root(), &["checkout", "-q", "work"]);
    fx.write("both.md", "ours\n");
    git(fx.root(), &["commit", "-q", "-am", "ours"]);
    assert!(!Command::new("git").args(["merge", "-q", "other"]).current_dir(fx.root()).output().unwrap().status.success());
    notes(&fx, "0001", "seogo\n");
    let before = others_staged(&fx);
    assert_eq!(before.iter().filter(|l| l.ends_with("both.md")).count(), 3, "{before:?}");
    assert_eq!(write::commit(&fx.ws, false).unwrap()["error"], "a merge is in progress; not committing");
    std::fs::remove_file(fx.root().join(".git/MERGE_HEAD")).unwrap();
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert_eq!(committed(&fx), format!("M\t{NOTES}"));
    assert_eq!(others_staged(&fx), before);
}

/// The marks a person can put on an entry (`git update-index`): one on another
/// file stays, and one on a file of the commit does not keep it out.
#[test]
fn commit_with_marks_in_the_index() {
    for mark in ["assume-unchanged", "skip-worktree"] {
        let fx = common::fixture();
        git_repo(&fx);
        tracked(&fx, "local.md", "before\n");
        git(fx.root(), &["commit", "-q", "-m", "file"]);
        git(fx.root(), &["update-index", &format!("--{mark}"), "local.md"]);
        fx.write("local.md", "only on this PC\n");
        let before = others_staged(&fx);
        notes(&fx, "0001", "seogo\n");
        // (`git status` does not name a marked file, so this one is marked after it)
        let root = fx.root().to_path_buf();
        seogo::txn::fault::on("commit_index_copy", move || {
            git(&root, &["update-index", &format!("--{mark}"), NOTES]);
        });
        let r = write::commit(&fx.ws, false).unwrap();
        assert_eq!(r["files"], serde_json::json!([NOTES]), "{mark}: {r}");
        assert_eq!(committed(&fx), format!("M\t{NOTES}"), "{mark}");
        assert_eq!(others_staged(&fx), before, "{mark}");
        assert_eq!(fx.read("local.md"), "only on this PC\n");
    }
}

/// The size and time the person's index has for a file are not taken as a sign
/// that a file of the commit is unchanged.
#[test]
fn commit_takes_a_change_with_the_same_size_and_time() {
    let fx = common::fixture();
    git_repo(&fx);
    let p = fx.root().join(NOTES);
    notes(&fx, "0001", "seogo one\n");
    write::commit(&fx.ws, false).unwrap();
    tracked(&fx, NOTES, &fx.read(NOTES));
    let noted = std::fs::metadata(&p).unwrap();
    notes(&fx, "0001", "seogo two\n");
    assert_eq!(std::fs::metadata(&p).unwrap().len(), noted.len());
    let time = noted.modified().unwrap();
    seogo::txn::fault::on("commit_index_copy", move || {
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(time).unwrap();
    });
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert!(git(fx.root(), &["show", &format!("HEAD:{NOTES}")]).contains("seogo two"));
}

/// The person's index is gone, or git cannot read it, when seogo copies it: the
/// commit is made from HEAD alone.
#[test]
fn commit_without_a_usable_index() {
    for broken in [None, Some("not an index")] {
        let fx = common::fixture();
        git_repo(&fx);
        notes(&fx, "0001", "seogo\n");
        let index = fx.root().join(".git/index");
        let good = std::fs::read(&index).unwrap();
        let i = index.clone();
        seogo::txn::fault::on("commit_index_copy", move || match broken {
            None => std::fs::remove_file(&i).unwrap(),
            Some(text) => std::fs::write(&i, text).unwrap(),
        });
        let i = index.clone();
        seogo::txn::fault::on("commit_before_add", move || std::fs::write(&i, &good).unwrap());
        let r = write::commit(&fx.ws, false).unwrap();
        assert_eq!(r["files"], serde_json::json!([NOTES]), "{broken:?}: {r}");
        assert!(r["index_from_head"].is_string(), "it says why: {r}");
        assert_eq!(committed(&fx), format!("M\t{NOTES}"), "{broken:?}");
        assert_eq!(git(fx.root(), &["status", "--porcelain"]), "", "{broken:?}");
        assert_eq!(common::own_indexes(fx.root()), Vec::<std::path::PathBuf>::new());
    }
}

/// A sparse index has one entry for a folder that is not checked out. An empty
/// file in it is no reason to stop or to go the slow way.
#[test]
fn commit_with_a_sparse_index() {
    let fx = common::fixture();
    git_repo(&fx);
    // (the last entry of the index: git puts one after it without looking)
    fx.write("zfar/.gitkeep", "");
    fx.write("zfar/a.md", "a\n");
    git(fx.root(), &["add", "zfar"]);
    git(fx.root(), &["commit", "-q", "-m", "zfar"]);
    git(fx.root(), &["sparse-checkout", "set", "--cone", "--sparse-index", "people", "wiki", "rooms", "templates"]);
    assert!(!fx.root().join("zfar").exists());
    assert!(git(fx.root(), &["ls-files", "--sparse"]).lines().any(|l| l == "zfar/"), "one entry for the folder");
    notes(&fx, "0001", "seogo\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert!(r.get("index_from_head").is_none(), "{r}");
    assert_eq!(committed(&fx), format!("M\t{NOTES}"));
    assert_eq!(git(fx.root(), &["status", "--porcelain"]), "");
}

/// An empty file whose name is not UTF-8 (an old Korean one).
#[test]
fn commit_beside_a_name_that_is_not_utf8() {
    use std::io::Write as _;
    let fx = common::fixture();
    git_repo(&fx);
    let empty = git(fx.root(), &["hash-object", "-w", "--stdin"]);
    let mut c = Command::new("git").args(["update-index", "-z", "--index-info"]).current_dir(fx.root()).stdin(std::process::Stdio::piped()).spawn().unwrap();
    let entry = [format!("100644 {empty}\t").as_bytes(), b"\xb0\xa1.md\0"].concat();
    c.stdin.take().unwrap().write_all(&entry).unwrap();
    assert!(c.wait().unwrap().success());
    git(fx.root(), &["commit", "-q", "-m", "an old name"]);
    notes(&fx, "0001", "seogo\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert!(r.get("index_from_head").is_none(), "{r}");
    assert_eq!(committed(&fx), format!("M\t{NOTES}"));
}

/// The copied index ends up with a path nobody asked for: the commit is made
/// from HEAD alone, and the run says so.
#[test]
fn commit_from_head_when_the_copy_has_something_else() {
    let fx = common::fixture();
    git_repo(&fx);
    notes(&fx, "0001", "seogo\n");
    let root = fx.root().to_path_buf();
    seogo::txn::fault::on("commit_before_add", move || {
        let own = common::own_indexes(&root).pop().unwrap();
        let o = Command::new("git")
            .args(["rm", "-q", "--cached", "wiki/index.md"])
            .env("GIT_INDEX_FILE", seogo::util::display_path(&own))
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    });
    let r = seogo::runs::noted(fx.root(), "commit", false, None, || write::commit(&fx.ws, false)).unwrap();
    assert_eq!(r["files"], serde_json::json!([NOTES]), "{r}");
    assert_eq!(committed(&fx), format!("M\t{NOTES}"));
    let noted = seogo::runs::read(fx.root()).unwrap().pop().unwrap();
    for why in [&r["index_from_head"], &noted["commits"][0]["index_from_head"]] {
        assert!(why.as_str().unwrap().starts_with("wiki/index.md (repository path) appeared"), "{why}");
    }
}

/// The codes that agents go by. The texts are those of the errors as they are today: when one
/// of them is changed, its code has to stay.
#[test]
fn every_kind_of_error_keeps_its_code() {
    for (code, texts) in [
        (
            "not_accepted",
            &["not_accepted: timed out after 4.8s waiting for lock a/write.lock, held by the HTTP server (pid 7, since x); nothing was written"][..],
        ),
        ("unreadable", &["the workspace cannot be read: people.jsonl: line 3 is not JSON"]),
        ("request_id_reused", &["request_id was already used for a different request; nothing was written"]),
        (
            "conflict",
            &[
                "conflict: people.jsonl changed since it was read; nothing written",
                "conflict: memory 01A was changed concurrently",
                "conflict: another write came first; nothing written",
            ],
        ),
        ("busy", &["timed out after 5s waiting for lock a/0001.lock (another seogo write or commit is running)"]),
        ("not_found", &["person not found: Nobody", "no page matches x", "unknown type \"x\""]),
        ("ambiguous", &["Mira matches several person nodes"]),
        ("approval_required", &["not approved yet: 12"]),
        ("permission_denied", &["room Design may not use node_update"]),
        ("check_failed", &["verification failed, nothing written: x"]),
        ("forbidden_path", &["protected path: .git"]),
        ("invalid_argument", &["memory 01A already exists", "bundle work: no case for person 0001"]),
        // the words of another error in a path, a title or a value change nothing
        (
            "conflict",
            &[
                "conflict: wiki/pages/approval notes.md changed since it was read; nothing written",
                "conflict: people/0002/room token.md changed since it was read; nothing written",
            ],
        ),
        (
            "check_failed",
            &[
                "verification failed, nothing written: person 0009: tag \"approval board\" is there twice",
                "verification failed, nothing written: person 0009: tag \"disabled\" is there twice",
                "verification failed, nothing written: person 0009: tag \"not found\" is there twice",
            ],
        ),
        ("invalid_argument", &["invalid arguments: unknown field `txt`, expected one of `owner`, `text`, `room`, `room_token`, `actor`"]),
        (
            "not_found",
            &[
                "nothing matches \"approval board\"",
                "no page matches \"room token list\"",
                "nothing matches \"timed out jobs\"",
                "nothing matches \"conflict: how\"",
                "no person has the id or alias \"approval board\"",
                "no person/room matches \"disk full\"",
            ],
        ),
        // as before
        ("ambiguous", &["no person has the id or alias \"Mi\"; writes need an exact id or alias. Did you mean: person 0002 (Mira)"]),
        ("unavailable", &["No space left on device (os error 28)", "memory store is read-only (set memory.read_only = false to allow writes)"]),
        ("busy", &["a.md is open in another program that does not let it be replaced; nothing was written"]),
        ("invalid_argument", &["limit 0 is out of range: use 1 to 1000"]),
        ("forbidden_path", &["a.md is inside protected path docs"]),
    ] {
        for text in texts {
            let v: serde_json::Value = serde_json::from_str(&seogo::server::error_json(text)).unwrap();
            assert_eq!((v["error"]["code"].as_str(), v["error"]["message"].as_str()), (Some(code), Some(*text)), "{v}");
        }
    }
}
