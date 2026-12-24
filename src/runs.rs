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
use std::io::Write;
use std::path::Path;

const FILE: &str = ".seogo/local/runs.jsonl";
/// The lines before those in [`FILE`].
const OLDER: &str = ".seogo/local/runs.1.jsonl";
/// [`FILE`] becomes [`OLDER`] at this size: years, with a few runs a day.
const MAX_BYTES: u64 = 1024 * 1024;
/// Longest error kept (characters).
const MAX_ERROR: usize = 1000;
/// Most files named per run in each list, so that a line stays short. How many
/// there were is noted beside it.
const MAX_NAMED: usize = 20;

thread_local! {
    /// The commits of the run that is noted now, on this thread.
    static MADE: std::cell::RefCell<Option<Vec<Value>>> = const { std::cell::RefCell::new(None) };
}

/// A commit was made. It is noted at once, because the answer of a run that
/// fails after it (e.g. in `git fetch`) does not name it.
/// `index_from_head`: why it could not use a copy of the person's index.
pub(crate) fn made(commit: &str, files: usize, index_from_head: Option<&str>) {
    MADE.with_borrow_mut(|m| {
        if let Some(m) = m {
            let mut c = json!({"commit": commit, "files": files});
            if let Some(why) = index_from_head {
                c["index_from_head"] = json!(short(why));
            }
            m.push(c);
        }
    });
}

/// Do the work of a command and note when it began and how it ended. A dry run
/// is not noted. `push`: for a sync, whether it was to push too. A note that cannot be written is said on stderr and stops
/// nothing.
pub fn noted(root: &Path, cmd: &str, dry_run: bool, push: Option<bool>, work: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    // no notes in a folder that is no workspace (a wrong path)
    if dry_run || !(root.join("seogo.toml").is_file() || root.join(".seogo").is_dir()) {
        return work();
    }
    let id = util::ulid();
    let line = |state: &str| {
        let mut l = json!({"id": id, "time": util::now_rfc3339(), "cmd": cmd, "state": state, "seogo": env!("CARGO_PKG_VERSION")});
        if let Some(push) = push {
            l["push"] = json!(push);
        }
        l
    };
    let began = std::time::Instant::now();
    add(root, line("start"));
    MADE.set(Some(Vec::new()));
    let r = work();
    let commits = MADE.take().unwrap_or_default();
    let mut end = line("end");
    end["ms"] = json!(began.elapsed().as_millis() as u64);
    if let Some(o) = end.as_object_mut() {
        o.extend(outcome(&r, commits));
    }
    add(root, end);
    r
}

fn add(root: &Path, line: Value) {
    let write = || {
        txn::local_folder(root, &[], true)?;
        let file = root.join(FILE);
        if std::fs::metadata(&file).is_ok_and(|m| m.len() >= MAX_BYTES) {
            // when that fails, a file that is too long is better than no note
            let _ = std::fs::rename(&file, root.join(OLDER));
        }
        // the same rules as for the audit log: a plain file, whole lines
        txn::append_audit(root, FILE, &line)
    };
    if let Err(e) = write() {
        // (not eprintln!, which panics when stderr is closed)
        let _ = writeln!(std::io::stderr(), "seogo: this run is not noted in {FILE}: {e}");
    }
}

/// How a run ended, without texts of files: what its answer says, and the
/// commits that it made. What the answer does not say is left out: not known.
fn outcome(r: &Result<Value, String>, commits: Vec<Value>) -> Map<String, Value> {
    let v = match r {
        Ok(v) => v,
        Err(e) => return fields(json!({"ok": false, "commits": commits, "error": short(e)})),
    };
    let ok = v["ok"] != false;
    let mut out = json!({"ok": ok, "commits": commits});
    // the answer of a sync has that of its commit in it
    let commit = if v["commit"].is_object() { &v["commit"] } else { v };
    if let Some(skipped) = commit["skipped"].as_array() {
        // first those that someone should look at
        let (settings, others): (Vec<&Value>, Vec<&Value>) = skipped.iter().partition(|s| s["why"] == crate::commit::NOT_IN_PATHS);
        name(&mut out, "skipped", &[others, settings].concat());
        // the answer has only a few of those that stay out of git
        out["skipped_count"] = json!(skipped.len() as u64 + commit["more_kept_out"].as_u64().unwrap_or(0));
    }
    // answered writes that could not be saved: how many, not each of them
    if commit["waiting_left"].is_object() {
        let w = &commit["waiting_left"];
        let mut left = json!({"left": w["left"], "saved": w["saved"], "conflicts": w["conflicts"], "error": short(&util::value_str(&w["error"]))});
        if !w["set_aside"].is_null() {
            left["set_aside"] = w["set_aside"].clone();
        }
        out["waiting_left"] = left;
    }
    // the files git could not merge in the rebase of a sync, which was then taken back
    if let Some(files) = v["conflicts"].as_array() {
        name(&mut out, "rebase_conflicts", &files.iter().collect::<Vec<_>>());
    }
    let m = &v["mirror"];
    if !m["error"].is_null() || !m["compared"].is_null() {
        let differ = m["differ"].as_array().map_or(0, Vec::len);
        out["mirror"] = json!({"ok": m["error"].is_null(), "left": m["left_count"].as_u64().unwrap_or(0), "differ": differ});
        if let Some(e) = m["error"].as_str() {
            out["mirror"]["error"] = json!(short(e));
        }
    }
    if !ok {
        let why = [&v["push"]["error"], &v["error"], &v["message"]].into_iter().find_map(Value::as_str);
        out["error"] = json!(short(why.unwrap_or("it did not say why")));
    }
    if let Some(n) = v["outgoing"].as_u64() {
        let pushed = v["push"]["pushed"] == true;
        out["pushed"] = json!(pushed);
        // commits that are still only on this PC
        out["outgoing"] = json!(if pushed { n.saturating_sub(v["push"]["commits"].as_u64().unwrap_or(0)) } else { n });
    }
    fields(out)
}

/// The first of a list, and how many there are.
fn name(out: &mut Value, list: &str, all: &[&Value]) {
    out[list] = json!(&all[..all.len().min(MAX_NAMED)]);
    out[format!("{list}_count")] = json!(all.len());
}

fn fields(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// A text without what may be a password or a token in the address of a remote:
/// what is before the host, and what is after a `?`.
pub(crate) fn plain_addresses(text: &str) -> String {
    let (Ok(user), Ok(query)) = (util::regex(r"://[^/\s]*@"), util::regex(r#"(://[^\s?'"]*)\?[^\s'"]*"#)) else {
        return "it cannot be shown".into();
    };
    query.replace_all(&user.replace_all(text, "://"), "$1").into_owned()
}

/// An error cut to [`MAX_ERROR`] characters, without [the secrets of an
/// address](plain_addresses) and lines that look like a secret.
fn short(e: &str) -> String {
    let (e, _) = crate::tools::hide_secrets(plain_addresses(e.trim()), &Default::default());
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
        let e = short("fatal: unable to access 'https://example.com/x.git?token=hidden': refused");
        assert_eq!(e, "fatal: unable to access 'https://example.com/x.git': refused");
        // all before the last @ is the name and the password
        assert_eq!(plain_addresses("https://me:hid@den@example.com/x.git"), "https://example.com/x.git");
        assert_eq!(plain_addresses("git@example.com:x.git"), "git@example.com:x.git");
        // cut between letters, not in one
        assert_eq!(short(&"\u{e9}".repeat(MAX_ERROR + 5)), "\u{e9}".repeat(MAX_ERROR) + "...");
    }

    #[test]
    fn the_outcome_of_a_sync_has_that_of_its_commit() {
        let commits = || vec![json!({"commit": "abc", "files": 2})];
        let of = |v: Value| Value::Object(outcome(&Ok(v), commits()));
        let skipped = json!([{"path": "c", "why": "w"}]);
        let sync = json!({
            "ok": false, "outgoing": 3, "message": "the push failed", "push": {"pushed": false, "error": "refused"},
            "commit": {"ok": true, "commit": "abc", "files": ["a", "b"], "skipped": skipped},
        });
        let want = json!({
            "ok": false, "commits": commits(), "skipped": skipped, "skipped_count": 1, "error": "refused", "pushed": false, "outgoing": 3,
        });
        assert_eq!(of(sync), want);
        let pushed = json!({"ok": true, "outgoing": 3, "push": {"pushed": true, "commits": 3}, "commit": {"ok": true, "skipped": []}});
        assert_eq!(of(pushed), json!({"ok": true, "commits": commits(), "skipped": [], "skipped_count": 0, "pushed": true, "outgoing": 0}));
        // answered writes that wait are counted; there can be thousands
        let failed = json!([{"op": "o", "path": "a.md", "error": "at https://me:hidden@example.com/x"}]);
        let left = json!({"ok": false, "left": 1, "saved": 2, "conflicts": 0, "failed": failed, "error": "at https://me:hidden@example.com/x"});
        let v = of(json!({"ok": false, "message": "m", "commit": {"ok": false, "error": "e", "waiting_left": left}}));
        assert_eq!(v["waiting_left"], json!({"left": 1, "saved": 2, "conflicts": 0, "error": "at https://example.com/x"}));
        // it failed before it looked for files: which are left out is not known
        assert_eq!(of(json!({"ok": false, "error": "busy"})), json!({"ok": false, "commits": commits(), "error": "busy"}));
    }

    #[test]
    fn long_lists_are_counted_and_cut() {
        let mut skipped: Vec<Value> = (0..30).map(|i| json!({"path": format!("{i}.txt"), "why": crate::commit::NOT_IN_PATHS})).collect();
        skipped.push(json!({"path": "wiki/plan.md", "why": "w"}));
        let files: Vec<String> = (0..25).map(|i| format!("{i}.md")).collect();
        let v = Value::Object(outcome(&Ok(json!({"ok": false, "message": "m", "conflicts": files, "commit": {"skipped": skipped}})), Vec::new()));
        assert_eq!((v["skipped"].as_array().unwrap().len(), &v["skipped_count"]), (MAX_NAMED, &json!(31)));
        assert_eq!(v["skipped"][0]["path"], "wiki/plan.md");
        assert_eq!((v["rebase_conflicts"].as_array().unwrap().len(), &v["rebase_conflicts_count"]), (MAX_NAMED, &json!(25)));
    }

    #[test]
    fn a_full_file_is_put_aside_and_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("seogo.toml"), "").unwrap();
        let run = || noted(root, "commit", false, None, || Ok(json!({"ok": true})));
        run().unwrap();
        let file = root.join(FILE);
        let filler = json!({"filler": "x".repeat(MAX_BYTES as usize)}).to_string() + "\n";
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + &filler).unwrap();
        run().unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() < 1000 && root.join(OLDER).is_file());
        assert_eq!(read(root).unwrap().iter().filter(|r| r["ok"] == true).count(), 2);
    }
}
