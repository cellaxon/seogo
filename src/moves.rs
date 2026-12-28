//! Which folders got another name: `.seogo/moves/<number>.json`, one small file
//! for each change of a name ([`crate::rename`]), committed with the workspace.
//!
//! git brings the renamed files to the other PCs. What git does not have there,
//! above all photos, stays in the old folder. So every PC moves the rest after
//! these files ([`settle`]): right after it receives, and whenever something
//! turns up in an old folder later. Nothing is deleted and nothing is
//! replaced: a file whose place is taken goes to `.seogo/local/moved-aside/`.
//!
//! A record says of the registered files where each one went, and of others that
//! did not go by the rule ([`rule`]): the registry comes with git, so the file has to get the
//! very name that is in it. Two PCs may have changed the same name in two ways. All
//! folders that somebody ever had are therefore looked at together ([`Line`]), and the
//! log says which one it is now.
//!
//! What another PC wrote is text from others: every path is checked as those of
//! a write are.

use crate::config::{Config, SourceDef};
use crate::graph;
use crate::names::{Kind, Word, Words};
use crate::perms::Caller;
use crate::txn;
use crate::{git, pcs, util, write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

const DIR: &str = ".seogo/moves";
/// Largest file and most files that are read.
const MAX_FILE: u64 = 8 << 20;
const MAX_FILES: usize = 2000;
/// How long the old folders are looked at after this PC did a record.
const DAYS: i64 = 90;
const DONE: &str = "moves-done.json";
const ASIDE: &str = "moved-aside";
/// Here while the registry may still have old paths: a [`Behind`].
const FOLLOW: &str = "moves-registry";
/// What folders of each node were called in the changes that this PC made or followed:
/// `<type>:<id>` -> names. The ledger may have lost one, when two PCs gave different names and
/// a person took out a line. A record that was refused gets none in here.
const NAMES: &str = "moves-names.json";

/// A folder of somebody that got another name, or in which only files did (then `from`
/// is `to`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Folder {
    /// Whose it is: a place in `nodes`.
    pub who: usize,
    pub from: String,
    pub to: String,
    /// Paths in the folder: before, and after.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
}

impl Folder {
    /// The same the other way.
    pub fn turned(&self) -> Folder {
        let files = self.files.iter().map(|(a, b)| (b.clone(), a.clone())).collect();
        Folder { who: self.who, from: self.to.clone(), to: self.from.clone(), files }
    }
}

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
    pub folders: Vec<Folder>,
}

impl Record {
    pub fn new(root: &Path, nodes: Vec<String>, rooms: Vec<String>, words: Vec<Word>, folders: Vec<Folder>) -> Record {
        let after = all(root).iter().rfind(|r| r.nodes.iter().any(|n| nodes.contains(n))).map(|r| r.id.clone());
        Record { v: 1, id: util::ulid(), at: util::now_rfc3339(), after, nodes, rooms, words, folders }
    }

    fn text(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&Record { id: String::new(), ..self.clone() }).map(|t| t + "\n").map_err(|e| e.to_string())
    }

    /// Whether the other PCs can read it.
    pub fn fits(&self) -> Result<(), String> {
        match self.text()?.len() as u64 > MAX_FILE {
            true => Err("too many registered files are in these folders for one change; name some of the folders in `skip`".into()),
            false => Ok(()),
        }
    }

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

/// A record as it was read once, by the size and time of its file. None: it is no good one.
struct Seen {
    len: u64,
    at: SystemTime,
    record: Option<Arc<Record>>,
}

/// How old a file has to be for its time to tell the next change of it.
const SURE: Duration = Duration::from_secs(3);

/// The records of the workspace that was asked for last. Every load asks for them, and a large
/// one takes a while to read.
static READ: Mutex<Option<(PathBuf, HashMap<String, Seen>)>> = Mutex::new(None);

/// [`read`], or what it said before of the same file.
fn seen(file: &Path, id: &str, before: &mut HashMap<String, Seen>) -> Option<Seen> {
    let m = file.symlink_metadata().ok()?;
    let (len, at) = (m.len(), m.modified().ok()?);
    if let Some(s) = before.remove(id).filter(|s| m.is_file() && s.len == len && s.at == at)
        && SystemTime::now().duration_since(at).is_ok_and(|age| age > SURE)
    {
        return Some(s);
    }
    Some(Seen { len, at, record: read(file, id).map(Arc::new) })
}

fn read(file: &Path, id: &str) -> Option<Record> {
    file.symlink_metadata().ok().filter(|m| m.is_file() && m.len() <= MAX_FILE)?;
    let mut r: Record = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    r.id = id.into();
    let fits = |p: &str| !p.is_empty() && txn::plain_path(p).is_ok() && txn::protected(p, &[]).is_none();
    let inside = |m: &Folder| m.files.iter().all(|(a, b)| fits(&format!("{}/{a}", m.from)) && fits(&format!("{}/{b}", m.to)));
    let good = r.v == 1
        && r.folders.iter().all(|m| m.who < r.nodes.len() && fits(&m.from) && fits(&m.to) && inside(m))
        && r.words.iter().all(|w| w.who < r.nodes.len().max(1) && !w.old.is_empty() && !w.new.is_empty());
    good.then_some(r)
}

/// Every record, in the order in which they were made.
pub(crate) fn all(root: &Path) -> Vec<Arc<Record>> {
    let entries = folder(root).and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten();
    let ids = entries.filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".json").filter(|i| is_id(i))?.to_string(), e.path())));
    let mut left: Vec<Arc<Record>> = {
        let mut last = READ.lock().unwrap_or_else(PoisonError::into_inner);
        let mut before = last.take().filter(|(of, _)| of == root).map(|(_, seen)| seen).unwrap_or_default();
        let now: HashMap<String, Seen> = ids.take(MAX_FILES).filter_map(|(id, p)| seen(&p, &id, &mut before).map(|s| (id, s))).collect();
        let good = now.values().filter_map(|s| s.record.clone()).collect();
        *last = Some((root.to_path_buf(), now));
        good
    };
    left.sort_by(|a, b| (&a.at, &a.id).cmp(&(&b.at, &b.id)));
    let mut out = Vec::new();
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
    if r.folders.is_empty() && r.words.is_empty() {
        return Ok(());
    }
    let dir = folder(root).ok_or_else(|| format!("{DIR} is a link or not a folder"))?;
    let (rel, file) = (format!("{DIR}/{}.json", r.id), dir.join(format!("{}.json", r.id)));
    if !file.exists() {
        let text = r.text()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let _writer = txn::write_lock(root)?;
        let entry = json!({"time": util::now_rfc3339(), "actor": by.actor, "room": by.room, "tool": crate::rename::TOOL, "targets": r.nodes, "files": [txn::audit_file(&rel, None, Some(text.as_bytes()))]});
        txn::append_audit(root, &cfg.write.audit_log, &entry)?;
        util::replace_file(&file, text.as_bytes())?;
    }
    let own = r.folders.iter().filter_map(|f| Some((r.nodes.get(f.who)?.as_str(), f)));
    learn(root, own.flat_map(|(node, f)| [(node, last(&f.from)), (node, last(&f.to))]))?;
    mark(root, std::slice::from_ref(&r.id))
}

fn learned(root: &Path) -> BTreeMap<String, Vec<String>> {
    let t = std::fs::read(txn::local_dir(root).join(NAMES)).ok();
    t.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

fn learn<'a>(root: &Path, names: impl Iterator<Item = (&'a str, &'a str)>) -> Result<(), String> {
    let old = learned(root);
    let mut all = old.clone();
    for (node, name) in names {
        let (of, name) = (all.entry(node.into()).or_default(), util::norm(name));
        if !of.contains(&name) {
            of.push(name);
        }
    }
    if all == old {
        return Ok(());
    }
    let text = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    util::replace_file(&txn::local_folder(root, &[], true)?.join(NAMES), text.as_bytes())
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

/// Files that stay in a folder that is somebody else's now, by the record that left it: from
/// -> (to, [`stamp`]). As long as one of them is there the record is not done.
type Stays = BTreeMap<String, (String, String)>;

/// A record of which something [`Stays`]: `{"at": <when>, "stays": {...}}` in the place of the time.
fn stays_of(done: &Map<String, Value>, id: &str) -> Stays {
    done.get(id).and_then(|v| serde_json::from_value(v.get("stays")?.clone()).ok()).unwrap_or_default()
}

/// Size and time: another file of the same name is not the one that stayed.
fn stamp(root: &Path, rel: &str) -> Option<String> {
    let m = std::fs::symlink_metadata(txn::safe_path(root, rel).ok()?).ok()?;
    let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{} {}", m.len(), at.as_nanos()))
}

fn note_stays(root: &Path, all: &[Arc<Record>], stays: &HashMap<usize, Stays>) -> Result<(), String> {
    let old = done(root);
    let mut d = old.clone();
    for (i, r) in all.iter().enumerate() {
        let at = d.get(&r.id).map_or_else(|| json!(util::now_rfc3339()), |v| v.get("at").unwrap_or(v).clone());
        match stays.get(&i).filter(|s| !s.is_empty()) {
            Some(s) => drop(d.insert(r.id.clone(), json!({"at": at, "stays": s}))),
            None if d.get(&r.id).is_some_and(Value::is_object) => drop(d.insert(r.id.clone(), at)),
            None => {}
        }
    }
    if d == old {
        return Ok(());
    }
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
    /// `<type>:<id>`: name and folder.
    of: HashMap<String, (String, String)>,
    /// `<type>:<id>`: every name and folder that the log ever gave them.
    ever: HashMap<String, Vec<String>>,
    /// What [`learned`] has. A record of another PC may have brought these, so they are only
    /// whole names of folders: "secret" is not theirs because "0002-secret" was.
    learned: BTreeMap<String, Vec<String>>,
}

impl Now {
    /// Whether a folder has the name of this node: its id, or a name, folder or slug that
    /// the log or this PC knows of it. What the record itself says of names does not count.
    fn is_of(&self, node: &str, path: &str) -> bool {
        let (name, id) = (util::norm(last(path)), util::norm(node.split_once(':').map_or(node, |(_, id)| id)));
        let within = |whole: &str, part: &str| {
            whole.match_indices(part).any(|(at, _)| {
                let free = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
                free(whole[..at].chars().next_back()) && free(whole[at + part.len()..].chars().next())
            })
        };
        !name.is_empty() && !id.is_empty() && within(&name, &id)
            || self.learned.get(node).is_some_and(|known| known.contains(&name))
            || self.ever.get(node).into_iter().flatten().any(|known| name == *known || name.chars().count() > 1 && within(known, &name))
    }

    /// Whether no new name makes this change: a folder with a new name lies where it lay.
    fn refuses(&self, node: &str, from: &str, to: &str) -> bool {
        let above = |p: &str| p.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string());
        above(from) != above(to) || !self.is_of(node, from) || !self.is_of(node, to)
    }
}

/// What a record of another PC must not touch, whoever's folder it is in: files that seogo
/// writes in another way, the memories, and what the config protects.
fn guarded(cfg: &Config) -> Vec<String> {
    let mut out = write::protected_in(cfg);
    if let Some(m) = &cfg.memory {
        out.extend(["", "-wal", "-shm", "-journal"].map(|end| format!("{}{end}", m.path.trim_end_matches(['/', '\\']))));
    }
    out.extend(cfg.resources.iter().map(|r| r.registry.clone()));
    out.push(cfg.write.audit_log.clone());
    out
}

fn now(cfg: &Config, root: &Path) -> Now {
    let mut now = Now { names: HashSet::new(), others: Vec::new(), of: HashMap::new(), ever: HashMap::new(), learned: learned(root) };
    for t in &cfg.types {
        for s in &t.sources {
            let SourceDef::Events(ev) = s else { continue };
            let Ok((records, _)) = graph::replay(cfg, root, t, ev) else { continue };
            let folder = ev.write.as_ref().and_then(|w| w.folder_field.as_deref());
            let log = std::fs::read_to_string(root.join(&ev.path)).unwrap_or_default();
            for line in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                let Some(id) = line.get(&ev.key).map(util::value_str) else { continue };
                let said = graph::name_field(t).into_iter().chain(folder).chain(["slug"]).filter_map(|k| line.get(k)).map(|v| util::norm(&util::value_str(v)));
                now.ever.entry(format!("{}:{id}", t.name)).or_default().extend(said.filter(|v| !v.is_empty()));
            }
            for (id, f) in records {
                let of = |k: &str| f.get(k).map(util::value_str).filter(|v| !v.is_empty());
                let (name, folder) = (graph::name_field(t).and_then(of), folder.and_then(of));
                if let Some(folder) = &folder {
                    let short = folder.strip_prefix(&format!("{id}-")).map(String::from);
                    now.others.extend(short.clone());
                    now.names.extend(short);
                    now.names.insert(folder.clone());
                }
                now.others.extend(name.clone());
                now.names.extend(name.clone());
                now.of.insert(format!("{}:{id}", t.name), (name.unwrap_or_default(), folder.unwrap_or_default()));
                now.names.insert(id);
            }
        }
    }
    now
}

/// The name of a folder, without where it lies.
fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// All folders that somebody had for one thing, whoever renamed them where.
struct Line<'a> {
    node: &'a str,
    /// Each change of one of them: the place of the record, and the folder in it.
    steps: Vec<(usize, &'a Folder)>,
    /// Which one it is now.
    now: String,
}

impl Line<'_> {
    fn has(&self, place: &str) -> bool {
        self.steps.iter().any(|(_, s)| s.from == place || s.to == place)
    }

    /// Those that are not it any more.
    fn old(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in self.steps.iter().flat_map(|(_, s)| [&s.from, &s.to]).filter(|p| **p != self.now) {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
        out
    }

    /// Two PCs went two ways.
    fn forked(&self) -> bool {
        self.old().iter().any(|p| !self.steps.iter().any(|(_, s)| s.from == *p && s.to != *p))
    }

    /// The changes from `at` to where it is now: (place in `steps`, forwards). Where that
    /// does not go on, one of the other way is taken back.
    fn way(&self, at: &str) -> Vec<(usize, bool)> {
        let find = |back: bool| -> Option<Vec<(usize, bool)>> {
            let mut came: Vec<(&str, Option<usize>, (usize, bool))> = vec![(at, None, (0, true))];
            let mut n = 0;
            while n < came.len() {
                let place = came[n].0;
                if place == self.now {
                    let (mut out, mut i) = (Vec::new(), n);
                    while let Some(before) = came[i].1 {
                        out.push(came[i].2);
                        i = before;
                    }
                    out.reverse();
                    return Some(out);
                }
                // (the last change first)
                for (k, (_, s)) in self.steps.iter().enumerate().rev().filter(|(_, (_, s))| s.from != s.to) {
                    let to = match () {
                        _ if s.from == place => (s.to.as_str(), true),
                        _ if back && s.to == place => (s.from.as_str(), false),
                        _ => continue,
                    };
                    if !came.iter().any(|c| c.0 == to.0) {
                        came.push((to.0, Some(n), (k, to.1)));
                    }
                }
                n += 1;
            }
            None
        };
        find(false).or_else(|| find(true)).unwrap_or_default()
    }

    /// What happens on that way to the names in a folder.
    fn changes(&self, all: &[Arc<Record>], others: &[String], at: &str) -> Vec<Names> {
        let mut out = Vec::new();
        // names that changed while the folder kept its own
        let stay = |place: &str, after: Option<usize>, before: usize, out: &mut Vec<Names>| {
            let here = self.steps.iter().enumerate().filter(|(k, (_, s))| s.from == place && s.to == place && *k < before && after.is_none_or(|a| *k > a));
            out.extend(here.map(|(_, (i, s))| Names::of(&all[*i], s, others, true)));
        };
        let way = self.way(at);
        let mut place = at;
        for (k, forwards) in &way {
            let (i, s) = self.steps[*k];
            if *forwards {
                stay(place, None, *k, &mut out);
            }
            out.push(Names::of(&all[i], s, others, *forwards));
            place = if *forwards { &s.to } else { &s.from };
        }
        if let Some((k, _)) = way.last() {
            stay(place, Some(*k), self.steps.len(), &mut out);
        }
        out
    }
}

/// One change of the names in a folder.
struct Names {
    files: BTreeMap<String, String>,
    words: Words,
    who: usize,
}

impl Names {
    fn of(r: &Record, f: &Folder, others: &[String], forwards: bool) -> Names {
        let words: Vec<Word> = match forwards {
            true => r.words.clone(),
            false => r.words.iter().map(|w| Word { old: w.new.clone(), new: w.old.clone(), ..w.clone() }).collect(),
        };
        let files = if forwards { f.files.clone() } else { f.turned().files };
        Names { files, words: rule(&words, others), who: f.who }
    }

    fn go(&self, rel: &str) -> String {
        self.files.get(rel).cloned().unwrap_or_else(|| crate::rename::inside(&self.words, self.who, rel, |_| false))
    }
}

/// The words by which a file goes that no record names. Every PC has the same ones.
fn rule(words: &[Word], others: &[String]) -> Words {
    Words::new(words, others.iter().filter(|o| !words.iter().any(|w| w.old == **o)).cloned())
}

/// Where the other PCs put a file of `who` that no record names.
pub(crate) fn by_rule(root: &Path, cfg: &Config, words: &[Word]) -> impl Fn(usize, &str) -> String {
    let words = rule(words, &now(cfg, root).others);
    move |who, rel| crate::rename::inside(&words, who, rel, |_| false)
}

/// The folders of everybody, by what belongs together. `ledger` is asked only where two
/// PCs went two ways.
fn lines<'a>(all: &'a [Arc<Record>], ledger: &dyn Fn() -> HashMap<String, (String, String)>) -> Vec<Line<'a>> {
    // (a line that got another folder goes to the end)
    let mut out: Vec<Option<Line>> = Vec::new();
    let mut of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, r) in all.iter().enumerate() {
        for f in &r.folders {
            let Some(node) = r.nodes.get(f.who) else { continue };
            let mut line = Line { node, steps: Vec::new(), now: String::new() };
            let places = of.entry(node).or_default();
            let (same, rest) = places.iter().partition(|p| out[**p].as_ref().is_some_and(|l| l.has(&f.from) || l.has(&f.to)));
            *places = rest;
            let same: Vec<usize> = same;
            line.steps = same.into_iter().filter_map(|p| out[p].take()).flat_map(|l| l.steps).collect();
            line.steps.sort_by_key(|(i, _)| *i);
            line.steps.push((i, f));
            line.now = f.to.clone();
            places.push(out.len());
            out.push(Some(line));
        }
    }
    let mut out: Vec<Line> = out.into_iter().flatten().collect();
    if out.iter().any(Line::forked) {
        let ledger = ledger();
        for line in out.iter_mut().filter(|l| l.forked()) {
            let Some((name, folder)) = ledger.get(line.node) else { continue };
            let agrees = |r: &Record| {
                let who = r.nodes.iter().position(|n| n == line.node);
                r.folders.iter().any(|f| Some(f.who) == who && last(&f.to) == folder)
                    || r.words.iter().any(|w| Some(w.who) == who && w.kind == Kind::Full && w.new == *name)
            };
            if let Some((_, f)) = line.steps.iter().rfind(|(i, _)| agrees(&all[*i])) {
                line.now = f.to.clone();
            }
        }
    }
    out
}

/// Whose this folder is or was, by a record: `<type>:<id>` and the time of the last one.
/// Not those of `node` itself.
pub(crate) fn had_by_another(root: &Path, node: &str, folder: &str) -> Option<(String, String)> {
    let same = |p: &str| p.to_lowercase() == folder.to_lowercase();
    let of = |r: &Record| {
        let f = r.folders.iter().find(|f| f.from != f.to && (same(&f.from) || same(&f.to)) && r.nodes[f.who] != node)?;
        Some((r.nodes[f.who].clone(), r.at.clone()))
    };
    all(root).iter().rev().find_map(|r| of(r))
}

/// Whether every PC did a record of this time long ago, or there is no other PC.
pub(crate) fn settled_everywhere(root: &Path, at: &str) -> bool {
    let old = util::rfc3339_secs(at).is_some_and(|t| t < util::now_secs() - DAYS * 86_400);
    old || git::git(root, &["remote"]).is_ok_and(|r| r.trim().is_empty())
}

/// What [`settle`] did.
#[derive(Debug, Default)]
pub struct Settled {
    pub moved: usize,
    /// The folders they were in, and where they are now.
    pub places: Vec<(String, String)>,
    /// Files and folders that a record names and that it may not move.
    pub kept: Vec<String>,
    /// Files whose place was taken: they are in `.seogo/local/moved-aside/`.
    pub aside: Vec<String>,
    /// Files that another program has open: tried again later.
    pub left: Vec<String>,
    /// Files that git has under an old name: somebody added them there since.
    pub in_git: Vec<String>,
    /// Files in an old folder that is somebody else's now, and where they belong.
    pub stayed: Vec<(String, String)>,
    /// Whom the records are about that this PC did not know yet.
    pub(crate) new: Vec<String>,
}

/// The first few of them.
fn some(v: &[String]) -> String {
    v.iter().take(3).cloned().collect::<Vec<_>>().join(", ") + if v.len() > 3 { ", ..." } else { "" }
}

impl Settled {
    /// For a person, one text for each thing.
    fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.moved > 0 {
            let places: Vec<String> = self.places.iter().map(|(a, b)| format!("{a} -> {b}")).collect();
            out.push(format!("{} file(s) that git does not have went to the folder with the new name: {}", self.moved, some(&places)));
        }
        if !self.kept.is_empty() {
            out.push(format!(
                "a change of a name (.seogo/moves) speaks of {} folder(s) or file(s) that seogo left where they are: nothing here says that they are of whoever it is about, or they are protected. Ask the user to look at them. When two computers gave somebody different names they may be theirs, and a person moves them to the folder with the name of now; else somebody wrote a wrong record: {}",
                self.kept.len(),
                some(&self.kept)
            ));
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
        if let Some((_, to)) = self.stayed.first() {
            let from: Vec<String> = self.stayed.iter().map(|(f, _)| f.clone()).collect();
            out.push(format!(
                "{} file(s) are in a folder that had been somebody else's, so seogo cannot tell whose they are and left them there. Look at them, and move those of the one before to {to}: {}",
                from.len(),
                some(&from)
            ));
        }
        out
    }
}

/// The records that this PC did so long ago that nothing is looked for any more.
fn long_ago(root: &Path, all: &[Arc<Record>]) -> HashSet<usize> {
    let done = done(root);
    let since = util::now_secs() - DAYS * 86_400;
    let at = |v: &Value| v.get("at").unwrap_or(v).as_str().map(String::from);
    let old = |r: &Record| done.get(&r.id).and_then(at).as_deref().and_then(util::rfc3339_secs).is_some_and(|t| t < since);
    all.iter().enumerate().filter(|(_, r)| old(r)).map(|(i, _)| i).collect()
}

/// The old folders of a line that are there and may have something in them.
fn open(root: &Path, line: &Line, old: &HashSet<usize>) -> Vec<String> {
    let mut out = line.old();
    out.retain(|p| line.steps.iter().any(|(i, s)| !old.contains(i) && (s.from == *p || s.to == *p)) && txn::safe_path(root, p).is_ok_and(|d| d.is_dir()));
    out
}

/// Whether there may be something for [`settle`] to do. Looks at a few folders only.
pub fn waiting(root: &Path) -> bool {
    if !root.join(DIR).is_dir() {
        return false;
    }
    let all = all(root);
    let (done, old) = (done(root), long_ago(root, &all));
    let stays = |r: &Record| stays_of(&done, &r.id).iter().any(|(f, (_, s))| stamp(root, f).as_ref() == Some(s));
    all.iter().any(|r| !done.contains_key(&r.id) || stays(r)) || lines(&all, &HashMap::new).iter().any(|l| !open(root, l, &old).is_empty())
}

/// Folders that a record moved away from and that no node has by its log: a load
/// does not take what is left there for a second folder of the same node.
pub(crate) fn left_behind(root: &Path, cfg: &Config) -> HashSet<String> {
    if !root.join(DIR).is_dir() {
        return HashSet::new();
    }
    let all = all(root);
    let lines = lines(&all, &|| now(cfg, root).of);
    let mut out: HashSet<String> = lines.iter().flat_map(Line::old).collect();
    // (a folder that somebody got again)
    for l in &lines {
        out.remove(&l.now);
    }
    out
}

/// What [`follow`] has to do.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Behind {
    /// It was looked at, and a person has to do something first.
    left: bool,
    /// The files that [`settle`] moved, or was about to: the old path, and the [`stamp`] the file
    /// had there. It keeps that when it moves, so whoever is in the new place with the same one is
    /// this file, whatever is in it by now. That holds when it was stopped at any point.
    was: BTreeMap<String, String>,
}

impl Behind {
    /// (what cannot be read says only that there is something to do)
    fn read(root: &Path) -> Option<Behind> {
        let t = std::fs::read(txn::local_dir(root).join(FOLLOW)).ok()?;
        Some(serde_json::from_slice(&t).unwrap_or_default())
    }

    fn write(&self, root: &Path) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        util::replace_file(&txn::local_folder(root, &[], true)?.join(FOLLOW), text.as_bytes())
    }

    /// Before these files go: one that waits for a person keeps what was noted first, as another
    /// file may have come to its old path.
    fn note<'a>(root: &Path, files: impl Iterator<Item = &'a String>) -> Result<(), String> {
        let mut b = Behind::read(root).unwrap_or_default();
        b.left = false;
        for f in files {
            if let Some(now) = stamp(root, f) {
                b.was.entry(f.clone()).or_insert(now);
            }
        }
        b.write(root)
    }
}

/// Move what lies in a folder with an old name to where the folder is now. The caller
/// has the writer lock. Doing it again does no harm.
pub(crate) fn settle(root: &Path, cfg: &Config) -> Result<Settled, String> {
    let all = all(root);
    let mut out = Settled::default();
    if all.is_empty() {
        return Ok(out);
    }
    let known = done(root);
    let is_new = |i: &usize| !known.contains_key(&all[*i].id);
    for n in all.iter().filter(|r| !known.contains_key(&r.id)).flat_map(|r| &r.nodes) {
        if !out.new.contains(n) {
            out.new.push(n.clone());
        }
    }
    if cfg.resources.is_some() && all.iter().any(|r| !known.contains_key(&r.id)) {
        // (only for a change that is new here: an old folder that stays would else ask about the
        // lines that wait for a person at every command)
        Behind::note(root, std::iter::empty())?;
    }
    let now = now(cfg, root);
    let lines = lines(&all, &|| now.of.clone());
    let old = long_ago(root, &all);
    let mine = lines.iter().flat_map(|l| l.steps.iter().filter(|(i, s)| is_new(i) && !now.refuses(l.node, &s.from, &s.to)).map(|(_, s)| (l.node, *s)));
    learn(root, mine.flat_map(|(node, s)| [(node, last(&s.from)), (node, last(&s.to))]))?;
    let guarded = guarded(cfg);
    let mut stuck: HashSet<usize> = HashSet::new();
    let mut stays: HashMap<usize, Stays> = HashMap::new();
    for (i, r) in all.iter().enumerate() {
        let mut s = stays_of(&known, &r.id);
        s.retain(|f, (_, was)| stamp(root, f).as_ref() == Some(was));
        stays.insert(i, s);
    }
    let mut registered: Option<Vec<(String, String)>> = None;
    for line in &lines {
        // (from, to, what happens to the names, the records it is about)
        let mut work: Vec<(String, Vec<Names>, Vec<usize>)> = Vec::new();
        for from in open(root, line, &old) {
            let about = line.steps.iter().filter(|(_, s)| s.from == from).map(|(i, _)| *i).collect();
            work.push((from.clone(), line.changes(&all, &now.others, &from), about));
        }
        // the folder kept its name and only the files in it got others: once, as a file that
        // comes later may have such a name on purpose
        let here = |s: &Folder| s.from == s.to && s.to == line.now;
        let names: Vec<&(usize, &Folder)> = line.steps.iter().filter(|(i, s)| here(s) && is_new(i)).collect();
        if !names.is_empty() && txn::safe_path(root, &line.now).is_ok_and(|d| d.is_dir()) {
            let changes = names.iter().map(|(i, s)| Names::of(&all[*i], s, &now.others, true)).collect();
            work.push((line.now.clone(), changes, names.iter().map(|(i, _)| *i).collect()));
        }
        for (from, changes, about) in work {
            let to = &line.now;
            let news = about.iter().any(is_new);
            if now.refuses(line.node, &from, to) || [&from, to].into_iter().any(|p| txn::protected(p, &guarded).is_some()) {
                // (said as long as something is in it)
                if !out.kept.contains(&from) && std::fs::read_dir(root.join(&from)).is_ok_and(|mut d| d.next().is_some()) {
                    out.kept.push(from.clone());
                }
                continue;
            }
            let theirs = from != *to && (now.names.contains(last(&from)) || lines.iter().any(|l| l.now == from));
            if theirs && !news {
                continue;
            }
            let (files, dirs) = match crate::rename::walk(root, &from) {
                Ok(all) => all,
                Err(e) => {
                    out.left.push(e);
                    stuck.extend(about);
                    continue;
                }
            };
            let tracked = tracked(root, &from)?;
            let (git, files): (Vec<String>, Vec<String>) = files.into_iter().partition(|f| tracked.contains(f));
            if theirs {
                // Never out of a folder that is somebody's now. What the register says is theirs
                // is so, unless this PC hears only now that the folder is: then it is older
                let registered = registered.get_or_insert_with(|| graph::registered(cfg, root));
                let just_now = lines.iter().filter(|l| l.node != line.node).flat_map(|l| &l.steps).any(|(i, s)| s.to == from && s.from != from && is_new(i));
                let own = |f: &String| !just_now && registered.iter().any(|(p, owner)| p == f && owner != line.node);
                if let Some(last) = about.last() {
                    let more = files.into_iter().filter(|f| !own(f)).filter_map(|f| Some((f.clone(), (to.clone(), stamp(root, &f)?))));
                    stays.entry(*last).or_default().extend(more);
                }
                continue;
            }
            if from != *to {
                out.in_git.extend(git);
            }
            let id = about.last().map_or("", |i| all[*i].id.as_str());
            let before = out.moved;
            let mut go: Vec<(&String, String)> = Vec::new();
            for f in &files {
                let rel = &f[from.len() + 1..];
                let new = format!("{to}/{}", changes.iter().fold(rel.to_string(), |rel, c| c.go(&rel)));
                if *f == new {
                    continue;
                }
                if [f, &new].into_iter().any(|p| txn::protected(p, &guarded).is_some()) {
                    out.kept.push(f.clone());
                    continue;
                }
                go.push((f, new));
            }
            if cfg.resources.is_some() && !go.is_empty() {
                // before the first file moves: whoever is stopped here has done half of it
                Behind::note(root, go.iter().map(|(f, _)| *f))?;
            }
            for (f, new) in go {
                match put(root, id, f, &new) {
                    Ok(true) => out.moved += 1,
                    Ok(false) => out.aside.push(f.clone()),
                    Err(_) => {
                        out.left.push(f.clone());
                        stuck.extend(about.iter().copied());
                    }
                }
            }
            if out.moved > before {
                out.places.push((from.clone(), to.clone()));
            }
            if from != *to {
                txn::remove_empty(root, &dirs);
            }
            txn::fault::run("moves_folder");
        }
    }
    let ids: Vec<String> = all.iter().enumerate().filter(|(i, _)| !stuck.contains(i)).map(|(_, r)| r.id.clone()).collect();
    mark(root, &ids)?;
    note_stays(root, &all, &stays)?;
    out.stayed = stays.into_values().flatten().map(|(f, (to, _))| (f, to)).collect();
    out.stayed.sort();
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

/// After [`settle`]: a registry that git does not have is this PC's own, so nobody else put the
/// new paths into it. A file that is gone from its old place and is in the new one gets a line. The
/// caller has the writer lock. Doing it again does no harm. Returns what a person should know:
/// the lines that did not follow, as nothing says that the file in the new place is theirs.
fn follow(ws: &crate::store::Workspace) -> Result<Option<String>, String> {
    let root = &*ws.root;
    let noted = txn::local_dir(root).join(FOLLOW);
    let Some(Behind { mut was, .. }) = Behind::read(root) else { return Ok(None) };
    let end = || std::fs::remove_file(&noted).map(|()| None).map_err(|e| format!("{}: {e}", util::display_path(&noted)));
    let cfg = ws.config()?;
    let Some(rc) = &cfg.resources else { return end() };
    if !root.join(&rc.registry).is_file() || !tracked(root, &rc.registry)?.is_empty() {
        return end();
    }
    let protected = write::protected_paths(ws, &cfg);
    txn::recover_locked(root, &cfg.write.audit_log, &protected)?;
    ws.recheck();
    let s = ws.snapshot()?;
    let (all, now) = (all(root), now(&cfg, root));
    let lines = lines(&all, &|| now.of.clone());
    let nodes: Vec<_> = s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") != "purged").collect();
    let known: HashSet<String> = nodes.iter().flat_map(|n| crate::parts::paths_of(n)).collect();
    let there = |p: &str| txn::safe_path(root, p).is_ok_and(|p| p.is_file());
    let news = |path: &str| -> Vec<String> {
        let mut out = Vec::new();
        for l in &lines {
            for place in l.old().into_iter().chain([l.now.clone()]) {
                let Some(rel) = path.strip_prefix(&place).and_then(|p| p.strip_prefix('/')) else { continue };
                if now.refuses(l.node, &place, &l.now) {
                    continue;
                }
                let mut go = |changes: &[Names]| out.push(format!("{}/{}", l.now, changes.iter().fold(rel.to_string(), |rel, c| c.go(&rel))));
                if place != l.now {
                    go(&l.changes(&all, &now.others, &place));
                    continue;
                }
                // the folder kept its name; the line may have the name from before any of the changes
                let here = l.steps.iter().filter(|(_, s)| s.from == s.to && s.to == l.now);
                let changes: Vec<Names> = here.map(|(i, s)| Names::of(&all[*i], s, &now.others, true)).collect();
                (0..changes.len()).for_each(|first| go(&changes[first..]));
            }
        }
        out.retain(|new| new != path && there(new));
        out
    };
    // What is known of the file decides, and not that something lies in the new place: that may be
    // somebody else's, for whom the file was put aside. First whether it is the one that was moved,
    // then the hash of the line. A folder [`ASIDE`] may be from another time, so it is only asked
    // where the line has no hash
    let aside: Vec<PathBuf> = std::fs::read_dir(txn::local_dir(root).join(ASIDE)).into_iter().flatten().flatten().map(|d| d.path()).collect();
    let hash = |p: &Path| txn::sha256_file(p, u64::MAX).ok().map(|(h, _)| h);
    // Another file can have the same size and time by chance: when the one that was moved still
    // lies where it was put aside, what is in both decides
    let moved = |path: &str, new: &str| {
        was.get(path).is_some_and(|w| {
            stamp(root, new).as_ref() == Some(w)
                && aside.iter().find(|d| stamp(d, path).as_ref() == Some(w)).is_none_or(|d| {
                    let of = hash(&d.join(path));
                    of.is_some() && of == hash(&root.join(new))
                })
        })
    };
    let is_it = |hashes: &[String], path: &str, new: &str| match hashes {
        _ if moved(path, new) => true,
        [] => !aside.iter().any(|d| d.join(path).exists()),
        some => txn::safe_path(root, new).and_then(|p| txn::sha256_file(&p, u64::MAX)).is_ok_and(|(h, _)| some.contains(&h)),
    };
    let (mut events, mut left, mut waits) = (Vec::new(), Vec::new(), HashSet::new());
    for n in nodes {
        let mut to: HashMap<String, String> = HashMap::new();
        for (k, e) in crate::parts::entries_of(n).into_iter().enumerate().filter(|(_, e)| !there(&e.path)) {
            // (a photo that was changed and looked at since)
            let looked = crate::pictures::checked(n).filter(|_| k == 0).and_then(|c| c.get("sha256")).map(util::value_str);
            let hashes: Vec<String> = [e.sha256].into_iter().chain(looked).filter(|h| !h.is_empty()).collect();
            let news = news(&e.path);
            match news.iter().find(|new| !known.contains(*new) && is_it(&hashes, &e.path, new)) {
                Some(new) => drop(to.insert(e.path, new.clone())),
                None if !news.is_empty() && n.get_str("status") != "archived" => {
                    left.push(format!("{} ({})", n.id, e.path));
                    waits.insert(e.path);
                }
                None => {}
            }
        }
        let mut line = Map::new();
        if let Some(to) = to.get(&n.get_str("path")) {
            line.insert("path".into(), json!(to));
        }
        if let Some(parts) = crate::parts::moved(n, |path| to.get(path).cloned()) {
            line.insert(crate::parts::PARTS.into(), parts);
        }
        if !line.is_empty() {
            let (date, at) = crate::resources::after(&s, [&n.id]);
            let mut e = json!({"date": date, "recorded": at, "op": "update", "id": n.id}).as_object().cloned().unwrap_or_default();
            e.extend(line);
            events.push(write::event_line(&e));
        }
    }
    if !events.is_empty() {
        let mut plan = txn::Plan::default();
        write::add_timed_events(ws, &mut plan, &rc.registry, &events, "")?;
        let ctx = txn::Context {
            root,
            audit_log: &cfg.write.audit_log,
            actor: "seogo",
            room: "",
            tool: "node_rename",
            targets: vec![rc.registry.clone()],
            protected: &protected,
        };
        plan.apply_locked(&ctx, || Ok(()))?;
        ws.invalidate();
    }
    if left.is_empty() {
        return end();
    }
    was.retain(|path, _| waits.contains(path));
    Behind { left: true, was }.write(root)?;
    Ok(Some(format!(
        "the registry still has the old path of {} file(s), as the file in the new place is another one, was changed since, or has a line of its own: {}. Look at them with the user. Where it is another file, put the right one in the new place (it may be in .seogo/local/{ASIDE}), and the next sync writes its path. Where it is the right one, changed since: resource_register with its new path, then resource_delete with the old id",
        left.len(),
        some(&left)
    )))
}

/// What a person should know after [`settle`], with the registry done ([`follow`]). The caller has
/// the writer lock. An error of the one does not take the words of the other away.
pub(crate) fn followed(ws: &crate::store::Workspace, s: &Settled) -> Vec<String> {
    said(ws, s).into_iter().chain(follow(ws).unwrap_or_else(Some)).collect()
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
    // (another program may take the place at the last moment)
    let go = |b: &Path| -> Result<bool, String> {
        if let Some(d) = b.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
        }
        txn::put_new(&a, b).map_err(|e| format!("{from}: {e}"))
    };
    txn::fault::run("moves_file");
    if go(&b)? || is_same(&a, &b) && std::fs::rename(&a, &b).is_ok() {
        return Ok(true);
    }
    let dir = txn::local_folder(root, &[ASIDE, id], true)?;
    let mut n = 1;
    let mut place = dir.join(from);
    while !go(&place)? {
        n += 1;
        place = dir.join(format!("{from}.{n}"));
    }
    Ok(false)
}

/// Whether only the case of the letters differs, where that is the same file.
fn is_same(a: &Path, b: &Path) -> bool {
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    a != b && low(a) == low(b) && matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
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
            "these computers have a seogo older than 0.5.0: {}. It does not move the files that git does not have, and could receive nothing any more. Upgrade it there first and let it sync, or call again with old_pcs = true",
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
        out.push("Before this, let every computer sync, this one too: what was changed there in the old folders can clash. A computer with seogo 0.4.0 or older is in no list and does not move the files that git does not have: ask the user whether all of them are upgraded");
        if git::git(root, &["check-ignore", "-q", ".seogo/moves/00000000000000000000000000.json"]).is_ok() {
            out.push("git ignores .seogo/moves, so other computers do not learn which folders to move; take that rule out of .gitignore");
        }
    }
    (!out.is_empty()).then(|| out.join(". "))
}

/// What the mirror has under an old name goes the same way, file by file, wherever
/// the place is free.
pub(crate) fn settle_mirror(root: &Path, cfg: &Config, mirror: &Path) -> usize {
    let all = all(root);
    if all.is_empty() {
        return 0;
    }
    let now = now(cfg, root);
    let lines = lines(&all, &|| now.of.clone());
    let behind = left_behind(root, cfg);
    let guarded = guarded(cfg);
    let mut moved = 0;
    let mut go = |from: &str, to: &str| {
        if [from, to].into_iter().any(|p| txn::protected(p, &guarded).is_some()) {
            return;
        }
        let (Ok(a), Ok(b)) = (txn::safe_path(mirror, from), txn::safe_path(mirror, to)) else { return };
        if b.parent().is_none_or(|d| std::fs::create_dir_all(d).is_ok()) && txn::put_new(&a, &b).is_ok_and(|done| done) {
            moved += 1;
        }
    };
    for line in &lines {
        for from in line.old().iter().filter(|f| behind.contains(*f) && !now.refuses(line.node, f, &line.now) && mirror.join(f).is_dir()) {
            let Ok((files, dirs)) = crate::rename::walk(mirror, from) else { continue };
            let changes = line.changes(&all, &now.others, from);
            for f in &files {
                let rel = changes.iter().fold(f[from.len() + 1..].to_string(), |rel, c| c.go(&rel));
                go(f, &format!("{}/{rel}", line.now));
            }
            txn::remove_empty(mirror, &dirs);
        }
        // the folder kept its name: only what a record names, when it went that way here
        for (_, s) in line.steps.iter().filter(|(_, s)| s.from == s.to && s.to == line.now && !now.refuses(line.node, &s.from, &s.to)) {
            for (a, b) in s.files.iter().filter(|(a, b)| a != b) {
                let (from, to) = (format!("{}/{a}", s.from), format!("{}/{b}", s.to));
                if !root.join(&from).exists() && root.join(&to).exists() && mirror.join(&from).is_file() {
                    go(&from, &to);
                }
            }
        }
    }
    moved
}

/// What a person should know after [`settle`]: also of the memories that did not come
/// with git.
fn said(ws: &crate::store::Workspace, s: &Settled) -> Vec<String> {
    let memories = crate::rename::memories_left(ws, &s.new).unwrap_or(0);
    let who: Vec<&str> = s.new.iter().filter_map(|n| Some(n.split_once(':')?.1)).collect();
    let more = (memories > 0).then(|| {
        format!(
            "{memories} memories that only this computer has may still have an old name: node_rename with scope = \"memory\" and the ids {} shows them (`seogo rename <id> --memory`)",
            who.join(", ")
        )
    });
    let chats = if s.new.is_empty() { None } else { crate::connect::tell_note(ws, None) };
    s.notes().into_iter().chain(more).chain(chats).collect()
}

/// All that a change of a name left to do here, whoever made it. Cheap when there is
/// nothing.
pub fn tidy(ws: &crate::store::Workspace, wait: std::time::Duration) -> Option<String> {
    let all = tidied(ws, wait);
    (!all.is_empty()).then(|| all.join("; "))
}

/// [`tidy`], one text for each thing.
pub(crate) fn tidied(ws: &crate::store::Workspace, wait: std::time::Duration) -> Vec<String> {
    let after = || -> Result<Vec<String>, String> {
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
        // (what waits for a person is looked at again by a sync, not by every command)
        let noted = Behind::read(&ws.root).is_some_and(|b| !b.left || !wait.is_zero());
        if !noted || crate::swap::pending(&ws.root) {
            return Ok(said(ws, &s));
        }
        Ok(match crate::writer::hold(&ws.root, wait) {
            Ok(_writer) => followed(ws, &s),
            Err(e) => said(ws, &s).into_iter().chain([e.to_string()]).collect(),
        })
    };
    after().unwrap_or_else(|e| vec![e])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_read_once_until_its_file_changes() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let write = |root: &Path, node: &str, age: u64| {
            let r = Record { v: 1, id: id.into(), at: "2026-01-01T00:00:00Z".into(), nodes: vec![node.into()], ..Record::default() };
            std::fs::create_dir_all(root.join(DIR)).unwrap();
            let file = root.join(DIR).join(format!("{id}.json"));
            std::fs::write(&file, r.text().unwrap()).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        };
        let nodes = |root: &Path| all(root).iter().flat_map(|r| r.nodes.clone()).collect::<Vec<_>>();
        write(a.path(), "cast:0001", 100);
        write(b.path(), "cast:0002", 100);
        // (other tests of this process may ask for another workspace in between)
        assert!((0..50).any(|_| Arc::ptr_eq(&all(a.path())[0], &all(a.path())[0])));
        assert_eq!(nodes(b.path()), ["cast:0002"]);
        write(a.path(), "cast:0003", 50);
        assert_eq!(nodes(a.path()), ["cast:0003"]);
        // a file of just now may change again without another time
        write(a.path(), "cast:0004", 0);
        assert!(!Arc::ptr_eq(&all(a.path())[0], &all(a.path())[0]));
        std::fs::remove_dir_all(a.path().join(DIR)).unwrap();
        assert!(all(a.path()).is_empty());
    }
}
