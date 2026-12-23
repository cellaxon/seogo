//! Lists of files that something else keeps (`[[resources.catalogs]]`), e.g. an
//! index of photos: `resource_list` finds entries in them and picks some at
//! random. The list is read on every call and never written; an answer gives
//! the paths, not the contents.

use crate::config::Catalog;
use crate::filter::Filter;
use crate::server::ResourceListReq;
use crate::store::Workspace;
use crate::util;
use crate::waiting::Waiting;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The last picks that are not picked again while others match.
pub const RECENT: usize = 60;

/// Most entries one call picks.
const MAX_PICK: usize = 20;

/// Most bytes that are read ahead for one answer.
pub const AHEAD: u64 = 20 * 1024 * 1024;

/// Largest list that is read.
const MAX_LIST: u64 = 64 * 1024 * 1024;

/// An entry and the objects it lies in, the innermost last.
type Entry<'a> = Vec<&'a Map<String, Value>>;

/// The paths picked lately, the newest first, for each workspace and catalog.
type Picks = HashMap<(PathBuf, String), VecDeque<String>>;

/// The entries at `at`, e.g. `people[].photos[]`: every object of the array
/// `photos` in every object of the array `people`.
fn entries<'a>(v: &'a Value, at: &[&str], over: &Entry<'a>, out: &mut Vec<Entry<'a>>) {
    let mut chain = over.clone();
    chain.extend(v.as_object());
    let Some((step, rest)) = at.split_first() else {
        if v.is_object() {
            out.push(chain);
        }
        return;
    };
    let (key, each) = step.strip_suffix("[]").map_or((*step, false), |k| (k, true));
    let Some(next) = (if key.is_empty() { Some(v) } else { v.get(key) }) else { return };
    match next.as_array().filter(|_| each) {
        Some(items) => items.iter().for_each(|x| entries(x, rest, &chain, out)),
        None if each => {}
        None => entries(next, rest, &chain, out),
    }
}

/// A field of the entry, or of the nearest object around it that has it.
fn field<'a>(e: &Entry<'a>, key: &str) -> Option<&'a Value> {
    e.iter().rev().find_map(|o| o.get(key))
}

/// The field as a condition sees it: also under its other name (`names`).
fn value(c: &Catalog, list: &Value, e: &Entry, key: &str) -> Option<Value> {
    let v = field(e, key)?;
    let other = c.names.get(key).and_then(|table| list.get(table)?.get(util::value_str(v)));
    Some(other.map_or_else(|| v.clone(), |o| json!([v, o])))
}

/// The path of an entry, when it is in the workspace.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let p = root.join(path);
    // a share is not asked whether it is the workspace: that alone would connect to it
    let share = |s: &str| s.replace('\\', "/").starts_with("//");
    let other = share(&util::display_path(&p)) && !share(&util::display_path(root));
    (!other && util::is_inside(root, &p)).then_some(p)
}

/// What an answered write that is not saved yet makes of this file: None when
/// there is none, else whether the file is there after it.
fn unsaved(ws: &Workspace, waiting: &Waiting, p: &Path) -> Option<bool> {
    let name = crate::files::waits(waiting, &util::rel(&ws.root, p))?;
    Some(ws.is_file(&name))
}

/// Whether the workspace has the file of an entry on this PC, to be opened now.
fn here(ws: &Workspace, waiting: &Waiting, path: &str) -> bool {
    inside(&ws.root, path).is_some_and(|p| p.is_file() && unsaved(ws, waiting, &p) != Some(false))
}

/// The fields that an answer shows. A condition takes no other one: with it a
/// caller could find out, value by value, what the answer leaves out.
fn open_fields(c: &Catalog) -> Vec<&String> {
    c.label.iter().chain(&c.owner).chain(&c.fields).collect()
}

/// What `workspace_types` says about a catalog.
pub(crate) fn about(c: &Catalog) -> Value {
    json!({"name": c.name, "where": open_fields(c), "call": "resource_list with kind = name"})
}

fn shown(ws: &Workspace, c: &Catalog, waiting: &Waiting, e: &Entry) -> Value {
    let path = field(e, &c.path).map(util::value_str).unwrap_or_default();
    let mut v = match inside(&ws.root, &path) {
        Some(p) => {
            let unsaved = unsaved(ws, waiting, &p);
            let mut v = json!({"absolute_path": util::display_path(&p).replace('\\', "/"), "exists": unsaved.unwrap_or_else(|| p.is_file())});
            if unsaved == Some(true) {
                v["note"] = json!(crate::write::NOT_YET);
            }
            v
        }
        None => json!({"exists": false, "note": "its path is outside the workspace"}),
    };
    for key in open_fields(c) {
        if let Some(x) = field(e, key) {
            v[key] = x.clone();
        }
    }
    v
}

/// The entries that match, or a few of them at random.
fn list(ws: &Workspace, c: &Catalog, r: &ResourceListReq) -> Result<Value, String> {
    let filter = Filter::parse(r.filter.as_ref())?;
    let open: Vec<&String> = open_fields(c);
    if let Some(k) = filter.fields().into_iter().find(|k| *k != c.path && !open.iter().any(|o| o == k)) {
        let open = open.into_iter().map(String::as_str).collect::<Vec<_>>().join(", ");
        return Err(format!("{}: where has the field {k:?}; it takes {open} (`fields` in [[resources.catalogs]] adds others)", c.name));
    }
    let owner = match (r.id.as_deref(), &c.owner) {
        (None, _) => None,
        (Some(_), None) => return Err(format!("{}: `id` needs `owner` in its [[resources.catalogs]]", c.name)),
        (Some(id), Some(key)) => {
            let s = ws.snapshot()?;
            Some((key, s.graph.nodes[crate::bundle::resolve(&s.graph, id, &[])?].id.clone()))
        }
    };
    let waiting = ws.unsaved();
    let list = load(ws, &waiting, c)?;
    let mut all = Vec::new();
    entries(&list, &c.items.split('.').collect::<Vec<_>>(), &Vec::new(), &mut all);
    let wrong = mistakes(c, &all);
    all.retain(|e| {
        field(e, &c.path).is_some()
            && owner.as_ref().is_none_or(|(key, id)| field(e, key).is_some_and(|v| util::value_str(v) == *id))
            && filter.eval(&|k| value(c, &list, e, k))
    });
    let mut v = json!({"matches": all.len()});
    if all.is_empty() {
        v["note"] = json!(wrong.into_iter().next().unwrap_or_else(|| format!("the list has entries, but none matches `id` and `where` (catalog {})", c.name)));
    }
    v["resources"] = match r.pick {
        // only what the answer shows is looked for on the disk
        None => {
            let from = r.offset.unwrap_or(0);
            let page = from..from.saturating_add(r.limit.unwrap_or(crate::server::RESOURCES));
            all.iter().enumerate().map(|(i, e)| if page.contains(&i) { shown(ws, c, &waiting, e) } else { Value::Null }).collect()
        }
        Some(n) => {
            let picked = pick(ws, c, &waiting, &all, n);
            if picked.is_empty() && !all.is_empty() {
                v["note"] = json!("none of the files that match is on this PC");
            } else if picked.len() < n && !all.is_empty() {
                v["note"] = json!(format!("only {} of the files that match are on this PC", picked.len()));
            }
            // they are opened next, from a disk that may need a while for each
            let files: Vec<PathBuf> = picked.iter().filter_map(|e| field(e, &c.path)).map(|p| ws.root.join(util::value_str(p))).collect();
            std::thread::spawn(move || read_ahead(&files));
            picked.iter().map(|e| shown(ws, c, &waiting, e)).collect()
        }
    };
    Ok(v)
}

/// The list as it is now, with an answered write that is not saved yet.
fn load(ws: &Workspace, waiting: &Waiting, c: &Catalog) -> Result<Value, String> {
    let path = crate::txn::safe_path(&ws.root, &c.file)?;
    let failed = |e: &dyn std::fmt::Display| format!("catalog {}: {} cannot be read: {e}", c.name, c.file);
    if let Some(name) = crate::files::waits(waiting, &c.file) {
        let bytes = ws.read_file(&name).map_err(|e| failed(&e))?.ok_or_else(|| failed(&"it was removed"))?;
        let text = String::from_utf8(bytes).map_err(|e| failed(&e))?;
        return parsed(c, &text);
    }
    let size = std::fs::metadata(&path).map_err(|e| failed(&e))?.len();
    if size > MAX_LIST {
        return Err(format!("catalog {}: {} is over {} MiB", c.name, c.file, MAX_LIST >> 20));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| failed(&e))?;
    parsed(c, &text)
}

fn parsed(c: &Catalog, text: &str) -> Result<Value, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("catalog {}: {}: {e}", c.name, c.file))
}

/// What in the settings of a catalog does not fit its list.
fn mistakes(c: &Catalog, all: &[Entry]) -> Vec<String> {
    let nowhere = |k: &String| !all.iter().any(|e| field(e, k).is_some());
    if all.is_empty() {
        return vec![format!("catalog {}: there is no entry at items = {:?} in {}", c.name, c.items, c.file)];
    }
    let mut out = Vec::new();
    if nowhere(&c.path) {
        out.push(format!("catalog {}: no entry in {} has the field {:?} (`path`)", c.name, c.file, c.path));
    }
    out.extend(open_fields(c).into_iter().filter(|k| nowhere(k)).map(|k| format!("catalog {}: no entry in {} has the field {k:?}", c.name, c.file)));
    out
}

/// Catalogs that cannot give what their settings say: for `seogo check`.
pub(crate) fn problems(ws: &Workspace, r: &crate::config::ResourcesConfig) -> Vec<String> {
    let waiting = ws.unsaved();
    let of = |c: &Catalog| match load(ws, &waiting, c) {
        Err(e) => vec![e],
        Ok(list) => {
            let mut all = Vec::new();
            entries(&list, &c.items.split('.').collect::<Vec<_>>(), &Vec::new(), &mut all);
            mistakes(c, &all)
        }
    };
    r.catalogs.iter().flat_map(of).collect()
}

/// `n` entries whose files are here. The owners are shuffled first and take
/// turns, so one with many files does not come more often. What was picked
/// lately comes only when nothing else is left, the oldest first.
fn pick<'a, 'b>(ws: &Workspace, c: &Catalog, waiting: &Waiting, all: &'b [Entry<'a>], n: usize) -> Vec<&'b Entry<'a>> {
    static LAST: Mutex<Option<Picks>> = Mutex::new(None);
    let path = |e: &Entry| field(e, &c.path).map(util::value_str).unwrap_or_default();
    // held to the end, so two calls at the same time do not pick the same
    let mut kept = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let recent = kept.get_or_insert_default().entry((ws.root.clone(), c.name.clone())).or_default();

    let mut old: Vec<(usize, &Entry)> = Vec::new();
    let mut owners: Vec<(String, Vec<&Entry>)> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    for e in all {
        if let Some(age) = recent.iter().position(|r| *r == path(e)) {
            old.push((age, e));
            continue;
        }
        let owner = c.owner.as_ref().and_then(|k| field(e, k)).map(util::value_str).unwrap_or_default();
        let i = *place.entry(owner.clone()).or_insert_with(|| {
            owners.push((owner, Vec::new()));
            owners.len() - 1
        });
        owners[i].1.push(e);
    }
    shuffle(&mut owners);
    owners.iter_mut().for_each(|(_, files)| shuffle(files));
    let here = |e: &&Entry| here(ws, waiting, &path(e));
    let mut out: Vec<&Entry> = Vec::new();
    while out.len() < n && !owners.is_empty() {
        owners.retain_mut(|(_, files)| {
            if out.len() < n {
                while let Some(e) = files.pop() {
                    if here(&e) {
                        out.push(e);
                        break;
                    }
                }
            }
            !files.is_empty()
        });
    }
    old.sort_by_key(|(age, _)| std::cmp::Reverse(*age));
    let missing = n - out.len();
    out.extend(old.into_iter().map(|(_, e)| e).filter(here).take(missing));
    for e in &out {
        let p = path(e);
        recent.retain(|r| *r != p);
        recent.push_front(p);
    }
    recent.truncate(RECENT);
    out
}

/// Read the files once, so the operating system has them in memory. Not
/// videos, and at most [`AHEAD`] bytes together. Returns how many it read.
pub fn read_ahead(files: &[PathBuf]) -> u64 {
    let mut done = 0;
    for f in files.iter().filter(|f| crate::files::media(&f.to_string_lossy().replace('\\', "/")) != Some("video")) {
        if std::fs::metadata(f).is_ok_and(|m| done + m.len() <= AHEAD) {
            done += std::fs::File::open(f).and_then(|mut f| std::io::copy(&mut f, &mut std::io::sink())).unwrap_or(0);
        }
    }
    done
}

fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let mut b = [0; 8];
        // without random numbers the order stays; nothing depends on it
        if getrandom::fill(&mut b).is_ok() {
            items.swap(i, (u64::from_le_bytes(b) % (i as u64 + 1)) as usize);
        }
    }
}

/// The answer of `resource_list` when its `kind` is a catalog.
pub fn of(ws: &Workspace, r: &ResourceListReq) -> Result<Option<Value>, String> {
    let cfg = ws.config()?;
    let all = cfg.resources.as_ref().map(|r| r.catalogs.as_slice()).unwrap_or_default();
    let Some(c) = all.iter().find(|c| r.kind.as_ref() == Some(&c.name)) else {
        if r.filter.is_some() || r.pick.is_some() {
            let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
            return Err(format!("where and pick need the name of a catalog as `kind` (catalogs: {})", names.join(", ")));
        }
        return Ok(None);
    };
    if r.status.is_some() {
        return Err("status is for registered resources, not for a catalog".into());
    }
    if r.pick.is_some_and(|n| n == 0 || n > MAX_PICK || r.offset.is_some() || r.limit.is_some()) {
        return Err(format!("pick: use 1 to {MAX_PICK}, without limit and offset"));
    }
    list(ws, c, r).map(Some)
}
