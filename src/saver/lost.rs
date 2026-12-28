//! Which answered writes are in the files, by the audit log; and those that it has and the
//! files do not, after a power failure.

use super::draft::{Step, whole};
use crate::accept_log::{Accept, Contents, FileOp};
use crate::waiting::Waiting;
use crate::{txn, util};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// Which of these writes the audit log has, and were not taken back.
pub(super) fn audited(audit: &str, ops: &HashSet<&str>) -> HashSet<String> {
    noted(audit, ops).into_values().filter(|n| !n.back).flat_map(|n| n.ops).collect()
}

/// What a process knows of the audit log while writes of another one wait, so that it is
/// not read for every call: (size, time and the writes looked for, what it says of them).
#[derive(Default)]
pub(crate) struct Known(Option<(String, HashMap<String, Noted>)>);

/// A transaction in the audit log.
#[derive(Default)]
struct Noted {
    ops: Vec<String>,
    /// It was taken back, or some of it.
    back: bool,
}

/// The transactions with these writes, by number.
fn noted(audit: &str, ops: &HashSet<&str>) -> HashMap<String, Noted> {
    let mut found: HashMap<String, Noted> = HashMap::new();
    for l in audit.lines().filter(|l| l.contains("\"op\":") || l.contains("rolled_back")) {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let txn = util::value_str(&v["txn"]);
        if v["rolled_back"] == true {
            found.entry(txn).and_modify(|n| n.back = true);
        } else if let Some(op) = v["op"].as_str().filter(|o| ops.contains(o)) {
            found.entry(txn).or_default().ops.push(op.into());
        }
    }
    found
}

/// Answered writes of another process's log, without those that are in the files
/// already: it notes that in the log a moment later, or was ended before it did. Of a
/// transaction that is not over some files may have the new text and others not:
/// its writes stay, and a list says by its text whether it has their lines.
pub(crate) fn not_in_files(root: &Path, audit_log: &str, known: &mut Known, writes: Vec<Accept>) -> Result<Waiting, String> {
    let mut out = Waiting::default();
    if writes.is_empty() {
        return Ok(out);
    }
    // looked at before and after: one that begins or ends meanwhile counts as not over
    let mut open = txn::under_way(root);
    let audit = txn::safe_path(root, audit_log)?;
    let ops: Vec<&str> = writes.iter().map(|w| w.op.as_str()).collect();
    let key = format!("{:?} {}", util::stamp(&audit), ops.join(" "));
    if known.0.as_ref().is_none_or(|(k, _)| *k != key) {
        known.0 = Some((key, noted(&crate::audit::text(&audit)?, &ops.into_iter().collect())));
    }
    open.extend(txn::under_way(root));
    let Some((_, found)) = &known.0 else { return Ok(out) };
    let there: HashSet<&String> = found.iter().filter(|(txn, n)| !n.back && !open.contains_key(*txn)).flat_map(|(_, n)| &n.ops).collect();
    writes.into_iter().filter(|w| !there.contains(&w.op)).for_each(|w| out.add(Arc::new(w)));
    for (txn, files) in open {
        let Some(n) = found.get(&txn) else { continue };
        for (path, ops) in super::lists_of(&out, &n.ops.iter().cloned().collect()) {
            if let Some((_, Some(hash))) = files.iter().find(|(p, _)| *p == path) {
                out.saving(&path, hash.clone(), ops);
            }
        }
    }
    Ok(out)
}

/// Writes the log calls saved whose files are what they were before. Either the
/// power failed (Windows does not promise that a renamed file stays renamed),
/// or a person brought back an old copy, which keeps its old time: nothing tells
/// the two apart, so they are kept aside and the files stay. Only when the PC
/// started after they were saved and nobody wrote the file since.
/// `booted`: when the PC started, in seconds since 1970 (None: such a thing
/// does not happen here).
/// They are taken up again, without the lines they added to lists, unless the list too
/// is what it was: `audit` says what each write found and left there.
pub(super) fn lost_by_power_failure(root: &Path, c: &mut Contents, booted: Option<i64>, audit: &str) -> HashSet<String> {
    let Some(booted) = booted else { return HashSet::new() };
    let mut steps: BTreeMap<&str, Vec<Step>> = BTreeMap::new();
    for (i, w) in c.writes.iter().enumerate() {
        for (path, before, after) in w.write.files.iter().filter_map(whole) {
            steps.entry(path).or_default().push((i, before, after));
        }
    }
    // not since: it was put back when the power came again
    let undone = |path: &str, saved: i64| {
        let p = root.join(path);
        // of a file that is not there, its folder tells
        let changed = std::fs::metadata(&p).or_else(|_| p.parent().map_or(Err(std::io::ErrorKind::NotFound.into()), std::fs::metadata));
        let changed = changed.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        booted > saved && changed.is_some_and(|c| c <= saved)
    };
    let mut lost = HashSet::new();
    let mut lines = lost_lines(root, c, audit, undone);
    // in the files, but the log had not heard of it yet: its files say nothing about earlier writes
    let open: HashSet<&str> = c.writes.iter().filter(|w| w.done.is_none()).map(|w| w.write.op.as_str()).collect();
    let newer = audited(audit, &open);
    for (path, steps) in steps {
        if steps.iter().any(|(i, ..)| newer.contains(&c.writes[*i].write.op)) {
            continue;
        }
        let done = |i: &usize| c.writes[*i].done.as_ref().filter(|d| d.archive.is_none()).and_then(|d| util::rfc3339_secs(&d.at));
        let Some((_, _, after)) = steps.iter().rfind(|(i, ..)| done(i).is_some()) else { continue };
        let Ok(now) = txn::Plan::read(root, path) else { continue };
        if now.as_deref() == after.map(str::as_bytes) {
            continue;
        }
        let Some(k) = steps.iter().rposition(|(i, before, _)| done(i).is_some() && now.as_deref() == before.map(str::as_bytes)) else { continue };
        let saved = done(&steps[k].0).unwrap_or_default();
        if undone(path, saved) {
            lost.extend(steps[k..].iter().map(|(i, ..)| *i).filter(|i| done(i).is_some()));
        }
    }
    let mut ops = HashSet::new();
    for i in lost.iter().copied().chain(lines.keys().copied().filter(|i| !lost.contains(i)).collect::<Vec<_>>()) {
        let its = lines.remove(&i).unwrap_or_default();
        let w = &mut c.writes[i];
        w.done = None;
        w.write.files.retain(|f| if matches!(f, FileOp::Line { .. }) { its.contains(f.path()) } else { lost.contains(&i) });
        ops.insert(w.write.op.clone());
    }
    ops
}

/// The same for lines added to lists: (write, lists that lost its line).
fn lost_lines(root: &Path, c: &Contents, audit: &str, undone: impl Fn(&str, i64) -> bool) -> HashMap<usize, HashSet<String>> {
    let mut lists: BTreeMap<&str, Vec<(usize, i64)>> = BTreeMap::new();
    for (i, w) in c.writes.iter().enumerate() {
        let Some(at) = w.done.as_ref().filter(|d| d.archive.is_none()).and_then(|d| util::rfc3339_secs(&d.at)) else { continue };
        for f in w.write.files.iter().filter(|f| matches!(f, FileOp::Line { .. })) {
            lists.entry(f.path()).or_default().push((i, at));
        }
    }
    let mut lost: HashMap<usize, HashSet<String>> = HashMap::new();
    if lists.is_empty() {
        return lost;
    }
    let entries: Vec<Value> = audit.lines().filter(|l| l.contains("\"op\":")).filter_map(|l| serde_json::from_str(l).ok()).collect();
    let of: HashMap<&str, &Value> = entries.iter().filter_map(|e| Some((e["op"].as_str()?, e))).collect();
    for (path, writes) in lists {
        let Ok(now) = txn::Plan::read(root, path) else { continue };
        let now = json!(now.map(|t| txn::sha256(&t)));
        let hash = |i: usize, when: &str| {
            let files = of.get(c.writes[i].write.op.as_str()).and_then(|e| e["files"].as_array());
            files.into_iter().flatten().find(|f| f["path"] == path).map(|f| f[when].clone())
        };
        if writes.last().and_then(|(i, _)| hash(*i, "after")).is_none_or(|h| h == now) {
            continue;
        }
        if let Some(k) = writes.iter().rposition(|(i, _)| hash(*i, "before").is_some_and(|h| h == now))
            && undone(path, writes[k].1)
        {
            writes[k..].iter().for_each(|(i, _)| _ = lost.entry(*i).or_default().insert(path.into()));
        }
    }
    lost
}
