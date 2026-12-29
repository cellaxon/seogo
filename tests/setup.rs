//! `.seogo/setup.toml`, `seogo setup`, `seogo doctor`, storage rules for heavy
//! files and the per-PC mirror. Every command here is a harmless git call;
//! nothing is registered with the OS.

mod common;

use seogo::setup;
use std::path::Path;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn git_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "core.autocrlf", "false"]);
}

const RULES: &str = r#"
[[resources.tracking]]
path = "media/keep/**"
store = "git"

[[resources.tracking]]
path = "media/**"
ext = ["jpg", "png"]
store = "exclude"

[[resources.tracking]]
ext = ["mp4"]
store = "exclude"

[[resources.tracking]]
min_size = "2KB"
path = "big/**"
store = "exclude"
"#;

fn with_setup(fx: &common::Fx, extra: &str) {
    fx.write(".seogo/setup.toml", &format!("schema_version = 1\nmin_seogo = \"0.1.0\"\nrooms = [\"HR\"]\n{extra}\n{RULES}"));
    fx.write("media/a.jpg", "photo");
    fx.write("media/sub/b.PNG", "photo");
    fx.write("media/keep/c.jpg", "kept in git");
    fx.write("media/notes.md", "text stays in git");
    fx.write("clips/x.mp4", "video");
    fx.write("big/small.bin", "x");
    fx.write("big/large.bin", &"y".repeat(4096));
}

#[test]
fn setup_file_is_strict() {
    let fx = common::fixture();
    for (text, want) in [
        ("schema_version = 1\nunknown = 1\n", "unknown field"),
        ("schema_version = 0\n", "1 or more"),
        ("schema_version = 9\n", "newer than this seogo"),
        ("[[resources.tracking]]\next = [\"jpg\"]\nstore = \"cloud\"\n", "git, lfs or exclude"),
        ("[[resources.tracking]]\nstore = \"git\"\n", "matches nothing"),
        ("[[resources.tracking]]\npath = \"../x/**\"\nstore = \"exclude\"\n", "workspace-relative"),
        ("[schedule]\ncommit_at = \"25:00\"\n", "HH:MM"),
    ] {
        fx.write(".seogo/setup.toml", text);
        let e = setup::load(fx.root()).unwrap_err();
        assert!(e.contains(want), "{text}: {e}");
    }
    assert!(setup::version_at_least("0.1.10", "0.1.9") && !setup::version_at_least("0.1.0", "0.2.0"));
    assert_eq!(setup::parse_size("20MB").unwrap(), 20 << 20);
}

const UNKNOWN: &str = "a typo or a setting of a newer seogo";

/// An unknown key in a workspace that needs a newer seogo: the error names
/// the version to install. Each case writes one file and loads it.
#[test]
fn unknown_keys_name_the_version_the_workspace_needs() {
    let fx = common::fixture();
    let have = env!("CARGO_PKG_VERSION");
    let config = fx.read("seogo.toml");
    let too_old = |e: &str| {
        assert!(e.contains(&format!("needs seogo 99.1.0 or newer (this is {have})")), "{e}");
        assert!(e.contains("upgrade seogo") && e.contains("https://github.com/cellaxon/seogo#quick-start"), "{e}");
        assert!(!e.contains(UNKNOWN), "{e}");
    };
    let load_config = || seogo::config::Config::load(&fx.root().join("seogo.toml")).unwrap_err();

    // setup.toml itself, also with a later schema_version or a value only a newer version knows
    for (text, detail) in [
        ("schema_version = 1\nmin_seogo = \"99.1.0\"\nfuture = 1\n", "unknown field `future`"),
        ("schema_version = 9\nmin_seogo = \"99.1.0\"\n", "schema_version 9"),
        ("min_seogo = \"99.1.0\"\n[schedule]\ncommit_at = \"03:00\"\nrunner = \"future\"\n", "schedule.runner"),
    ] {
        fx.write(".seogo/setup.toml", text);
        let e = setup::load(fx.root()).unwrap_err();
        too_old(&e);
        assert!(e.contains(detail), "{e}");
    }
    // seogo.toml, next to a setup.toml this version cannot read either
    fx.write(".seogo/setup.toml", "min_seogo = \"99.1.0\"\nfuture = 1\n");
    fx.write("seogo.toml", &format!("{config}\n[future]\nx = 1\n"));
    let e = load_config();
    too_old(&e);
    assert!(e.contains("unknown field `future`"), "{e}");
    // and what a server and `seogo doctor` say
    too_old(&fx.ws.config().unwrap_err());
    too_old(setup::doctor(&fx.ws)["items"][0]["detail"].as_str().unwrap());
    // a config file elsewhere (--config) belongs to the workspace it is used for
    let other = fx.dir.path().join("other.toml");
    std::fs::write(&other, fx.read("seogo.toml")).unwrap();
    too_old(&seogo::store::Workspace::open(fx.root(), Some(&other)).err().unwrap());
    // the per-PC config
    let local = seogo::local::path(fx.root());
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, "future = 1\n").unwrap();
    too_old(&seogo::local::load(fx.root()).unwrap_err());

    // min_seogo missing, reached or unreadable: still an error, with a hint
    for text in ["schema_version = 1\n", "min_seogo = \"0.1.0\"\n", "min_seogo = 3\n", "not toml"] {
        fx.write(".seogo/setup.toml", text);
        for e in [load_config(), seogo::local::load(fx.root()).unwrap_err()] {
            assert!(e.contains("unknown field `future`") && e.contains(UNKNOWN), "{text}: {e}");
            assert!(!e.contains("needs seogo"), "{text}: {e}");
        }
    }
    fx.write(".seogo/setup.toml", &format!("min_seogo = \"{have}\"\nfuture = 1\n"));
    let e = setup::load(fx.root()).unwrap_err();
    assert!(e.contains("unknown field `future`") && e.contains(UNKNOWN), "{e}");
    // an ordinary mistake gets no such hint
    fx.write(".seogo/setup.toml", "rooms = 3\n");
    let e = setup::load(fx.root()).unwrap_err();
    assert!(!e.contains(UNKNOWN) && !e.contains("needs seogo"), "{e}");

    // a workspace this version reads without an error keeps working below
    // min_seogo; doctor reports it
    std::fs::remove_file(&local).unwrap();
    fx.write("seogo.toml", &config);
    fx.write(".seogo/setup.toml", "min_seogo = \"99.1.0\"\n");
    assert!(fx.ws.config().is_ok() && setup::load(fx.root()).unwrap().is_some());
    let d = setup::doctor(&fx.ws);
    let v = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "version").unwrap_or_else(|| panic!("{d}"));
    assert_eq!(v["status"], "error");
    too_old(&v["detail"].to_string());
    too_old(&setup::setup(&fx.ws, false).unwrap_err());
}

/// The generated .gitignore must make git ignore exactly the files the rules
/// exclude (first matching rule wins).
#[test]
fn generated_gitignore_agrees_with_the_rules() {
    let fx = common::fixture();
    git_repo(fx.root());
    with_setup(&fx, "");
    let changed = setup::ensure_blocks(&fx.ws, false).unwrap();
    assert_eq!(changed, vec![".gitignore", ".gitattributes"]);
    let gi = fx.read(".gitignore");
    assert!(gi.contains("/.seogo/local/") && gi.contains("!/media/keep/**"), "{gi}");
    assert!(fx.read(".gitattributes").contains("/people.jsonl merge=union"));
    let s = setup::load(fx.root()).unwrap().unwrap();
    let mut excluded = Vec::new();
    for (rel, store, _) in setup::classify(&fx.ws, &s) {
        let ignored = std::process::Command::new("git").args(["check-ignore", "-q", "--no-index", &rel]).current_dir(fx.root()).status().unwrap().success();
        assert_eq!(ignored, store == "exclude", "{rel} is {store}");
        if ignored {
            excluded.push(rel);
        }
    }
    assert_eq!(excluded, vec!["big/large.bin", "clips/x.mp4", "media/a.jpg", "media/sub/b.PNG"]);
    // running again changes nothing
    assert!(setup::ensure_blocks(&fx.ws, false).unwrap().is_empty());
}

#[test]
fn setup_shows_a_plan_and_applies_it_only_when_asked() {
    let fx = common::fixture();
    git_repo(fx.root());
    let clients = r#"
[[clients]]
name = "ready"
check = ["git", "--version"]
register = ["git", "--version"]

[[clients]]
name = "needs-registration"
check = ["git", "rev-parse", "--verify", "-q", "refs/heads/registered"]
register = ["git", "branch", "registered"]

[[clients]]
name = "absent"
check = ["seogo-test-no-such-program", "status"]
register = ["seogo-test-no-such-program", "add", "{url}"]
optional = true

[schedule]
commit_at = "23:30"
runner = "command"
check = ["git", "rev-parse", "--verify", "-q", "refs/heads/scheduled"]
register = ["git", "branch", "scheduled"]
"#;
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "init"]);
    with_setup(&fx, clients);
    let token = fx.token_dir().join("token");
    let plan = setup::setup(&fx.ws, false).unwrap();
    let status = |v: &serde_json::Value, step: &str| {
        v["actions"].as_array().unwrap().iter().find(|a| a["step"] == step).unwrap_or_else(|| panic!("{step}: {v}"))["status"].clone()
    };
    // the plan runs nothing: every command step is listed, none is checked
    for (step, want) in [
        ("git files", "would"),
        ("server token", "would"),
        ("room HR", "would"),
        ("client ready", "would"),
        ("client needs-registration", "would"),
        ("client absent", "would"),
        ("schedule", "would"),
    ] {
        assert_eq!(status(&plan, step), want, "{step}: {plan}");
    }
    let shown = plan.to_string();
    assert!(shown.contains("check: git rev-parse --verify -q refs/heads/registered") && shown.contains("if the check fails: git branch registered"), "{shown}");
    assert!(!token.exists(), "the plan changes nothing");
    let before = setup::doctor(&fx.ws);
    assert!(before["warnings"].as_u64().unwrap() >= 3, "{before}");
    let done = setup::setup(&fx.ws, true).unwrap();
    assert_eq!(done["ok"], true, "{done}");
    for step in ["git files", "server token", "room HR", "client needs-registration", "schedule"] {
        assert_eq!(status(&done, step), "done", "{step}: {done}");
    }
    assert_eq!(status(&done, "client ready"), "ok", "{done}");
    assert_eq!(status(&done, "client absent"), "skipped", "{done}");
    assert!(token.exists());
    // token values are never shown
    let t = std::fs::read_to_string(&token).unwrap();
    assert!(!done.to_string().contains(t.trim()), "{done}");
    // now everything is in place
    let again = setup::setup(&fx.ws, false).unwrap();
    assert!(again["actions"].as_array().unwrap().iter().all(|a| a["status"] != "would"), "{again}");
    let doc = setup::doctor(&fx.ws);
    // doctor read the test's own call log, never this PC's (common::isolate_state)
    let log = doc["items"].as_array().unwrap().iter().find(|i| i["check"] == "call log").unwrap()["detail"].as_str().unwrap().replace('\\', "/");
    assert!(log.contains("seogo-state/setup/logs"), "{log}");
    let bad: Vec<_> = doc["items"].as_array().unwrap().iter().filter(|i| i["status"] == "warn" || i["status"] == "error").collect();
    assert!(bad.is_empty(), "{doc}");
}

#[test]
fn doctor_reports_committed_excluded_files_and_missing_resources() {
    let fx = common::fixture();
    git_repo(fx.root());
    with_setup(&fx, "");
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "photos committed by mistake"]);
    // a registered file that this PC does not have
    fx.write(
        "resources.jsonl",
        "{\"date\": \"2026-01-01\", \"op\": \"register\", \"id\": \"r-1\", \"owner\": \"0001\", \"owner_type\": \"person\", \"kind\": \"avatar\", \"path\": \"media/gone.jpg\", \"sha256\": \"x\", \"bytes\": 1, \"mime\": \"image/jpeg\", \"description\": \"\", \"mode\": \"link\"}\n",
    );
    fx.ws.invalidate();
    let doc = setup::doctor(&fx.ws);
    assert_eq!(doc["ok"], false, "{doc}");
    let text = doc.to_string();
    assert!(text.contains("excluded by the rules but committed") && text.contains("media/a.jpg"), "{text}");
    assert!(text.contains("missing on this computer: r-1 media/gone.jpg"), "{text}");
    let r = seogo::write::resource_get(&fx.ws, "r-1").unwrap();
    assert_eq!(r["exists"], false);
    assert!(r["note"].as_str().unwrap().contains("missing on this computer"));
    let g = seogo::tools::get(&fx.ws, "r-1", Some("resource"), &[], &[]).unwrap();
    assert_eq!(g["present"], false, "{g}");
}

#[test]
fn mirror_copies_excluded_files_both_ways_and_never_overwrites() {
    let fx = common::fixture();
    with_setup(&fx, "[resources.mirror]\nenabled = true\n");
    let cfgdir = fx.dir.path().join("cfg");
    let mirror = fx.dir.path().join("nas");
    std::fs::create_dir_all(&mirror).unwrap();
    // the per-PC config names the mirror folder
    let run = |args: &[&str]| {
        let mut all = vec!["--workspace", fx.root().to_str().unwrap()];
        all.extend_from_slice(args);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo")).args(&all).env("SEOGO_CONFIG_DIR", &cfgdir).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr)))
    };
    let r = run(&["mirror"]);
    assert!(r["note"].as_str().unwrap().contains("[mirror] path"), "{r}");
    let local = {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(["--workspace", fx.root().to_str().unwrap(), "check"])
            .env("SEOGO_CONFIG_DIR", &cfgdir)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        std::path::PathBuf::from(v["local_config"].as_str().unwrap())
    };
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", mirror.to_string_lossy().replace('\\', "/"))).unwrap();
    // something only the mirror has, and a file that differs on both sides
    std::fs::create_dir_all(mirror.join("clips")).unwrap();
    std::fs::write(mirror.join("clips/from-other-pc.mp4"), "other").unwrap();
    std::fs::create_dir_all(mirror.join("media")).unwrap();
    std::fs::write(mirror.join("media/a.jpg"), "different").unwrap();
    let dry = run(&["mirror", "--dry-run"]);
    assert_eq!(dry["from_mirror"], serde_json::json!(["clips/from-other-pc.mp4"]), "{dry}");
    assert!(!fx.root().join("clips/from-other-pc.mp4").exists());
    let r = run(&["mirror"]);
    assert_eq!(r["to_mirror"], serde_json::json!(["big/large.bin", "clips/x.mp4", "media/sub/b.PNG"]), "{r}");
    assert_eq!(r["differ"], serde_json::json!(["media/a.jpg"]), "{r}");
    assert_eq!(fx.read("clips/from-other-pc.mp4"), "other");
    assert_eq!(fx.read("media/a.jpg"), "photo", "never overwritten");
    assert_eq!(std::fs::read_to_string(mirror.join("media/a.jpg")).unwrap(), "different");
    assert!(!mirror.join("media/keep/c.jpg").exists() && !mirror.join("media/notes.md").exists(), "only excluded files");
}

/// `seogo mirror` with a config folder of its own, which names this mirror.
fn mirrored(fx: &common::Fx, mirror: &Path, args: &[&str]) -> serde_json::Value {
    let cfgdir = fx.dir.path().join("cfg");
    let seogo = |args: &[&str]| {
        let mut all = vec!["--workspace", fx.root().to_str().unwrap()];
        all.extend_from_slice(args);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo")).args(&all).env("SEOGO_CONFIG_DIR", &cfgdir).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr)))
    };
    let local = std::path::PathBuf::from(seogo(&["check"])["local_config"].as_str().unwrap());
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", mirror.to_string_lossy().replace('\\', "/"))).unwrap();
    seogo(&[&["mirror"], args].concat())
}

/// Thousands of photos are not read in every sync: the same size and time are
/// enough, and what was compared once is remembered.
#[test]
fn mirror_reads_only_what_may_have_changed() {
    use std::time::{Duration, SystemTime};
    let fx = common::fixture();
    with_setup(&fx, "[resources.mirror]\nenabled = true\n");
    let mirror = fx.dir.path().join("nas");
    std::fs::create_dir_all(&mirror).unwrap();
    let run = |compare: bool| {
        let v = mirrored(&fx, &mirror, if compare { &["--compare"][..] } else { &[] });
        (v["to_mirror"].as_array().unwrap().len(), v["compared"].as_u64().unwrap(), v["differ"].clone())
    };
    let none = serde_json::json!([]);
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_001);
    let time = |p: &Path, t: SystemTime| std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    let (here, there) = (fx.root().join("media/a.jpg"), mirror.join("media/a.jpg"));
    time(&here, base);
    assert_eq!(run(false), (4, 0, none.clone()));
    let kept = std::fs::metadata(&there).unwrap().modified().unwrap();
    assert_eq!(kept, base, "a copy has the time of its file");
    assert_eq!(run(false), (0, 0, none.clone()));
    // a place with times in steps of two seconds, seen for the first time
    let forget = || std::fs::remove_file(fx.root().join(".seogo/local/mirror-seen.json")).unwrap();
    time(&there, base + Duration::from_secs(1));
    forget();
    assert_eq!(run(false), (0, 0, none.clone()));
    // one that gives files a time of its own: compared once, then remembered
    time(&there, base + Duration::from_secs(5_000_000));
    assert_eq!(run(false), (0, 1, none.clone()));
    assert_eq!(run(false), (0, 0, none.clone()));
    // touched here again: compared again
    time(&here, base + Duration::from_secs(60));
    assert_eq!(run(false), (0, 1, none.clone()));
    // other content of the same size: read, named every time, never overwritten
    std::fs::write(&there, "other").unwrap();
    time(&there, base + Duration::from_secs(7_000_000));
    let differ = serde_json::json!(["media/a.jpg"]);
    assert_eq!(run(false), (0, 1, differ.clone()));
    assert_eq!(run(false), (0, 0, differ.clone()), "known, not read again");
    // of another size: known without reading
    std::fs::write(&there, "longer than before").unwrap();
    assert_eq!(run(false), (0, 0, differ.clone()));
    // changed after that: read, although the time says that it is the same
    std::fs::write(&there, "other").unwrap();
    time(&there, base + Duration::from_secs(60));
    assert_eq!(run(false), (0, 1, differ.clone()));
    // a copy that lost its content and kept size and time is found only by
    // reading all, and named from then on
    std::fs::write(&there, "photo").unwrap();
    time(&there, base + Duration::from_secs(61));
    assert_eq!(run(false), (0, 1, none.clone()));
    std::fs::write(&there, "other").unwrap();
    time(&there, base + Duration::from_secs(61));
    assert_eq!(run(false), (0, 0, none.clone()));
    assert_eq!(run(true), (0, 4, differ.clone()));
    assert_eq!(run(false), (0, 0, differ));
    // somebody put it right
    std::fs::write(&there, "photo").unwrap();
    assert_eq!(run(false), (0, 1, none));
    std::fs::write(&there, "other").unwrap();
    assert_eq!((fx.read("media/a.jpg"), std::fs::read_to_string(&there).unwrap()), ("photo".into(), "other".into()));
}

/// A workspace whose photos are all excluded, and its mirror.
fn with_photos() -> (common::Fx, setup::Setup, std::path::PathBuf) {
    let fx = common::fixture();
    fx.write(
        ".seogo/setup.toml",
        "schema_version = 1\n[[resources.tracking]]\npath = \"photos/**\"\nstore = \"exclude\"\n[resources.mirror]\nenabled = true\n",
    );
    let nas = fx.dir.path().join("nas");
    std::fs::create_dir_all(&nas).unwrap();
    let s = setup::load(fx.root()).unwrap().unwrap();
    (fx, s, nas)
}

/// For a file that is not in git the mirror may have the only copy: one that
/// was changed during the copy is not taken for a copy of what it is now.
#[test]
fn a_file_changed_while_it_is_copied_is_copied_again() {
    use seogo::txn::fault;
    let (fx, s, nas) = with_photos();
    let run = || setup::mirror_in(&fx.ws, &s, &nas, false, false).unwrap();
    let (here, there) = (fx.root().join("photos/a.jpg"), nas.join("photos/a.jpg"));
    fx.write("photos/a.jpg", "before");
    fx.write("photos/b.jpg", "b");
    // the same size: only the time tells
    let file = here.clone();
    let later = std::time::SystemTime::now() + std::time::Duration::from_millis(500);
    fault::on("mirror_copied", move || {
        std::fs::write(&file, "after!").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
    });
    let v = run();
    assert_eq!((&v["to_mirror"], &v["left_count"]), (&serde_json::json!(["photos/b.jpg"]), &serde_json::json!(1)), "{v}");
    assert!(v["left"][0]["why"].as_str().unwrap().contains("changed while") && v["error"].as_str().unwrap().contains("1 file(s)"), "{v}");
    assert!(!there.exists() && std::fs::read_dir(nas.join("photos")).unwrap().count() == 1);
    let v = run();
    assert_eq!((&v["to_mirror"], v.get("left")), (&serde_json::json!(["photos/a.jpg"]), None), "{v}");
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "after!");
    // changed right after the copy: read, however near the times are
    std::fs::write(&here, "newer!").unwrap();
    std::fs::File::options().write(true).open(&here).unwrap().set_modified(later + std::time::Duration::from_millis(500)).unwrap();
    assert_eq!(run()["differ"], serde_json::json!(["photos/a.jpg"]));
}

/// What a copy left behind that was cut off is no photo.
#[test]
fn half_copies_do_not_travel() {
    let (fx, s, nas) = with_photos();
    std::fs::create_dir_all(nas.join("photos")).unwrap();
    for name in [".a.jpg.seogo-tmp", ".a.jpg.0011aabb.seogo-tmp"] {
        std::fs::write(nas.join("photos").join(name), "half").unwrap();
        fx.write(&format!("photos/{}", name.replace("a.jpg", "b.jpg")), "half");
    }
    let v = setup::mirror_in(&fx.ws, &s, &nas, false, false).unwrap();
    assert_eq!((&v["to_mirror"], &v["from_mirror"]), (&serde_json::json!([]), &serde_json::json!([])), "{v}");
}

/// Copies that were cut off do not pile up. Another PC may be writing one
/// right now, so only those go that this PC has known for a day and that have
/// not grown, and only names that seogo makes.
#[test]
fn half_copies_go_after_a_day() {
    let (fx, s, nas) = with_photos();
    fx.write("photos/a.jpg", "a");
    std::fs::create_dir_all(nas.join("photos")).unwrap();
    let ours = "photos/.a.jpg.0011aabb.seogo-tmp";
    let grows = "photos/.b.jpg.0011aabb.seogo-tmp";
    let others = ["photos/.a.jpg.seogo-tmp", "photos/.c.jpg.0011AABB.seogo-tmp", "photos/a.jpg.0011aabb.seogo-tmp.txt"];
    for name in [&[ours, grows], &others[..]].concat() {
        std::fs::write(nas.join(name), "half").unwrap();
    }
    fx.write(ours, "half");
    let run = |dry| setup::mirror_in(&fx.ws, &s, &nas, dry, false).unwrap();
    for _ in 0..2 {
        assert!(run(false)["half_copies_deleted"].is_null());
    }
    let seen = fx.root().join(".seogo/local/mirror-seen.json");
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
    let half = v["half"].as_object_mut().unwrap();
    assert_eq!(half.len(), 3, "{half:?}");
    for first in half.values_mut() {
        first[0] = serde_json::json!(first[0].as_i64().unwrap() - 86_400);
    }
    std::fs::write(&seen, v.to_string()).unwrap();
    std::fs::write(nas.join(grows), "more than half").unwrap();
    assert!(run(true)["half_copies_deleted"].is_null() && nas.join(ours).exists());
    assert_eq!(run(false)["half_copies_deleted"], 2);
    assert!(!nas.join(ours).exists() && !fx.root().join(ours).exists());
    for name in [&[grows], &others[..]].concat() {
        assert!(nas.join(name).exists(), "{name}");
    }
}

/// A photo without the right to write has a copy as well.
#[test]
fn a_read_only_file_is_copied() {
    let (fx, s, nas) = with_photos();
    fx.write("photos/a.jpg", "a");
    let file = fx.root().join("photos/a.jpg");
    let before = std::fs::metadata(&file).unwrap().permissions();
    let mut mode = before.clone();
    mode.set_readonly(true);
    std::fs::set_permissions(&file, mode.clone()).unwrap();
    let v = setup::mirror_in(&fx.ws, &s, &nas, false, false).unwrap();
    assert_eq!((&v["to_mirror"], v.get("error")), (&serde_json::json!(["photos/a.jpg"]), None), "{v}");
    let there = nas.join("photos/a.jpg");
    assert!(std::fs::metadata(&there).unwrap().permissions().readonly());
    // (so that the folders of the test can be deleted)
    for p in [file, there] {
        std::fs::set_permissions(p, before.clone()).unwrap();
    }
}

/// A file another program has open holds up only itself, and what was read of
/// the others stays known.
#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_read_is_left_and_the_others_go_on() {
    use std::os::windows::fs::OpenOptionsExt;
    let (fx, s, nas) = with_photos();
    std::fs::create_dir_all(nas.join("photos")).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for i in 0..6 {
        fx.write(&format!("photos/{i}.jpg"), &i.to_string());
        if i < 4 {
            let there = nas.join(format!("photos/{i}.jpg"));
            std::fs::write(&there, i.to_string()).unwrap();
            std::fs::File::options().write(true).open(there).unwrap().set_modified(old).unwrap();
        }
    }
    let run = || setup::mirror_in(&fx.ws, &s, &nas, false, false).unwrap();
    let hold = |i: usize| std::fs::OpenOptions::new().read(true).share_mode(0).open(fx.root().join(format!("photos/{i}.jpg"))).unwrap();
    let held = [hold(0), hold(4)];
    let v = run();
    assert_eq!(
        (&v["to_mirror"], &v["compared"], &v["left_count"]),
        (&serde_json::json!(["photos/5.jpg"]), &serde_json::json!(3), &serde_json::json!(2)),
        "{v}"
    );
    assert_eq!((&v["left"][0]["path"], &v["left"][1]["path"]), (&serde_json::json!("photos/0.jpg"), &serde_json::json!("photos/4.jpg")), "{v}");
    assert_eq!(run()["compared"], 0);
    drop(held);
    let v = run();
    assert_eq!((&v["to_mirror"], &v["compared"], v.get("error")), (&serde_json::json!(["photos/4.jpg"]), &serde_json::json!(1), None), "{v}");
}

/// `--plan`: an agent shows the plan in a chat and carries out exactly that one.
#[test]
fn a_plan_is_carried_out_by_its_code_only_while_it_is_the_same() {
    let fx = common::fixture();
    git_repo(fx.root());
    let client = |branch: &str| {
        format!(
            "schema_version = 1\n[agents]\n[[clients]]\nname = \"c\"\ncheck = [\"git\", \"rev-parse\", \"--verify\", \"-q\", \"refs/heads/{branch}\"]\nregister = [\"git\", \"init\", \"-q\", \"{branch}\"]\n"
        )
    };
    let code = |v: &serde_json::Value| v["plan"].as_str().unwrap_or_else(|| panic!("{v}")).to_string();
    fx.write(".seogo/setup.toml", &client("one"));
    let first = code(&setup::setup(&fx.ws, false).unwrap());
    assert_eq!(first, code(&setup::setup(&fx.ws, false).unwrap()), "the same plan has the same code");
    // another command, or another text in a file it changes: another plan
    fx.write(".seogo/setup.toml", &client("two"));
    let r = setup::apply_plan(&fx.ws, false, &first).unwrap();
    assert!(r["ok"] == false && r["applied"] == false && r["error"].as_str().unwrap().contains("Nothing has run"), "{r}");
    let second = code(&r);
    fx.write("AGENTS.md", "# Ours\n");
    let third = code(&setup::apply_plan(&fx.ws, false, &second).unwrap());
    assert_ne!(second, third);
    fx.write(".gitignore", "# ours\n");
    let fourth = code(&setup::apply_plan(&fx.ws, false, &third).unwrap());
    assert_ne!(third, fourth);
    // the room tokens would go to another file
    let ours = fx.read(".seogo/setup.toml");
    fx.write(".seogo/setup.toml", &ours.replace("schema_version = 1\n", "schema_version = 1\nrooms = [\"HR\"]\n"));
    let _ = std::fs::remove_file(fx.token_dir().join("rooms.toml"));
    let config = fx.read("seogo.toml");
    let here = code(&setup::setup(&fx.ws, false).unwrap());
    fx.write("seogo.toml", &config.replace("rooms.toml", "other-rooms.toml"));
    assert_ne!(here, code(&setup::setup(&fx.ws, false).unwrap()));
    fx.write("seogo.toml", &config);
    fx.write(".seogo/setup.toml", &ours);
    assert!(!fx.root().join("one").exists() && !fx.root().join("two").exists(), "nothing has run");
    assert_eq!(fx.read("AGENTS.md"), "# Ours\n");
    // the command line: without a terminal it names the code, never --yes
    let run = |args: &[&str]| {
        let o = common::seogo()
            .args([&["--workspace", fx.root().to_str().unwrap(), "setup"], args].concat())
            .env("HOME", fx.dir.path())
            .env("USERPROFILE", fx.dir.path())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    let (_, said) = run(&["--apply"]);
    assert!(said.contains("--plan") && !said.contains("--yes") && !fx.root().join("two").exists(), "{said}");
    assert_eq!(run(&["--apply", "--plan", "0123"]).0, 1);
    assert_eq!(run(&["--plan", &fourth]).0, 2, "--plan without --apply");
    assert!(!fx.root().join("two").exists());
    // the plan that was shown
    let done = setup::apply_plan(&fx.ws, false, &fourth).unwrap();
    assert!(done["ok"] == true && done["applied"] == true, "{done}");
    assert!(fx.root().join("two").exists() && fx.read("AGENTS.md").starts_with("# Ours\n\n<!-- seogo:agents"), "{done}");
    // done: the code again does nothing and is no error
    let again = setup::apply_plan(&fx.ws, false, &fourth).unwrap();
    assert!(again["ok"] == true && again["applied"] == false && again["plan"].is_null(), "{again}");
}

/// A command that prints its arguments, or a file with room tokens, and fails.
#[test]
fn output_of_a_failed_command_shows_no_token() {
    let fx = common::fixture();
    git_repo(fx.root());
    let (server, room) = ("server-token-of-this-test", "room-token-of-this-test");
    std::fs::write(fx.token_dir().join("token"), server).unwrap();
    let rooms = format!("{room} = \"HR\"\n");
    std::fs::write(fx.token_dir().join("rooms.toml"), &rooms).unwrap();
    fx.write("r", &rooms);
    fx.write("e", "");
    let client = |name: &str, register: &str| {
        format!(
            "[[clients]]\nname = \"{name}\"\ncheck = [\"git\", \"rev-parse\", \"--verify\", \"-q\", \"refs/heads/none\"]\nregister = [\"git\", {register}]\n"
        )
    };
    let text = [client("args", "\"{url}\""), client("file", "\"diff\", \"--no-index\", \"--exit-code\", \"e\", \"r\"")].concat();
    fx.write(".seogo/setup.toml", &format!("schema_version = 1\n{text}"));
    let done = setup::setup(&fx.ws, true).unwrap();
    for step in ["client args", "client file"] {
        let a = done["actions"].as_array().unwrap().iter().find(|a| a["step"] == step).unwrap();
        assert!(a["status"] == "failed" && a["detail"].as_str().unwrap().contains("<redacted>"), "{a}");
    }
    let all = done.to_string();
    assert!(!all.contains(server) && !all.contains(room), "{all}");
}

/// `seogo doctor` and the `seogo setup` plan never run a command from the
/// committed setup.toml (a clone or pull could plant one); only
/// `seogo setup --apply` does.
#[test]
fn doctor_and_plan_never_run_setup_toml_commands() {
    let fx = common::fixture();
    git_repo(fx.root());
    let marker = |name: &str| format!("[\"git\", \"init\", \"-q\", \"{name}\"]");
    fx.write(
        ".seogo/setup.toml",
        &format!(
            "schema_version = 1\n[[clients]]\nname = \"planted\"\ncheck = {}\nregister = {}\n[schedule]\ncommit_at = \"23:30\"\nrunner = \"command\"\ncheck = {}\nregister = {}\n",
            marker("ran-client-check"),
            marker("ran-client-register"),
            marker("ran-schedule-check"),
            marker("ran-schedule-register")
        ),
    );
    let ran = |fx: &common::Fx| {
        ["ran-client-check", "ran-client-register", "ran-schedule-check", "ran-schedule-register"].iter().filter(|m| fx.root().join(m).exists()).count()
    };
    let doc = setup::doctor(&fx.ws);
    assert_eq!(ran(&fx), 0, "doctor ran a setup.toml command: {doc}");
    let plan = setup::setup(&fx.ws, false).unwrap();
    assert_eq!(ran(&fx), 0, "the plan ran a setup.toml command: {plan}");
    // the CLI without --apply, and --apply without a terminal or --yes, run nothing either
    for args in [vec!["setup"], vec!["setup", "--apply"], vec!["doctor"]] {
        let mut all = vec!["--workspace", fx.root().to_str().unwrap()];
        all.extend(args.iter().copied());
        common::seogo().args(&all).env("HOME", fx.dir.path()).env("USERPROFILE", fx.dir.path()).stdin(std::process::Stdio::null()).output().unwrap();
        assert_eq!(ran(&fx), 0, "{args:?} ran a setup.toml command");
    }
    // --apply runs the checks (each passes here, so nothing is registered)
    let done = setup::setup(&fx.ws, true).unwrap();
    assert_eq!(done["ok"], true, "{done}");
    assert!(fx.root().join("ran-client-check").exists() && fx.root().join("ran-schedule-check").exists());
    assert!(!fx.root().join("ran-client-register").exists());
    // what --apply confirmed is remembered; a changed command is new again
    let again = setup::setup(&fx.ws, false).unwrap();
    assert!(again["actions"].as_array().unwrap().iter().all(|a| a["status"] != "would"), "{again}");
    let text = fx.read(".seogo/setup.toml").replace("ran-client-check", "ran-client-check-2");
    fx.write(".seogo/setup.toml", &text);
    let changed = setup::setup(&fx.ws, false).unwrap();
    let client = changed["actions"].as_array().unwrap().iter().find(|a| a["step"] == "client planted").unwrap().clone();
    assert_eq!(client["status"], "would", "{changed}");
    assert!(!fx.root().join("ran-client-check-2").exists());
}

fn ignored(root: &Path, rel: &str) -> bool {
    std::process::Command::new("git")
        .args(["-c", "core.ignorecase=false", "check-ignore", "-q", "--no-index", rel])
        .current_dir(root)
        .status()
        .unwrap()
        .success()
}

fn attr(root: &Path, rel: &str, name: &str) -> String {
    let out = git(root, &["-c", "core.ignorecase=false", "check-attr", name, "--", rel]);
    out.rsplit(": ").next().unwrap_or("").to_string()
}

/// The generated blocks agree with the rules where git's own rules differ:
/// a git rule inside an excluded folder, a git rule before an lfs rule, and
/// extensions in another case on a case-sensitive file system.
#[test]
fn generated_blocks_handle_reincludes_lfs_overrides_and_case() {
    let fx = common::fixture();
    git_repo(fx.root());
    let rules = r#"schema_version = 1
[[resources.tracking]]
path = "resources/keep/**"
store = "git"
[[resources.tracking]]
path = "resources/**"
store = "exclude"
[[resources.tracking]]
path = "assets/small/**"
store = "git"
[[resources.tracking]]
ext = ["png"]
store = "lfs"
[[resources.tracking]]
ext = ["mp4"]
store = "exclude"
"#;
    fx.write(".seogo/setup.toml", rules);
    for f in [
        "resources/keep/a.txt",
        "resources/keep/deep/b.txt",
        "resources/other/c.txt",
        "assets/small/icon.png",
        "assets/big.png",
        "clips/CLIP.MP4",
        "clips/x.mp4",
    ] {
        fx.write(f, "x");
    }
    setup::ensure_blocks(&fx.ws, false).unwrap();
    let s = setup::load(fx.root()).unwrap().unwrap();
    for (rel, store, _) in setup::classify(&fx.ws, &s) {
        if rel.starts_with('.') || !(rel.starts_with("resources/") || rel.starts_with("assets/") || rel.starts_with("clips/")) {
            continue;
        }
        assert_eq!(ignored(fx.root(), &rel), store == "exclude", "{rel} is {store}");
        let filter = attr(fx.root(), &rel, "filter");
        if store == "lfs" {
            assert_eq!(filter, "lfs", "{rel}");
        } else if store == "git" {
            assert_ne!(filter, "lfs", "{rel} is git but goes to lfs");
        }
    }
    assert!(!ignored(fx.root(), "resources/keep/deep/b.txt"));
    assert!(ignored(fx.root(), "clips/CLIP.MP4"));
    assert_eq!(attr(fx.root(), "assets/big.png", "filter"), "lfs");
    assert_ne!(attr(fx.root(), "assets/small/icon.png", "filter"), "lfs");
}

/// The storage scan skips build folders from [settings] exclude (not those a
/// rule names); sizes and versions are parsed safely.
#[test]
fn scan_skips_excluded_folders_and_parsing_is_safe() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml").replace(
        "exclude = [\".git\", \".seogo\", \"memories\", \"templates\"]",
        "exclude = [\".git\", \".seogo\", \"memories\", \"templates\", \"target\", \"media\"]",
    );
    fx.write("seogo.toml", &cfg);
    fx.write(
        ".seogo/setup.toml",
        "schema_version = 1\n[[resources.tracking]]\next = [\"bin\"]\nstore = \"exclude\"\n[[resources.tracking]]\npath = \"media/**\"\nstore = \"exclude\"\n",
    );
    fx.write("target/debug/huge.bin", "x");
    fx.write("media/photo.jpg", "x");
    fx.ws.invalidate();
    let s = setup::load(fx.root()).unwrap().unwrap();
    let files: Vec<String> = setup::classify(&fx.ws, &s).into_iter().map(|(f, _, _)| f).collect();
    assert!(!files.iter().any(|f| f.starts_with("target/")), "{files:?}");
    assert!(files.contains(&"media/photo.jpg".to_string()), "a folder a rule names is scanned: {files:?}");
    assert!(setup::parse_size("99999999999999999999GB").is_err());
    assert!(setup::parse_size("18446744073709551615GB").is_err());
    assert!(!setup::version_at_least("0.1.0-alpha.1", "0.1.0"));
    assert!(setup::version_at_least("0.1.0", "0.1.0-alpha.1"));
    assert!(setup::version_at_least("0.1.0+build.5", "0.1.0"));
    // each is older than the next: a development build lies between two releases
    let v = ["0.3.1", "0.4.0-dev", "0.4.0-dev.1", "0.4.0-dev.9", "0.4.0-dev.10", "0.4.0", "0.4.1-dev.1"];
    for (i, a) in v.iter().enumerate() {
        for (j, b) in v.iter().enumerate() {
            assert_eq!(setup::version_at_least(a, b), i >= j, "{a} >= {b}");
        }
    }
}

/// Rules that need a list of files (size or kind) give the same block on
/// every PC: a file listed by another PC and missing here (excluded files
/// do not travel through git) stays listed; it leaves the list when it is
/// here and no longer matches, or when the rule changes.
#[test]
fn listed_files_survive_a_pc_without_them() {
    let fx = common::fixture();
    git_repo(fx.root());
    with_setup(&fx, "");
    setup::ensure_blocks(&fx.ws, false).unwrap();
    let first = fx.read(".gitignore");
    assert!(first.contains("/big/large.bin"), "{first}");
    // PC B: the excluded file is not there
    std::fs::remove_file(fx.root().join("big/large.bin")).unwrap();
    assert!(setup::ensure_blocks(&fx.ws, false).unwrap().is_empty(), "{}", fx.read(".gitignore"));
    assert_eq!(fx.read(".gitignore"), first);
    assert!(ignored(fx.root(), "big/large.bin"));
    // the file comes back small: it matches no exclude rule any more
    fx.write("big/large.bin", "z");
    assert_eq!(setup::ensure_blocks(&fx.ws, false).unwrap(), vec![".gitignore"]);
    assert!(!fx.read(".gitignore").contains("/big/large.bin"));
    // listed again, then the rule changes while the file is away: dropped
    fx.write("big/large.bin", &"y".repeat(4096));
    setup::ensure_blocks(&fx.ws, false).unwrap();
    assert!(fx.read(".gitignore").contains("/big/large.bin"));
    std::fs::remove_file(fx.root().join("big/large.bin")).unwrap();
    let t = fx.read(".seogo/setup.toml").replace("min_size = \"2KB\"", "min_size = \"3KB\"");
    fx.write(".seogo/setup.toml", &t);
    setup::ensure_blocks(&fx.ws, false).unwrap();
    assert!(!fx.read(".gitignore").contains("/big/large.bin"), "{}", fx.read(".gitignore"));
}

/// M1: rules like a real team's (an avatar folder kept in git ahead of a video
/// exclusion, upper-case extensions, a whole `resources/` folder) give
/// blocks that git reads the same way, and a file committed before the rules
/// stays tracked: doctor reports it, nothing untracks it.
#[test]
fn team_like_rules_agree_with_git_and_keep_tracked_files() {
    let fx = common::fixture();
    git_repo(fx.root());
    fx.write("resources/old/committed.png", "committed before the rules");
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "init"]);
    fx.write(
        ".seogo/setup.toml",
        r#"schema_version = 1
min_seogo = "0.1.0"
rooms = ["HR"]

[[resources.tracking]]
path = "personas/*/chat-avatar/**"
store = "git"

[[resources.tracking]]
ext = ["mp4", "mov", "webm", "m4v", "mkv"]
store = "exclude"

[[resources.tracking]]
path = "resources/**"
store = "exclude"
"#,
    );
    let files = [
        ("personas/00000001-a/chat-avatar/avatar-512.webp", false),
        ("personas/00000001-a/chat-avatar/intro.mp4", false),
        ("personas/00000001-a/clip.MP4", true),
        ("docs/talk.Mov", true),
        ("resources/personas/00000001-a/face.png", true),
        ("resources/photos/INDEX.md", true),
        ("personas/00000001-a/SOUL.md", false),
    ];
    for (f, _) in files {
        fx.write(f, "x");
    }
    setup::ensure_blocks(&fx.ws, false).unwrap();
    let s = setup::load(fx.root()).unwrap().unwrap();
    let classes: std::collections::HashMap<String, String> = setup::classify(&fx.ws, &s).into_iter().map(|(f, st, _)| (f, st)).collect();
    for (f, excluded) in files {
        assert_eq!(classes[f] == "exclude", excluded, "{f} is {}", classes[f]);
        assert_eq!(ignored(fx.root(), f), excluded, "git check-ignore for {f}:\n{}", fx.read(".gitignore"));
    }
    // already tracked: still tracked after the blocks, and doctor says so
    assert_eq!(git(fx.root(), &["ls-files", "resources/old/committed.png"]), "resources/old/committed.png");
    let d = setup::doctor(&fx.ws).to_string();
    assert!(d.contains("excluded by the rules but committed") && d.contains("resources/old/committed.png"), "{d}");
    assert_eq!(git(fx.root(), &["ls-files", "resources/old/committed.png"]), "resources/old/committed.png");
}

/// M1: a .gitignore that cannot be read as text is an error, never replaced
/// by the block alone.
#[test]
fn unreadable_git_files_are_not_replaced() {
    let fx = common::fixture();
    git_repo(fx.root());
    with_setup(&fx, "");
    let raw = b"# rules a person wrote\n/secret-\xff-folder/\n".to_vec();
    std::fs::write(fx.root().join(".gitignore"), &raw).unwrap();
    let e = setup::ensure_blocks(&fx.ws, false).unwrap_err();
    assert!(e.contains("not UTF-8"), "{e}");
    assert_eq!(std::fs::read(fx.root().join(".gitignore")).unwrap(), raw);
    let d = setup::doctor(&fx.ws).to_string();
    assert!(d.contains("not UTF-8"), "{d}");
    let stray: Vec<_> = std::fs::read_dir(fx.root()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("seogo-tmp")).collect();
    assert!(stray.is_empty());
}

// ------------------------------------------------------------------ 0.1.1: Windows tasks

/// Windows autostart and the daily commit register a task for the current
/// user only (`Register-ScheduledTask`, a logon trigger for this user,
/// `Limited`), never `schtasks /SC ONLOGON`, which a standard user cannot
/// use; an existing task with the name is kept; no `"` reaches the
/// PowerShell command line; a trailing backslash cannot escape a quote.
#[test]
fn windows_tasks_need_no_administrator() {
    let t = setup::WindowsTask {
        name: "seogo-ws-0a1b2c",
        exe: r"no-such-dir\seogo.exe",
        workspace: r"ws\it's here\",
        args: &["serve", "--http"],
        trigger: setup::WindowsTrigger::Logon,
    };
    let s = t.script();
    assert!(!s.contains("schtasks") && !s.contains('"'), "{s}");
    assert!(s.contains("-AtLogOn -User $u") && s.contains("-RunLevel Limited") && s.contains("-LogonType Interactive"), "{s}");
    assert!(s.contains("already exists; kept as it is"), "{s}");
    // values go in as base64 only; the trailing backslash is doubled
    assert!(!s.split_once("#>").unwrap().1.contains("it's here"), "{s}");
    assert!(s.contains(&format!("'{}'", seogo::util::base64(br"ws\it's here\\"))), "{s}");
    assert!(s.starts_with(r"<# task seogo-ws-0a1b2c: no-such-dir\seogo.exe --workspace 'ws\it's here\' serve --http (at logon) #> "), "{s}");
    assert!(s.contains("-ExecutionTimeLimit ([TimeSpan]::Zero)"), "the server is not stopped after 72 hours: {s}");
    assert_eq!(t.install()[0], "powershell.exe");
    assert_eq!(t.check(), vec!["schtasks", "/Query", "/TN", "seogo-ws-0a1b2c"]);
    let daily = setup::WindowsTask { trigger: setup::WindowsTrigger::Daily("23:30"), args: &["commit"], ..t };
    assert!(
        daily.script().contains(&format!("-Daily -At ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))", seogo::util::base64(b"23:30")))
    );
}

/// `seogo setup --apply` says why no server came, and starts none on a port
/// that another program has.
#[test]
fn a_server_that_does_not_start_is_told() {
    let fx = common::fixture();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut cfg = (*fx.ws.config().unwrap()).clone();
    cfg.server.port = listener.local_addr().unwrap().port();
    let start: Vec<String> = ["git", "init", "-q", "started"].iter().map(|a| a.to_string()).collect();
    let wait = seogo::service::Patience { first: std::time::Duration::from_secs(1), ..Default::default() };
    let e = setup::start_server(&fx.ws, &cfg, &start, wait).unwrap_err();
    assert!(e.contains("used by another program") && !fx.root().join("started").exists(), "{e}");
    let addr = listener.local_addr().unwrap();
    drop(listener);
    // a program that another test starts right now keeps the port open until it runs
    for _ in 0..500 {
        if std::net::TcpStream::connect(addr).is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let e = setup::start_server(&fx.ws, &cfg, &start, wait).unwrap_err();
    assert!(e.contains("nothing answers") && fx.root().join("started").exists(), "{e}");
}

#[test]
fn base64_matches_rfc_4648() {
    for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
        assert_eq!(seogo::util::base64(i.as_bytes()), o);
    }
    assert_eq!(seogo::util::base64(&[0xff, 0xfe, 0xfd]), "//79");
}

/// Review 0.1.1, M2: no name, path or time reaches the task script as text.
/// PowerShell runs the script up to the task action (nothing is
/// registered) with values full of quotes PowerShell ends strings at
/// (' and U+2018 to U+201B), `$()`, `;`, `#>` and wildcards, and gets
/// exactly those values back; the injected command never runs.
#[cfg(windows)]
#[test]
fn windows_task_values_cannot_inject_commands() {
    let evil = "x\u{2019});Write-Output INJECTED;exit #\u{2018}\u{201a}\u{201b}'$(Write-Output INJECTED)\"#>[a]*";
    let ws = format!(r"dir\{evil}\ws");
    let exe = format!(r"dir\{evil}\seogo.exe");
    let name = format!("seogo-commit-{evil}");
    let t = setup::WindowsTask { name: &name, exe: &exe, workspace: &ws, args: &["commit"], trigger: setup::WindowsTrigger::Daily("23:30") };
    // everything but the lookup and the registration
    let mut lines: Vec<String> = t
        .script_lines()
        .into_iter()
        .filter(|l| !l.contains("Get-ScheduledTask") && !l.starts_with("Register-ScheduledTask") && !l.contains("registered task"))
        .collect();
    lines.insert(0, "[Console]::OutputEncoding = [Text.Encoding]::UTF8".into());
    lines.push("Write-Output ('N=' + $n); Write-Output ('E=' + $a.Execute); Write-Output ('A=' + $a.Arguments); Write-Output ('W=' + $a.WorkingDirectory); Write-Output ('T=' + ([datetime]$t.StartBoundary).ToString('HH:mm'))".into());
    let o = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &lines.join("; ")]).output().unwrap();
    let out = format!("\n{}", String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"));
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(!out.lines().any(|l| l == "INJECTED"), "{out}");
    assert!(out.contains(&format!("\nN={name}\n")), "{out}");
    assert!(out.contains(&format!("\nE={exe}\n")), "{out}");
    assert!(out.contains(&format!("\nA=\"--workspace\" \"{ws}\" \"commit\"\n")), "{out}");
    assert!(out.contains(&format!("\nW={ws}\n")), "{out}");
    assert!(out.contains("\nT=23:30"), "{out}");
}

/// Two folders with one name have a daily commit each. The task of an older
/// seogo, which had the folder's name alone, counts for the folder it commits
/// and for no other.
#[cfg(windows)]
#[test]
fn folders_of_one_name_have_a_daily_commit_each() {
    let dir = tempfile::tempdir().unwrap();
    let schedule = |place: &str| {
        let root = dir.path().join(place).join("my notes");
        std::fs::create_dir_all(root.join(".seogo")).unwrap();
        std::fs::write(root.join("seogo.toml"), "schema_version = 1\n").unwrap();
        std::fs::write(root.join(".seogo/setup.toml"), "schema_version = 1\n[schedule]\nrunner = \"os\"\ncommit_at = \"23:30\"\n").unwrap();
        let ws = seogo::store::Workspace::open(&root, None).unwrap();
        let plan = setup::setup(&ws, false).unwrap();
        let step = plan["actions"].as_array().unwrap().iter().find(|a| a["step"] == "schedule").unwrap().clone();
        step["commands"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let (one, two) = (schedule("a"), schedule("b"));
    let name = |c: &[String]| c[1].split("<# task ").nth(1).unwrap().split(':').next().unwrap().to_string();
    assert!(name(&one).starts_with("seogo-commit-my_notes-") && name(&one) != name(&two), "{} {}", name(&one), name(&two));
    // the task as 0.3.1 registered it for the first folder: PowerShell looks into this list instead of the real one
    let ws = seogo::util::display_path(&dir.path().join("a").join("my notes").canonicalize().unwrap()).trim_start_matches("//?/").to_string();
    let there = |c: &[String], task: &str, ws: &str| {
        let script = c[0].split_once("-Command ").unwrap().1;
        let list = format!(
            "function Get-ScheduledTask {{ [pscustomobject]@{{ TaskName = '{task}'; Actions = @([pscustomobject]@{{ Arguments = '\"--workspace\" \"{ws}\" \"commit\"'.Replace('~', [string][char]34) }}) }} }}; "
        );
        // (a double quote does not get through a command line)
        let list = list.replace("\"", "~");
        std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &(list + script)]).status().unwrap().code()
    };
    assert_eq!(there(&one, "seogo-commit-my notes", &ws), Some(0), "the old one of this folder");
    assert_eq!(there(&two, "seogo-commit-my notes", &ws), Some(1), "it commits the other folder");
    assert_eq!(there(&two, &name(&two), "elsewhere"), Some(0));
    assert_eq!(there(&one, "seogo-commit-else", &ws), Some(1));
}

/// Registers a real task as the user running the tests, starts nothing,
/// and removes it again. Opt-in (it changes the Task Scheduler):
/// `SEOGO_TEST_WINDOWS_TASK=1 cargo test windows_task_registers`.
#[cfg(windows)]
#[test]
fn windows_task_registers_for_this_user() {
    if std::env::var("SEOGO_TEST_WINDOWS_TASK").as_deref() != Ok("1") {
        eprintln!("set SEOGO_TEST_WINDOWS_TASK=1 to register a real task; skipping");
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let name = format!("seogo-test-{}", seogo::util::random_hex());
    let wsp = seogo::util::display_path(ws.path());
    let t = setup::WindowsTask {
        name: &name,
        exe: env!("CARGO_BIN_EXE_seogo"),
        workspace: &wsp,
        args: &["serve", "--http"],
        trigger: setup::WindowsTrigger::Logon,
    };
    let run = |argv: Vec<String>| std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
    assert!(!run(t.check()).status.success(), "no such task yet");
    let o = run(t.install());
    let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    let registered = o.status.success() && run(t.check()).status.success();
    let again = run(t.install());
    let again_out = String::from_utf8_lossy(&again.stdout).to_string();
    let xml = run(vec!["schtasks".into(), "/Query".into(), "/TN".into(), name.clone(), "/XML".into()]);
    let xml = String::from_utf8_lossy(&xml.stdout).to_string();
    let _ = run(vec!["powershell.exe".into(), "-NoProfile".into(), "-Command".into(), format!("Unregister-ScheduledTask -TaskName '{name}' -Confirm:$false")]);
    assert!(registered, "{out}");
    assert!(again.status.success() && again_out.contains("already exists"), "{again_out}");
    // a logon trigger for this user, the default (least) run level, no time limit
    let trigger = xml.split("<LogonTrigger>").nth(1).unwrap_or_default();
    assert!(trigger.split("</LogonTrigger>").next().unwrap_or_default().contains("<UserId>"), "{xml}");
    assert!(xml.contains("seogow.exe") && !xml.contains("HighestAvailable") && xml.contains("PT0S"), "{xml}");
    assert!(!run(t.check()).status.success(), "removed again");
}

/// Review 0.1.1, M3: when seogow is ended (as `Stop-ScheduledTask` ends
/// it), the program it started ends too. A copy of seogow runs a stand-in
/// `seogo.exe` (a copy of ping that runs for a minute) in a temporary folder.
#[cfg(windows)]
#[test]
fn ending_seogow_ends_the_server() {
    let d = tempfile::tempdir().unwrap();
    let sys = std::env::var("SystemRoot").unwrap();
    std::fs::copy(std::path::Path::new(&sys).join(r"System32\PING.EXE"), d.path().join("seogo.exe")).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_seogow"), d.path().join("seogow.exe")).unwrap();
    let mut w = std::process::Command::new(d.path().join("seogow.exe")).args(["-n", "60", "127.0.0.1"]).spawn().unwrap();
    let ps = |script: String| {
        let o = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    // the stand-in, found by its parent (never another seogo.exe on this PC)
    let mut child = String::new();
    for _ in 0..100 {
        child = ps(format!("(Get-CimInstance Win32_Process -Filter 'ParentProcessId={}').ProcessId", w.id()));
        if !child.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(child.parse::<u32>().is_ok(), "the stand-in started: {child:?}");
    w.kill().unwrap();
    w.wait().unwrap();
    let mut alive = true;
    for _ in 0..50 {
        alive = !ps(format!("Get-Process -Id {child} -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id")).is_empty();
        if !alive {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if alive {
        let _ = std::process::Command::new("taskkill").args(["/PID", &child, "/F"]).output();
    }
    assert!(!alive, "the program seogow started ended with it");
}

/// `seogow` runs the seogo next to it with the same arguments and passes
/// its exit code on.
#[test]
fn seogow_runs_seogo_and_passes_the_exit_code() {
    let ok = std::process::Command::new(env!("CARGO_BIN_EXE_seogow")).arg("--version").status().unwrap();
    assert!(ok.success());
    let bad = std::process::Command::new(env!("CARGO_BIN_EXE_seogow")).arg("no-such-command").status().unwrap();
    assert!(!bad.success());
}

/// What the server says of writes it answered and cannot save is in `seogo doctor`.
#[test]
fn doctor_says_that_the_server_cannot_save() {
    let of = |state: &str| setup::writes_report(&serde_json::json!({"writes": {"state": state, "last_error": "the reason"}}));
    for state in ["ok", "waiting", "late", "conflict"] {
        assert_eq!(of(state), None, "{state}");
    }
    for (state, status) in [("starting", "warn"), ("failing", "warn"), ("stuck", "error")] {
        let i = of(state).unwrap();
        assert!(i["check"] == "answered writes" && i["status"] == status && i["detail"].as_str().unwrap().ends_with(": the reason"), "{i}");
    }
}

/// The `watch` item warns when the server falls behind outside changes or
/// runs at low priority, also for an older server without the new fields.
#[test]
fn doctor_warns_when_the_watcher_falls_behind() {
    let report = |watch: serde_json::Value, priority: serde_json::Value| {
        let mut w = serde_json::json!({"mode": "watching", "pending_changes": 1, "last_apply": "t", "last_apply_ms": 900.0, "overflows": 0, "errors": 0});
        w.as_object_mut().unwrap().extend(watch.as_object().unwrap().clone());
        setup::watch_report(&serde_json::json!({"watch": w, "priority": priority}))
    };
    let normal = serde_json::json!({"cpu": "normal", "io": "normal", "memory": "normal"});
    let none = serde_json::json!({});
    assert_eq!(report(none.clone(), normal.clone())["status"], "ok");
    assert_eq!(report(none.clone(), serde_json::Value::Null)["status"], "ok");
    assert_eq!(report(serde_json::json!({"oldest_waiting_ms": 20_000}), normal.clone())["status"], "ok");
    for (item, text) in [
        (report(serde_json::json!({"oldest_waiting_ms": 170_000}), normal.clone()), "a change has waited 170 s"),
        (report(serde_json::json!({"last_apply_ms": 168_090.7}), serde_json::Value::Null), "the last apply took 30 s or more"),
        (report(none, serde_json::json!({"cpu": "normal", "io": "low", "memory": "normal"})), "low priority"),
    ] {
        assert_eq!(item["status"], "warn", "{item}");
        assert!(item["detail"].as_str().unwrap().contains(text), "{item}");
    }
}
