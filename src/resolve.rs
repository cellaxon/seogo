//! Writes that were answered and then kept aside, because someone else had
//! changed the same lines: what they were, and how a person or an agent settles
//! them. Each has a folder `.seogo/local/conflicts/<op>/` ([`crate::saver`]).
//! Nothing here deletes one: a settled one gets `resolved.json`.

use crate::store::Workspace;
use crate::util::{self, value_str};
use crate::wiki::{Kept, WriteOpts};
use crate::{accept, saver};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The tool.
pub const TOOL: &str = "write_resolve";

/// Whether this call only lists or shows them: it changes nothing.
pub fn only_shows(tool: &str, keep: Option<&Value>) -> bool {
    tool == TOOL && keep.is_none_or(Value::is_null)
}

/// The mark of a settled one.
pub const DONE: &str = "resolved.json";

fn info(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("info.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

fn files(info: &Value) -> impl Iterator<Item = &Value> {
    info["files"].as_array().into_iter().flatten()
}

fn paths(info: &Value) -> Vec<String> {
    files(info).map(|f| value_str(&f["path"])).collect()
}

/// (its folder, what it says)
fn find(root: &Path, op: &str) -> Result<(PathBuf, Value), String> {
    let mut all = saver::conflicts(root).into_iter().map(|d| (info(&d), d));
    let named = |i: &Value| i["writes"].as_array().is_some_and(|w| w.iter().any(|w| w["op"] == op));
    all.find(|(i, _)| named(i)).map(|(i, d)| (d, i)).ok_or_else(|| format!("no write {op} is kept aside, or it is settled already"))
}

/// What a read of this file says about a write that is kept aside.
pub fn of_file(root: &Path, path: &str) -> Option<Value> {
    let mut all = saver::conflicts(root).into_iter().map(|d| info(&d)).filter(|i| files(i).any(|f| f["path"] == path));
    let last = all.next_back()?["writes"].as_array()?.last()?.clone();
    Some(json!({"op": last["op"], "actor": last["actor"], "at": last["at"]}))
}

/// One line for somebody who starts to work. None: nothing is kept aside.
pub fn warning(root: &Path) -> Option<String> {
    let all: Vec<Value> = saver::conflicts(root).iter().map(|d| info(d)).collect();
    let mut names: Vec<String> = all.iter().flat_map(paths).collect();
    names.sort();
    names.dedup();
    let more = names.len().saturating_sub(5);
    names.truncate(5);
    let rest = if more > 0 { format!(" and {more} more") } else { String::new() };
    (!all.is_empty()).then(|| {
        format!(
            "seogo: {} answered write(s) are not in the files, because someone else changed the same lines: {}{rest}. `{TOOL}` shows and settles them.",
            all.len(),
            names.join(", ")
        )
    })
}

fn text(dir: &Path, f: &Value, kind: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(name) = f[kind].as_str() else { return Ok(None) };
    std::fs::read(dir.join(name)).map(Some).map_err(|e| format!("{}: {e}", util::display_path(&dir.join(name))))
}

/// Without `op`: all of them. Without `keep`: the texts of one. Else settle it:
/// `person` leaves the files as they are, `seogo` writes what was kept, `text`
/// writes `new`.
pub fn resolve(ws: &Workspace, op: Option<&str>, keep: Option<&str>, new: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    let root = &ws.root;
    let Some(op) = op else {
        let one = |i: Value| {
            let last = i["writes"].as_array().and_then(|w| w.last()).cloned().unwrap_or_default();
            json!({"op": last["op"], "tool": last["tool"], "actor": last["actor"], "at": last["at"], "files": paths(&i)})
        };
        let all: Vec<Value> = saver::conflicts(root).iter().map(|d| one(info(d))).collect();
        return Ok(json!({"count": all.len(), "conflicts": all}));
    };
    let (dir, info) = find(root, op)?;
    if new.is_some() != (keep == Some("text")) {
        return Err("give text with keep=\"text\", and only then".into());
    }
    let mut out = match keep {
        None => {
            let mut all = Vec::new();
            for f in files(&info) {
                let mut v = json!({"path": f["path"]});
                for k in ["base", "seogo", "person"] {
                    v[k] = json!(text(&dir, f, k)?.map(|t| String::from_utf8_lossy(&t).into_owned()));
                }
                all.push(v);
            }
            return Ok(json!({"writes": info["writes"], "files": all}));
        }
        Some("person") if o.dry_run => return Ok(json!({"dry_run": true, "would_keep": paths(&info)})),
        Some("person") => {
            accept::begin()?;
            crate::tools::said(ws, json!({"ok": true, "changed": []}), false)
        }
        Some("seogo" | "text") => {
            let mut kept = Vec::new();
            for f in files(&info) {
                kept.push(Kept { path: value_str(&f["path"]), person: text(&dir, f, "person")?, wanted: text(&dir, f, "seogo")? });
            }
            crate::wiki::put_kept(ws, op, kept, new, o)?
        }
        Some(k) => return Err(format!("keep must be \"person\", \"seogo\" or \"text\", not {k:?}")),
    };
    // a preview, or a confirmation that is needed first
    if out["ok"] != true {
        return Ok(out);
    }
    // the new write is accepted. If it is kept aside in turn, it has a folder of
    // its own; if the process ends here, asking again finds the text in place
    crate::txn::fault::run("resolve_mark");
    let mark = json!({"at": util::now_rfc3339(), "keep": keep, "actor": o.caller.actor, "room": o.caller.room});
    util::replace_file(&dir.join(DONE), mark.to_string().as_bytes())?;
    out["resolved"] = json!(op);
    Ok(out)
}
