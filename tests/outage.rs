//! When the server is slow or stuck: memory writes wait in the pending queue,
//! clients record what they saw, and `seogo doctor` shows both, plus the
//! files `seogo commit` keeps leaving out.
mod common;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

const EXE: &str = env!("CARGO_BIN_EXE_seogo");

/// Run the CLI with its own per-user config folder. (exit code, stdout JSON or text, stderr)
fn seogo(fx: &common::Fx, args: &[&str]) -> (i32, Value, String) {
    let o = Command::new(EXE)
        .arg("--workspace")
        .arg(fx.root())
        .args(args)
        .env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"))
        .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
        .env_remove("SEOGO_ROOM_TOKEN")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let v = serde_json::from_str(&out).unwrap_or(Value::String(out));
    (o.status.code().unwrap_or(-1), v, String::from_utf8_lossy(&o.stderr).to_string())
}

fn pending_files(root: &Path) -> Vec<std::path::PathBuf> {
    seogo::pending::files(root)
}

fn add(fx: &common::Fx, text: &str, extra: &[&str]) -> (i32, Value, String) {
    let mut a = vec!["memory", "add", "--owner", "0001", "--text", text, "--room", "R1", "--actor", "t", "--date", "2026-05-01"];
    a.extend_from_slice(extra);
    seogo(fx, &a)
}

/// Hold the owner's memory lock the way a stuck write would.
fn hold_owner_lock(fx: &common::Fx, owner: &str) -> seogo::txn::Locked {
    let d = fx.root().join("memories/.locks");
    seogo::memory::lock_dir(&d).unwrap();
    seogo::txn::lock_file(&d.join(format!("{owner}.lock")), std::time::Duration::from_secs(10)).unwrap()
}

#[test]
fn memory_add_queues_when_the_lock_is_held_and_apply_writes_once() {
    let fx = common::fixture();
    let lock = hold_owner_lock(&fx, "0001");
    let (code, v, err) = add(&fx, "Likes tea.", &["--lock-wait", "0"]);
    assert_eq!(code, 2, "{v} {err}");
    assert_eq!(v["queued"], true, "{v}");
    assert!(v["error"].as_str().unwrap().contains("timed out"), "{v}");
    assert_eq!(pending_files(fx.root()).len(), 1);
    // the room token is never in the queued file
    let saved = std::fs::read_to_string(&pending_files(fx.root())[0]).unwrap();
    assert!(!saved.contains("room_token"), "{saved}");
    // --no-queue fails instead
    let (code, v, err) = add(&fx, "Likes coffee.", &["--lock-wait", "0", "--no-queue"]);
    assert_eq!(code, 1, "{v} {err}");
    assert!(err.contains("timed out"), "{err}");
    assert_eq!(pending_files(fx.root()).len(), 1);
    // listing changes nothing; doctor counts it
    let (code, v, _) = seogo(&fx, &["memory", "pending"]);
    assert_eq!((code, v["pending"].as_u64()), (0, Some(1)), "{v}");
    assert_eq!(v["items"][0]["owner"], "0001");
    let (_, d, _) = seogo(&fx, &["doctor"]);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "pending memory").unwrap().clone();
    assert_eq!(item["status"], "warn", "{item}");
    // the lock is free again: apply writes the entry and removes its file
    drop(lock);
    let (code, v, _) = seogo(&fx, &["memory", "pending", "--apply"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["applied"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["left"], 0);
    assert!(pending_files(fx.root()).is_empty());
    let (_, l, _) = seogo(&fx, &["memory", "list", "--owner", "0001"]);
    let texts: Vec<&str> = l["items"].as_array().unwrap().iter().filter_map(|m| m["text"].as_str()).collect();
    assert_eq!(texts.iter().filter(|t| **t == "Likes tea.").count(), 1, "{l}");
    // the write is in the audit log for `seogo commit`, with the room and actor
    let audit = fx.read(".seogo/local/audit.jsonl");
    assert!(audit.lines().any(|l| l.contains("\"memory_add\"") && l.contains("\"R1\"")), "{audit}");
    // nothing left: apply again does nothing
    let (_, v, _) = seogo(&fx, &["memory", "pending", "--apply"]);
    assert_eq!(v["applied"], json!([]), "{v}");
    let (_, d, _) = seogo(&fx, &["doctor"]);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "pending memory").unwrap().clone();
    assert_eq!(item["status"], "ok", "{item}");
}

#[test]
fn pending_entries_are_written_once_and_failures_stay() {
    let fx = common::fixture();
    let e = seogo::pending::MemoryEntry {
        owner: "0002".into(),
        text: "Reads at night.".into(),
        date: "2026-05-02".into(),
        source: "cli:R1:t".into(),
        room: "R1".into(),
        actor: "t".into(),
        ..Default::default()
    };
    // the same entry queued twice (a retry) is written once
    seogo::pending::enqueue(fx.root(), &e, "x").unwrap();
    seogo::pending::enqueue(fx.root(), &e, "x").unwrap();
    // an owner that does not exist fails and stays
    let bad = seogo::pending::MemoryEntry { owner: "9999".into(), ..e.clone() };
    seogo::pending::enqueue(fx.root(), &bad, "x").unwrap();
    let r = seogo::pending::apply(&fx.ws);
    assert_eq!(r["applied"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["duplicates"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["failed"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["left"], 1);
    let left = std::fs::read_to_string(&pending_files(fx.root())[0]).unwrap();
    let left: Value = serde_json::from_str(&left).unwrap();
    assert_eq!(left["owner"], "9999");
    assert_eq!(left["attempts"], 1);
    assert!(left["last_error"].as_str().is_some_and(|e| e != "x"), "{left}");
    let r = seogo::pending::apply(&fx.ws);
    assert_eq!(r["failed"].as_array().unwrap().len(), 1, "{r}");
    let left: Value = serde_json::from_str(&std::fs::read_to_string(&pending_files(fx.root())[0]).unwrap()).unwrap();
    assert_eq!(left["attempts"], 2);
    // only one process applies at a time; a second one skips
    let d = seogo::txn::local_folder(fx.root(), &[], true).unwrap();
    let _held = seogo::txn::lock_file(&d.join("pending.lock"), std::time::Duration::from_secs(10)).unwrap();
    let r = seogo::pending::apply(&fx.ws);
    assert_eq!(r["busy"], true, "{r}");
}

#[test]
fn refused_entries_are_never_queued() {
    let fx = common::fixture();
    // a secret, an unknown owner, a tag that is not allowed: errors, nothing queued
    let (code, _, err) = add(&fx, "passcode: 1234", &[]);
    assert_eq!(code, 1);
    assert!(err.contains("refused"), "{err}");
    let (code, _, _) = seogo(&fx, &["memory", "add", "--owner", "9999", "--text", "x", "--room", "R1", "--actor", "t"]);
    assert_eq!(code, 1);
    let (code, _, _) = add(&fx, "Tagged.", &["--tags", "nope"]);
    assert_eq!(code, 1);
    assert!(pending_files(fx.root()).is_empty());
    // a normal add writes directly and queues nothing
    let (code, v, err) = add(&fx, "Plain fact.", &[]);
    assert_eq!(code, 0, "{v} {err}");
    assert!(v["item"]["id"].is_string(), "{v}");
    assert!(pending_files(fx.root()).is_empty());
}

#[test]
fn server_start_applies_pending_entries() {
    let fx = common::fixture();
    let e = seogo::pending::MemoryEntry {
        owner: "0001".into(),
        text: "Queued while the server was down.".into(),
        date: "2026-05-03".into(),
        source: "cli:R1:t".into(),
        room: "R1".into(),
        actor: "t".into(),
        ..Default::default()
    };
    seogo::pending::enqueue(fx.root(), &e, "x").unwrap();
    // a stdio server whose stdin is closed starts, applies, and ends
    let o = Command::new(EXE)
        .args(["--workspace", fx.root().to_str().unwrap(), "serve"])
        .env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"))
        .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("pending memory entries: 1 written"), "{err}");
    assert!(pending_files(fx.root()).is_empty());
}

#[test]
fn log_incident_keeps_only_safe_fields_and_doctor_counts_them() {
    let fx = common::fixture();
    let (code, v, err) = seogo(&fx, &["log-incident", "--tool", "workspace_check", "--room", "R1", "--kind", "timeout", "--note", "no answer in 60s"]);
    assert_eq!(code, 0, "{v} {err}");
    // it goes into the call log folder, as an incident line
    let logs = fx.dir.path().join("config/logs");
    let lines = || -> Vec<Value> {
        seogo::calllog::files(&logs)
            .iter()
            .flat_map(|f| std::fs::read_to_string(&f.2).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Value>>())
            .collect()
    };
    let line = lines()[0].clone();
    assert_eq!(line["event"], "incident");
    assert_eq!(line["tool"], "workspace_check");
    assert_eq!(line["room"], "R1");
    assert_eq!(line["kind"], "timeout");
    assert_eq!(line["note"], "no answer in 60s");
    let keys: Vec<&String> = line.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["ts", "event", "tool", "room", "kind", "workspace", "seogo", "note"], "{line}");
    // no option for tokens, confirm codes or texts
    for bad in [&["--room-token", "x"][..], &["--confirm", "x"], &["--token", "x"], &["--text", "x"]] {
        let mut a = vec!["log-incident", "--tool", "t", "--room", "R1", "--kind", "error"];
        a.extend_from_slice(bad);
        let (code, _, _) = seogo(&fx, &a);
        assert_eq!(code, 2, "{bad:?} must be rejected by the parser");
    }
    // a note that looks like a secret, a long or multi-line note, a bad kind or tool
    let fake_token = format!("ghp_{}", "a".repeat(36));
    for a in [
        &["--tool", "t", "--room", "R1", "--kind", "error", "--note", "passcode: 9"][..],
        &["--tool", "t", "--room", "R1", "--kind", "error", "--note", &fake_token],
        &["--tool", "t", "--room", "R1", "--kind", "error", "--note", "two\nlines"],
        &["--tool", "a b", "--room", "R1", "--kind", "error"],
    ] {
        let mut args = vec!["log-incident"];
        args.extend_from_slice(a);
        let (code, _, _) = seogo(&fx, &args);
        assert_eq!(code, 1, "{a:?}");
    }
    let long = "x".repeat(201);
    let (code, _, _) = seogo(&fx, &["log-incident", "--tool", "t", "--room", "R1", "--kind", "error", "--note", &long]);
    assert_eq!(code, 1);
    let (code, _, _) = seogo(&fx, &["log-incident", "--tool", "t", "--room", "R1", "--kind", "slow"]);
    assert_eq!(code, 2);
    assert_eq!(lines().len(), 1, "refused incidents are not written");
    seogo(&fx, &["log-incident", "--tool", "memory_add", "--room", "R2", "--kind", "error"]);
    let (_, d, _) = seogo(&fx, &["doctor"]);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "incidents").unwrap().clone();
    assert!(item["detail"].as_str().unwrap().starts_with("2 client-reported"), "{item}");
    assert!(item["detail"].as_str().unwrap().contains("1 timeout(s), 1 error(s)"), "{item}");
    // incidents are not counted as calls in the call log item
    let calls = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "call log").unwrap().clone();
    assert!(calls["detail"].as_str().unwrap().contains("last 24 h: 0 calls"), "{calls}");
    // with the call log off nothing is recorded
    let o = Command::new(EXE)
        .args(["--workspace", fx.root().to_str().unwrap(), "log-incident", "--tool", "t", "--room", "R1", "--kind", "error"])
        .env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"))
        .env("SEOGO_LOG", "off")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("off"));
    assert_eq!(lines().len(), 2);
    // another workspace's incidents are not counted
    let other = common::fixture();
    let o = Command::new(EXE)
        .args(["--workspace", other.root().to_str().unwrap(), "doctor"])
        .env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"))
        .output()
        .unwrap();
    let d: Value = serde_json::from_slice(&o.stdout).unwrap();
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "incidents").unwrap().clone();
    assert_eq!(item["status"], "ok", "{item}");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn commit_records_files_it_left_out_and_doctor_shows_them() {
    let fx = common::fixture();
    let r = fx.root();
    git(r, &["init", "-q", "-b", "work"]);
    git(r, &["config", "user.name", "Test"]);
    git(r, &["config", "user.email", "test@example.com"]);
    git(r, &["config", "core.autocrlf", "false"]);
    std::fs::write(r.join(".gitignore"), ".seogo/\n").unwrap();
    git(r, &["add", "-A"]);
    git(r, &["commit", "-q", "-m", "init"]);
    let c = common::hr();
    let o = seogo::write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    let docs = json!({"NOTES.md": "# Notes\n\nseogo wrote this.\n"}).as_object().unwrap().clone();
    seogo::write::node_update(&fx.ws, "0003", None, serde_json::Map::new(), docs, &o).unwrap();
    fx.write("people/0003-cy/NOTES.md", "# Notes\n\nedited by hand\n");
    // a dry run records nothing
    seogo::write::commit(&fx.ws, true).unwrap();
    assert!(seogo::write::commit_skipped(r).is_empty());
    seogo::write::commit(&fx.ws, false).unwrap();
    let s = seogo::write::commit_skipped(r);
    let e = &s["people/0003-cy/NOTES.md"];
    assert_eq!(e["why"], "changed by someone else after seogo wrote it", "{s:?}");
    let first = e["first"].as_str().unwrap().to_string();
    assert_eq!(e["last"].as_str().unwrap(), first);
    let (_, d, _) = seogo(&fx, &["doctor"]);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "commit skipped").unwrap().clone();
    assert_eq!(item["status"], "warn", "{item}");
    let detail = item["detail"].as_str().unwrap();
    assert!(detail.contains("people/0003-cy/NOTES.md") && detail.contains(&format!("last on {}", &first[..10])), "{detail}");
    // a later run keeps the first time and moves the last one
    std::thread::sleep(std::time::Duration::from_millis(5));
    seogo::write::commit(&fx.ws, false).unwrap();
    let s = seogo::write::commit_skipped(r);
    assert_eq!(s["people/0003-cy/NOTES.md"]["first"].as_str().unwrap(), first);
    assert!(s["people/0003-cy/NOTES.md"]["last"].as_str().unwrap() > first.as_str());
    // once the person's change is committed, the file leaves the list
    git(r, &["commit", "-q", "-am", "hand edit"]);
    seogo::write::commit(&fx.ws, false).unwrap();
    assert!(seogo::write::commit_skipped(r).is_empty());
    let (_, d, _) = seogo(&fx, &["doctor"]);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "commit skipped").unwrap().clone();
    assert_eq!(item["status"], "ok", "{item}");
}
