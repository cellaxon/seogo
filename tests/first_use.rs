//! The first steps of a new user: `check` says when nothing was read, a
//! missing config says what to do, and the example of the README works.
mod common;
use seogo::store::Workspace;
use seogo::{server, tools};
use std::path::Path;

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `check`: its answer and the warnings about sources that gave nothing.
fn unread(root: &Path) -> (serde_json::Value, Vec<String>) {
    let v = tools::check(&Workspace::open(root, None).unwrap()).unwrap();
    let w = v["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("read from")).map(String::from).collect();
    (v, w)
}

fn init(root: &Path, answers: &str) {
    common::isolate_state();
    server::init_with(root, &mut std::io::Cursor::new(answers.as_bytes().to_vec()), &mut Vec::new()).unwrap();
}

/// `seogo init` in a folder whose notes are not under `notes/`: `check` says
/// where it looked, and still passes.
#[test]
fn check_warns_when_the_notes_are_elsewhere() {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "ideas.md", "# Ideas\n");
    init(d.path(), "");
    let (v, w) = unread(d.path());
    assert_eq!((&v["ok"], &v["nodes"]), (&true.into(), &0.into()), "a warning, not an error: {v}");
    assert_eq!(w.len(), 1, "{v}");
    assert!(w[0].contains(r#"type "note""#) && w[0].contains(r#""notes/**/*.md" (there is no folder "notes")"#), "{w:?}");
    // an empty folder is named too while nothing at all was read
    std::fs::create_dir(d.path().join("notes")).unwrap();
    assert!(unread(d.path()).1[0].contains("no file there"), "{:?}", unread(d.path()));
    put(d.path(), "notes/ideas.md", "# Ideas\n");
    let (v, w) = unread(d.path());
    assert_eq!((&v["nodes"], w.len()), (&1.into(), 0), "{v}");
}

const TYPES: &str = r#"
schema_version = 1
[[types]]
name = "note"
sources = [{ kind = "files", pattern = "notes/*.md" }]
[[types]]
name = "decision"
sources = [{ kind = "files", pattern = "decisions/[0-9]*.md" }]
[[types]]
name = "person"
sources = [{ kind = "records", path = "people.jsonl", key = "id" }, { kind = "dirs", pattern = "people/*" }]
[[types]]
name = "rule"
sources = [{ kind = "sections", path = "RULES.md" }]
"#;

/// In a workspace in use, a kind left empty on purpose (its folder or file is
/// there and empty) is quiet; one that reads the wrong place is not.
#[test]
fn check_is_quiet_about_kinds_left_empty() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    put(root, "seogo.toml", TYPES);
    put(root, "notes/a.md", "# A\n");
    put(root, "decisions/.gitkeep", "");
    put(root, "decisions/README.md", "Numbered decisions go here.\n");
    put(root, "people.jsonl", "");
    put(root, "people/.gitkeep", "");
    put(root, "RULES.md", "");
    let (v, w) = unread(root);
    assert!(w.is_empty(), "{v}");
    // files the pattern or the levels do not fit, and a folder that is gone
    put(root, "decisions/first.md", "# First\n");
    put(root, "RULES.md", "# Only a title\n");
    std::fs::remove_dir_all(root.join("people")).unwrap();
    let (v, w) = unread(root);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(w.len(), 3, "one per type: {w:?}");
    assert!(w[0].contains(r#""decisions/[0-9]*.md" (no file there fits)"#), "{w:?}");
    assert!(w[1].contains(r#""people/*" (there is no folder "people")"#) && !w[1].contains("people.jsonl"), "{w:?}");
    assert!(w[2].contains(r#""RULES.md" (no heading of level 2 in it)"#), "{w:?}");
}

#[test]
fn check_warns_when_no_wiki_page_was_read() {
    let d = tempfile::tempdir().unwrap();
    init(d.path(), "wiki\n");
    // the folders that are missing have their own warning
    let (v, w) = unread(d.path());
    assert!(w.is_empty() && v["warnings"].to_string().contains("does not exist"), "{v}");
    put(d.path(), "wiki/page.markdown", "# Page\n");
    let w = unread(d.path()).1;
    assert!(w.len() == 1 && w[0].contains(r#""wiki/**/*.md" (no file there fits)"#), "{w:?}");
}

/// No `seogo.toml`: the error names the next step, or the folder above or
/// below that has one.
#[test]
fn a_missing_config_says_what_to_do() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let err = |p: &Path, c: Option<&Path>| Workspace::open(p, c).err().expect("no config");
    let name = |p: &Path| seogo::util::display_path(&p.canonicalize().unwrap());
    let ws = d.path().join("team");
    std::fs::create_dir_all(ws.join("rooms")).unwrap();
    let e = err(&ws, None);
    assert!(e.contains("run `seogo init`") && e.contains("--workspace") && e.contains(&name(&ws)), "{e}");
    put(&ws, "seogo.toml", "schema_version = 1\n");
    for wrong in [d.path().to_path_buf(), ws.join("rooms")] {
        let e = err(&wrong, None);
        assert!(e.contains(&format!("there is one in {};", name(&ws))) && e.contains("--workspace"), "{e}");
    }
    // a file named with --config is not something `init` writes
    let e = err(&ws, Some(&ws.join("other.toml")));
    assert!(e.contains("other.toml") && e.contains("--config") && !e.contains("init"), "{e}");
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), &t).map(|_| ()).unwrap() }
    }
}

/// The quick start of the README: a copy of the example passes `check`
/// without a warning, is found by search and gives a bundle.
#[test]
fn the_example_of_the_quick_start_works() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("my-team");
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/team"), &ws);
    let run = |args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(args)
            .current_dir(&ws)
            .env_remove("SEOGO_WORKSPACE")
            .env("APPDATA", d.path().join("appdata"))
            .env("XDG_CONFIG_HOME", d.path().join("appdata"))
            .env("SEOGO_CONFIG_DIR", d.path().join("config"))
            .env("SEOGO_STATE_DIR", d.path().join("state"))
            .env("SEOGO_LOG_DIR", d.path().join("logs"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    };
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    for step in ["seogo check ", "seogo search \"event log\"", "seogo bundle session 01"] {
        assert!(readme.contains(step), "the README no longer has {step:?}");
    }
    let v: serde_json::Value = serde_json::from_str(&run(&["check"])).unwrap();
    assert_eq!((&v["ok"], &v["warnings"]), (&true.into(), &serde_json::json!([])), "{v}");
    let v: serde_json::Value = serde_json::from_str(&run(&["search", "event log"])).unwrap();
    assert!(v["count"].as_u64().unwrap() > 0, "{v}");
    let bundle = run(&["bundle", "session", "01"]);
    assert!(bundle.contains("Ada Example") && bundle.contains("room ready"), "{bundle}");
    assert_eq!(run(&["call", "context_bundle", "--json", r#"{"name": "session", "id": "01", "max_bytes": 0}"#]), bundle);
}
