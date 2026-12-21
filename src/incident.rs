//! Incidents a client (a room) saw: a seogo tool call that timed out or
//! failed on the client's side, where the server may never have logged
//! anything.
//!
//! `seogo log-incident` appends one JSON line to
//! `<config dir>/logs/incidents.jsonl` (per user, next to the server's call
//! logs). Only the tool name, the room, the kind, an optional short note and
//! the workspace folder are kept. Tokens, room tokens, confirm codes and
//! texts are never asked for; a note that looks like a secret is refused.
//! The file is cut over to `incidents.1.jsonl` when it grows past 1 MiB.

use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};

pub const KINDS: &[&str] = &["timeout", "error"];
const MAX_NOTE: usize = 200;
const MAX_BYTES: u64 = 1024 * 1024;

/// The logs folder: `<config dir>/logs`.
pub fn logs_dir() -> PathBuf {
    crate::local::config_dir().join("logs")
}

pub fn file() -> PathBuf {
    logs_dir().join("incidents.jsonl")
}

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

/// Check and append one incident. `settings` adds the workspace's own secret
/// patterns when its config could be read.
pub fn log(root: &Path, i: &Incident, settings: &crate::config::Settings) -> Result<Value, String> {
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
    let mut entry = json!({
        "time": crate::util::now_rfc3339(),
        "workspace": workspace_key(root),
        "tool": i.tool,
        "room": room,
        "kind": i.kind,
        "seogo": env!("CARGO_PKG_VERSION"),
    });
    if let Some(n) = note {
        entry["note"] = json!(n);
    }
    let path = file();
    std::fs::create_dir_all(logs_dir()).map_err(|e| format!("{}: {e}", crate::util::display_path(&logs_dir())))?;
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, logs_dir().join("incidents.1.jsonl"));
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("{}: {e}", crate::util::display_path(&path)))?;
    writeln!(f, "{entry}").map_err(|e| format!("{}: {e}", crate::util::display_path(&path)))?;
    Ok(json!({"logged": entry, "file": crate::util::display_path(&path)}))
}

/// The UTC day `days` ago as YYYY-MM-DD (a lower bound for [`recent`]).
pub fn days_ago(days: i64) -> String {
    let (y, m, d) = crate::util::civil(crate::util::now_secs().div_euclid(86400) - days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// This workspace's incidents since `since` (RFC 3339, compared as text).
pub fn recent(root: &Path, since: &str) -> Vec<Value> {
    let key = workspace_key(root);
    let same = |w: &str| if cfg!(windows) { w.eq_ignore_ascii_case(&key) } else { w == key };
    [logs_dir().join("incidents.1.jsonl"), file()]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .flat_map(|t| t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>())
        .filter(|v| v["workspace"].as_str().is_some_and(same) && v["time"].as_str().is_some_and(|t| t >= since))
        .collect()
}
