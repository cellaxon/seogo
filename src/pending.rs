//! Memory writes that wait for a later try.
//!
//! When `seogo memory add` cannot write right away (a lock is held too long, or the write fails with an I/O error) after every check passed,
//! the entry is kept as one JSON file in `.seogo/local/pending/` (per PC,
//! never committed). `seogo memory pending --apply` and every server start
//! write the waiting entries through the normal memory path:
//!
//! - each entry carries its date, so a second try of the same entry is a
//!   duplicate and is not written twice (`memory_add` is idempotent on
//!   owner, date and text);
//! - only one process applies at a time (`.seogo/local/pending.lock`); a
//!   second one waits at most a second, then skips. It also skips while
//!   another process stays the writer of the workspace ([`crate::writer`]);
//! - a written (or duplicate) entry's file is removed; an entry that fails
//!   again stays, with the number of attempts and the last error.
//!
//! Room tokens are never stored: the write was authorized when it was
//! queued, and the file is in the per-PC folder that only this PC's user can
//! write.

use crate::store::Workspace;
use crate::{requests, tools, txn, util};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The pending folder (it may not exist).
pub fn dir(root: &Path) -> PathBuf {
    txn::local_dir(root).join("pending")
}

/// One memory entry to write later.
#[derive(Debug, Clone, Default)]
pub struct MemoryEntry {
    pub owner: String,
    pub text: String,
    pub tags: Vec<String>,
    /// Always set (the day it was queued when none was given), so a retry
    /// is recognised as a duplicate.
    pub date: String,
    pub expires: Option<String>,
    pub source: String,
    pub room: String,
    pub actor: String,
    /// The number and content hash of the request, so an entry that a server
    /// wrote after all is not written again ([`crate::requests`]).
    pub request: Option<(String, String)>,
    /// The config file of the command ([`config_name`]): only a process with
    /// the same one writes the entry.
    pub config: Option<String>,
}

/// The config file in use, relative to the workspace when it is inside.
pub fn config_name(ws: &Workspace) -> String {
    if ws.config_path.starts_with(&ws.root) { util::rel(&ws.root, &ws.config_path) } else { util::display_path(&ws.config_path) }
}

/// Queue one memory entry. Returns the file it was written to.
pub fn enqueue(root: &Path, e: &MemoryEntry, error: &str) -> Result<PathBuf, String> {
    let d = txn::local_folder(root, &["pending"], true)?;
    let path = d.join(format!("{}.json", util::ulid()));
    let v = json!({
        "kind": "memory_add",
        "queued": util::now_rfc3339(),
        "owner": e.owner,
        "text": e.text,
        "tags": e.tags,
        "date": e.date,
        "expires": e.expires,
        "source": e.source,
        "room": e.room,
        "actor": e.actor,
        "attempts": 0,
        "last_error": error,
        "request_id": e.request.as_ref().map(|r| &r.0),
        "request_hash": e.request.as_ref().map(|r| &r.1),
        "config": e.config,
    });
    util::replace_file(&path, serde_json::to_string_pretty(&v).unwrap().as_bytes())?;
    Ok(path)
}

/// The waiting entry files, oldest first.
pub fn files(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir(root))
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json") && p.is_file()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// What is waiting, without changing anything.
pub fn list(root: &Path) -> Value {
    let items: Vec<Value> = files(root)
        .iter()
        .map(|p| {
            let v: Value = std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            json!({
                "file": util::display_path(p),
                "owner": v["owner"],
                "date": v["date"],
                "queued": v["queued"],
                "room": v["room"],
                "actor": v["actor"],
                "attempts": v["attempts"],
                "last_error": v["last_error"],
            })
        })
        .collect();
    json!({"pending": items.len(), "items": items})
}

fn entry_of(v: &Value) -> Result<MemoryEntry, String> {
    if v["kind"] != "memory_add" {
        return Err(format!("unknown kind {}", v["kind"]));
    }
    let s = |k: &str| v[k].as_str().map(String::from).ok_or_else(|| format!("missing {k}"));
    Ok(MemoryEntry {
        owner: s("owner")?,
        text: s("text")?,
        tags: v["tags"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default(),
        date: s("date")?,
        expires: v["expires"].as_str().map(String::from),
        source: s("source")?,
        room: s("room")?,
        actor: s("actor")?,
        request: v["request_id"].as_str().zip(v["request_hash"].as_str()).map(|(i, h)| (i.to_string(), h.to_string())),
        config: v["config"].as_str().map(String::from),
    })
}

/// Write the waiting entries. Never fails as a whole: problems are listed
/// per entry. `busy` is true when another process is applying them or writes.
pub fn apply(ws: &Workspace) -> Value {
    let files = files(&ws.root);
    if files.is_empty() {
        return json!({"applied": [], "duplicates": [], "failed": [], "left": 0});
    }
    let lock = txn::local_folder(&ws.root, &[], true).and_then(|d| txn::lock_file(&d.join("pending.lock"), std::time::Duration::from_secs(1)));
    let Ok(_lock) = lock else {
        return json!({"busy": true, "applied": [], "duplicates": [], "failed": [], "left": files.len(), "note": "another seogo is applying the pending entries"});
    };
    // an entry that only finds the workspace taken keeps its count of attempts
    if let Err(e) = crate::accept::settled(ws, crate::accept::LIMIT).and_then(|_| crate::writer::hold(&ws.root, crate::accept::LIMIT).map(drop)) {
        return json!({"busy": true, "applied": [], "duplicates": [], "failed": [], "left": files.len(), "note": e});
    }
    let (mut applied, mut duplicates, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for p in &files {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // the file may be gone when another process finished it first
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        let mut v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                failed.push(json!({"file": name, "error": format!("not JSON: {e}")}));
                continue;
            }
        };
        let r = entry_of(&v).and_then(|e| write_one(ws, &e).map(|r| (e, r)));
        match r {
            Ok((_, w)) => {
                if w["duplicate"] == true {
                    duplicates.push(json!({"file": name, "id": w["item"]["id"]}));
                } else {
                    let mut x = json!({"file": name, "id": w["item"]["id"], "owner": w["item"]["owner"]});
                    if let Some(warn) = w.get("warning") {
                        x["warning"] = warn.clone();
                    }
                    applied.push(x);
                }
                if let Err(e) = std::fs::remove_file(p) {
                    // written; the next run finds it a duplicate and removes it
                    failed.push(json!({"file": name, "error": format!("written, but the file could not be removed ({e})")}));
                }
            }
            Err(e) => {
                v["attempts"] = json!(v["attempts"].as_u64().unwrap_or(0) + 1);
                v["last_error"] = json!(e);
                v["last_attempt"] = json!(util::now_rfc3339());
                let _ = util::replace_file(p, serde_json::to_string_pretty(&v).unwrap().as_bytes());
                failed.push(json!({"file": name, "error": e}));
            }
        }
    }
    let left = self::files(&ws.root).len();
    json!({"applied": applied, "duplicates": duplicates, "failed": failed, "left": left})
}

fn write_one(ws: &Workspace, e: &MemoryEntry) -> Result<Value, String> {
    if let Some(c) = e.config.as_ref().filter(|c| **c != config_name(ws)) {
        return Err(format!("queued by a command with another config file; `seogo --config {c} memory pending --apply` writes it"));
    }
    let Some((id, hash)) = &e.request else { return write_entry(ws, e, &e.date) };
    let r = requests::Request { date: Some(e.date.clone()), ..requests::Request::with_hash(id, "memory_add", hash.clone())? };
    match requests::start(ws, &r)? {
        requests::Start::Done(answer) => {
            let mut v: Value = serde_json::from_str(&answer).unwrap_or(json!({}));
            v["duplicate"] = json!(true);
            Ok(v)
        }
        requests::Start::Run(t) => {
            let r = write_entry(ws, e, &t.date);
            t.finish(r.is_err(), &r.as_ref().map(Value::to_string).unwrap_or_default());
            r
        }
    }
}

fn write_entry(ws: &Workspace, e: &MemoryEntry, date: &str) -> Result<Value, String> {
    let caller = crate::perms::Caller { role: String::new(), room: e.room.clone(), actor: e.actor.clone() };
    tools::memory_add(
        ws,
        tools::NewMemory {
            owner: &e.owner,
            text: &e.text,
            tags: &e.tags,
            date: Some(date),
            expires: e.expires.as_deref(),
            source: &e.source,
            dry_run: false,
            caller: Some(&caller),
        },
    )
}
