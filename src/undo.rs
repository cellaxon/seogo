//! Undoing a write: `workspace_undo`.
//!
//! Every write that goes through a tool leaves a record of what it changed:
//! the texts before it, and the fields and the memory entries before and after
//! it. An undo is one more write, planned from that record. It is checked,
//! approved, logged and saved like any other, and has a record of its own, so
//! it can be undone in turn. Nothing is undone in part, and nothing is undone
//! that was changed again after the write.
//!
//! The number of a write is its `request_id`. The records are on this PC,
//! outside the workspace (`<state dir>/undo/<workspace>/`), so that no text is
//! in git or in a mirror because of them. They are no part of the write: it
//! counts whether its record could be made or not. They have a limit in days
//! and in size, and removing one touches no other file of seogo.

use crate::accept_log::FileOp;
use crate::config::{Config, SourceDef};
use crate::memory::{ACTIVE, Change, MemoryItem};
use crate::perms::{self, Caller};
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Plan};
use crate::util::{self, value_str};
use crate::wiki::WriteOpts;
use crate::{accept, requests, saver};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The tool.
pub const TOOL: &str = "workspace_undo";

/// Whether this call only lists the writes: it changes nothing.
pub fn only_shows(tool: &str, id: Option<&Value>) -> bool {
    tool == TOOL && id.is_none_or(Value::is_null)
}

/// How long a write can be undone.
const KEEP_DAYS: u64 = 7;
/// Most bytes of all records of a workspace; the oldest go first.
const MOST: u64 = 64 << 20;
/// Longest text that is kept, and most bytes of all texts of one write.
const MOST_TEXT: usize = 1 << 20;
const MOST_TEXTS: usize = 4 << 20;
/// How many writes a list shows, and how many records it looks through.
const SHOWN: usize = 20;
const LOOKED: usize = 2000;

/// What a write did. The first line of its file; the second one has the texts
/// (path -> text before), so that a list does not read them.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
    v: u32,
    pub id: String,
    pub at: String,
    pub tool: String,
    pub room: String,
    pub actor: String,
    /// What a caller must be allowed to write ([`perms::Request`]).
    pub group: String,
    pub types: Vec<String>,
    pub gate: String,
    /// The latest day an event of it counts for.
    pub date: String,
    pub targets: Vec<String>,
    /// One line for a list.
    pub what: String,
    pub files: Vec<FileRec>,
    pub nodes: Vec<NodeRec>,
    pub memory: Vec<MemRec>,
    /// The write this one undid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undoes: Option<String>,
    /// Why it cannot be undone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cannot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FileRec {
    pub path: String,
    /// There was a file before.
    pub had: bool,
    /// Hash of the text after it ([`hash`]). None: no file.
    pub after: Option<String>,
}

/// A node or a resource whose log got a line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NodeRec {
    pub ty: String,
    pub id: String,
    /// None: the write made it.
    pub before: Option<State>,
    pub after: State,
    /// The time in the line.
    pub recorded: Option<String>,
}

/// The status, and the fields the write named.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    pub status: String,
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MemRec {
    pub before: Option<MemoryItem>,
    pub after: MemoryItem,
}

/// The texts before a write.
pub(crate) type Texts = BTreeMap<String, String>;

thread_local! {
    /// The write that is being undone on this thread.
    static UNDOING: RefCell<Option<String>> = const { RefCell::new(None) };
}

// ------------------------------------------------------------------ the files

/// The folder of this workspace's records. They hold texts, so only this user
/// may read it.
fn folder(root: &Path) -> PathBuf {
    crate::server::state_dir().join("undo").join(crate::server::instance_key(root))
}

fn file_of(root: &Path, id: &str) -> PathBuf {
    folder(root).join(format!("{}.json", &txn::sha256(id.as_bytes())[..32]))
}

fn put(root: &Path, r: &Record, texts: &Texts) -> Result<(), String> {
    let d = folder(root);
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
    let line = |v: serde_json::Result<String>| v.map_err(|e| e.to_string());
    let data = format!("{}\n{}\n", line(serde_json::to_string(r))?, line(serde_json::to_string(texts))?);
    prune(&d, data.len() as u64);
    perms::write_private(&file_of(root, &r.id), data.as_bytes())
}

fn head(line: &str) -> Option<Record> {
    let mut r: Record = serde_json::from_str(line).ok()?;
    if r.v != 1 {
        r.cannot = Some("another version of seogo made its record".into());
    }
    Some(r)
}

fn read_head(p: &Path) -> Option<Record> {
    let mut line = String::new();
    std::io::BufReader::new(std::fs::File::open(p).ok()?).read_line(&mut line).ok()?;
    head(&line)
}

fn no_record(id: &str) -> String {
    format!(
        "cannot undo {id}: not found among the writes of this PC. Either it changed nothing, or it is older than {KEEP_DAYS} days, or it was made on another PC, or its record was removed to save space; nothing was changed. {TOOL} without `id` lists the writes of this room"
    )
}

fn load(root: &Path, id: &str) -> Result<(Record, Texts), String> {
    let text = std::fs::read_to_string(file_of(root, id)).map_err(|_| no_record(id))?;
    let mut lines = text.lines();
    let r = lines.next().and_then(head).filter(|r| r.id == id);
    let texts = lines.next().and_then(|l| serde_json::from_str(l).ok());
    match (r, texts) {
        (Some(r), Some(t)) => Ok((r, t)),
        _ => Err(format!("cannot undo {id}: its record is damaged; nothing was changed")),
    }
}

/// The files of the records, the newest first: (path, age, bytes).
fn all(dir: &Path) -> Vec<(PathBuf, Duration, u64)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            // the mark of prune is no record; what a killed process left is old one day
            (e.file_name() != "pruned").then(|| (e.path(), m.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default(), m.len()))
        })
        .collect();
    out.sort_by_key(|(_, age, _)| *age);
    out
}

/// Remove old records and those over the limit in size: once an hour, and after
/// every few megabytes.
fn prune(dir: &Path, more: u64) {
    static SINCE: AtomicU64 = AtomicU64::new(0);
    let mark = dir.join("pruned");
    let fresh = std::fs::metadata(&mark).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a < Duration::from_secs(3600));
    if SINCE.fetch_add(more, Ordering::Relaxed) + more < MOST / 8 && fresh {
        return;
    }
    SINCE.store(0, Ordering::Relaxed);
    let _ = std::fs::write(&mark, b"");
    prune_to(dir, MOST - MOST / 8);
}

fn prune_to(dir: &Path, most: u64) {
    let mut bytes = 0;
    for (p, age, len) in all(dir) {
        bytes += len;
        if bytes > most || age > Duration::from_secs(KEEP_DAYS * 86_400) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The write on this thread failed: it changed nothing.
pub(crate) fn failed(ws: &Workspace, error: &str) {
    // a write that may count after all keeps its record
    if !error.starts_with("outcome unknown")
        && let Some((id, _)) = requests::current()
    {
        let _ = std::fs::remove_file(file_of(&ws.root, &id));
    }
}

/// These files were deleted for good: so are their texts in the records.
pub(crate) fn purged(root: &Path, paths: &[String]) {
    for (p, ..) in all(&folder(root)) {
        let Some(mut r) = read_head(&p).filter(|r| r.cannot.is_none() && r.files.iter().any(|f| paths.contains(&f.path))) else { continue };
        r.cannot = Some("a file it changed was purged".into());
        // without the text there is nothing to read, whatever comes of this
        if put(root, &r, &Texts::new()).is_err() {
            let _ = std::fs::remove_file(&p);
        }
    }
}

// ------------------------------------------------------------------ recording

/// Hash of a text, whatever its line ends are: git may change them.
fn hash(t: &[u8]) -> String {
    match std::str::from_utf8(t) {
        Ok(s) => txn::sha256(util::normalize_newlines(s).as_bytes()),
        Err(_) => txn::sha256(t),
    }
}

/// Tool group of a gate.
fn group_of(gate: &str) -> &'static str {
    match gate.split('_').next() {
        Some("node") => "persona",
        Some("resource") => "resource",
        _ => "wiki",
    }
}

fn start(tool: &str, caller: Option<&Caller>, group: &str) -> Option<Record> {
    let (id, _) = requests::current()?;
    Some(Record {
        v: 1,
        id,
        at: util::now_rfc3339(),
        tool: tool.into(),
        room: caller.map(|c| c.room.clone()).unwrap_or_default(),
        actor: caller.map(|c| c.actor.clone()).unwrap_or_default(),
        group: group.into(),
        undoes: UNDOING.with(|u| u.borrow().clone()),
        ..Default::default()
    })
}

/// Write the record. The answer says it when the write cannot be undone.
fn end(ws: &Workspace, mut r: Record, texts: &Texts) -> Option<String> {
    let texts = if r.cannot.is_some() { &Texts::new() } else { texts };
    if r.cannot.is_some() {
        // the values may be what must not be kept
        (r.nodes, r.memory) = (Vec::new(), Vec::new());
    }
    let kept = if txn::fault::hit("undo_record") { Err("injected failure".into()) } else { put(&ws.root, &r, texts) };
    let why = match (r.cannot, kept) {
        (Some(why), _) => why,
        (None, Ok(())) => return None,
        (None, Err(e)) => {
            // one of an earlier try says something else
            let _ = std::fs::remove_file(file_of(&ws.root, &r.id));
            format!("what was there before could not be kept ({e})")
        }
    };
    Some(format!("this write cannot be undone with {TOOL}: {why}"))
}

/// The nodes and resources whose logs get a line, and which keys it names.
fn lines<'a>(cfg: &'a Config, plan: &Plan) -> Vec<(&'a str, String, Option<String>, Vec<String>)> {
    let mut out: Vec<(&str, String, Option<String>, Vec<String>)> = Vec::new();
    // one write may add two lines for the same node: the later one counts
    let mut add = |ty: &'a str, id: String, recorded: Option<String>, keys: Vec<String>| match out.iter_mut().find(|n| n.0 == ty && n.1 == id) {
        Some(n) => {
            n.2 = recorded.or(n.2.take());
            let new: Vec<String> = keys.into_iter().filter(|k| !n.3.contains(k)).collect();
            n.3.extend(new);
        }
        None => out.push((ty, id, recorded, keys)),
    };
    for f in plan.later.iter().flat_map(|l| &l.files) {
        let FileOp::Line { path, line, .. } = f else { continue };
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else { continue };
        let keys = |not: &dyn Fn(&str) -> bool| o.keys().filter(|k| !not(k)).cloned().collect::<Vec<_>>();
        if let Some(rc) = cfg.resources.as_ref().filter(|r| r.registry == *path) {
            let own = |k: &str| ["date", "recorded", "op", "id", "status"].contains(&k);
            add(rc.node_type.as_str(), value_str(&o["id"]), o.get("recorded").map(value_str), keys(&own));
        }
        for t in &cfg.types {
            for s in &t.sources {
                let SourceDef::Events(ev) = s else { continue };
                if ev.path != *path {
                    continue;
                }
                let own = |k: &str| {
                    k == ev.op
                        || k == ev.key
                        || ev.exclude_fields.iter().any(|x| x == k)
                        || [&ev.order, &ev.event_id, &ev.recorded].into_iter().flatten().any(|x| x == k)
                };
                let recorded = ev.recorded.as_ref().and_then(|f| o.get(f)).map(value_str);
                add(t.name.as_str(), o.get(&ev.key).map(value_str).unwrap_or_default(), recorded, keys(&own));
            }
        }
    }
    out
}

/// The field with the status of a type.
fn status_field<'a>(cfg: &'a Config, ty: &str) -> &'a str {
    let of = |t: &'a crate::config::TypeDef| {
        t.sources.iter().find_map(|s| match s {
            SourceDef::Events(e) => Some(e.status_field.as_str()),
            _ => None,
        })
    };
    cfg.types.iter().find(|t| t.name == ty).and_then(of).unwrap_or("status")
}

pub(crate) fn state(s: &Snapshot, ty: &str, id: &str, keys: &[String]) -> Option<State> {
    let n = &s.graph.nodes[s.graph.node(ty, id)?];
    let fields = keys.iter().map(|k| (k.clone(), n.fields.get(k).cloned().unwrap_or(Value::Null))).collect();
    Some(State { status: n.get_str(status_field(&s.cfg, ty)), fields })
}

/// What an event of `ty` clears takes the fields `<key>_...` with it.
fn cleared_with(s: &Snapshot, ty: &str, id: &str, keys: &mut Vec<String>) {
    if let Some(i) = s.graph.node(ty, id) {
        let more = |f: &String| !keys.contains(f) && keys.iter().any(|k| f.strip_prefix(k.as_str()).is_some_and(|r| r.starts_with('_')));
        let derived = |f: &String| s.cfg.types.iter().any(|t| t.name == ty && t.derive.iter().any(|d| d.field == *f));
        let more: Vec<String> = s.graph.nodes[i].fields.keys().filter(|f| more(f) && !derived(f)).cloned().collect();
        keys.extend(more);
    }
}

/// Record what a plan is about to do. Some: why it cannot be undone.
pub(crate) fn keep(
    ws: &Workspace,
    cfg: &Config,
    plan: &Plan,
    o: &crate::write::Opts,
    gate: &str,
    targets: &[String],
    after: Option<&Snapshot>,
) -> Option<String> {
    let mut r = start(o.tool, Some(o.caller), group_of(gate))?;
    let changed = plan.changed();
    if changed.is_empty() {
        return None;
    }
    (r.gate, r.targets) = (gate.into(), targets.to_vec());
    r.date = o.date.unwrap_or_default().max(&util::today(cfg.settings.utc_offset_hours)).to_string();
    let mut texts = Texts::new();
    let told = tell(&mut r, &mut texts, cfg, plan, after);
    r.what = what(&r);
    if r.group == "persona" {
        r.types = r.nodes.iter().map(|n| n.ty.clone()).chain(targets.iter().filter_map(|t| Some(t.split_once(':')?.0.to_string()))).collect();
        r.types.sort();
        r.types.dedup();
    }
    r.cannot = if gate.ends_with(":purge") { Some("it deleted a file for good".into()) } else { told.err() };
    end(ws, r, &texts)
}

fn tell(r: &mut Record, texts: &mut Texts, cfg: &Config, plan: &Plan, after: Option<&Snapshot>) -> Result<(), String> {
    let base = accept::base();
    for (ty, id, recorded, mut keys) in lines(cfg, plan) {
        let (Some(b), Some(a)) = (&base, after) else { return Err("the state before it is not known".into()) };
        cleared_with(b, ty, &id, &mut keys);
        let Some(after) = state(a, ty, &id, &keys) else { return Err(format!("{ty} {id} is not there after it")) };
        r.nodes.push(NodeRec { ty: ty.into(), before: state(b, ty, &id, &keys), id, after, recorded });
    }
    for f in plan.changed().into_iter().filter(|f| !plan.derived.contains(&f.rel)) {
        r.files.push(FileRec { path: f.rel.clone(), had: f.before.is_some(), after: f.after.as_deref().map(hash) });
    }
    if r.files.is_empty() && r.nodes.is_empty() {
        return Err("it only wrote the wiki's index or log again".into());
    }
    // what a new node or resource has in its folder stays there
    if r.group != "wiki" && r.makes_node() {
        return Ok(());
    }
    for f in plan.changed().into_iter().filter(|f| !plan.derived.contains(&f.rel)) {
        for (t, before) in [(&f.before, true), (&f.after, false)] {
            let Some(t) = t else { continue };
            let t = std::str::from_utf8(t).map_err(|_| format!("{} is no text file", f.rel))?;
            if t.len() > MOST_TEXT {
                return Err(format!("{} is too big", f.rel));
            }
            // the text after it is what undoing the undo would need
            no_secret(&f.rel, t, cfg)?;
            if before {
                texts.insert(f.rel.clone(), t.into());
            }
        }
    }
    if texts.values().map(String::len).sum::<usize>() > MOST_TEXTS {
        return Err("it changed too much text".into());
    }
    for (k, v) in r.nodes.iter().flat_map(|n| n.before.iter().chain([&n.after])).flat_map(|s| &s.fields) {
        no_secret(k, &value_str(v), cfg)?;
    }
    Ok(())
}

fn no_secret(what: &str, text: &str, cfg: &Config) -> Result<(), String> {
    crate::tools::refuse_secrets(text, &cfg.settings).map_err(|_| format!("{what} has something that looks like a secret, which is not kept"))
}

/// Record a memory write.
pub(crate) fn keep_memory(ws: &Workspace, tool: &str, caller: Option<&Caller>, owner: &str, changes: &[Change]) -> Option<String> {
    let mut r = start(tool, caller, "memory")?;
    r.targets = vec![owner.into()];
    r.memory = changes
        .iter()
        .map(|c| match c {
            Change::Insert(i) => MemRec { before: None, after: i.clone() },
            Change::Replace { item, old } => MemRec { before: Some((**old).clone()), after: item.clone() },
        })
        .collect();
    r.what = what(&r);
    if let Ok(cfg) = ws.config() {
        r.cannot = r.memory.iter().filter_map(|m| m.before.as_ref()).find_map(|m| no_secret("the entry before it", &m.text, &cfg).err());
        if r.cannot.is_some() {
            r.what = format!("{owner}: a memory entry");
        }
    }
    end(ws, r, &Texts::new())
}

/// What a write did, in one line and without the texts.
fn what(r: &Record) -> String {
    let mut out = Vec::new();
    for n in &r.nodes {
        let name = format!("{} {}", n.ty, n.id);
        let Some(b) = &n.before else {
            out.push(format!("new {name}"));
            continue;
        };
        let mut said: Vec<String> = Vec::new();
        if b.status != n.after.status {
            said.push(format!("{} -> {}", b.status, n.after.status));
        }
        said.extend(b.fields.iter().filter(|(k, v)| n.after.fields.get(*k) != Some(*v)).map(|(k, _)| k.clone()));
        out.push(format!("{name}: {}", if said.is_empty() { "a new line in its log".into() } else { said.join(", ") }));
    }
    match r.moved() {
        Some((from, to)) => {
            out.push(format!("moved {from} to {to}"));
            let links = r.files.len() - 2;
            if links > 0 {
                out.push(format!("links in {links} other file(s)"));
            }
        }
        None => {
            let verb = |f: &FileRec| {
                if !f.had {
                    "new"
                } else if f.after.is_none() {
                    "removed"
                } else {
                    "changed"
                }
            };
            out.extend(r.files.iter().take(3).map(|f| format!("{} {}", verb(f), f.path)));
            if r.files.len() > 3 {
                out.push(format!("{} more file(s)", r.files.len() - 3));
            }
        }
    }
    for m in &r.memory {
        let text: String = m.after.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let short: String = text.chars().take(50).collect();
        let short = if short.len() < text.len() { format!("{short}\u{2026}") } else { short };
        let verb = match &m.before {
            None => "added",
            Some(_) if m.after.status != ACTIVE => "archived",
            Some(_) => "changed",
        };
        out.push(format!("{}: {verb} {short:?}", m.after.owner));
    }
    out.join("; ")
}

impl Record {
    /// It made the node or the resource.
    pub fn makes_node(&self) -> bool {
        self.nodes.iter().any(|n| n.before.is_none())
    }

    /// It moved one file: (from, to).
    pub fn moved(&self) -> Option<(&str, &str)> {
        let mut gone = self.files.iter().filter(|f| f.after.is_none());
        let mut new = self.files.iter().filter(|f| !f.had);
        match (gone.next(), gone.next(), new.next(), new.next()) {
            (Some(a), None, Some(b), None) => Some((&a.path, &b.path)),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ undoing

/// The write is not in the files: someone else changed the same lines first.
fn kept_aside(root: &Path, id: &str) -> bool {
    saver::conflicts(root).iter().any(|d| {
        let info = std::fs::read_to_string(d.join("info.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
        info["writes"].as_array().is_some_and(|w| w.iter().any(|w| w["request"] == id))
    })
}

/// The same for whoever reads it: `updated`, the reason and the source are not
/// the entry.
fn same_entry(a: &MemoryItem, b: &MemoryItem) -> bool {
    a.status == b.status && a.text == b.text && a.tags == b.tags && a.date == b.date && a.expires == b.expires
}

/// Why a write cannot be undone now. None: it can.
fn blocked(ws: &Workspace, r: &Record) -> Result<Option<String>, String> {
    if let Some(why) = &r.cannot {
        return Ok(Some(why.clone()));
    }
    if kept_aside(&ws.root, &r.id) {
        return Ok(Some(format!(
            "it is not in the files: it was kept aside because someone else changed the same lines. {} shows and settles it",
            crate::resolve::TOOL
        )));
    }
    let instead = if r.makes_node() {
        if r.group == "resource" { "; resource_delete archives it" } else { "; node_end archives it" }
    } else if r.group == "wiki" && r.moved().is_none() && r.files.iter().any(|f| !f.had) {
        "; wiki_page_archive archives it"
    } else {
        ""
    };
    for f in &r.files {
        if accept::read(ws, &f.path)?.as_deref().map(hash) != f.after {
            return Ok(Some(format!("{} was changed again after it{instead}", f.path)));
        }
    }
    let s = ws.snapshot()?;
    for n in &r.nodes {
        let keys: Vec<String> = n.after.fields.keys().cloned().collect();
        let Some(now) = state(&s, &n.ty, &n.id, &keys) else { return Ok(Some(format!("{} {} is not there any more", n.ty, n.id))) };
        let field = keys.iter().find(|k| now.fields[*k] != n.after.fields[*k]);
        if let Some(k) = field.map(String::as_str).or((now.status != n.after.status).then_some("status")) {
            return Ok(Some(format!("{k} of {} {} was changed again after it{instead}", n.ty, n.id)));
        }
    }
    if !r.memory.is_empty() {
        let svc = ws.memory()?.ok_or("no [memory] store configured")?;
        for m in &r.memory {
            if !svc.backend.get(&m.after.id)?.is_some_and(|now| same_entry(&now, &m.after)) {
                return Ok(Some(format!("memory {} was changed again after it", m.after.id)));
            }
        }
    }
    Ok(None)
}

/// What a caller has to be allowed to write to undo this: (group, type).
pub fn needs(ws: &Workspace, id: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let r = read_head(&file_of(&ws.root, id)).filter(|r| r.id == id).ok_or_else(|| no_record(id))?;
    Ok(r.needs())
}

impl Record {
    fn needs(&self) -> Vec<(String, Option<String>)> {
        match self.types.is_empty() {
            true => vec![(self.group.clone(), None)],
            false => self.types.iter().map(|t| (self.group.clone(), Some(t.clone()))).collect(),
        }
    }
}

/// The last writes of a room, and whether each can be undone.
pub fn recent(ws: &Workspace, room: &str, may: impl Fn(&str, Option<&str>) -> bool) -> Result<Value, String> {
    let mut known: HashMap<(String, Option<String>), bool> = HashMap::new();
    let mut undone: HashMap<String, String> = HashMap::new();
    let mut found = Vec::new();
    for (p, age, _) in all(&folder(&ws.root)).into_iter().take(LOOKED) {
        let Some(r) = read_head(&p).filter(|_| age <= Duration::from_secs(KEEP_DAYS * 86_400)) else { continue };
        if let Some(u) = &r.undoes {
            // whoever did it
            undone.entry(u.clone()).or_insert_with(|| r.id.clone());
        }
        if r.room == room && r.needs().into_iter().all(|(g, t)| *known.entry((g.clone(), t.clone())).or_insert_with(|| may(&g, t.as_deref()))) {
            found.push(r);
        }
    }
    let more = found.len() > SHOWN;
    // two of one moment: the files are not in their order
    found.sort_by(|a, b| b.at.cmp(&a.at));
    found.truncate(SHOWN);
    accept::op_on_all(ws, || {
        let mut writes = Vec::new();
        for r in &found {
            let mut v = json!({"id": r.id, "at": r.at, "actor": r.actor, "tool": r.tool, "what": r.what});
            let why = blocked(ws, r)?;
            v["can_undo"] = json!(why.is_none());
            if let Some(why) = why {
                v["why_not"] = match undone.get(&r.id) {
                    Some(by) => json!(format!("it is undone already; to do it again, undo {by}")),
                    None => json!(why),
                };
            }
            writes.push(v);
        }
        let mut v = json!({"count": writes.len(), "writes": writes, "next": format!("nothing was changed. {TOOL} with `id` undoes one of them; each number is the request_id of that write")});
        if more {
            v["more"] = json!(format!("only the last {SHOWN}; an older one can be undone by its number"));
        }
        Ok(v)
    })
}

/// Undo a write with a new one.
pub fn undo(ws: &Workspace, id: &str, o: &WriteOpts) -> Result<Value, String> {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            UNDOING.with(|u| *u.borrow_mut() = None);
        }
    }
    let (r, texts) = load(&ws.root, id)?;
    UNDOING.with(|u| *u.borrow_mut() = Some(id.into()));
    let _end = End;
    let not = |why: String| format!("cannot undo {id}: {why}; nothing was changed");
    if r.group == "memory" {
        let check = || blocked(ws, &r)?.map_or(Ok(()), |why| Err(not(why)));
        return crate::tools::memory_undo(ws, &r, &check, o);
    }
    accept::op_on_all(ws, || {
        let s = ws.snapshot()?;
        let cfg = &s.cfg;
        if !cfg.write.enabled {
            return Err("writes are disabled ([write] enabled = false)".into());
        }
        if r.group != "wiki" {
            crate::write::current_records(ws, cfg)?;
        }
        accept::current(ws, r.files.iter().map(|f| f.path.as_str()))?;
        if let Some(why) = blocked(ws, &r)? {
            return Err(accept::unless_newer(ws, not(why)));
        }
        // the config may know more secrets by now
        for (p, t) in &texts {
            no_secret(p, t, cfg).map_err(not)?;
        }
        let (mut plan, back) = match r.group.as_str() {
            "wiki" => crate::wiki::undo_plan(ws, &s, &r, &texts, o.caller)?,
            _ => crate::write::undo_plan(ws, &s, &r, &texts)
                .map_err(|e| if e.starts_with("cannot undo") { not(e["cannot undo: ".len()..].into()) } else { e })?,
        };
        plan.says.insert("undone".into(), json!({"id": id, "tool": r.tool, "what": r.what}));
        // the approval the write needed, or else that of what is done now
        let gate = if perms::needs_confirm(cfg, &r.gate) { r.gate.as_str() } else { back };
        let targets: Vec<String> = r.targets.iter().rev().cloned().collect();
        let wo = crate::write::Opts { caller: o.caller, tool: TOOL, dry_run: o.dry_run, confirm: o.confirm, date: None };
        crate::write::finish(ws, cfg, plan, &wo, gate, targets, None)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_too_many_records_go_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, len: usize, days: u64| {
            let p = d.path().join(name);
            std::fs::write(&p, vec![b'x'; len]).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(days * 86_400 + 60);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        };
        file("new.json", 100, 0);
        file("two.json", 100, 2);
        file("six.json", 100, 6);
        file("old.json", 1, 8);
        file("pruned", 1000, 30);
        prune_to(d.path(), 250);
        let mut left: Vec<String> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["new.json", "pruned", "two.json"]);
    }

    #[test]
    fn line_ends_are_not_a_change() {
        assert_eq!(hash(b"a\r\nb\r\n"), hash(b"a\nb\n"));
        assert_ne!(hash(b"a\nb\n"), hash(b"a\nb"));
        assert_ne!(hash(b"\xff\r\n"), hash(b"\xff\n"));
    }
}
