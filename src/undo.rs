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
use crate::{accept, fail, requests, saver};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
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
/// After so many new bytes the folder is looked through, and so much room is made.
const BATCH: u64 = MOST / 8;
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
    /// Of a change of a name: the files that went elsewhere, and the memories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moving: Option<crate::rename::Moved>,
    /// seogo made the number up: the caller did not know it before the answer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    own: bool,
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
    let line = |v: serde_json::Result<String>| v.map_err(|e| e.to_string());
    let data = format!("{}\n{}\n", line(serde_json::to_string(r))?, line(serde_json::to_string(texts))?);
    let write = || {
        b.create(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
        txn::fault::run("undo_folder");
        perms::write_private(&file_of(root, &r.id), data.as_bytes())
    };
    // the sweep of another process may just have removed the empty folder
    write().or_else(|_| write())?;
    written(&d, data.len() as u64);
    sweep();
    Ok(())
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

/// Whether a write of a tool that `counts` left a record here; one that cannot be read may be of such a tool.
pub(crate) fn wrote(root: &Path, counts: &dyn Fn(&str) -> bool) -> Result<bool, String> {
    let dir = folder(root);
    match std::fs::read_dir(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r.map_err(|e| format!("{}: {e}", util::display_path(&dir)))?,
    };
    // (one that is gone by now was too old)
    Ok(files(&dir, Kind::Record).any(|(p, _)| read_head(&p).map_or_else(|| p.exists(), |r| counts(&r.tool))))
}

fn no_record(id: &str) -> String {
    format!(
        "cannot undo {id}: not found among the writes of this computer. Either it changed nothing, or it is older than {KEEP_DAYS} days, or it was made on another computer or by hand, or its record was removed to save space or lost in a power failure, or it changed the keeper (call {} with the one before); nothing was changed. {TOOL} without `id` lists the writes of this room",
        crate::keeper::TOOL
    )
}

fn damaged(id: &str) -> String {
    format!("cannot undo {id}: its record is damaged; nothing was changed")
}

/// The record of a write, unless it is too old: nobody may have removed it yet.
fn record_of(root: &Path, id: &str) -> Result<PathBuf, String> {
    let p = file_of(root, id);
    std::fs::metadata(&p).ok().filter(|m| !old(m)).map(|_| p).ok_or_else(|| no_record(id))
}

/// This number was made up by seogo for a write that has a record: whoever sends
/// it has the answer of that write.
pub(crate) fn is_own_number(root: &Path, id: &str) -> bool {
    record_of(root, id).ok().and_then(|p| read_head(&p)).is_some_and(|r| r.id == id && r.own)
}

fn load(root: &Path, id: &str) -> Result<(Record, Texts), String> {
    let text = std::fs::read_to_string(record_of(root, id)?).map_err(|_| damaged(id))?;
    let mut lines = text.lines();
    let r = lines.next().and_then(head).filter(|r| r.id == id);
    let texts = lines.next().and_then(|l| serde_json::from_str(l).ok());
    match (r, texts) {
        (Some(r), Some(t)) => Ok((r, t)),
        _ => Err(damaged(id)),
    }
}

/// What a file in the folder is, by its name. Nothing else is ever read or removed.
#[derive(PartialEq)]
enum Kind {
    Record,
    /// What a process that was killed while it wrote a record left.
    Rest,
}

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn kind(name: &str) -> Option<Kind> {
    if name.strip_suffix(".json").is_some_and(|n| is_hex(n, 32)) {
        return Some(Kind::Record);
    }
    // perms::write_private
    let (n, random) = name.strip_prefix('.')?.strip_suffix(".seogo-tmp")?.split_once(".json.")?;
    (is_hex(n, 32) && is_hex(random, 16)).then_some(Kind::Rest)
}

fn age(m: &std::fs::Metadata) -> Duration {
    m.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default()
}

fn old(m: &std::fs::Metadata) -> bool {
    age(m) > Duration::from_secs(KEEP_DAYS * 86_400)
}

/// The plain files of one kind: (path, its data).
fn files(dir: &Path, of: Kind) -> impl Iterator<Item = (PathBuf, std::fs::Metadata)> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter(move |e| e.file_name().to_str().and_then(kind).as_ref() == Some(&of))
        // of the entry itself: a link is no file
        .filter_map(|e| Some((e.path(), e.metadata().ok().filter(|m| m.is_file())?)))
}

/// The records, the newest first: (path, too old, bytes).
fn all(dir: &Path) -> Vec<(PathBuf, bool, u64)> {
    let mut out: Vec<_> = files(dir, Kind::Record).collect();
    out.sort_by_key(|(_, m)| std::cmp::Reverse(m.modified().ok()));
    out.into_iter().map(|(p, m)| (p, old(&m), m.len())).collect()
}

/// How much was written since the folder was looked through: the length of this
/// file in KiB. Commands are processes of their own, so none of them can count.
const SINCE: &str = "since";

/// A record was written. Keeps the folder within its limits.
fn written(dir: &Path, bytes: u64) {
    use std::io::Write as _;
    let since = dir.join(SINCE);
    let add = || -> std::io::Result<u64> {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&since)?;
        f.write_all(&vec![b'.'; (bytes / 1024 + 1) as usize])?;
        Ok(f.metadata()?.len())
    };
    // where it cannot be counted, look every time
    if add().is_ok_and(|kib| kib * 1024 < BATCH) {
        return;
    }
    let _ = std::fs::write(&since, b"");
    clean(dir, MOST - 2 * BATCH);
}

/// Remove the records that are too old, the oldest over `most` bytes, and what
/// killed processes left.
fn clean(dir: &Path, most: u64) {
    let mut sum = 0;
    for (p, old, len) in all(dir) {
        sum += len;
        if old || sum > most {
            let _ = std::fs::remove_file(p);
        }
    }
    for (p, m) in files(dir, Kind::Rest) {
        if age(&m) > Duration::from_secs(86_400) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Its time is that of the last [`sweep`] on this PC.
const SWEPT: &str = "swept";

/// Once a day: [`clean`] for every workspace, also one that is not there any
/// more. Every new record asks for it, and a server does without any write.
fn sweep() {
    sweep_in(&crate::server::state_dir().join("undo"));
}

/// A server starts: old records go also when nobody writes.
pub(crate) fn sweep_from_now_on() {
    static ONE: std::sync::Once = std::sync::Once::new();
    ONE.call_once(|| {
        let forever = || loop {
            sweep();
            std::thread::sleep(Duration::from_secs(3600));
        };
        let _ = std::thread::Builder::new().name("undo-sweep".into()).spawn(forever);
    });
}

fn sweep_in(undo: &Path) {
    let folder = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let mark = undo.join(SWEPT);
    let last = std::fs::metadata(&mark).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if !folder(undo) || last.is_some_and(|t| t < Duration::from_secs(86_400)) {
        return;
    }
    let _ = std::fs::write(&mark, b"");
    for e in std::fs::read_dir(undo).into_iter().flatten().flatten() {
        let d = e.path();
        if !e.file_name().to_str().is_some_and(|n| is_hex(n, 16)) || !folder(&d) {
            continue;
        }
        clean(&d, MOST - 2 * BATCH);
        // nothing is left but the count
        if std::fs::read_dir(&d).is_ok_and(|mut r| r.all(|e| e.is_ok_and(|e| e.file_name() == SINCE))) {
            let _ = std::fs::remove_file(d.join(SINCE));
            let _ = std::fs::remove_dir(&d);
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

/// These memory entries were deleted for good: so are the records that have them.
/// Gives the files that could not be removed.
pub(crate) fn forget(root: &Path, ids: &[String]) -> Vec<String> {
    let dir = folder(root);
    let mut left = Vec::new();
    for (p, _) in files(&dir, Kind::Record).chain(files(&dir, Kind::Rest)) {
        let has = std::fs::read(&p).is_ok_and(|b| crate::private::has_one(&b, ids));
        if has && std::fs::remove_file(&p).is_err() {
            left.push(util::display_path(&p));
        }
    }
    left
}

// ------------------------------------------------------------------ recording

/// Hash of a text, whatever its line ends are: git may change them.
fn hash(t: &[u8]) -> String {
    match std::str::from_utf8(t) {
        Ok(s) => txn::sha256(util::normalize_newlines(s).as_bytes()),
        Err(_) => txn::sha256(t),
    }
}

fn start(tool: &str, caller: Option<&Caller>, group: &str) -> Option<Record> {
    let (id, hash) = requests::current()?;
    Some(Record {
        own: hash.is_empty(),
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
        (r.nodes, r.memory, r.moving) = (Vec::new(), Vec::new(), None);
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
#[allow(clippy::type_complexity)]
fn lines<'a>(cfg: &'a Config, plan: &Plan) -> Result<Vec<(&'a str, String, Option<String>, Vec<String>)>, String> {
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
        let registry = cfg.resources.as_ref().filter(|r| r.registry == *path);
        let logs = || {
            let events =
                |t: &'a crate::config::TypeDef| t.sources.iter().filter_map(move |s| if let SourceDef::Events(e) = s { Some((t, &**e)) } else { None });
            cfg.types.iter().flat_map(events).filter(|(_, e)| e.path == *path)
        };
        // the log of the wiki
        if registry.is_none() && logs().next().is_none() {
            continue;
        }
        for l in line.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(Value::Object(o)) = serde_json::from_str::<Value>(l) else { return Err(format!("a line it added to {path} cannot be read")) };
            let keys = |not: &dyn Fn(&str) -> bool| o.keys().filter(|k| !not(k)).cloned().collect::<Vec<_>>();
            let id = |k: &str| o.get(k).map(value_str).filter(|s| !s.is_empty()).ok_or_else(|| format!("a line it added to {path} names nobody"));
            if let Some(rc) = registry {
                let own = |k: &str| ["date", "recorded", "op", "id", "status"].contains(&k);
                add(rc.node_type.as_str(), id("id")?, o.get("recorded").map(value_str), keys(&own));
            }
            for (t, ev) in logs() {
                let own = |k: &str| {
                    k == ev.op
                        || k == ev.key
                        || k == crate::graph::FORMER
                        || ev.exclude_fields.iter().any(|x| x == k)
                        || [&ev.order, &ev.event_id, &ev.recorded].into_iter().flatten().any(|x| x == k)
                };
                let recorded = ev.recorded.as_ref().and_then(|f| o.get(f)).map(value_str);
                add(t.name.as_str(), id(&ev.key)?, recorded, keys(&own));
            }
        }
    }
    Ok(out)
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
    let mut r = start(o.tool, Some(o.caller), perms::write_group(gate))?;
    if plan.is_empty() {
        return None;
    }
    r.moving = crate::rename::Moved::of(plan);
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
    for (ty, id, recorded, mut keys) in lines(cfg, plan)? {
        let (Some(b), Some(a)) = (&base, after) else { return Err("the state before it is not known".into()) };
        cleared_with(b, ty, &id, &mut keys);
        let Some(after) = state(a, ty, &id, &keys) else { return Err(format!("{ty} {id} is not there after it")) };
        r.nodes.push(NodeRec { ty: ty.into(), before: state(b, ty, &id, &keys), id, after, recorded });
    }
    for f in plan.changed().into_iter().filter(|f| !plan.derived.contains(&f.rel)) {
        r.files.push(FileRec { path: f.rel.clone(), had: f.before.is_some(), after: f.after.as_deref().map(hash) });
    }
    if r.files.is_empty() && r.nodes.is_empty() && r.moving.is_none() {
        return Err("it only wrote the wiki's index or log again".into());
    }
    // what a new node or resource has in its folder stays there
    let stays = |f: &&txn::FileChange| r.makes_node() && f.before.is_none();
    for f in plan.changed().into_iter().filter(|f| !plan.derived.contains(&f.rel) && !stays(f)) {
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
    let swaps = r.moving.iter().flat_map(|m| &m.rest.swaps).flat_map(|s| [&s.before.text, &s.after.text]);
    let memories = r.moving.iter().flat_map(|m| &m.rest.edits).flat_map(|e| [&e.before, &e.text]).chain(swaps);
    if texts.values().chain(memories.clone()).map(String::len).sum::<usize>() > MOST_TEXTS {
        return Err(TOO_MUCH.into());
    }
    for t in memories {
        no_secret("a memory", t, cfg)?;
    }
    for (k, v) in r.nodes.iter().flat_map(|n| n.before.iter().chain([&n.after])).flat_map(|s| &s.fields) {
        no_secret(k, &value_str(v), cfg)?;
    }
    Ok(())
}

const TOO_MUCH: &str = "it changed too much text";

/// Whether a plan has more text than a record keeps.
pub(crate) fn too_much(plan: &Plan) -> Option<String> {
    let texts = || plan.changed().into_iter().filter(|f| !plan.derived.contains(&f.rel));
    let big = |t: &Option<Vec<u8>>| t.as_ref().is_some_and(|t| t.len() > MOST_TEXT);
    match texts().find(|f| big(&f.before) || big(&f.after)) {
        Some(f) => Some(format!("{} is too big", f.rel)),
        None => (texts().filter_map(|f| f.before.as_ref()).map(Vec::len).sum::<usize>() > MOST_TEXTS).then(|| TOO_MUCH.into()),
    }
}

fn no_secret(what: &str, text: &str, cfg: &Config) -> Result<(), String> {
    crate::secrets::refuse_secrets(text, &cfg.settings).map_err(|_| format!("{what} has something that looks like a secret, which is not kept"))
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

/// What a list of the records says of one: of a private entry only that there is one.
pub(crate) fn said(r: &Record, private: &[String]) -> String {
    match r.memory.first() {
        Some(m) if crate::private::is_owner(private, &m.after.owner) => format!("{}: {} {}", m.after.owner, r.memory.len(), crate::private::LABEL),
        _ => r.what.clone(),
    }
}

/// What a write did, in one line and without the texts.
fn what(r: &Record) -> String {
    let mut out = Vec::new();
    let more = |all: usize, what: &str| (all > 3).then(|| format!("{} more {what}", all - 3));
    for n in r.nodes.iter().take(3) {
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
    out.extend(more(r.nodes.len(), "node(s)"));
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
            out.extend(more(r.files.len(), "file(s)"));
        }
    }
    if let Some(m) = &r.moving {
        out.extend((!m.files.is_empty()).then(|| format!("{} more file(s) to another place", m.files.len())));
        out.extend((!m.rest.edits.is_empty()).then(|| format!("{} memory entries", m.rest.edits.len())));
        if m.rest.after.brings() {
            out.extend((!m.rest.facts.is_empty()).then(|| format!("{} new memory entries", m.rest.facts.len())));
            out.extend((!m.rest.forget.is_empty()).then(|| format!("{} memory entries archived", m.rest.forget.len())));
            out.extend((!m.rest.swaps.is_empty()).then(|| format!("{} memory entries as a backup had them", m.rest.swaps.len())));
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
    /// It made a node or a resource, maybe besides others it changed.
    pub fn makes_node(&self) -> bool {
        self.nodes.iter().any(|n| n.before.is_none())
    }

    /// It moved one file: (from, to).
    pub fn moved(&self) -> Option<(&str, &str)> {
        if self.moving.is_some() {
            return None;
        }
        let mut gone = self.files.iter().filter(|f| f.after.is_none());
        let mut new = self.files.iter().filter(|f| !f.had);
        match (gone.next(), gone.next(), new.next(), new.next()) {
            (Some(a), None, Some(b), None) => Some((&a.path, &b.path)),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ undoing

/// Something is not as the write left it. Its record is older than the write
/// itself: a kill in between leaves a record of nothing.
pub(crate) const AGAIN: &str = "was changed again after it, or it was never finished";

/// What to do about it, for the list and the error.
pub(crate) const LATER: &str = "a write that was changed again can go back only after the later changes are undone, the newest first. Those may be somebody else's work: ask the user before you undo them or write over them";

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
    let instead = if r.moving.as_ref().is_some_and(|m| m.rest.after == crate::rename::After::Rename) {
        "; node_rename with the old name changes it back and keeps what was written since"
    } else if r.makes_node() {
        if r.group == "resource" { "; resource_delete archives it" } else { "; node_end archives it" }
    } else if r.moved().is_some() {
        "; wiki_page_move can move the page back"
    } else if r.group == "wiki" && r.files.iter().any(|f| !f.had) {
        "; wiki_page_archive archives it"
    } else {
        ""
    };
    let lists = lists_since(ws, r)?;
    for f in r.files.iter().filter(|f| !lists.contains(&f.path)) {
        if accept::read(ws, &f.path)?.as_deref().map(hash) != f.after {
            return Ok(Some(format!("{} {AGAIN}{instead}", f.path)));
        }
    }
    let s = ws.snapshot()?;
    for n in &r.nodes {
        let keys: Vec<String> = n.after.fields.keys().cloned().collect();
        let Some(now) = state(&s, &n.ty, &n.id, &keys) else { return Ok(Some(format!("{} {} is not there any more", n.ty, n.id))) };
        let field = keys.iter().find(|k| now.fields[*k] != n.after.fields[*k]);
        if let Some(k) = field.map(String::as_str).or((now.status != n.after.status).then_some("status")) {
            return Ok(Some(format!("{k} of {} {} {AGAIN}{instead}", n.ty, n.id)));
        }
    }
    if let Some(why) = r.moving.as_ref().map_or(Ok(None), |m| m.blocked(ws, &r.files))? {
        return Ok(Some(format!("{why}{instead}")));
    }
    if !r.memory.is_empty() {
        let svc = ws.memory()?.ok_or("no [memory] store configured")?;
        for m in &r.memory {
            if !svc.backend.get(&m.after.id)?.is_some_and(|now| same_entry(&now, &m.after)) {
                return Ok(Some(format!("memory {} {AGAIN}", m.after.id)));
            }
        }
    }
    Ok(None)
}

/// Lists of people that a change of a name wrote and that a script made again since:
/// they do not keep the rest from going back.
fn lists_since(ws: &Workspace, r: &Record) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for l in r.moving.iter().flat_map(|m| &m.rest.lists) {
        let after = r.files.iter().find(|f| f.path == *l).map(|f| &f.after);
        if after.is_some_and(|a| a.is_some()) && accept::read(ws, l)?.as_deref().map(hash) != *after.unwrap() {
            out.push(l.clone());
        }
    }
    Ok(out)
}

/// What a caller has to be allowed to write to undo this: (group, type).
pub fn needs(ws: &Workspace, id: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let r = read_head(&record_of(&ws.root, id)?).filter(|r| r.id == id).ok_or_else(|| damaged(id))?;
    Ok(r.needs())
}

impl Record {
    fn needs(&self) -> Vec<(String, Option<String>)> {
        if let Some(m) = &self.moving {
            return m.rest.needs.clone();
        }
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
    for (p, _, _) in all(&folder(&ws.root)).into_iter().take_while(|(_, old, _)| !old).take(LOOKED) {
        let Some(r) = read_head(&p) else { continue };
        if let Some(u) = &r.undoes {
            // whoever did it
            undone.entry(u.clone()).or_insert_with(|| r.id.clone());
        }
        // (a command has no room, and an import may have ended before it said its number)
        let here = r.room == room || [crate::pack::import::TOOL, crate::backup::people::TOOL].contains(&r.tool.as_str());
        if here && r.needs().into_iter().all(|(g, t)| *known.entry((g.clone(), t.clone())).or_insert_with(|| may(&g, t.as_deref()))) {
            found.push(r);
            // the undo of a write is newer than it
            if found.len() > SHOWN {
                break;
            }
        }
    }
    let more = found.len() > SHOWN;
    // two of one moment: the files are not in their order
    found.sort_by(|a, b| b.at.cmp(&a.at));
    found.truncate(SHOWN);
    accept::op_on_all(ws, || {
        let (mut writes, mut again) = (Vec::new(), false);
        let private = crate::private::owners(&*ws.config()?);
        for r in &found {
            let mut v = json!({"id": r.id, "at": r.at, "actor": r.actor, "tool": r.tool, "what": said(r, &private)});
            let why = blocked(ws, r)?;
            v["can_undo"] = json!(why.is_none());
            if let Some(why) = why {
                v["why_not"] = match undone.get(&r.id) {
                    Some(by) => json!(format!("it is undone already; to do it again, undo {by}")),
                    None => {
                        again |= why.contains(AGAIN);
                        json!(why)
                    }
                };
            }
            writes.push(v);
        }
        let writes_none = writes.is_empty();
        let mut v = json!({"count": writes.len(), "writes": writes, "next": format!("nothing was changed. {TOOL} with `id` undoes one of them; each number is the request_id of that write")});
        if writes_none {
            v["note"] = json!(format!(
                "no write of this room is on record on this computer for the last {KEEP_DAYS} days. seogo has no older texts: tell the user, and ask for the right text"
            ));
        } else if again {
            v["note"] = json!(LATER);
        }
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
    let (mut r, texts) = load(&ws.root, id)?;
    UNDOING.with(|u| *u.borrow_mut() = Some(id.into()));
    let _end = End;
    let not = |why: String| format!("cannot undo {id}: {why}; nothing was changed");
    if r.group == "memory" {
        let check = || blocked(ws, &r)?.map_or(Ok(()), |why| Err(not(why)));
        return crate::tools::memory_undo(ws, &r, &check, o);
    }
    if r.moving.is_some() {
        // the memories come after the files, and the files move at once
        crate::rename::go_on(ws)?;
        crate::rename::save_first(ws)?;
    }
    let lists = lists_since(ws, &r)?;
    r.files.retain(|f| !lists.contains(&f.path));
    let mut v = accept::op_on_all(ws, || {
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
            _ => crate::write::undo_plan(ws, &s, &r, &texts, o.caller).map_err(|e| if e.is(fail::Kind::NotBack) { not(e.text) } else { e.text })?,
        };
        if !lists.is_empty() {
            let say = format!("these lists of people were made again since and stay as they are; run the script that makes them: {}", lists.join(", "));
            plan.says.insert("lists".into(), json!(say));
        }
        plan.says.insert("undone".into(), json!({"id": id, "tool": r.tool, "what": r.what}));
        // the approval the write needed, or else that of what is done now
        let gates = || std::iter::once(r.gate.as_str()).chain(back.iter().copied());
        let gate = gates().find(|g| perms::needs_confirm(cfg, g)).unwrap_or(back[0]);
        let targets: Vec<String> = r.targets.iter().rev().cloned().collect();
        let wo = crate::write::Opts { caller: o.caller, tool: TOOL, dry_run: o.dry_run, confirm: o.confirm, date: None };
        crate::write::finish(ws, cfg, plan, &wo, gate, targets, None)
    })?;
    if r.moving.is_some() && v["ok"] == true {
        crate::rename::after(ws, &mut v);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &str = "0123456789abcdef0123456789abcdef.json";

    /// A file of so many bytes that was written so many days ago.
    fn aged(p: &Path, len: usize, days: u64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; len]).unwrap();
        let t = std::time::SystemTime::now() - Duration::from_secs(days * 86_400 + 60);
        std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn old_and_too_many_records_go_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let of = |c: char| format!("{}.json", c.to_string().repeat(32));
        for (n, len, days) in [(of('a'), 100, 0), (of('b'), 100, 2), (of('c'), 100, 6), (of('d'), 1, 8)] {
            aged(&d.path().join(n), len, days);
        }
        let rest = |r: &str| format!(".{}.{r}.seogo-tmp", of('a'));
        let others = ["notes.json", "README.md", ".x.json.0123456789abcdef.seogo-tmp", "since"];
        for n in others {
            aged(&d.path().join(n), 1000, 30);
        }
        aged(&d.path().join(rest("0123456789abcdef")), 10, 2);
        aged(&d.path().join(rest("fedcba9876543210")), 10, 0);
        clean(d.path(), 250);
        let mut want: Vec<String> = others.iter().map(|s| s.to_string()).chain([of('a'), of('b'), rest("fedcba9876543210")]).collect();
        want.sort();
        assert_eq!(names(d.path()), want);
        assert_eq!(all(d.path()).len(), 2, "a rest is no record");
    }

    /// The folders of all workspaces, also of one that is gone; nothing beside them.
    #[test]
    fn a_sweep_empties_the_folders_of_every_workspace() {
        let d = tempfile::tempdir().unwrap();
        let undo = d.path().join("undo");
        let put = |folder: &str, name: &str, days: u64| aged(&undo.join(folder).join(name), 10, days);
        put("0000000000000001", RECORD, 8);
        put("0000000000000001", SINCE, 8);
        put("0000000000000002", RECORD, 8);
        put("0000000000000002", "mine.txt", 8);
        put("0000000000000003", RECORD, 1);
        put("somebody", RECORD, 8);
        aged(&undo.join(RECORD), 10, 8);
        aged(&d.path().join("requests/0000000000000001").join(RECORD), 10, 8);
        aged(&d.path().join("away").join(RECORD), 10, 8);
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.path().join("away"), undo.join("0000000000000004")).unwrap();
        sweep_in(&undo);
        assert!(!undo.join("0000000000000001").exists());
        assert_eq!(names(&undo.join("0000000000000002")), ["mine.txt"]);
        for p in [undo.join("0000000000000003"), undo.join("somebody"), undo.clone(), d.path().join("requests/0000000000000001"), d.path().join("away")] {
            assert!(p.join(RECORD).is_file(), "{p:?}");
        }
        sweep_in(&d.path().join("nothing"));
        // once a day
        put("0000000000000003", RECORD, 8);
        sweep_in(&undo);
        assert!(undo.join("0000000000000003").exists());
        aged(&undo.join(SWEPT), 0, 1);
        sweep_in(&undo);
        assert!(!undo.join("0000000000000003").exists());
    }

    /// Every record is written by a process of its own, as `seogo call` does.
    #[test]
    fn the_limit_holds_for_many_processes() {
        let d = tempfile::tempdir().unwrap();
        let mut most = 0;
        for i in 0..90u32 {
            let p = d.path().join(format!("{i:032x}.json"));
            std::fs::File::create(&p).unwrap().set_len(1 << 20).unwrap();
            written(d.path(), 1 << 20);
            most = most.max(all(d.path()).iter().map(|f| f.2).sum::<u64>());
        }
        assert!((40 << 20..=MOST).contains(&most), "{most}");
    }

    /// A write as the photos of a person make it: new resources and the old one
    /// archived, in one plan, and all lines in one piece or one by one.
    #[test]
    fn a_write_that_makes_some_and_changes_others_goes_back_whole() {
        use crate::write::{Opts, RegisterArgs, add_event, finish, records_plan, resource_register};
        for (later, one_piece) in [(false, false), (true, false), (true, true)] {
            let d = tempfile::tempdir().unwrap();
            crate::local::isolate_state(d.path().join("pc"));
            let root = d.path().join("ws");
            std::fs::create_dir_all(root.join("photos")).unwrap();
            for n in 0..9 {
                std::fs::write(root.join(format!("photos/{n}.png")), [0x89, 0xff, n]).unwrap();
            }
            std::fs::write(root.join("notes.txt"), "Old.\n").unwrap();
            let cfg = r#"schema_version = 1
[[types]]
name = "person"
label = "{id}"
[[types.sources]]
kind = "inline"
records = [{ id = "ada" }]
[resources]
registry = "resources.jsonl"
kinds = [{ name = "avatar", mode = "link", owner_types = ["person"] }]
[write]
enabled = true
"#;
            std::fs::write(root.join("seogo.toml"), cfg).unwrap();
            let ws = std::sync::Arc::new(Workspace::open(&root, None).unwrap());
            let hour = Duration::from_secs(3600);
            let saver = later.then(|| saver::Saver::start(&ws, saver::Settings { quiet: hour, max_delay: hour, dir: None }, true).unwrap());
            let c = Caller { role: "member".into(), room: "r".into(), actor: "t".into() };
            let o = |tool| Opts { caller: &c, tool, dry_run: false, confirm: None, date: None };
            let first = RegisterArgs { owner: "ada", kind: "avatar", path: Some("photos/0.png"), source: None, description: "0" };
            let old = resource_register(&ws, &first, &o("resource_register")).unwrap()["id"].as_str().unwrap().to_string();
            let active = || -> Vec<String> {
                let v = crate::write::resource_list(&ws, None, None, None).unwrap();
                let mut v: Vec<String> = v["resources"].as_array().unwrap().iter().map(|r| value_str(&r["path"])).collect();
                v.sort();
                v
            };
            let own = requests::Own::new();
            let id = own.0.clone();
            accept::op_on_all(&ws, || {
                let s = ws.snapshot()?;
                crate::write::current_records(&ws, &s.cfg)?;
                let mut plan = records_plan();
                let mut lines = Vec::new();
                for n in 1..6 {
                    lines.push(json!({"date": util::today(0), "recorded": util::now_rfc3339(), "op": "register", "id": format!("r-{n}"), "owner": "ada", "owner_type": "person", "kind": "avatar", "path": format!("photos/{n}.png"), "mode": "link"}).to_string());
                }
                lines.push(json!({"date": util::today(0), "recorded": util::now_rfc3339(), "op": "archive", "id": old, "reason": "a new one"}).to_string());
                let lines = if one_piece { vec![lines.join("\n")] } else { lines };
                for l in &lines {
                    add_event(&ws, &mut plan, "resources.jsonl", l)?;
                }
                plan.put(&*ws, "notes.txt", Some(b"New.\n".to_vec()))?;
                finish(&ws, &s.cfg, plan, &o("resource_register"), "resource_register", vec![old.clone()], None)
            })
            .unwrap();
            drop(own);
            let after: Vec<String> = (1..6).map(|n| format!("photos/{n}.png")).collect();
            assert_eq!(active(), after);
            let notes = || String::from_utf8(accept::read(&ws, "notes.txt").unwrap().unwrap()).unwrap();
            assert_eq!(notes(), "New.\n");
            let w = WriteOpts { caller: &c, dry_run: false, confirm: None };
            for (want, id) in [(vec!["photos/0.png".to_string()], id.clone()), (after.clone(), String::new())] {
                let id = if id.is_empty() { recent(&ws, "r", |_, _| true).unwrap()["writes"][0]["id"].as_str().unwrap().to_string() } else { id };
                let own = requests::Own::new();
                let v = undo(&ws, &id, &w).unwrap();
                let what = v["undone"]["what"].as_str().unwrap();
                assert!(what.contains("3 more node(s)") && what.matches("resource ").count() == 3, "{what}");
                drop(own);
                assert_eq!(active(), want);
                assert_eq!(notes(), if want.len() == 1 { "Old.\n" } else { "New.\n" });
                if let Some(s) = &saver {
                    assert_eq!(s.flush(&ws, saver::PATIENCE)["ok"], true);
                    assert_eq!(active(), want);
                }
            }
        }
    }

    #[test]
    fn a_line_that_cannot_be_read_is_said() {
        let cfg: Config = toml::from_str("schema_version = 1\n[resources]\nregistry = \"r.jsonl\"\nkinds = []\n").unwrap();
        let plan = |line: &str| Plan {
            later: Some(txn::Later { files: vec![FileOp::Line { path: "r.jsonl".into(), line: line.into(), replace: vec![] }], ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(lines(&cfg, &plan("{\"id\": \"a\"}\n{\"id\": \"b\"}")).unwrap().len(), 2);
        assert!(lines(&cfg, &plan("{\"id\": \"a\"}\nnonsense")).is_err() && lines(&cfg, &plan("{\"op\": \"x\"}")).is_err());
    }

    #[test]
    fn line_ends_are_not_a_change() {
        assert_eq!(hash(b"a\r\nb\r\n"), hash(b"a\nb\n"));
        assert_ne!(hash(b"a\nb\n"), hash(b"a\nb"));
        assert_ne!(hash(b"\xff\r\n"), hash(b"\xff\n"));
    }
}
