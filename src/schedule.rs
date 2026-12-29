//! Built-in daily commit scheduler and notification hooks.
//!
//! Both are off unless configured (`[commit.schedule]` with `enabled = true`,
//! and hooks in the per-PC local config, see `local`). Only the long-running
//! HTTP server runs them.

use crate::config::HooksConfig;
use crate::store::Workspace;
use crate::util;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// "HH:MM" -> minutes after midnight.
pub fn parse_hhmm(s: &str) -> Result<u32, String> {
    let (h, m) = s.trim().split_once(':').ok_or_else(|| format!("time must be HH:MM, got {s:?}"))?;
    let h: u32 = h.parse().map_err(|_| format!("bad hour in {s:?}"))?;
    let m: u32 = m.parse().map_err(|_| format!("bad minute in {s:?}"))?;
    if h > 23 || m > 59 {
        return Err(format!("time out of range: {s:?}"));
    }
    Ok(h * 60 + m)
}

/// The local day the run is due for, if it is due now.
pub fn due(now_secs: i64, offset_hours: i32, at_min: u32, window_min: u32, last_day: Option<&str>) -> Option<String> {
    let local = now_secs + offset_hours as i64 * 3600;
    let (y, mo, d) = util::civil(local.div_euclid(86400));
    let day = format!("{y:04}-{mo:02}-{d:02}");
    let min = (local.rem_euclid(86400) / 60) as u32;
    if min >= at_min && min < at_min + window_min.max(1) && last_day != Some(day.as_str()) { Some(day) } else { None }
}

/// Longest a hook may run before it is stopped.
pub const HOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Hooks running at the same time; more are dropped with a warning.
const MAX_HOOKS: usize = 2;
static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The process that ran a hook, for what the hook starts: `seogo update` must not end the server it
/// runs in, and the hook itself may have been stopped by then ([`HOOK_TIMEOUT`]), so that nobody is
/// between the two any more.
pub const HOOK_OF: &str = "SEOGO_HOOK_OF";

/// Run a hook command (argv) in the workspace with one environment variable;
/// never through a shell; stopped after `HOOK_TIMEOUT`. Ok(exit code).
pub fn run_hook(root: &Path, argv: &[String], var: &str, value: &str) -> Result<i32, String> {
    let Some((cmd, args)) = argv.split_first() else { return Ok(0) };
    crate::child::keep_own_output();
    let mut child = std::process::Command::new(cmd)
        .args(args)
        .current_dir(root)
        .env(var, value)
        .env(HOOK_OF, std::process::id().to_string())
        // never the server's own stdin and stdout: in a stdio server they are
        // the MCP channel, which a hook must not read from or write into
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("hook {cmd}: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        if let Some(st) = child.try_wait().map_err(|e| format!("hook {cmd}: {e}"))? {
            return Ok(st.code().unwrap_or(-1));
        }
        if start.elapsed() > HOOK_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("hook {cmd}: stopped after {}s", HOOK_TIMEOUT.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Fire-and-forget hook in a background thread (at most `MAX_HOOKS` at once).
pub fn spawn_hook(root: &Path, argv: Vec<String>, var: &'static str, value: String) {
    use std::sync::atomic::Ordering;
    if argv.is_empty() {
        return;
    }
    if RUNNING.fetch_add(1, Ordering::SeqCst) >= MAX_HOOKS {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        eprintln!("seogo: hook {} skipped: {MAX_HOOKS} hooks are already running", argv[0]);
        return;
    }
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        if let Err(e) = run_hook(&root, &argv, var, &value) {
            eprintln!("seogo: {e}");
        }
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// `.seogo/local/schedule-state.json`; the folders on the way must be real
/// folders (`txn::local_folder`).
fn state_path(root: &Path, create: bool) -> Result<std::path::PathBuf, String> {
    crate::txn::local_folder(root, &[], create).map(|d| d.join("schedule-state.json"))
}

/// How soon a commit is tried again that had to leave answered writes out.
const AGAIN_SECS: i64 = 600;

/// One scheduler tick: commit if due. Returns the result when a run happened.
pub fn tick(ws: &Workspace, now_secs: i64) -> Option<Value> {
    tick_with(ws, now_secs, &HooksConfig::default())
}

/// Like `tick`; runs the local `on_commit` hook afterwards.
pub fn tick_with(ws: &Workspace, now_secs: i64, hooks: &HooksConfig) -> Option<Value> {
    let cfg = ws.config().ok()?;
    let sc = cfg.commit.schedule.as_ref().filter(|s| s.enabled)?;
    let at = parse_hhmm(&sc.at).ok()?;
    let offset = sc.utc_offset_hours.unwrap_or(cfg.settings.utc_offset_hours);
    // a linked local state folder: no run (the commit would refuse it too)
    let sp = state_path(&ws.root, false).ok()?;
    let state: Value = std::fs::read_to_string(&sp).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let day = due(now_secs, offset, at, sc.window_minutes, state["last_day"].as_str())?;
    let again = state["tried_day"] == day.as_str();
    if again && state["tried_at"].as_i64().is_some_and(|t| now_secs < t + AGAIN_SECS) {
        return None;
    }
    let result = match crate::commit::commit(ws, false) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": e}),
    };
    // answered writes that could not be saved are in no commit: again soon,
    // until the window is over. Any other failure is the result of the day
    let state = if result["waiting_left"].is_null() {
        json!({"last_day": day, "result": result})
    } else {
        json!({"last_day": state["last_day"], "tried_day": day, "tried_at": now_secs, "result": result})
    };
    let _ = state_path(&ws.root, true).and_then(|sp| util::replace_file(&sp, state.to_string().as_bytes()));
    let mut entry = json!({"time": util::now_rfc3339(), "actor": "seogo", "room": "", "tool": "scheduled_commit", "targets": [], "files": [], "result": {"ok": result["ok"], "commit": result["commit"], "files": result["files"], "skipped": result["skipped"], "error": result["error"]}});
    if result["index_from_head"].is_string() {
        entry["result"]["index_from_head"] = result["index_from_head"].clone();
    }
    let _ = crate::txn::append_audit(&ws.root, &cfg.write.audit_log, &entry);
    // one word about a failure that lasts
    if !again || result["ok"] == true {
        spawn_hook(&ws.root, hooks.on_commit.clone(), "SEOGO_COMMIT_RESULT", result.to_string());
    }
    Some(result)
}

/// Background scheduler thread (checks every 30 seconds). It looks at the
/// config each time: `[commit.schedule]` may be turned on or off while the
/// server runs.
pub fn start(ws: Arc<Workspace>, hooks: HooksConfig) {
    std::thread::spawn(move || {
        loop {
            let _ = tick_with(&ws, util::now_secs(), &hooks);
            crate::receive::tick(&ws, util::now_secs());
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    });
}
