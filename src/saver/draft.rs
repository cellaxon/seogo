//! One transaction out of answered writes: which belong together, and what the files say then.

use crate::accept_log::{Accept, FileOp};
use crate::waiting::{Waiting, add_line};
use crate::{txn, util};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// A write of a node or a resource: what it may do rests on rules about all of
/// them. An undo is one when what it undoes was.
pub(super) fn is_record(w: &Accept) -> bool {
    w.records || w.tool.starts_with("node_") || w.tool.starts_with("resource_")
}

/// Writes that change the same files, oldest first: saved together or not.
pub(super) type Group = Vec<Arc<Accept>>;

/// What a write does to one file: (its place among the writes, before, after).
pub(super) type Step<'a> = (usize, Option<&'a str>, Option<&'a str>);

pub(super) fn whole(f: &FileOp) -> Option<(&str, Option<&str>, Option<&str>)> {
    match f {
        FileOp::Put { path, before, after } => Some((path, before.as_deref(), Some(after))),
        FileOp::Remove { path, before } => Some((path, Some(before), None)),
        FileOp::Line { .. } | FileOp::Derive { .. } => None,
    }
}

/// Lines added to a common list do not tie writes together: each can be added
/// without the others.
pub(super) fn groups(waiting: &Waiting) -> Vec<Group> {
    let mut groups: Vec<Option<Group>> = Vec::new();
    let mut of: HashMap<&str, usize> = HashMap::new();
    for w in waiting.writes() {
        let paths: Vec<&str> = w.files.iter().filter_map(whole).map(|(p, ..)| p).collect();
        let mut mine: Vec<usize> = paths.iter().filter_map(|p| of.get(p).copied()).collect();
        mine.sort_unstable();
        mine.dedup();
        let to = match mine.split_first() {
            None => {
                groups.push(Some(Vec::new()));
                groups.len() - 1
            }
            Some((to, others)) => {
                for o in others {
                    let moved = groups[*o].take().unwrap_or_default();
                    groups[*to].get_or_insert_default().extend(moved);
                    of.values_mut().filter(|g| *g == o).for_each(|g| *g = *to);
                }
                *to
            }
        };
        groups[to].get_or_insert_default().push(w.clone());
        paths.iter().for_each(|p| _ = of.insert(p, to));
    }
    // two groups that became one have to be in the order of the writes again
    let at: HashMap<&str, usize> = waiting.writes().iter().enumerate().map(|(i, w)| (w.op.as_str(), i)).collect();
    let mut out: Vec<Group> = groups.into_iter().flatten().collect();
    out.iter_mut().for_each(|g| g.sort_by_key(|w| at[w.op.as_str()]));
    out
}

/// The lists that some of these writes add lines to: (path, those writes).
pub(super) fn lists_of(waiting: &Waiting, ops: &HashSet<String>) -> BTreeMap<String, HashSet<String>> {
    let mut out: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for w in waiting.writes().iter().filter(|w| ops.contains(&w.op)) {
        for f in w.files.iter().filter(|f| matches!(f, FileOp::Line { .. })) {
            out.entry(f.path().into()).or_default().insert(w.op.clone());
        }
    }
    out
}

pub(super) type Text = Option<Vec<u8>>;

/// One transaction being put together.
pub(super) struct Draft<'a> {
    root: &'a Path,
    cfg: &'a crate::config::Config,
    /// Each file as it was read, once, and as it will be.
    pub(super) files: BTreeMap<String, (Text, Text)>,
    /// One audit entry per write.
    pub(super) entries: Vec<Value>,
    /// The last write (its entry) that wants the wiki index made anew.
    pub(super) index_of: Option<usize>,
    /// Files that say already what they should: they are left alone.
    same: HashSet<String>,
    /// Files that someone else changed in other lines.
    pub(super) merged: BTreeSet<String>,
}

impl<'a> Draft<'a> {
    pub(super) fn new(root: &'a Path, cfg: &'a crate::config::Config) -> Self {
        Draft { root, cfg, files: Default::default(), entries: Vec::new(), index_of: None, same: Default::default(), merged: Default::default() }
    }

    /// Change a file for the write with this audit entry, which names each file
    /// once: from what it was to what this write leaves ([`lost_lines`]).
    pub(super) fn change(&mut self, entry: usize, rel: &str, after: Text) -> Result<(), String> {
        let now = self.file(rel)?;
        if *now != after {
            let file = txn::audit_file(rel, now.as_deref(), after.as_deref());
            *now = after;
            if let Some(files) = self.entries[entry]["files"].as_array_mut() {
                match files.iter_mut().find(|f| f["path"] == rel) {
                    Some(f) => f["after"] = file["after"].clone(),
                    None => files.push(file),
                }
            }
        }
        Ok(())
    }

    pub(super) fn file(&mut self, rel: &str) -> Result<&mut Text, String> {
        if !self.files.contains_key(rel) {
            let now = txn::Plan::read(self.root, rel)?;
            self.files.insert(rel.into(), (now.clone(), now));
        }
        Ok(&mut self.files.get_mut(rel).expect("it was just added").1)
    }

    pub(super) fn plan(self) -> txn::Plan {
        let files = self.files.into_iter().map(|(rel, (before, after))| txn::FileChange { rel, before, after }).collect();
        txn::Plan { files, ..Default::default() }
    }

    /// Whether writes that belong together can be added. Not when a file they
    /// start from was changed by someone else.
    pub(super) fn fits(&mut self, group: &[Arc<Accept>]) -> Result<bool, String> {
        let (mut same, mut merged) = (Vec::new(), Vec::new());
        let mut ends: BTreeMap<&str, (Option<&str>, Option<&str>)> = BTreeMap::new();
        for (path, before, after) in group.iter().flat_map(|w| &w.files).filter_map(whole) {
            ends.entry(path).or_insert((before, after)).1 = after;
        }
        let (mut gone, mut changes) = (false, false);
        for (path, (before, after)) in ends {
            let now = self.file(path)?;
            if now.as_deref() == before.map(str::as_bytes) {
                changes |= before != after;
                continue;
            }
            if !txn::same_text(now.as_deref(), after.map(str::as_bytes)) {
                let mut now = now.clone();
                let steps = group.iter().flat_map(|w| w.files.iter().filter_map(whole).map(move |f| (w, f)));
                for (w, (_, before, after)) in steps.filter(|(_, (p, ..))| *p == path) {
                    let Some(new) = self.put_together(w, path, before, after, now) else { return Ok(false) };
                    now = new;
                }
                merged.push(path.to_string());
                changes = true;
                continue;
            }
            gone |= after.is_none();
            same.push(path.to_string());
        }
        // a page to be moved that is not there: somebody removed it, or the write
        // that made it was kept aside. It must not come back somewhere else
        if gone && changes {
            return Ok(false);
        }
        self.same.extend(same);
        self.merged.extend(merged);
        Ok(true)
    }

    /// One step from `before` to `after`, on a file that says `now`. None: only
    /// a person can tell what it should be.
    fn put_together(&self, w: &Accept, path: &str, before: Option<&str>, after: Option<&str>, now: Text) -> Option<Text> {
        if now.as_deref() == before.map(str::as_bytes) {
            return Some(after.map(|t| t.as_bytes().to_vec()));
        }
        // the registry says the hash of a registered file: it is that one or none
        let exact = after.is_some_and(|t| {
            let hash = txn::sha256(t.as_bytes());
            w.files.iter().any(|f| matches!(f, FileOp::Line { line, .. } if line.contains(&hash)))
        });
        // nobody changed the text, only git its line ends
        if txn::same_text(now.as_deref(), before.map(str::as_bytes)) {
            if exact {
                return Some(after.map(|t| t.as_bytes().to_vec()));
            }
            return Some(after.map(|t| txn::as_text(now, t)));
        }
        // a file that is gone, new or to be removed has no lines to compare
        let (before, after, now) = (before?, after?, String::from_utf8(now?).ok()?);
        let text = crate::merge::merge(before, after, &now).filter(|_| !exact && crate::wiki::is_text(self.cfg, path))?;
        crate::secrets::refuse_secrets(&text, &self.cfg.settings).ok()?;
        Some(Some(text.into_bytes()))
    }

    pub(super) fn add(&mut self, writes: &[Arc<Accept>]) -> Result<(), String> {
        for w in writes {
            let mut e = json!({"time": util::now_rfc3339(), "txn": null, "op": w.op, "accepted_at": w.at, "actor": w.actor, "room": w.room, "tool": w.tool, "targets": w.targets, "files": []});
            if let Some(r) = &w.request {
                e["request_id"] = json!(r.id);
                if !r.hash.is_empty() {
                    e["request_hash"] = json!(r.hash);
                }
            }
            let entry = self.entries.len();
            self.entries.push(e);
            let mut files = w.files.iter().peekable();
            while let Some(f) = files.next() {
                let rel = f.path();
                if self.same.contains(rel) {
                    continue;
                }
                let after: Text = match f {
                    FileOp::Put { before, after, .. } if self.merged.contains(rel) => {
                        let now = self.file(rel)?.clone();
                        if !txn::same_text(now.as_deref(), before.as_deref().map(str::as_bytes)) {
                            self.entries[entry]["merged"] = json!(true);
                        }
                        self.put_together(w, rel, before.as_deref(), Some(after), now).ok_or_else(|| format!("{rel}: it changed while it was merged"))?
                    }
                    FileOp::Put { after, .. } => Some(after.clone().into_bytes()),
                    FileOp::Remove { .. } => None,
                    FileOp::Line { line, replace, .. } => {
                        let mut t = self.file(rel)?.clone().unwrap_or_default();
                        add_line(&mut t, line, replace);
                        // the lines of many files at once are one change of the list
                        while let Some(FileOp::Line { line, replace, .. }) = files.next_if(|f| matches!(f, FileOp::Line { path, .. } if path == rel)) {
                            add_line(&mut t, line, replace);
                        }
                        Some(t)
                    }
                    FileOp::Derive { path } => {
                        // no index any more, if the config changed meanwhile
                        if self.cfg.wiki.as_ref().is_some_and(|w| w.index.as_ref() == Some(path)) {
                            self.index_of = Some(entry);
                        }
                        continue;
                    }
                };
                self.change(entry, rel, after)?;
            }
        }
        Ok(())
    }

    /// Keep writes that cannot be saved: what they started from, what they
    /// wanted, and what the file says. Returns the folder.
    pub(super) fn keep(root: &Path, group: &[Arc<Accept>]) -> Result<String, String> {
        let last = group.last().ok_or("no writes")?;
        let dir = txn::local_folder(root, &["conflicts", &last.op], true)?;
        let mut files = Vec::new();
        let mut layer = Waiting::default();
        group.iter().for_each(|w| layer.add(w.clone()));
        let made: HashSet<&str> = layer.derived().collect();
        for (i, path) in layer.paths().filter(|p| !made.contains(p)).enumerate() {
            let person = txn::Plan::read(root, path)?;
            let seogo = layer.content(path, || Ok::<_, String>(person.clone()))?;
            let base = layer.base(path).map(|b| b.map(|t| t.as_bytes().to_vec()));
            let mut names = json!({"path": path});
            for (kind, text) in [("base", base.flatten()), ("seogo", seogo), ("person", person)] {
                let Some(t) = text else { continue };
                let name = format!("{i}.{kind}");
                util::replace_file(&dir.join(&name), &t)?;
                names[kind] = json!(name);
            }
            files.push(names);
        }
        let writes: Vec<Value> = group
            .iter()
            .map(|w| json!({"op": w.op, "at": w.at, "tool": w.tool, "room": w.room, "actor": w.actor, "targets": w.targets, "request": w.request.as_ref().map(|r| &r.id)}))
            .collect();
        // last: without it the folder is not finished
        let info = json!({"at": util::now_rfc3339(), "writes": writes, "files": files});
        util::replace_file(&dir.join("info.json"), serde_json::to_string_pretty(&info).unwrap_or_default().as_bytes())?;
        txn::sync_file(&dir.join("info.json"))?;
        dir.parent().map_or(Ok(()), |d| txn::sync_folders(d, 3)).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        Ok(format!(".seogo/local/conflicts/{}", last.op))
    }
}
