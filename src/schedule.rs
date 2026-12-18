//! Built-in daily commit scheduler and notification hooks.
//!
//! Both are off unless configured (`[commit.schedule]` with `enabled = true`,
//! `[hooks]`). Only the long-running HTTP server runs them.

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

/// Run a hook command (argv) with one environment variable; never through a shell.
pub fn run_hook(argv: &[String], var: &str, value: &str) -> Result<i32, String> {
    let Some((cmd, args)) = argv.split_first() else { return Ok(0) };
    let status =
        std::process::Command::new(cmd).args(args).env(var, value).stdin(std::process::Stdio::null()).status().map_err(|e| format!("hook {cmd}: {e}"))?;
    Ok(status.code().unwrap_or(-1))
}

/// Fire-and-forget hook in a background thread.
pub fn spawn_hook(argv: Vec<String>, var: &'static str, value: String) {
    if argv.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = run_hook(&argv, var, &value) {
            eprintln!("seogo: {e}");
        }
    });
}

fn state_path(root: &Path) -> std::path::PathBuf {
    root.join(".seogo/schedule-state.json")
}

/// One scheduler tick: commit if due. Returns the result when a run happened.
pub fn tick(ws: &Workspace, now_secs: i64) -> Option<Value> {
    let cfg = ws.config().ok()?;
    let sc = cfg.commit.schedule.as_ref().filter(|s| s.enabled)?;
    let at = parse_hhmm(&sc.at).ok()?;
    let offset = sc.utc_offset_hours.unwrap_or(cfg.settings.utc_offset_hours);
    let sp = state_path(&ws.root);
    let last: Option<String> =
        std::fs::read_to_string(&sp).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["last_day"].as_str().map(String::from));
    let day = due(now_secs, offset, at, sc.window_minutes, last.as_deref())?;
    let result = match crate::write::commit(ws, false) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": e}),
    };
    let _ = std::fs::create_dir_all(ws.root.join(".seogo"));
    let _ = std::fs::write(&sp, json!({"last_day": day, "result": result}).to_string());
    let entry = json!({"time": util::now_rfc3339(), "actor": "seogo", "room": "", "tool": "scheduled_commit", "targets": [], "files": [], "result": {"ok": result["ok"], "commit": result["commit"], "files": result["files"], "skipped": result["skipped"], "error": result["error"]}});
    let _ = crate::txn::append_audit(&ws.root, &cfg.write.audit_log, &entry);
    spawn_hook(cfg.hooks.on_commit.clone(), "SEOGO_COMMIT_RESULT", result.to_string());
    Some(result)
}

/// Background scheduler thread (checks every 30 seconds).
pub fn start(ws: Arc<Workspace>) {
    std::thread::spawn(move || {
        loop {
            let _ = tick(&ws, util::now_secs());
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    });
}
