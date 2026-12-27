//! Human approval for gated writes (`[permissions] confirm`).
//!
//! In the default `approval = "terminal"` mode a dry run of a gated operation
//! records a pending approval under `.seogo/local/approvals/`. The change runs
//! only after a person runs `seogo approve <code>` in an interactive terminal
//! and answers "y", and the agent then calls again with the same `confirm`
//! code. Resending the code alone is not enough. Each approval is used once
//! and expires after [`TTL_SECS`].
//!
//! With `approval = "code"` there is no pending record: resending the code
//! from the dry run is the approval, so an agent can approve by itself and
//! only its instructions stop it.
//!
//! Limits: this is a guard against mistakes and agents acting on their own, not
//! a security boundary. Anyone who can use this PC's terminal, an agent that
//! is given a real terminal (a pseudo-terminal), or an agent that can write
//! files in the workspace (it can edit the pending approval under
//! `.seogo/local/approvals/`) can approve.

use crate::util;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// How long a pending approval stays valid after the dry run.
pub const TTL_SECS: i64 = 30 * 60;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Pending {
    pub confirm: String,
    pub gate: String,
    pub targets: Vec<String>,
    pub room: String,
    pub actor: String,
    pub created: String,
    pub expires_at: i64,
    /// The dry run the person sees (files and diffs).
    pub preview: Value,
    #[serde(default)]
    pub approved_at: Option<String>,
}

/// The approvals folder. It and the folders above it inside the workspace
/// (`.seogo`, `.seogo/local`) must be real folders, not links or
/// junctions: a pending approval holds a preview of the change and is never
/// written to (or read from) a place outside the workspace.
fn dir(root: &Path, create: bool) -> Result<PathBuf, String> {
    crate::txn::local_folder(root, &["approvals"], create)
}

fn file(root: &Path, confirm: &str, create: bool) -> Result<PathBuf, String> {
    if confirm.is_empty() || !confirm.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{confirm:?} is not a confirmation code"));
    }
    Ok(dir(root, create)?.join(format!("{confirm}.json")))
}

/// Remember a dry run that needs approval. A dry run of the same change keeps
/// an approval already given.
pub fn record(root: &Path, p: Pending) -> Result<(), String> {
    file(root, &p.confirm, false)?;
    if let Ok(old) = load(root, &p.confirm)
        && old.approved_at.is_some()
    {
        return Ok(());
    }
    renew(root, &p)
}

/// [`record`] with a new time to live, whatever was there.
pub fn renew(root: &Path, p: &Pending) -> Result<(), String> {
    let path = file(root, &p.confirm, true)?;
    util::replace_file(&path, serde_json::to_string_pretty(p).unwrap().as_bytes())
}

/// A pending approval that has not expired.
pub fn load(root: &Path, confirm: &str) -> Result<Pending, String> {
    let path = file(root, confirm, false)?;
    let text = std::fs::read_to_string(&path).map_err(|_| format!("no pending approval {confirm}; run the dry run again"))?;
    let p: Pending = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
    if util::now_secs() > p.expires_at {
        let _ = std::fs::remove_file(&path);
        return Err(format!("approval {confirm} expired; run the dry run again"));
    }
    Ok(p)
}

/// All pending approvals (expired ones are removed).
pub fn list(root: &Path) -> Vec<Pending> {
    let mut out = Vec::new();
    if let Ok(rd) = dir(root, false).and_then(|d| std::fs::read_dir(d).map_err(|e| e.to_string())) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(c) = name.strip_suffix(".json")
                && let Ok(p) = load(root, c)
            {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| a.created.cmp(&b.created));
    out
}

/// Mark a pending change approved. Only the `seogo approve` command calls
/// this, after a person answered in an interactive terminal.
pub fn approve(root: &Path, confirm: &str) -> Result<Pending, String> {
    let mut p = load(root, confirm)?;
    p.approved_at = Some(util::now_rfc3339());
    let path = file(root, confirm, false)?;
    util::replace_file(&path, serde_json::to_string_pretty(&p).unwrap().as_bytes())?;
    Ok(p)
}

/// Text safe to print on a terminal: control characters (escape sequences,
/// carriage returns, ...) are shown as `\u{..}`; newlines and tabs stay.
pub fn printable(s: &str) -> String {
    s.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { format!("\\u{{{:x}}}", c as u32) } else { c.to_string() }).collect()
}

/// Whether [`take`] would work.
pub fn given(root: &Path, confirm: &str, gate: &str) -> Result<(), String> {
    let p = load(root, confirm)?;
    if p.gate != gate {
        return Err(format!("approval {confirm} is for {}, not {gate}", p.gate));
    }
    if p.approved_at.is_none() {
        return Err(format!("{gate} is not approved yet: the owner must run `seogo approve {confirm}` in a terminal first"));
    }
    Ok(())
}

/// Use an approval (once). Errors when it is missing, expired or not approved.
pub fn take(root: &Path, confirm: &str, gate: &str) -> Result<(), String> {
    given(root, confirm, gate)?;
    std::fs::remove_file(file(root, confirm, false)?).map_err(|e| format!("approval {confirm}: {e}"))
}

/// What the log of answered writes keeps of a code.
pub fn used(confirm: &str) -> String {
    crate::txn::sha256(confirm.as_bytes())
}

/// Forget the approval an answered write used up: a process may be killed
/// between the two.
pub fn forget_used(root: &Path, hash: &str) {
    for p in list(root).iter().filter(|p| used(&p.confirm) == hash) {
        let _ = file(root, &p.confirm, false).map(std::fs::remove_file);
    }
}
