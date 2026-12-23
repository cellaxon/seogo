//! What `seogo commit` and `seogo sync` did, kept on this PC.
//!
//! These commands usually run at night, when nobody sees what they print, and
//! the note of a failed commit goes away with the next one that works
//! ([`crate::commit::last_failure`]). So each run leaves two lines in
//! `.seogo/local/runs.jsonl`: one when it begins, and one with its outcome when
//! it ends. A run without the second line was ended in the middle.
//!
//! The daily commit of a server is noted in the audit log instead
//! ([`crate::schedule`]).

use crate::{txn, util};
use serde_json::{Map, Value, json};
use std::path::Path;

const FILE: &str = ".seogo/local/runs.jsonl";
/// The lines before those in [`FILE`].
const OLDER: &str = ".seogo/local/runs.1.jsonl";
/// [`FILE`] becomes [`OLDER`] at this size: years, with a few runs a day.
const MAX_BYTES: u64 = 1024 * 1024;
/// Longest error kept (characters).
const MAX_ERROR: usize = 1000;
/// Most left out files named per run.
const MAX_SKIPPED: usize = 200;

/// Do the work of a command and note when it began and how it ended. A dry run
/// is not noted. A note that cannot be written is said on stderr and stops
/// nothing.
pub fn noted(root: &Path, cmd: &str, dry_run: bool, work: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    // no notes in a folder that is no workspace (a wrong path)
    if dry_run || !(root.join("seogo.toml").is_file() || root.join(".seogo").is_dir()) {
        return work();
    }
    let id = util::ulid();
    let line = |state: &str| json!({"id": id, "time": util::now_rfc3339(), "cmd": cmd, "state": state, "seogo": env!("CARGO_PKG_VERSION")});
    let began = std::time::Instant::now();
    add(root, line("start"));
    let r = work();
    let mut end = line("end");
    end["ms"] = json!(began.elapsed().as_millis() as u64);
    if let Some(o) = end.as_object_mut() {
        o.extend(outcome(&r));
    }
    add(root, end);
    r
}

fn add(root: &Path, line: Value) {
    let write = || {
        txn::local_folder(root, &[], true)?;
        let file = root.join(FILE);
        if std::fs::metadata(&file).is_ok_and(|m| m.len() >= MAX_BYTES) {
            std::fs::rename(&file, root.join(OLDER)).map_err(|e| format!("{}: {e}", util::display_path(&file)))?;
        }
        // the same rules as for the audit log: a plain file, whole lines
        txn::append_audit(root, FILE, &line)
    };
    if let Err(e) = write() {
        eprintln!("seogo: this run is not noted in {FILE}: {e}");
    }
}

/// What the answer of a commit or a sync says, without texts of files.
fn outcome(r: &Result<Value, String>) -> Map<String, Value> {
    let v = match r {
        Ok(v) => v,
        Err(e) => return fields(json!({"ok": false, "error": short(e)})),
    };
    let ok = v["ok"] != false;
    // the answer of a sync has that of its commit in it
    let commit = if v["commit"].is_object() { &v["commit"] } else { v };
    let again = v["committed_again"].as_array().into_iter().flatten();
    let commits: Vec<Value> = std::iter::once(commit)
        .chain(again)
        .filter(|c| c["commit"].is_string())
        .map(|c| json!({"commit": c["commit"], "files": c["files"].as_array().map_or(0, Vec::len)}))
        .collect();
    let skipped = commit["skipped"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out = json!({"ok": ok, "commits": commits, "skipped": &skipped[..skipped.len().min(MAX_SKIPPED)]});
    if skipped.len() > MAX_SKIPPED {
        out["skipped_count"] = json!(skipped.len());
    }
    if !ok {
        let why = [&v["push"]["error"], &v["error"], &v["message"]].into_iter().find_map(Value::as_str);
        out["error"] = json!(short(why.unwrap_or("it did not say why")));
    }
    // answered writes that could not be saved, and so are in no commit
    for (name, value) in [("conflicts", &v["conflicts"]), ("waiting_left", &commit["waiting_left"])] {
        if !value.is_null() {
            out[name] = value.clone();
        }
    }
    if let Some(n) = v["outgoing"].as_u64() {
        let pushed = v["push"]["pushed"] == true;
        out["pushed"] = json!(pushed);
        // commits that are still only on this PC
        out["outgoing"] = json!(if pushed { n.saturating_sub(v["push"]["commits"].as_u64().unwrap_or(0)) } else { n });
    }
    fields(out)
}

fn fields(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// An error without a name or password in the address of a remote, cut to
/// [`MAX_ERROR`] characters.
fn short(e: &str) -> String {
    let e = match util::regex(r"://[^/\s@]+@") {
        Ok(r) => r.replace_all(e.trim(), "://").into_owned(),
        Err(_) => return "it cannot be shown".into(),
    };
    match e.char_indices().nth(MAX_ERROR) {
        Some((i, _)) => format!("{}...", &e[..i]),
        None => e,
    }
}

/// The noted runs, oldest first, each as one object: what the end says, with
/// `time` when it began and `ended`. `state` is `start` for a run that did not
/// end (yet).
pub fn read(root: &Path) -> Result<Vec<Value>, String> {
    txn::local_folder(root, &[], false)?;
    let mut runs: Vec<Value> = Vec::new();
    for file in [OLDER, FILE] {
        let text = crate::audit::text(&root.join(file))?;
        for mut line in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|l| l["id"].is_string()) {
            if line["state"] == "end" {
                line["ended"] = line["time"].clone();
            }
            let begun = runs.iter_mut().rev().find(|r| r["id"] == line["id"]);
            match begun {
                Some(run) => {
                    line["time"] = run["time"].clone();
                    *run = line;
                }
                None => runs.push(line),
            }
        }
    }
    Ok(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_short_and_without_a_password() {
        let e = short("git push failed: unable to access 'https://me:hidden@example.com/x.git/'\n");
        assert_eq!(e, "git push failed: unable to access 'https://example.com/x.git/'");
        assert_eq!(short("mail a@example.com"), "mail a@example.com");
        // cut between letters, not in one
        assert_eq!(short(&"\u{e9}".repeat(MAX_ERROR + 5)), "\u{e9}".repeat(MAX_ERROR) + "...");
    }

    #[test]
    fn the_outcome_of_a_sync_has_that_of_its_commit() {
        let sync = json!({
            "ok": false, "outgoing": 3, "message": "the push failed", "push": {"pushed": false, "error": "refused"},
            "commit": {"ok": true, "commit": "abc", "files": ["a", "b"], "skipped": [{"path": "c", "why": "w"}]},
            "committed_again": [{"commit": "def", "files": ["d"]}],
        });
        let want = json!({
            "ok": false, "commits": [{"commit": "abc", "files": 2}, {"commit": "def", "files": 1}],
            "skipped": [{"path": "c", "why": "w"}], "error": "refused", "pushed": false, "outgoing": 3,
        });
        assert_eq!(Value::Object(outcome(&Ok(sync))), want);
        let pushed = json!({"ok": true, "outgoing": 3, "push": {"pushed": true, "commits": 3}, "commit": {"ok": true, "skipped": []}});
        assert_eq!(Value::Object(outcome(&Ok(pushed))), json!({"ok": true, "commits": [], "skipped": [], "pushed": true, "outgoing": 0}));
    }

    #[test]
    fn a_full_file_is_put_aside_and_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("seogo.toml"), "").unwrap();
        let run = || noted(root, "commit", false, || Ok(json!({"ok": true})));
        run().unwrap();
        let file = root.join(FILE);
        let filler = json!({"filler": "x".repeat(MAX_BYTES as usize)}).to_string() + "\n";
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + &filler).unwrap();
        run().unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() < 1000 && root.join(OLDER).is_file());
        assert_eq!(read(root).unwrap().iter().filter(|r| r["ok"] == true).count(), 2);
    }
}
