//! The per-PC call log: what it keeps, what it never keeps, rotation, and the
//! `seogo doctor` summary.
use seogo::calllog::{self, CallLog};
use serde_json::{Value, json};

fn lines(dir: &std::path::Path) -> Vec<Value> {
    let mut out = Vec::new();
    for (_, _, p, _) in calllog::files(dir) {
        for l in std::fs::read_to_string(p).unwrap().lines() {
            out.push(serde_json::from_str(l).unwrap());
        }
    }
    out
}

#[test]
fn arguments_are_logged_by_name_and_size_only() {
    let args = json!({
        "id": "0001",
        "text": "a private sentence",
        "room_token": "0123456789abcdef0123456789abcdef",
        "confirm": "a1b2-c3d4",
        "tags": ["x", "y"],
        "filter": {"status": "active"},
        "limit": 5,
        "dry_run": true,
        "note": null
    });
    let s = calllog::summarize_args(args.as_object());
    assert_eq!(
        s,
        json!({"id": "str:4", "text": "str:18", "room_token": "str:32", "confirm": "str:9", "tags": "list:2", "filter": "obj:1", "limit": 5, "dry_run": true, "note": "null"})
    );
    let text = s.to_string();
    for secret in ["0001", "private", "0123456789abcdef", "a1b2", "active"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[test]
fn messages_lose_secrets_and_long_hex() {
    let args =
        json!({"room_token": "tok-SECRET-1234567", "confirm": "code-9876", "text": "body words here", "id": "0001", "headers": {"x_token": ["nested-secret"]}});
    let secrets = calllog::secrets_in(args.as_object());
    assert!(secrets.contains(&"tok-SECRET-1234567".to_string()) && secrets.contains(&"nested-secret".to_string()), "{secrets:?}");
    assert!(!secrets.contains(&"0001".to_string()));
    let msg = "room token tok-SECRET-1234567 is wrong; confirm code-9876 not approved for body words here; server token 0123456789abcdef0123456789abcdef0123456789abcdef; nested-secret; node 0001";
    let m = calllog::scrub(msg, &secrets);
    for s in ["tok-SECRET", "code-9876", "body words", "0123456789abcdef", "nested-secret"] {
        assert!(!m.contains(s), "{s} in {m}");
    }
    assert!(m.contains("node 0001") && m.contains("<redacted>"), "{m}");
    // long messages are cut
    let long = "x".repeat(5000);
    assert!(calllog::scrub(&long, &[]).chars().count() < 400);
}

#[test]
fn files_rotate_by_size_and_are_pruned_by_age_and_total() {
    let d = tempfile::tempdir().unwrap();
    let mut log = CallLog::new(d.path().join("logs"));
    log.max_file_bytes = 200;
    for i in 0..10 {
        log.write(&json!({"ts": seogo::util::now_rfc3339(), "tool": "t", "i": i, "pad": "p".repeat(60)}));
    }
    let fs = calllog::files(&log.dir);
    assert!(fs.len() >= 3, "{fs:?}");
    assert!(fs.iter().all(|f| f.3 < 200 + 120), "{fs:?}");
    assert_eq!(lines(&log.dir).len(), 10, "no line lost across parts");
    // old days go, then the oldest until under the total
    let dir = &log.dir;
    std::fs::write(dir.join("calls-2000-01-01.jsonl"), "{}\n").unwrap();
    std::fs::write(dir.join("calls-2000-01-01.1.jsonl"), "{}\n").unwrap();
    std::fs::write(dir.join("unrelated.txt"), "keep").unwrap();
    let today = seogo::util::today(0);
    calllog::prune_with(dir, &today, 14, u64::MAX);
    assert!(!dir.join("calls-2000-01-01.jsonl").exists() && !dir.join("calls-2000-01-01.1.jsonl").exists());
    assert!(dir.join("unrelated.txt").exists(), "only log files are touched");
    calllog::prune_with(dir, &today, 14, 1);
    let left = calllog::files(dir);
    assert_eq!(left.len(), 1, "the newest file always stays: {left:?}");
}

#[test]
fn doctor_counts_failures_slow_and_unfinished_calls() {
    let d = tempfile::tempdir().unwrap();
    let log = CallLog::new(d.path().to_path_buf());
    let now = seogo::util::now_rfc3339();
    log.write(&json!({"ts": now, "call": "a", "tool": "node_get", "ms": 12.0, "ok": true}));
    log.write(&json!({"ts": now, "call": "b", "tool": "node_get", "ms": 3.0, "ok": false, "error": {"code": "not_found", "message": "x"}}));
    log.write(&json!({"ts": now, "call": "c", "tool": "workspace_check", "ms": 12000.0, "ok": true}));
    log.write(&json!({"ts": now, "event": "running", "call": "d", "tool": "workspace_check", "after_ms": 10000}));
    log.write(&json!({"ts": now, "event": "running", "call": "e", "tool": "context_bundle", "after_ms": 10000}));
    log.write(&json!({"ts": now, "call": "e", "tool": "context_bundle", "ms": 15000.0, "ok": false, "error": {"code": "busy", "message": "y"}}));
    log.write(&json!({"ts": "2000-01-01T00:00:00.000Z", "call": "f", "tool": "old", "ms": 1.0, "ok": false, "error": {"code": "busy"}}));
    let r = calllog::recent(d.path(), 24);
    assert_eq!((r.calls, r.failed, r.server_failed, r.slow), (4, 2, 1, 3), "{r:?}");
    let item = seogo::setup::call_log_item(Some(d.path()));
    assert_eq!(item["status"], "warn", "{item}");
    assert!(item["detail"].as_str().unwrap().contains("4 calls, 2 failed (1 not caused by the request), 3 slow"), "{item}");
    // nothing wrong: ok
    let d2 = tempfile::tempdir().unwrap();
    CallLog::new(d2.path().to_path_buf()).write(&json!({"ts": now, "call": "a", "tool": "node_get", "ms": 1.0, "ok": true}));
    assert_eq!(seogo::setup::call_log_item(Some(d2.path()))["status"], "ok");
    assert_eq!(seogo::setup::call_log_item(None)["status"], "info");
}

#[test]
fn watcher_reloads_are_not_slow_calls() {
    let d = tempfile::tempdir().unwrap();
    let log = CallLog::new(d.path().to_path_buf());
    let now = seogo::util::now_rfc3339();
    log.write(&json!({"ts": now, "call": "a", "tool": "node_get", "ms": 12.0, "ok": true}));
    // a reload after the PC slept: slow, but no call waited on it
    log.write(&json!({"ts": now, "event": "apply", "job": "files", "reason": "idle", "reloaded": true, "ms": 91018.2}));
    log.write(&json!({"ts": now, "event": "apply", "job": "files", "reason": "periodic", "reloaded": false, "ms": 40.0}));
    let r = calllog::recent(d.path(), 24);
    assert_eq!((r.calls, r.failed, r.slow, r.slow_applies), (1, 0, 0, 1), "{r:?}");
    assert!(r.last.is_none(), "{r:?}");
    // not a slow call, but reads answered from old files for 91 s: a warning
    assert_eq!(r.long_reloads, 1, "{r:?}");
    let item = seogo::setup::call_log_item(Some(d.path()));
    assert_eq!(item["status"], "warn", "{item}");
    let detail = item["detail"].as_str().unwrap();
    assert!(detail.contains("1 reload(s) took 30 s or more"), "{item}");
    assert!(detail.contains("1 calls") && detail.contains("1 slow file reloads by the watcher (not calls), newest: reload took 91.0 s"), "{item}");
    assert!(!detail.contains("? took"), "{item}");
}

/// A slow check that found nothing to load, and a reload under 30 s, are
/// mentioned without a warning.
#[test]
fn slow_checks_and_shorter_reloads_do_not_warn() {
    let d = tempfile::tempdir().unwrap();
    let log = CallLog::new(d.path().to_path_buf());
    let now = seogo::util::now_rfc3339();
    log.write(&json!({"ts": now, "event": "apply", "job": "files", "reason": "periodic", "reloaded": false, "ms": 37720.0}));
    log.write(&json!({"ts": now, "event": "apply", "job": "files", "reason": "idle", "reloaded": true, "ms": 12000.0}));
    let r = calllog::recent(d.path(), 24);
    assert_eq!((r.slow, r.slow_applies, r.long_reloads), (0, 2, 0), "{r:?}");
    assert_eq!(seogo::setup::call_log_item(Some(d.path()))["status"], "ok");
}

#[test]
fn errors_are_logged_as_code_length_and_hash() {
    let e = calllog::error_entry("not_found", "nothing matches \"Kim Minji\" (room Board Office)", &[]);
    let text = e.to_string();
    assert!(!text.contains("Kim") && !text.contains("Board"), "{text}");
    assert_eq!(e["code"], "not_found");
    assert_eq!(e["chars"], 47);
    assert_eq!(e["hash"].as_str().unwrap().len(), 12);
    assert!(e.get("message").is_none(), "{text}");
    // the same message hashes the same; another one differently
    assert_eq!(e["hash"], calllog::error_entry("not_found", "nothing matches \"Kim Minji\" (room Board Office)", &[])["hash"]);
    assert_ne!(e["hash"], calllog::error_entry("not_found", "nothing matches \"Lee\"", &[])["hash"]);
}
