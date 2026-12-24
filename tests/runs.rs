//! Every `seogo commit` and `seogo sync` is noted on this PC, so that a failure
//! at night can still be seen after the next run that works.

mod common;

use seogo::{runs, tools};
use serde_json::{Value, json};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The fixture workspace in a repository whose remote is a folder.
fn repository() -> common::Fx {
    let fx = common::fixture();
    let (a, remote) = (fx.root(), fx.dir.path().join("remote.git"));
    git(fx.dir.path(), &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
    git(a, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(a, &["config", k, v]);
    }
    fx.write(".gitignore", "/.seogo/local/\n");
    git(a, &["add", "-A"]);
    git(a, &["commit", "-q", "-m", "init"]);
    git(a, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(a, &["push", "-q", "-u", "origin", "main"]);
    fx
}

fn remember(fx: &common::Fx, text: &str) {
    let v = tools::memory_add(&fx.ws, tools::NewMemory { owner: "0001", text, source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0001", &[v["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
}

/// Run seogo: whether it ended with exit code 0.
fn seogo(root: &Path, args: &[&str]) -> bool {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
    c.args(["--workspace", root.to_str().unwrap()]).args(args).stdin(std::process::Stdio::null()).output().unwrap().status.success()
}

/// A hook that ends every `git commit` with an error.
fn refuse_commits(root: &Path) -> std::path::PathBuf {
    let h = root.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(h.parent().unwrap()).unwrap();
    std::fs::write(&h, "#!/bin/sh\necho 'the disk is slow today' >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&h, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    h
}

#[test]
fn a_failed_commit_stays_noted_after_one_that_works() {
    let fx = repository();
    let a = fx.root();
    remember(&fx, "Worth a commit.");
    let hook = refuse_commits(a);
    assert!(!seogo(a, &["commit"]));
    std::fs::remove_file(hook).unwrap();
    // a dry run changes nothing, and nothing is noted
    assert!(seogo(a, &["commit", "--dry-run"]));
    assert!(seogo(a, &["commit"]));
    assert!(!a.join(".seogo/local/commit-failed.json").exists());
    let r = runs::read(a).unwrap();
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!((&r[0]["cmd"], &r[0]["ok"]), (&json!("commit"), &json!(false)));
    assert!(r[0]["error"].as_str().unwrap().contains("the disk is slow today"), "{}", r[0]);
    assert!(r[0]["time"].as_str() <= r[0]["ended"].as_str() && r[0]["ended"].as_str() <= r[1]["time"].as_str(), "{r:?}");
    let head = git(a, &["rev-parse", "HEAD"]);
    assert_eq!((&r[1]["ok"], r[1].get("error")), (&json!(true), None));
    assert!(head.starts_with(r[1]["commits"][0]["commit"].as_str().unwrap()), "{}", r[1]);
    assert!(r[1]["commits"][0]["files"].as_u64().unwrap() > 0, "{}", r[1]);
    // nothing of what was written
    assert!(!fx.read(".seogo/local/runs.jsonl").contains("Worth a commit"));
}

#[test]
fn a_sync_notes_whether_it_pushed() {
    let fx = repository();
    let a = fx.root();
    remember(&fx, "Worth a backup.");
    assert!(seogo(a, &["sync"]));
    let remote = fx.dir.path().join("remote.git");
    let away = fx.dir.path().join("away.git");
    std::fs::rename(&remote, &away).unwrap();
    remember(&fx, "Worth another backup.");
    assert!(!seogo(a, &["sync", "--push", "--yes"]));
    let head = git(a, &["rev-parse", "HEAD"]);
    std::fs::rename(&away, &remote).unwrap();
    assert!(seogo(a, &["sync", "--push", "--yes"]));
    let r = runs::read(a).unwrap();
    let said: Vec<_> = r.iter().map(|r| json!([r["cmd"], r["ok"], r["pushed"]])).collect();
    assert_eq!(said, [json!(["sync", true, false]), json!(["sync", false, null]), json!(["sync", true, true])], "{r:?}");
    assert!(r[0]["outgoing"].as_u64().unwrap() > 0 && r[2]["outgoing"] == 0, "{r:?}");
    assert!(r[1]["error"].as_str().unwrap().contains("git fetch"), "{}", r[1]);
    // the commit was made before the fetch failed
    assert!(r[1]["commits"].as_array().unwrap().iter().any(|c| c["commit"] == head.as_str()), "{} {head}", r[1]);
    assert_eq!(r[2]["commits"], json!([]), "{}", r[2]);
}

#[test]
fn a_sync_notes_the_files_git_could_not_merge() {
    let fx = repository();
    let (a, b) = (fx.root(), fx.dir.path().join("b"));
    git(fx.dir.path(), &["clone", "-q", fx.dir.path().join("remote.git").to_str().unwrap(), b.to_str().unwrap()]);
    for (dir, text) in [(a, "here\n"), (b.as_path(), "there\n")] {
        std::fs::write(dir.join("both.txt"), text).unwrap();
        git(dir, &["add", "both.txt"]);
        git(dir, &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", text]);
    }
    git(&b, &["push", "-q"]);
    assert!(!seogo(a, &["sync"]));
    let r = runs::read(a).unwrap();
    assert_eq!((&r[0]["rebase_conflicts"], &r[0]["rebase_conflicts_count"]), (&json!(["both.txt"]), &json!(1)), "{r:?}");
}

/// The settings may be of a newer seogo: the nightly commit of this PC fails.
#[test]
fn a_commit_that_cannot_read_the_settings_is_noted() {
    let fx = repository();
    let a = fx.root();
    let settings = fx.read("seogo.toml");
    fx.write("seogo.toml", &format!("a_setting_of_tomorrow = 1\n{settings}"));
    assert!(!seogo(a, &["commit"]));
    let r = runs::read(a).unwrap();
    assert!(r[0]["ok"] == false && r[0]["error"].as_str().unwrap().contains("a_setting_of_tomorrow"), "{r:?}");
    // and a wrong path is not made a workspace
    let other = fx.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    assert!(!seogo(&other, &["commit"]));
    assert!(!other.join(".seogo").exists());
}

#[test]
fn a_run_that_was_ended_in_the_middle_has_only_its_start() {
    let fx = common::fixture();
    let a = fx.root();
    let stopped = std::panic::catch_unwind(|| runs::noted(a, "commit", false, || panic!("ended")));
    assert!(stopped.is_err());
    runs::noted(a, "commit", false, || Ok::<Value, String>(json!({"ok": true}))).unwrap();
    let r = runs::read(a).unwrap();
    assert_eq!((&r[0]["state"], &r[1]["state"]), (&json!("start"), &json!("end")), "{r:?}");
    assert!(r[0]["ok"].is_null() && r[0]["ended"].is_null(), "{r:?}");
}

/// The command works also when its run cannot be noted.
#[test]
fn a_note_that_cannot_be_written_stops_nothing() {
    let fx = repository();
    let a = fx.root();
    std::fs::create_dir_all(a.join(".seogo/local/runs.jsonl")).unwrap();
    remember(&fx, "Worth a commit.");
    let before = git(a, &["rev-parse", "HEAD"]);
    assert!(seogo(a, &["commit"]));
    assert_ne!(git(a, &["rev-parse", "HEAD"]), before);
}
