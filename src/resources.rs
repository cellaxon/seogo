//! Registered files, e.g. the photos of people: what the write tools need
//! beyond one file at a time. The registry is the list of them, so nothing else
//! has to keep one; `resource_list` finds and picks in it ([`crate::catalog`]).
//!
//! Many files are registered with one write ([`register_many`]). They are read
//! before that, without a lock and for a limited time; the same call again goes
//! on with those that are left.

use crate::config::{Config, ResourceKind, ResourcesConfig};
use crate::graph::Node;
use crate::store::{Snapshot, Workspace};
use crate::txn;
use crate::util::{self, nfc};
use crate::write::{self, Opts};
use crate::{accept, bundle, catalog, media, parts, pictures};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// Most files one call registers or changes.
pub const MOST: usize = 500;

/// How long one call reads files that it registers.
pub const READING: Duration = Duration::from_secs(20);

/// Most files that are looked at in a folder.
const MOST_IN_FOLDER: usize = 100_000;

/// Most reasons an answer tells apart.
const REASONS: usize = 10;

/// Longest text of a value.
const MAX_VALUE: usize = 500;

/// How many files an answer names.
const NAMED: usize = 5;

/// What `workspace_types` says of a kind with settings an agent has to know.
pub(crate) fn about(k: &ResourceKind) -> Option<Value> {
    let keeps = crate::keep::takes(k);
    if !k.single && k.fields.is_empty() && k.owner_fields.is_empty() && !keeps {
        return None;
    }
    let mut v = json!({"name": k.name, "mode": k.mode, "single": k.single, "fields": k.fields});
    if let Some(what) = &k.used_for {
        v["use"] = json!(what);
    }
    if keeps {
        let video = if k.local_only == Some(true) { ", or a video as it is" } else { "" };
        v["keeps"] = json!(format!("resource_register with source keeps a smaller copy of a new picture in its place{video}"));
    }
    v["where"] = json!(catalog::of_kind(k).open());
    Some(v)
}

/// Values for the `fields` of a kind.
pub(crate) fn check_fields(kind: &ResourceKind, fields: &Map<String, Value>) -> Result<(), String> {
    let simple = |v: &Value| !v.is_object() && !v.is_array() && util::value_str(v).len() <= MAX_VALUE;
    for (k, v) in fields {
        if !kind.fields.contains(k) {
            let known = if kind.fields.is_empty() { "none".into() } else { kind.fields.join(", ") };
            return Err(format!("{} has no field {k:?}; its fields are: {known} (`fields` in [[resources.kinds]])", kind.name));
        }
        if !v.as_array().map_or_else(|| simple(v), |a| a.iter().all(simple)) {
            return Err(format!("{k}: give a text of up to {MAX_VALUE} bytes, a number, true or false, or a list of them"));
        }
    }
    Ok(())
}

/// "ada.webp" -> "ada-1f3a9c02.webp"
pub(crate) fn named_by_content(file: &str, sha256: &str) -> String {
    let hash = &sha256[..8];
    match file.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((stem, ext)) => format!("{stem}-{hash}.{ext}"),
        None => format!("{file}-{hash}"),
    }
}

/// (date, recorded) for new lines about these files: now, or right after their
/// last line when the clock of the PC that wrote it was ahead. The registry is
/// read by time, so an earlier line would change nothing.
pub(crate) fn after<'a>(s: &Snapshot, ids: impl IntoIterator<Item = &'a String>) -> (String, String) {
    let now = (write::today(&s.cfg), util::now_rfc3339());
    let Some(last) = ids.into_iter().filter_map(|id| s.graph.resource_times.get(id)).max().filter(|last| **last >= now) else { return now };
    let (date, at) = last;
    // (a line that somebody wrote by hand may have any text there)
    let next = util::just_after(at).filter(|t| t > at).unwrap_or_else(|| format!("{at}~"));
    (date.clone(), if now.1 > *at { now.1 } else { next })
}

/// A path as the registry has it: without empty parts and `.`, and where the
/// file system takes any case, with the names on the disk. Else one file could
/// be registered twice, and other systems would not find it.
pub(crate) fn settled(ws: &Workspace, path: &str) -> String {
    let parts: Vec<&str> = path.split('/').enumerate().filter(|(i, p)| (*i == 0 || !p.is_empty()) && *p != ".").map(|(_, p)| p).collect();
    let rel = parts.join("/");
    if cfg!(any(windows, target_os = "macos"))
        && let Ok(p) = txn::safe_path(&ws.root, &rel)
        && let (Ok(p), Ok(root)) = (p.canonicalize(), ws.root.canonicalize())
        && let Ok(real) = p.strip_prefix(&root)
    {
        let real = real.to_string_lossy().replace('\\', "/");
        // macOS may keep accents and Hangul in parts; git gives other PCs whole letters
        return if cfg!(target_os = "macos") { nfc(&real).into_owned() } else { real };
    }
    rel
}

/// A kind of which an owner has one of each expression needs to know which one this is.
pub(crate) fn check_expression(kind: &ResourceKind, values: &Map<String, Value>) -> Result<(), String> {
    if kind.single || !kind.one_each() {
        return Ok(());
    }
    match values.get(ResourceKind::EXPRESSION) {
        Some(Value::String(name)) => crate::faces::expression(name).map(|_| ()),
        _ => Err(format!("{}: say which one it is, as fields={{\"expression\": \"smile\"}}: {}", kind.name, crate::faces::EXPRESSION_FORM)),
    }
}

/// A card names so many expressions of one person, and no more come into use: one that is there would
/// go out of it without a word. `new`: the places ([`ResourceKind::place`]) of those that come, `but`:
/// files that leave theirs.
fn room_for(s: &Snapshot, rc: &ResourcesConfig, kind: &ResourceKind, (ty, owner): (&str, &str), new: BTreeSet<String>, but: &[String]) -> Result<(), String> {
    if kind.single || !kind.one_each() {
        return Ok(());
    }
    let most = crate::faces::MOST_EXPRESSIONS;
    let of = |n: &Node| n.get_str("status") == "active" && n.get_str("kind") == kind.name && n.get_str("owner") == owner && n.get_str("owner_type") == ty;
    let (mut before, mut after) = (BTreeSet::new(), new);
    for (_, n) in s.graph.of_type(&rc.node_type).filter(|(_, n)| of(n)) {
        let Some(place) = kind.place(&n.fields) else { continue };
        if !but.contains(&n.id) {
            after.insert(place.clone());
        }
        before.insert(place);
    }
    if after.len() <= most || after.len() <= before.len() {
        return Ok(());
    }
    let names = before.iter().cloned().collect::<Vec<_>>().join(", ");
    Err(format!(
        "{owner} has {} expressions, and answers use at most {most}: {names}. Take one out first (resource_delete), or use the name of one of them",
        before.len()
    ))
}

/// The same for one new file.
pub(crate) fn room_for_one(s: &Snapshot, rc: &ResourcesConfig, kind: &ResourceKind, owner: &Node, fields: &Map<String, Value>) -> Result<(), String> {
    room_for(s, rc, kind, (&owner.ty, &owner.id), kind.place(fields).into_iter().collect(), &[])
}

/// A value of `fields` as the registry has it: the name of an expression in one form, whatever
/// computer it was typed on.
pub(crate) fn as_kept(key: &str, v: &Value) -> Value {
    let name = v.as_str().filter(|_| key == ResourceKind::EXPRESSION).and_then(|n| crate::faces::expression(n).ok());
    name.map_or_else(|| v.clone(), Value::String)
}

/// A file that the owner has or had with this content, of a kind with one file at a time.
pub(crate) fn same_content<'s>(s: &'s Snapshot, rc: &'s ResourcesConfig, kind: &ResourceKind, owner: &Node, hash: &str) -> Option<&'s Node> {
    let of = |n: &&Node| {
        n.get_str("kind") == kind.name
            && n.get_str("owner") == owner.id
            && n.get_str("owner_type") == owner.ty
            && n.get_str("sha256") == hash
            && n.get_str("status") != "purged"
    };
    let same = || s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(of);
    same().find(|n| n.get_str("status") == "active").or_else(|| same().next()).filter(|_| kind.one_each())
}

/// What the registry notes of a file under `key`, when that is of the file as it is
/// registered now (`of`): seogo before 0.5.0 changes the file and leaves the note.
pub(crate) fn of_now<'n>(n: &'n Node, key: &str) -> Option<&'n Map<String, Value>> {
    n.fields.get(key)?.as_object().filter(|o| o.get("of").is_some_and(|of| util::value_str(of) == n.get_str("sha256")))
}

/// A file as the registry describes it.
pub(crate) struct File<'a> {
    pub rel: &'a str,
    pub hash: &'a str,
    pub bytes: u64,
}

/// The line that registers a file.
pub(crate) fn register_event(
    kind: &ResourceKind,
    (owner_type, owner): (&str, &str),
    file: &File,
    description: &str,
    (fields, more): (&Map<String, Value>, &[(&str, &Value)]),
    id: &str,
    (date, recorded): (&str, &str),
) -> String {
    let mut ev = json!({"date": date, "recorded": recorded, "op": "register", "id": id, "owner": owner, "owner_type": owner_type, "kind": kind.name, "path": file.rel, "sha256": file.hash, "bytes": file.bytes, "mime": write::mime(file.rel), "description": description, "mode": kind.mode});
    for (k, v) in fields {
        ev[k] = as_kept(k, v);
    }
    for (k, v) in more {
        ev[k] = (*v).clone();
    }
    write::event_line(ev.as_object().unwrap())
}

/// The files that give way to `new`, which is the one at `place` ([`ResourceKind::place`]): the active
/// one, and those that only count as archived, which would be back without it.
pub(crate) fn archive_others(s: &Snapshot, rc: &ResourcesConfig, (kind, place): (&ResourceKind, Option<String>), owner: &Node, new: &[String]) -> Vec<String> {
    if place.is_none() {
        return Vec::new();
    }
    let used = |n: &Node| n.get_str("status") == "active" || s.graph.set_aside.contains(&n.id);
    let same = |n: &Node| {
        used(n) && kind.place(&n.fields) == place && n.get_str("kind") == kind.name && n.get_str("owner") == owner.id && n.get_str("owner_type") == owner.ty
    };
    s.graph.of_type(&rc.node_type).filter(|(_, n)| same(n) && !new.contains(&n.id)).map(|(_, n)| n.id.clone()).collect()
}

/// A change of registered files.
pub struct Change<'a> {
    pub ids: &'a [String],
    pub description: Option<&'a str>,
    pub replace_with: Option<&'a str>,
    pub fields: &'a Map<String, Value>,
    /// "active": use an archived file again.
    pub status: Option<&'a str>,
    /// What is new, behind the description that is there.
    pub add: Option<&'a str>,
    /// The writer looked at the picture and the description is of what it shows.
    pub checked: bool,
    /// The description that the writer read ([`pictures::sha`]).
    pub expect_sha: Option<&'a str>,
    /// Where the preview of the file is ([`parts`]); "" takes it away.
    pub preview: Option<&'a str>,
    /// How the picture was made ([`pictures::MADE`]); "" takes it away.
    pub made: Option<&'a str>,
    /// The square that shows the face ([`crate::faces::Square`]); an empty one takes it away.
    pub face: Option<&'a [u32]>,
}

impl Default for Change<'_> {
    fn default() -> Self {
        static NONE: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
        Change {
            ids: &[],
            description: None,
            replace_with: None,
            fields: &NONE,
            status: None,
            add: None,
            checked: false,
            expect_sha: None,
            preview: None,
            made: None,
            face: None,
        }
    }
}

/// Where a file is after the change ([`ResourceKind::place`]), when the change puts it there: it
/// brings the file back, or gives another name to an expression in use.
pub(crate) fn place_after(kind: &ResourceKind, n: &Node, c: &Change) -> Option<String> {
    let named = c.fields.contains_key(ResourceKind::EXPRESSION) && n.get_str("status") == "active" && !kind.single;
    (c.status.is_some() || named).then(|| kind.place(if c.fields.contains_key(ResourceKind::EXPRESSION) { c.fields } else { &n.fields })).flatten()
}

/// The files a change is about, once it is clear that all of them take it.
pub(crate) fn to_change<'s>(s: &'s Snapshot, rc: &ResourcesConfig, c: &Change) -> Result<Vec<&'s Node>, String> {
    if c.ids.is_empty() || c.ids.len() > MOST {
        return Err(format!("give the id of a resource, or 1 to {MOST} of them as ids"));
    }
    if let Some(other) = c.status.filter(|s| *s != "active") {
        return Err(format!("status {other:?}: only \"active\" can be set (it brings an archived file back); resource_delete archives"));
    }
    let mut seen = HashSet::new();
    let mut one: BTreeMap<_, BTreeSet<String>> = BTreeMap::new();
    let mut out = Vec::new();
    for id in c.ids.iter().filter(|id| seen.insert(id.as_str())) {
        let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
        let n = &s.graph.nodes[i];
        let kind = rc.kinds.iter().find(|k| k.name == n.get_str("kind"));
        if !c.fields.is_empty() {
            check_fields(kind.ok_or_else(|| format!("{id}: its kind {} is not in the settings any more", n.get_str("kind")))?, c.fields)?;
        }
        if c.status.is_some() && n.get_str("status") == "purged" {
            return Err(format!("{id}: its file was deleted; register the file again"));
        }
        if let Some(k) = kind.filter(|k| k.one_each()) {
            if c.fields.contains_key(ResourceKind::EXPRESSION) {
                check_expression(k, c.fields)?;
            }
            // (only those that are in use afterwards)
            if let Some(place) = place_after(k, n, c)
                && !one.entry((k.name.clone(), n.get_str("owner_type"), n.get_str("owner"))).or_default().insert(place)
            {
                return Err(format!("{}: an owner has one of them{}, so choose one id", k.name, if k.single { "" } else { " for each expression" }));
            }
        }
        out.push(n);
    }
    for ((kind, ty, owner), new) in one {
        if let Some(k) = rc.kinds.iter().find(|k| k.name == kind) {
            room_for(s, rc, k, (&ty, &owner), new, c.ids)?;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ many at once

/// Where many files come from.
pub enum From<'a> {
    /// A folder (its images) or a pattern (`photos/ada/*cafe*`), workspace-relative.
    Files(&'a str),
    /// The name of a catalog: the files it lists.
    Catalog(&'a str),
}

pub struct Many<'a> {
    /// None: the owners that the catalog names.
    pub owner: Option<&'a str>,
    pub kind: &'a str,
    pub from: From<'a>,
    pub description: &'a str,
    pub fields: &'a Map<String, Value>,
}

/// What else there is to say of [`Many`].
#[derive(Default, Clone, Copy)]
pub struct Which<'a> {
    /// One of [`CLASSES`]: the files of a folder that are meant.
    pub media: Option<&'a str>,
    /// Where the preview of each file is ([`parts`]).
    pub preview: Option<&'a str>,
    /// How all of them were made ([`pictures::MADE`]).
    pub made: Option<&'a str>,
}

/// What a folder may be asked for.
const CLASSES: [&str; 4] = ["image", "video", "audio", "pdf"];

/// Whether a `path` stands for many files.
pub(crate) fn is_many(ws: &Workspace, path: &str) -> bool {
    path.contains(['*', '?']) || txn::safe_path(&ws.root, path.trim_end_matches('/')).is_ok_and(|p| p.is_dir())
}

/// A file that may be registered.
struct Found {
    rel: String,
    /// Type and id.
    owner: (String, String),
    fields: Map<String, Value>,
    /// What the list says of this one.
    about: Option<catalog::About>,
}

/// One that was read.
struct Read {
    file: Found,
    hash: String,
    bytes: u64,
    changed: SystemTime,
    /// What its head says.
    media: Option<Value>,
    preview: Option<parts::Seen>,
}

/// Files that are left out, by the reason: how many, and one of them.
#[derive(Default, Clone)]
struct Skipped(BTreeMap<String, (usize, String)>);

impl Skipped {
    fn add(&mut self, why: impl Into<String>, rel: &str) {
        let mut why = why.into();
        if self.0.len() >= REASONS && !self.0.contains_key(&why) {
            why = "other reasons".into();
        }
        self.0.entry(why).or_insert_with(|| (0, rel.to_string())).0 += 1;
    }

    fn json(&self) -> Value {
        self.0.iter().map(|(why, (n, first))| json!({"why": why, "count": n, "first": first})).collect()
    }
}

fn kind_of<'c>(cfg: &'c Config, name: &str) -> Result<(&'c ResourcesConfig, &'c ResourceKind), String> {
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let kind = rc.kinds.iter().find(|k| k.name == name).ok_or_else(|| format!("unknown resource kind {name}"))?;
    if kind.single {
        return Err(format!("{name}: an owner has one of them; give one file"));
    }
    if kind.mode != "link" {
        return Err(format!("{name} copies its files; register them one at a time (source)"));
    }
    Ok((rc, kind))
}

/// Whether a pattern says by an ending which files are meant, as in `*.pdf`.
fn names_an_ending(pattern: &str) -> bool {
    pattern.contains(['*', '?']) && pattern.rsplit('/').next().is_some_and(|last| last.contains('.'))
}

/// Which files of a folder are meant when nobody says it: those that are like all
/// that are registered of the kind, else images.
fn usual_class(s: &Snapshot, rc: &ResourcesConfig, kind: &ResourceKind) -> &'static str {
    let mut all = s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("kind") == kind.name && n.get_str("status") == "active");
    let class = |n: &Node| crate::files::media(&n.get_str("path"));
    let first = all.next().and_then(class);
    first.filter(|c| CLASSES.contains(c) && all.all(|n| class(n) == Some(*c))).unwrap_or("image")
}

/// Files of a folder or a pattern, without links, hidden files and what is
/// protected. `class`: only those of one of the [`CLASSES`]; `others` hears of the
/// rest of them.
fn in_folder(
    ws: &Workspace,
    protected: &[String],
    pattern: &str,
    class: Option<&str>,
    mut others: impl FnMut(&'static str, &str),
) -> Result<Vec<String>, String> {
    let pattern = pattern.trim_end_matches('/');
    let (base, rest) = match pattern.find(['*', '?']) {
        Some(i) => pattern[..i].rfind('/').map_or(("", pattern), |cut| (&pattern[..cut], &pattern[cut + 1..])),
        None => (pattern, ""),
    };
    let base = &settled(ws, base);
    let pattern = if base.is_empty() { rest.to_string() } else { format!("{base}/{rest}") };
    let start = if base.is_empty() { ws.root.clone() } else { txn::safe_path(&ws.root, base)? };
    if let Some(p) = txn::protected(base, protected).or_else(|| write::protected_on_disk(ws, &start, protected)) {
        return Err(format!("{base} is inside protected path {p}"));
    }
    if !start.is_dir() {
        return Err(format!("{base} is not a folder"));
    }
    let re = util::glob(&nfc(&pattern))?;
    let mut out = Vec::new();
    let mut seen = 0;
    let mut dirs = vec![(start, base.to_string())];
    while let Some((dir, rel)) = dirs.pop() {
        for e in std::fs::read_dir(&dir).map_err(|e| format!("{rel}: {e}"))? {
            let e = e.map_err(|e| format!("{rel}: {e}"))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ty) = e.file_type() else { continue };
            let rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ty.is_symlink() || name.starts_with('.') || txn::protected(&rel, protected).is_some() {
                continue;
            }
            seen += 1;
            if seen > MOST_IN_FOLDER {
                return Err(format!("{base} holds more than {MOST_IN_FOLDER} files; name a smaller folder"));
            }
            if ty.is_dir() {
                dirs.push((e.path(), rel));
            } else if rest.is_empty() || re.is_match(&nfc(&rel)) {
                match (class, crate::files::media(&rel)) {
                    (None, _) => out.push(rel),
                    (Some(want), Some(is)) if want == is => out.push(rel),
                    (_, Some(is)) if CLASSES.contains(&is) => others(is, &rel),
                    _ => {}
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Images of a folder that are not registered.
pub(crate) struct Waiting {
    pub folder: String,
    pub count: usize,
    pub bytes: u64,
    /// The names of the first ones.
    pub first: Vec<String>,
}

/// Most bytes that are read to tell whether files are copies of registered ones.
const MOST_COMPARED: u64 = 100 << 20;

/// The images in these folders that are not registered, for each folder. A
/// second file of an owner with the same content is no news: it is not
/// registered either.
pub(crate) fn waiting(ws: &Workspace, s: &Snapshot, rc: &ResourcesConfig, photo: &ResourceKind, folders: &[String]) -> Vec<Waiting> {
    let known = known(s, rc);
    let mut owners: HashMap<String, (String, String)> = HashMap::new();
    let mut sizes = HashSet::new();
    let photos = s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("kind") == photo.name && n.get_str("status") == "active");
    for n in photos {
        sizes.insert(n.get_str("bytes"));
        let path = n.get_str("path");
        owners.insert(path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string(), (n.get_str("owner_type"), n.get_str("owner")));
    }
    let hashes = hashes(s, rc, photo);
    let mut left = MOST_COMPARED;
    let mut copy = |rel: &str, dir: &str, bytes: u64| {
        let owner = std::iter::successors(Some(dir), |d| d.rsplit_once('/').map(|(up, _)| up)).find_map(|d| owners.get(d));
        let Some(owner) = owner.filter(|_| sizes.contains(&bytes.to_string())) else { return false };
        let p = ws.root.join(rel);
        let hash = read_before(&p).or_else(|| {
            left = left.checked_sub(bytes)?;
            read(&p, rc.max_bytes).ok()
        });
        hash.is_some_and(|(hash, ..)| hashes.contains(&(owner.clone(), hash)))
    };
    let protected = write::protected_paths(ws, &s.cfg);
    let mut out: BTreeMap<String, Waiting> = BTreeMap::new();
    // no such folder: nothing waits
    let files: std::collections::BTreeSet<String> =
        folders.iter().flat_map(|f| in_folder(ws, &protected, f, Some("image"), |_, _| {}).unwrap_or_default()).collect();
    for rel in files.iter().filter(|rel| !known.contains_key(nfc(rel).as_ref())) {
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        let bytes = std::fs::metadata(ws.root.join(rel)).map_or(0, |m| m.len());
        if copy(rel, dir, bytes) {
            continue;
        }
        let w = out.entry(dir.to_string()).or_insert_with(|| Waiting { folder: dir.to_string(), count: 0, bytes: 0, first: Vec::new() });
        w.count += 1;
        w.bytes += bytes;
        if w.first.len() < WAITING_NAMED {
            w.first.push(name.to_string());
        }
    }
    out.into_values().collect()
}

/// How many files of a folder are named: enough to choose one by its number.
const WAITING_NAMED: usize = 12;

/// A path of a list, as the registry writes it.
pub(crate) fn relative(root: &Path, path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path).replace('\\', "/");
    if !Path::new(&path).is_absolute() && !path.contains(':') {
        return Some(path.trim_start_matches("./").to_string());
    }
    let top = format!("{}/", util::display_path(root).replace('\\', "/").trim_end_matches('/'));
    let same = |a: &str| if cfg!(windows) { a.eq_ignore_ascii_case(&top) } else { a == top };
    if path.get(..top.len()).is_some_and(same) {
        return Some(path[top.len()..].to_string());
    }
    let p = catalog::inside(root, &path)?.canonicalize().ok()?;
    p.strip_prefix(root.canonicalize().ok()?).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// The files to look at, before any of them is read.
fn find(
    ws: &Workspace,
    s: &Snapshot,
    kind: &ResourceKind,
    m: &Many,
    class: Option<&str>,
    protected: &[String],
    skipped: &mut Skipped,
) -> Result<Vec<Found>, String> {
    let g = &s.graph;
    let who = |i: usize| (g.nodes[i].ty.clone(), g.nodes[i].id.clone());
    let owner = m.owner.map(|o| bundle::resolve_exact(g, o, &kind.owner_types).map(who)).transpose()?;
    let mut out = Vec::new();
    match m.from {
        From::Files(pattern) => {
            let owner = owner.ok_or("give the owner as `id`")?;
            let known = |class: &'static str, rel: &str| skipped.add(format!("{class}: media=\"{class}\" registers those"), rel);
            for rel in in_folder(ws, protected, pattern, class, known)? {
                out.push(Found { rel, owner: owner.clone(), fields: m.fields.clone(), about: None });
            }
        }
        From::Catalog(name) => {
            let mut known: HashMap<String, Option<(String, String)>> = HashMap::new();
            for e in catalog::listed(ws, &s.cfg, name, &kind.fields)? {
                let Some(rel) = relative(&ws.root, &e.path) else {
                    skipped.add("outside the workspace", &e.path);
                    continue;
                };
                let of = match e.owner {
                    Some(o) => known.entry(o.clone()).or_insert_with(|| bundle::resolve_exact(g, &o, &kind.owner_types).ok().map(who)).clone(),
                    None => owner.clone(),
                };
                let Some(of) = of else {
                    skipped.add("its owner is not in the workspace (without `owner` in the catalog give `id`)", &rel);
                    continue;
                };
                // with an id: only that owner's
                if owner.as_ref().is_some_and(|o| *o != of) {
                    continue;
                }
                let mut fields = e.fields;
                fields.extend(m.fields.clone());
                if let Err(why) = check_fields(kind, &fields) {
                    skipped.add(why, &rel);
                    continue;
                }
                out.push(Found { rel, owner: of, fields, about: e.about });
            }
        }
    }
    Ok(out)
}

/// What the registry has a path for. Of several the greatest counts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum As {
    Archived,
    /// Of a picture that was drawn.
    Source,
    /// Of another file.
    Preview,
    Used,
}

/// Paths the registry has.
fn known(s: &Snapshot, rc: &ResourcesConfig) -> HashMap<String, As> {
    let mut m = HashMap::new();
    for (_, n) in s.graph.of_type(&rc.node_type) {
        let used = n.get_str("status") == "active";
        let mut add = |path: &str, is: As| {
            let was = m.entry(nfc(path).into_owned()).or_insert(is);
            *was = is.max(*was);
        };
        add(&n.get_str("path"), if used { As::Used } else { As::Archived });
        // (also of one that was archived: it did not become a photo by that)
        for (what, known) in [(parts::PREVIEW, As::Preview), (parts::SOURCE, As::Source)] {
            if let Some((p, _)) = parts::part_of(n, what) {
                add(p, known);
            }
        }
    }
    m
}

fn not_known(known: &HashMap<String, As>, rel: &str, skipped: &mut Skipped) -> bool {
    match known.get(nfc(rel).as_ref()) {
        None => return true,
        Some(As::Used) => skipped.add("already registered", rel),
        Some(As::Preview) => skipped.add("the preview of a registered file", rel),
        Some(As::Source) => skipped.add("the source of a registered picture", rel),
        Some(As::Archived) => skipped.add("archived before (resource_update with status \"active\" brings one back)", rel),
    }
    false
}

type Hashes = HashMap<PathBuf, (u64, SystemTime, String)>;

/// The hashes of files that were read, by path, with their size and time then:
/// the write after a preview, and a call that goes on, do not read the same
/// files again.
static KEPT: Mutex<Option<Hashes>> = Mutex::new(None);

/// What [`read`] would say, when that is known.
pub(crate) fn read_before(p: &Path) -> Option<(String, u64, SystemTime)> {
    let (bytes, changed) = stamp(p).ok()?;
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, _, hash) = kept.as_ref()?.get(p).filter(|(b, c, _)| *b == bytes && *c == changed)?;
    Some((hash.clone(), bytes, changed))
}

/// Hash, size and time of a file.
pub(crate) fn read(p: &Path, max: u64) -> Result<(String, u64, SystemTime), String> {
    let (_, changed) = stamp(p)?;
    // without the path: the same reason is counted once
    let (hash, n) = txn::sha256_file(p, max).map_err(|e| e.strip_prefix(&format!("{}: ", p.display())).map(String::from).unwrap_or(e))?;
    if stamp(p)? != (n, changed) {
        return Err(CHANGED.into());
    }
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_default();
    if kept.len() >= MOST_IN_FOLDER {
        kept.clear();
    }
    kept.insert(p.to_path_buf(), (n, changed, hash.clone()));
    Ok((hash, n, changed))
}

pub(crate) const CHANGED: &str = "changed while it was read; call again";

/// Size and time of a regular file.
pub(crate) fn stamp(p: &Path) -> Result<(u64, SystemTime), String> {
    let m =
        std::fs::symlink_metadata(p).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "not on this computer".to_string() } else { e.to_string() })?;
    if !m.is_file() {
        return Err("not a regular file".into());
    }
    Ok((m.len(), m.modified().map_err(|e| e.to_string())?))
}

/// Why this file may not be registered, or where it is.
pub(crate) fn allowed(ws: &Workspace, waiting: &crate::waiting::Waiting, rel: &str, protected: &[String]) -> Result<PathBuf, Cow<'static, str>> {
    if txn::protected(rel, protected).is_some() {
        return Err("in a protected path".into());
    }
    if crate::files::waits(waiting, rel).is_some() {
        return Err("changed by an answered write that is not in the file yet; call workspace_flush, then again".into());
    }
    let p = txn::safe_path(&ws.root, rel).map_err(|_| "a path that is not allowed (a link, or a name other systems cannot have)")?;
    if write::protected_on_disk(ws, &p, protected).is_some() { Err("in a protected path".into()) } else { Ok(p) }
}

/// Register the files of a folder, a pattern or a catalog that are not
/// registered yet: at most [`MOST`], and as many as can be read in `most`.
pub fn register_many(ws: &Workspace, m: &Many, o: &Opts, most: Duration) -> Result<Value, String> {
    register_some(ws, m, Which::default(), o, most)
}

/// [`register_many`], of those files that `which` says.
pub fn register_some(ws: &Workspace, m: &Many, which: Which, o: &Opts, most: Duration) -> Result<Value, String> {
    if let Some(p) = which.preview {
        parts::for_many(p)?;
    }
    let made = pictures::made(which.made, false)?;
    if let Some(c) = which.media.filter(|c| !CLASSES.contains(c)) {
        return Err(format!("media {c:?}: use one of {}", CLASSES.join(", ")));
    }
    if which.media.is_some() && matches!(m.from, From::Catalog(_)) {
        return Err("media is for a folder or a pattern; a catalog names its files".into());
    }
    let mut skipped = Skipped::default();
    let mut said = Told::default();
    let (read, left) = accept::reading(most, |stop| -> Result<(Vec<Read>, usize), String> {
        let s = ws.before_write()?;
        let cfg = &s.cfg;
        write::writable(cfg)?;
        let (rc, kind) = kind_of(cfg, m.kind)?;
        check_fields(kind, m.fields)?;
        let protected = write::protected_paths(ws, cfg);
        let waiting = ws.unsaved();
        let known = known(&s, rc);
        let mut seen = HashSet::new();
        let class = match m.from {
            // `*cafe*` means what is usual; who wants others says which, as in `*.pdf`
            From::Files(p) => which.media.or_else(|| (!names_an_ending(p)).then(|| usual_class(&s, rc, kind))),
            From::Catalog(_) => None,
        };
        said.media = class.map(String::from);
        let mut found = find(ws, &s, kind, m, class, &protected, &mut skipped)?;
        found.retain(|f| not_known(&known, &f.rel, &mut skipped));
        let over = || stop.is_some_and(|stop| std::time::Instant::now() >= stop);
        // what was read is known by the name on the disk
        for f in &mut found {
            if over() {
                break;
            }
            f.rel = settled(ws, &f.rel);
        }
        // first those that were read before, and last those that may turn out to
        // be there already, so that every call gets on
        let sizes: HashSet<String> = s.graph.of_type(&rc.node_type).map(|(_, n)| n.get_str("bytes")).collect();
        found.sort_by_cached_key(|f| {
            if over() {
                return 1;
            }
            let p = ws.root.join(&f.rel);
            match read_before(&p) {
                Some(_) if stop.is_some() => 0,
                _ if std::fs::metadata(&p).is_ok_and(|m| sizes.contains(&m.len().to_string())) => 2,
                _ => 1,
            }
        });
        let mut out = Vec::new();
        let mut hashes = hashes(&s, rc, kind);
        let mut left = found.len();
        let mut begun = false;
        for mut file in found {
            file.rel = settled(ws, &file.rel);
            let before = read_before(&ws.root.join(&file.rel));
            // a preview read these: the write after it is of the same files, and
            // does not go on to others. Reads at least one, so that every call gets on
            let done = before.is_none() && ((!begun && stop.is_some() && !out.is_empty()) || (begun && over()));
            if out.len() >= MOST || done {
                break;
            }
            left -= 1;
            if !not_known(&known, &file.rel, &mut skipped) || !seen.insert(nfc(&file.rel).into_owned()) {
                continue;
            }
            if before.is_none() {
                begun |= ws.root.join(&file.rel).is_file();
                txn::fault::run("read_many");
                #[cfg(debug_assertions)]
                if let Some(ms) = std::env::var("SEOGO_TEST_READ_MS").ok().and_then(|s| s.parse().ok()) {
                    std::thread::sleep(Duration::from_millis(ms));
                }
            }
            match allowed(ws, &waiting, &file.rel, &protected).map_err(Cow::into_owned).and_then(|p| before.map_or_else(|| read(&p, u64::MAX), Ok)) {
                Ok((hash, ..)) if !hashes.insert((file.owner.clone(), hash.clone())) => skipped.add(SAME, &file.rel),
                Ok((hash, bytes, changed)) => {
                    let media = media::note(&ws.root.join(&file.rel), &hash);
                    let preview = which.preview.and_then(|p| match parts::look(ws, rc, (&waiting, &protected), p, &file.rel) {
                        Ok(seen) => Some(seen),
                        Err(why) => {
                            said.without_preview.get_or_insert((0, why)).0 += 1;
                            None
                        }
                    });
                    out.push(Read { file, hash, bytes, changed, media, preview });
                }
                Err(e) => skipped.add(e, &file.rel),
            }
        }
        Ok((out, left))
    })?;
    let files: Vec<&str> = read.iter().flat_map(|r| std::iter::once(r.file.rel.as_str()).chain(r.preview.as_ref().map(parts::Seen::rel))).collect();
    said.git = crate::ingit::note(ws, m.kind, &files);
    accept::op_on_all(ws, || write_many(ws, m, (&read, made), left, skipped.clone(), &said, o))
}

/// What the answer of [`register_some`] says that is known before the write.
#[derive(Default)]
struct Told {
    git: Option<String>,
    /// Which files of the folder were meant.
    media: Option<String>,
    /// How many have none, and why the first one has not.
    without_preview: Option<(usize, String)>,
}

const SAME: &str = "a file with the same content is registered already";

/// The contents each owner has of a kind.
fn hashes(s: &Snapshot, rc: &ResourcesConfig, kind: &ResourceKind) -> HashSet<((String, String), String)> {
    let of = s.graph.of_type(&rc.node_type).filter(|(_, n)| n.get_str("kind") == kind.name && n.get_str("status") == "active");
    of.map(|(_, n)| ((n.get_str("owner_type"), n.get_str("owner")), n.get_str("sha256"))).collect()
}

/// The write of [`register_many`]: only whether the files are still the ones
/// that were read, and not registered meanwhile, is looked at again.
fn write_many(
    ws: &Workspace,
    m: &Many,
    (files, made): (&[Read], Option<&str>),
    left: usize,
    mut skipped: Skipped,
    said: &Told,
    o: &Opts,
) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let (rc, kind) = kind_of(cfg, m.kind)?;
    let (known, mut hashes) = (known(&s, rc), hashes(&s, rc, kind));
    let (date, recorded) = after(&s, []);
    let (mut ids, mut lines, mut same) = (Vec::new(), Vec::new(), Vec::new());
    let mut first: Vec<&str> = Vec::new();
    let mut bytes = 0;
    for r in files {
        let rel = r.file.rel.as_str();
        if !not_known(&known, rel, &mut skipped) {
            continue;
        }
        if !stamp(&ws.root.join(rel)).is_ok_and(|now| now == (r.bytes, r.changed)) {
            skipped.add(CHANGED, rel);
            continue;
        }
        if !hashes.insert((r.file.owner.clone(), r.hash.clone())) {
            skipped.add(SAME, rel);
            continue;
        }
        let (ty, id) = &r.file.owner;
        let owner = &s.graph.nodes[s.graph.node(ty, id).ok_or_else(|| format!("{ty} {id} is not there any more"))?];
        let file = File { rel, hash: &r.hash, bytes: r.bytes };
        let about = r.file.about.as_ref();
        let checked = about.and_then(|a| a.checked(&r.hash, r.bytes));
        // (one that changed since is left out alone)
        let parts = r.preview.as_ref().filter(|p| p.still(ws)).and_then(|p| parts::new([p.entry()], &(r.hash.clone(), r.bytes)));
        let made = made.map(|m| pictures::note_of_made(m, &r.hash));
        let more = [(pictures::CHECKED, &checked), (media::MEDIA, &r.media), (parts::PARTS, &parts), (pictures::MADE, &made)];
        let more: Vec<(&str, &Value)> = more.into_iter().filter_map(|(k, v)| Some((k, v.as_ref()?))).collect();
        let description = about.map_or(m.description, |a| &a.description);
        let line = |id: &str, recorded: &str| register_event(kind, (&owner.ty, &owner.id), &file, description, (&r.file.fields, &more), id, (&date, recorded));
        let id = format!("r-{}", util::ulid());
        lines.push(line(&id, &recorded));
        same.push(line("", ""));
        bytes += r.bytes;
        ids.push(id);
        if first.len() < NAMED {
            first.push(rel);
        }
    }
    let n = ids.len();
    let mut says = json!({"registered": n, "first": first, "left": left});
    if n > 0 {
        says["size"] = json!(util::size_text(bytes));
    }
    if left > 0 {
        says["next"] = json!("the same call again goes on with those that are left");
    }
    if !skipped.0.is_empty() {
        says["skipped"] = skipped.json();
    }
    if let Some(class) = &said.media {
        says["media"] = json!(class);
    }
    if let Some((n, first)) = &said.without_preview {
        says["without_preview"] = json!({"count": n, "first": first});
    }
    if let Some(note) = &said.git {
        says["git"] = json!(note);
    }
    let says = says.as_object().expect("an object").clone();
    if n == 0 {
        let mut v = json!({"ok": true, "changed": [], "note": "nothing to register"});
        v.as_object_mut().expect("an object").extend(says);
        return Ok(v);
    }
    let mut plan = write::records_plan();
    write::add_timed_events(ws, &mut plan, &rc.registry, &lines, &same.join("\n"))?;
    // in the answer from the beginning: a request that is repeated gets the same
    plan.says.extend(says);
    let mut v = write::finish(ws, cfg, plan, o, "resource_register", ids, None)?;
    if v["ok"] != true {
        v["would_register"] = v["registered"].take();
        v.as_object_mut().expect("an answer").remove("registered");
        if left > 0 {
            v["next"] = json!("this is the first part; after it the same call goes on with those that are left");
        }
    }
    Ok(v)
}
