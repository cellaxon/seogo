//! Which folders got another name: `.seogo/moves/<number>.json`, one small file
//! for each change of a name ([`crate::rename`]), committed with the workspace.
//!
//! git brings the renamed files to the other PCs. What git does not have there,
//! above all photos, stays in the old folder. So every PC moves the rest after
//! these files ([`settle`]): right after it receives, and whenever something
//! turns up in an old folder later. Nothing is deleted and nothing is
//! replaced: a file whose place is taken goes to `.seogo/local/moved-aside/`.
//!
//! What another PC wrote is text from others: every path is checked as those of
//! a write are.

use crate::config::{Config, SourceDef, in_folder};
use crate::graph;
use crate::names::{self, Kind, Word, Words};
use crate::perms::Caller;
use crate::txn::{self, Move};
use crate::{git, pcs, util, write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const DIR: &str = ".seogo/moves";
/// Largest file and most files that are read.
const MAX_FILE: u64 = 1 << 20;
const MAX_FILES: usize = 2000;
/// How long the old folders are looked at after this PC did a record.
const DAYS: i64 = 90;
const DONE: &str = "moves-done.json";
const ASIDE: &str = "moved-aside";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
    pub v: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// When, in UTC.
    pub at: String,
    /// The record before it that is about one of the same. It comes first, whatever
    /// the clocks of the PCs say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// `<type>:<id>`; `who` of a word is a place in this list.
    pub nodes: Vec<String>,
    pub rooms: Vec<String>,
    pub words: Vec<Word>,
    pub moves: Vec<Move>,
}

impl Record {
    pub fn new(root: &Path, nodes: Vec<String>, rooms: Vec<String>, words: Vec<Word>, moves: Vec<Move>) -> Record {
        let after = all(root).into_iter().rfind(|r| r.nodes.iter().any(|n| nodes.contains(n))).map(|r| r.id);
        Record { v: 1, id: util::ulid(), at: util::now_rfc3339(), after, nodes, rooms, words, moves }
    }
}

impl Record {
    /// Who has another name now than before this change: (old, new).
    pub fn names(&self, cfg: &Config, g: &graph::Graph) -> Vec<(String, String)> {
        let of = |(i, node): (usize, &String)| {
            let (ty, id) = node.split_once(':')?;
            let field = graph::name_field(cfg.types.iter().find(|t| t.name == ty)?)?;
            let now = &g.nodes[g.node(ty, id)?].get_str(field);
            let full = || self.words.iter().filter(|w| w.who == i && w.kind == Kind::Full);
            let old = &full().find(|w| w.new == *now).or_else(|| full().next())?.old;
            (util::norm(old) != util::norm(now)).then(|| (old.clone(), now.clone()))
        };
        self.nodes.iter().enumerate().filter_map(of).collect()
    }
}

fn is_id(s: &str) -> bool {
    s.len() == 26 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Whether this workspace-relative path is such a file.
pub(crate) fn is_file(path: &str) -> bool {
    path.strip_prefix(DIR).and_then(|p| p.strip_prefix('/')).and_then(|p| p.strip_suffix(".json")).is_some_and(is_id)
}

/// The folder of the files; None when it, or `.seogo`, is a link or no folder.
fn folder(root: &Path) -> Option<PathBuf> {
    let mut d = root.to_path_buf();
    for part in DIR.split('/') {
        d.push(part);
        if d.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            return None;
        }
    }
    Some(d)
}

fn read(file: &Path, id: &str) -> Option<Record> {
    file.symlink_metadata().ok().filter(|m| m.is_file() && m.len() <= MAX_FILE)?;
    let mut r: Record = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    r.id = id.into();
    let fits = |p: &str| !p.is_empty() && txn::plain_path(p).is_ok() && txn::protected(p, &[]).is_none();
    let good = r.v == 1
        && r.moves.iter().all(|m| fits(&m.from) && fits(&m.to))
        && r.words.iter().all(|w| w.who < r.nodes.len().max(1) && !w.old.is_empty() && !w.new.is_empty());
    good.then_some(r)
}

/// Every record, in the order in which they were made.
pub(crate) fn all(root: &Path) -> Vec<Record> {
    let entries = folder(root).and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten();
    let ids = entries.filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".json").filter(|i| is_id(i))?.to_string(), e.path())));
    let mut left: Vec<Record> = ids.take(MAX_FILES).filter_map(|(id, p)| read(&p, &id)).collect();
    left.sort_by(|a, b| (&a.at, &a.id).cmp(&(&b.at, &b.id)));
    let mut out: Vec<Record> = Vec::new();
    while !left.is_empty() {
        // the first whose one before is done, or not here
        let waits = |r: &Record| r.after.as_ref().is_some_and(|a| *a != r.id && left.iter().any(|x| x.id == *a));
        let i = left.iter().position(|r| !waits(r)).unwrap_or(0);
        out.push(left.remove(i));
    }
    out
}

/// Write a record down, once; `seogo commit` takes it.
pub(crate) fn write(root: &Path, cfg: &Config, r: &Record, by: &Caller) -> Result<(), String> {
    if r.moves.is_empty() && r.words.is_empty() {
        return Ok(());
    }
    let dir = folder(root).ok_or_else(|| format!("{DIR} is a link or not a folder"))?;
    let (rel, file) = (format!("{DIR}/{}.json", r.id), dir.join(format!("{}.json", r.id)));
    if !file.exists() {
        let text = serde_json::to_string_pretty(&Record { id: String::new(), ..r.clone() }).map_err(|e| e.to_string())? + "\n";
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let _writer = txn::write_lock(root)?;
        let entry = json!({"time": util::now_rfc3339(), "actor": by.actor, "room": by.room, "tool": crate::rename::TOOL, "targets": r.nodes, "files": [txn::audit_file(&rel, None, Some(text.as_bytes()))]});
        txn::append_audit(root, &cfg.write.audit_log, &entry)?;
        util::replace_file(&file, text.as_bytes())?;
    }
    mark(root, std::slice::from_ref(&r.id))
}

fn done(root: &Path) -> Map<String, Value> {
    let t = std::fs::read(txn::local_dir(root).join(DONE)).ok();
    t.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

fn mark(root: &Path, ids: &[String]) -> Result<(), String> {
    let mut d = done(root);
    let new: Vec<&String> = ids.iter().filter(|i| !d.contains_key(*i)).collect();
    if new.is_empty() {
        return Ok(());
    }
    let now = util::now_rfc3339();
    new.into_iter().for_each(|i| drop(d.insert(i.clone(), json!(now))));
    util::replace_file(&txn::local_folder(root, &[], true)?.join(DONE), Value::Object(d).to_string().as_bytes())
}

/// The words of these nodes, from every name they had to the last one; `who` is the
/// place in `nodes`.
pub(crate) fn words_of(root: &Path, nodes: &[String]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    for r in all(root) {
        let new: Vec<Word> =
            r.words.iter().filter_map(|w| Some(Word { who: nodes.iter().position(|n| r.nodes.get(w.who) == Some(n))?, ..w.clone() })).collect();
        for w in &new {
            out.iter_mut().filter(|o| o.who == w.who && o.new == w.old).for_each(|o| o.new = w.new.clone());
        }
        for w in new {
            out.retain(|o| !(o.who == w.who && o.old == w.old));
            out.push(w);
        }
    }
    out.retain(|w| w.old != w.new);
    out
}

/// What the logs say now: every folder, name and slug somebody has.
struct Now {
    names: HashSet<String>,
    /// The names of people, which are no place for the words of somebody else.
    others: Vec<String>,
}

fn now(cfg: &Config, root: &Path) -> Now {
    let (mut names, mut others) = (HashSet::new(), Vec::new());
    for t in &cfg.types {
        for s in &t.sources {
            let SourceDef::Events(ev) = s else { continue };
            let Ok((records, _)) = graph::replay(cfg, root, t, ev) else { continue };
            let folder = ev.write.as_ref().and_then(|w| w.folder_field.as_deref());
            for (id, f) in records {
                let of = |k: &str| f.get(k).map(util::value_str).filter(|v| !v.is_empty());
                let name = graph::name_field(t).and_then(of);
                if let Some(folder) = folder.and_then(of) {
                    let short = folder.strip_prefix(&format!("{id}-")).map(String::from);
                    others.extend(short.clone());
                    names.extend(short);
                    names.insert(folder);
                }
                others.extend(name.clone());
                names.extend(name);
                names.insert(id);
            }
        }
    }
    Now { names, others }
}

/// Where a folder is by now, after every record from `i` on.
fn last_place(all: &[Record], i: usize, from: &str) -> String {
    let mut place = from.to_string();
    for r in &all[i..] {
        if let Some(m) = r.moves.iter().find(|m| in_folder(&place, &m.from)) {
            place = format!("{}{}", m.to, &place[m.from.len()..]);
        }
    }
    place
}

/// What [`settle`] did.
#[derive(Debug, Default)]
pub struct Settled {
    pub moved: usize,
    /// Files whose place was taken: they are in `.seogo/local/moved-aside/`.
    pub aside: Vec<String>,
    /// Files that another program has open: tried again later.
    pub left: Vec<String>,
    /// Files that git has under an old name: somebody added them there since.
    pub in_git: Vec<String>,
    /// Whom the records are about that this PC did not know yet.
    pub(crate) new: Vec<String>,
}

impl Settled {
    /// For a person; None when there is nothing to say.
    pub fn note(&self) -> Option<String> {
        let some = |v: &[String]| v.iter().take(3).cloned().collect::<Vec<_>>().join(", ") + if v.len() > 3 { ", ..." } else { "" };
        let mut out = Vec::new();
        if self.moved > 0 {
            out.push(format!("{} file(s) that git does not have went to the folder with the new name", self.moved));
        }
        if !self.aside.is_empty() {
            out.push(format!("{} file(s) had their new place taken and are in .seogo/local/{ASIDE}: {}", self.aside.len(), some(&self.aside)));
        }
        if !self.left.is_empty() {
            out.push(format!("{} file(s) in a folder with an old name are open in another program and follow later: {}", self.left.len(), some(&self.left)));
        }
        if !self.in_git.is_empty() {
            out.push(format!("git has {} file(s) in a folder with an old name; `git mv` them to the new one: {}", self.in_git.len(), some(&self.in_git)));
        }
        (!out.is_empty()).then(|| out.join("; "))
    }
}

/// The old folders that may still have something in them: (record, folder).
fn open(root: &Path) -> (Vec<Record>, Vec<(usize, String)>) {
    let all = all(root);
    let done = done(root);
    let since = util::now_secs() - DAYS * 86_400;
    let old = |r: &Record| done.get(&r.id).and_then(Value::as_str).and_then(util::rfc3339_secs).is_some_and(|t| t < since);
    let mut out = Vec::new();
    for (i, r) in all.iter().enumerate().filter(|(_, r)| !old(r)) {
        for m in r.moves.iter().filter(|m| txn::safe_path(root, &m.from).is_ok_and(|p| p.is_dir())) {
            out.push((i, m.from.clone()));
        }
    }
    (all, out)
}

/// Whether there may be something for [`settle`] to do. Looks at a few folders only.
pub fn waiting(root: &Path) -> bool {
    let d = root.join(DIR);
    if !d.is_dir() {
        return false;
    }
    let (all, open) = open(root);
    let done = done(root);
    !open.is_empty() || all.iter().any(|r| !done.contains_key(&r.id))
}

/// Folders that a record moved away from and that no node has by its log: a load
/// does not take what is left there for a second folder of the same node.
pub(crate) fn left_behind(root: &Path) -> HashSet<String> {
    if !root.join(DIR).is_dir() {
        return HashSet::new();
    }
    let all = all(root);
    let mut out = HashSet::new();
    for (i, r) in all.iter().enumerate() {
        out.extend(r.moves.iter().filter(|m| last_place(&all, i, &m.from) != m.from).map(|m| m.from.clone()));
    }
    // (a folder that somebody got again)
    for (i, r) in all.iter().enumerate() {
        for m in &r.moves {
            out.remove(&last_place(&all, i, &m.from));
        }
    }
    out
}

/// Move what lies in a folder with an old name to where the folder is now. The caller
/// has the writer lock. Doing it again does no harm.
pub(crate) fn settle(root: &Path, cfg: &Config) -> Result<Settled, String> {
    let (all, open) = open(root);
    let mut out = Settled::default();
    if all.is_empty() {
        return Ok(out);
    }
    let known = done(root);
    for n in all.iter().filter(|r| !known.contains_key(&r.id)).flat_map(|r| &r.nodes) {
        if !out.new.contains(n) {
            out.new.push(n.clone());
        }
    }
    if open.is_empty() {
        mark(root, &all.iter().map(|r| r.id.clone()).collect::<Vec<_>>())?;
        return Ok(out);
    }
    let now = now(cfg, root);
    let mut places: HashSet<String> = HashSet::new();
    for (i, r) in all.iter().enumerate() {
        places.extend(r.moves.iter().map(|m| last_place(&all, i, &m.from)));
    }
    let protected = write::protected_in(cfg);
    let mut stuck: HashSet<usize> = HashSet::new();
    for (i, from) in &open {
        let to = last_place(&all, *i, from);
        // never out of a folder that is somebody's now
        if to == *from || places.contains(from) || now.names.contains(from.rsplit('/').next().unwrap_or(from)) {
            continue;
        }
        if [from, &to].into_iter().any(|p| txn::protected(p, &protected).is_some()) {
            continue;
        }
        let files = match crate::rename::walk(root, from) {
            Ok((files, dirs)) => (files, dirs),
            Err(e) => {
                out.left.push(e);
                stuck.insert(*i);
                continue;
            }
        };
        let tracked = tracked(root, from)?;
        out.in_git.extend(files.0.iter().filter(|f| tracked.contains(*f)).cloned());
        for f in files.0.iter().filter(|f| !tracked.contains(*f)) {
            let new = format!("{to}/{}", inner(&all, *i, from, &f[from.len() + 1..], &now.others));
            match put(root, &all[*i].id, f, &new) {
                Ok(true) => out.moved += 1,
                Ok(false) => out.aside.push(f.clone()),
                Err(_) => {
                    out.left.push(f.clone());
                    stuck.insert(*i);
                }
            }
        }
        txn::remove_empty(root, &files.1);
        txn::fault::run("moves_folder");
    }
    let ids: Vec<String> = all.iter().enumerate().filter(|(i, _)| !stuck.contains(i)).map(|(_, r)| r.id.clone()).collect();
    mark(root, &ids)?;
    Ok(out)
}

/// [`settle`] with the lock, for whoever has none.
pub fn settle_now(root: &Path, cfg: &Config, wait: std::time::Duration) -> Result<Settled, String> {
    if !waiting(root) || crate::swap::pending(root) {
        return Ok(Settled::default());
    }
    let _writer = crate::writer::hold(root, wait)?;
    settle(root, cfg)
}

/// The path inside the folder, by the words of every change since.
fn inner(all: &[Record], i: usize, from: &str, rel: &str, others: &[String]) -> String {
    let mut place = from.to_string();
    let mut rel = rel.to_string();
    for r in &all[i..] {
        let Some(m) = r.moves.iter().find(|m| in_folder(&place, &m.from)) else { continue };
        // whose folder it is: the one with a word in its name, or else each of them
        let name = m.from.rsplit('/').next().unwrap_or(&m.from);
        let who = r
            .words
            .iter()
            .find(|w| w.kind == Kind::Slug && name.contains(&w.old))
            .or_else(|| r.words.iter().find(|w| name.contains(&w.old)))
            .map(|w| w.who)
            .unwrap_or(0);
        let words = Words::new(&r.words, others.iter().filter(|o| !r.words.iter().any(|w| w.old == **o)).cloned());
        rel = rel.split('/').map(|p| if p.starts_with('.') { p.to_string() } else { names::file_name(&words, p, who).0 }).collect::<Vec<_>>().join("/");
        place = format!("{}{}", m.to, &place[m.from.len()..]);
    }
    rel
}

/// The files under `dir` that git has: they are git's to move.
fn tracked(root: &Path, dir: &str) -> Result<HashSet<String>, String> {
    if !root.ancestors().any(|d| d.join(".git").exists()) {
        return Ok(HashSet::new());
    }
    Ok(git::git_names(root, &["--literal-pathspecs", "ls-files", "-z", "--", dir])?.into_iter().collect())
}

/// Move one file. False: its place was taken, so it is put aside.
fn put(root: &Path, id: &str, from: &str, to: &str) -> Result<bool, String> {
    let (a, b) = (txn::safe_path(root, from)?, txn::safe_path(root, to)?);
    let go = |b: &Path| -> Result<(), String> {
        if let Some(d) = b.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
        }
        std::fs::rename(&a, b).map_err(|e| format!("{from}: {e}"))
    };
    txn::fault::run("moves_file");
    if std::fs::symlink_metadata(&b).is_err() {
        go(&b)?;
        return Ok(true);
    }
    let dir = txn::local_folder(root, &[ASIDE, id], true)?;
    let mut place = dir.join(from);
    let mut n = 1;
    while std::fs::symlink_metadata(&place).is_ok() {
        n += 1;
        place = dir.join(format!("{from}.{n}"));
    }
    go(&place)?;
    Ok(false)
}

// ------------------------------------------------------------ the other PCs

/// The other PCs that can be seen, for the answer. An error: one of them has a seogo
/// that does not move what git does not have, and there is such a thing.
pub(crate) fn others(root: &Path, left: bool, anyway: bool) -> Result<Option<Value>, String> {
    let own = pcs::own(root);
    let all: Vec<pcs::Pc> = pcs::all(root).into_iter().filter(|p| Some(&p.id) != own.as_ref()).collect();
    let name = |p: &pcs::Pc| format!("{} ({})", p.name.clone().unwrap_or_else(|| p.id.clone()), p.seogo.as_deref().unwrap_or("version unknown"));
    let old: Vec<String> = all.iter().filter(|p| p.seogo.as_deref().is_none_or(|v| !crate::setup::version_at_least(v, "0.5.0"))).map(name).collect();
    if left && !anyway && !old.is_empty() {
        return Err(format!(
            "these PCs have a seogo older than 0.5.0: {}. It does not move the files that git does not have, and could receive nothing any more. Upgrade it there first and let it sync, or call again with old_pcs = true",
            old.join(", ")
        ));
    }
    Ok((!all.is_empty()).then(|| json!(all.iter().map(name).collect::<Vec<_>>())))
}

/// What to ask before a folder gets another name in a repository with a remote.
pub(crate) fn unseen(root: &Path) -> Option<String> {
    let remote = git::git(root, &["remote"]).is_ok_and(|r| !r.trim().is_empty());
    let mut out = Vec::new();
    if remote {
        out.push("Before this, let every PC sync, this one too: what was changed there in the old folders can clash. A PC with seogo 0.4.0 or older is in no list and does not move the files that git does not have: ask the user whether all of them are upgraded");
        if git::git(root, &["check-ignore", "-q", ".seogo/moves/00000000000000000000000000.json"]).is_ok() {
            out.push("git ignores .seogo/moves, so other PCs do not learn which folders to move; take that rule out of .gitignore");
        }
    }
    (!out.is_empty()).then(|| out.join(". "))
}

/// What the mirror has under an old name goes the same way, file by file, wherever
/// the place is free.
pub(crate) fn settle_mirror(root: &Path, cfg: &Config, mirror: &Path) -> usize {
    let behind = left_behind(root);
    let all = all(root);
    let (mut moved, mut now_) = (0, None);
    for (i, r) in all.iter().enumerate() {
        for from in r.moves.iter().map(|m| &m.from).filter(|f| behind.contains(*f) && mirror.join(f).is_dir()) {
            let Ok((files, dirs)) = crate::rename::walk(mirror, from) else { continue };
            let others = &now_.get_or_insert_with(|| now(cfg, root)).others;
            let to = last_place(&all, i, from);
            for f in &files {
                let new = format!("{to}/{}", inner(&all, i, from, &f[from.len() + 1..], others));
                let (Ok(a), Ok(b)) = (txn::safe_path(mirror, f), txn::safe_path(mirror, &new)) else { continue };
                let made = b.parent().is_none_or(|d| std::fs::create_dir_all(d).is_ok());
                if made && std::fs::symlink_metadata(&b).is_err() && std::fs::rename(a, b).is_ok() {
                    moved += 1;
                }
            }
            txn::remove_empty(mirror, &dirs);
        }
    }
    moved
}

/// What a person should know after [`settle`]: also of the memories that did not come
/// with git.
pub(crate) fn said(ws: &crate::store::Workspace, s: &Settled) -> Option<String> {
    let memories = crate::rename::memories_left(ws, &s.new).unwrap_or(0);
    let who: Vec<&str> = s.new.iter().filter_map(|n| Some(n.split_once(':')?.1)).collect();
    let more = (memories > 0).then(|| {
        format!(
            "{memories} memories that only this PC has may still have an old name: node_rename with scope = \"memory\" and the ids {} shows them (`seogo rename <id> --memory`)",
            who.join(", ")
        )
    });
    let chats = if s.new.is_empty() { None } else { crate::connect::tell_note(ws, None) };
    let all: Vec<String> = s.note().into_iter().chain(more).chain(chats).collect();
    (!all.is_empty()).then(|| all.join("; "))
}

/// All that a change of a name left to do here, whoever made it. Cheap when there is
/// nothing.
pub fn tidy(ws: &crate::store::Workspace, wait: std::time::Duration) -> Option<String> {
    let after = || -> Result<Option<String>, String> {
        if txn::unfinished(&ws.root)
            && let Ok(_writer) = crate::writer::hold(&ws.root, wait)
        {
            // half a change of a name cannot be read
            let cfg = ws.config()?;
            txn::recover_locked(&ws.root, &cfg.write.audit_log, &write::protected_paths(ws, &cfg))?;
            ws.recheck();
        }
        if !crate::rename::pending(&ws.root).is_empty() {
            crate::rename::go_on(ws)?;
        }
        let s = settle_now(&ws.root, &*ws.config()?, wait)?;
        if s.moved > 0 {
            ws.recheck();
        }
        Ok(said(ws, &s))
    };
    after().unwrap_or_else(Some)
}
