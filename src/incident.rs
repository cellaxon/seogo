//! Incidents a client (a room) saw: a seogo tool call that timed out or
//! failed on the client's side, where the server may never have logged
//! anything.
//!
//! `seogo log-incident` writes one line into the call log ([`crate::calllog`],
//! same folder, files and pruning) with `"event": "incident"`. Only the tool
//! name, the room, the kind, an optional short note and the workspace folder
//! are kept. Tokens, room tokens, confirm codes and texts are never asked
//! for; a note that looks like a secret is refused.

use serde_json::{Value, json};
use std::path::Path;

pub const KINDS: &[&str] = &["timeout", "error"];
const MAX_NOTE: usize = 200;

/// One incident to record.
pub struct Incident<'a> {
    pub tool: &'a str,
    pub room: &'a str,
    pub kind: &'a str,
    pub note: Option<&'a str>,
}

fn workspace_key(root: &Path) -> String {
    crate::util::display_path(&root.canonicalize().unwrap_or_else(|_| root.to_path_buf()))
}

/// Check one incident and write it to the call log in `dir` (None: the log
/// is off). `settings` adds the workspace's own secret patterns when its
/// config could be read.
pub fn log(dir: Option<&Path>, root: &Path, i: &Incident, settings: &crate::config::Settings) -> Result<Value, String> {
    let name_ok = |s: &str| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !name_ok(i.tool) {
        return Err("--tool must be a tool name (letters, digits, _ - .; at most 64)".into());
    }
    let room = i.room.trim();
    if room.is_empty() || room.chars().count() > 64 || room.chars().any(char::is_control) {
        return Err("--room must be a room name (at most 64 characters, one line)".into());
    }
    if !KINDS.contains(&i.kind) {
        return Err(format!("--kind must be one of {}", KINDS.join(", ")));
    }
    let note = i.note.map(str::trim).filter(|n| !n.is_empty());
    if let Some(n) = note {
        if n.chars().count() > MAX_NOTE || n.chars().any(char::is_control) {
            return Err(format!("--note must be one line of at most {MAX_NOTE} characters (no request or answer texts)"));
        }
        crate::tools::refuse_secrets(n, settings).map_err(|e| format!("--note {e}"))?;
    }
    let Some(dir) = dir else {
        return Err("the call log is off (SEOGO_LOG=off); nothing was recorded".into());
    };
    let mut entry = json!({
        "ts": crate::util::now_rfc3339(),
        "event": "incident",
        "tool": i.tool,
        "room": room,
        "kind": i.kind,
        "workspace": workspace_key(root),
        "seogo": env!("CARGO_PKG_VERSION"),
    });
    if let Some(n) = note {
        entry["note"] = json!(n);
    }
    crate::calllog::CallLog::new(dir.to_path_buf()).try_write(&entry).map_err(|e| format!("{}: {e}", crate::util::display_path(dir)))?;
    Ok(json!({"logged": entry, "dir": crate::util::display_path(dir)}))
}

/// The UTC day `days` ago as YYYY-MM-DD (a lower bound for [`recent`]).
pub fn days_ago(days: i64) -> String {
    let (y, m, d) = crate::util::civil(crate::util::now_secs().div_euclid(86400) - days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// This workspace's incidents in the call log in `dir` since `since`
/// (a date or RFC 3339 time, compared as text).
pub fn recent(dir: &Path, root: &Path, since: &str) -> Vec<Value> {
    let key = workspace_key(root);
    let same = |w: &str| if cfg!(windows) { w.eq_ignore_ascii_case(&key) } else { w == key };
    let day = since.get(..10).unwrap_or(since);
    crate::calllog::files(dir)
        .into_iter()
        .filter(|(d, _, _, _)| d.as_str() >= day)
        .filter_map(|(_, _, p, _)| std::fs::read_to_string(p).ok())
        .flat_map(|t| t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>())
        .filter(|v| v["event"] == "incident" && v["workspace"].as_str().is_some_and(same) && v["ts"].as_str().is_some_and(|t| t >= since))
        .collect()
}
