//! Find files in a list, and pick some of them at random: `resource_list` with
//! `where` and `pick`. The list is the registry (a kind of `[[resources.kinds]]`)
//! or a file that something else keeps (`[[resources.catalogs]]`, read on every
//! call and never written). An answer gives the paths, not the contents.

use crate::config::{Catalog, Config, ResourceKind, ResourcesConfig};
use crate::filter::Filter;
use crate::graph::Node;
use crate::parts;
use crate::pictures::{self, Pictures, State};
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

/// Most values of a field that are named when nothing matches.
const VALUES: usize = 20;

/// Longest one of them, in characters.
const VALUE_CHARS: usize = 60;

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
pub(crate) fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    joined(root, path).filter(|p| util::is_inside(root, p))
}

/// What an answered write that is not saved yet makes of this file: None when
/// there is none, else whether the file is there after it.
fn unsaved(ws: &Workspace, waiting: &Waiting, p: &Path) -> Option<bool> {
    let name = crate::files::waits(waiting, &util::rel(&ws.root, p))?;
    Some(ws.is_file(&name))
}

/// The path under the root, unless it is on a share and the root is not: a
/// share is not asked whether it is the workspace, that alone would connect to it.
fn joined(root: &Path, path: &str) -> Option<PathBuf> {
    let p = root.join(path);
    let share = |s: &str| s.replace('\\', "/").starts_with("//");
    let other = share(&util::display_path(&p)) && !share(&util::display_path(root));
    (!other).then_some(p)
}

/// Whether the workspace has the file of an entry on this PC, to be opened now.
/// On a PC without the photos this is asked for every entry, so the cheap
/// question comes first and a folder that is not here (`folders`) is asked for once.
fn here(ws: &Workspace, waiting: &Waiting, path: &str, folders: &mut HashMap<PathBuf, bool>) -> bool {
    let Some(p) = joined(&ws.root, path) else { return false };
    let Some(folder) = p.parent() else { return false };
    if !folders.contains_key(folder) {
        folders.insert(folder.to_path_buf(), folder.is_dir());
    }
    folders[folder] && p.is_file() && util::is_inside(&ws.root, &p) && unsaved(ws, waiting, &p) != Some(false)
}

/// The fields that an answer shows. A condition takes no other one: with it a
/// caller could find out, value by value, what the answer leaves out.
fn open_fields(c: &Catalog) -> Vec<&String> {
    c.label.iter().chain(&c.owner).chain(&c.fields).collect()
}

/// The registered files of a kind, described as a list like any other.
pub(crate) fn of_kind(k: &ResourceKind) -> Catalog {
    let own = ["id", "description"].map(String::from);
    Catalog {
        name: k.name.clone(),
        file: String::new(),
        items: String::new(),
        path: "path".into(),
        owner: Some("owner".into()),
        label: None,
        fields: {
            let mut all: Vec<String> = own.into_iter().chain(k.owner_fields.iter().cloned()).chain(k.fields.iter().cloned()).collect();
            let more: Vec<String> = pictures::SHOWN.iter().map(|f| f.to_string()).filter(|f| !all.contains(f)).collect();
            all.extend(more);
            all
        },
        names: Default::default(),
    }
}

impl Catalog {
    /// The fields that `where` takes.
    pub(crate) fn open(&self) -> Vec<String> {
        std::iter::once(&self.path).chain(open_fields(self)).cloned().collect()
    }
}

/// An entry of a catalog, to be registered.
pub(crate) struct Listed {
    pub path: String,
    pub owner: Option<String>,
    pub fields: Map<String, Value>,
    pub about: Option<About>,
}

/// What a list knows of one of its pictures.
pub(crate) struct About {
    pub description: String,
    /// When and by whom it was looked at.
    seen: Option<(String, String)>,
    /// The hash of the file then.
    of: Option<String>,
}

impl About {
    /// Only what the entry itself says, not what lies around it.
    fn of(e: &Entry) -> Option<About> {
        let get = |k: &str| e.last()?.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty());
        let day = get("checked").filter(|d| util::is_date(d));
        let seen = day.zip(get("checked_by")).map(|(on, by)| (on.to_string(), by.to_string()));
        Some(About { description: get("description")?.to_string(), seen, of: get("checked_sha256").map(str::to_lowercase) })
    }

    /// The check as the registry keeps it, or the note that the description is
    /// of another file. None: nobody looked.
    pub fn checked(&self, hash: &str, bytes: u64) -> Option<Value> {
        if let Some(of) = self.of.as_ref().filter(|of| *of != hash) {
            return Some(pictures::older(of, None));
        }
        let (on, by) = self.seen.as_ref()?;
        Some(json!({"on": on, "by": by, "sha256": hash, "bytes": bytes}))
    }
}

/// What a catalog lists, with those of its values that `keep` names.
pub(crate) fn listed(ws: &Workspace, cfg: &Config, name: &str, keep: &[String]) -> Result<Vec<Listed>, String> {
    let all = cfg.resources.as_ref().map(|r| r.catalogs.as_slice()).unwrap_or_default();
    let c = all.iter().find(|c| c.name == name).ok_or_else(|| {
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        format!("there is no catalog {name:?} in [[resources.catalogs]] (there are: {})", names.join(", "))
    })?;
    let list = load(ws, &ws.unsaved(), c)?;
    let mut all = Vec::new();
    entries(&list, &c.items.split('.').collect::<Vec<_>>(), &Vec::new(), &mut all);
    if let Some(wrong) = mistakes(c, &all).into_iter().next().filter(|_| !all.iter().any(|e| field(e, &c.path).is_some())) {
        return Err(wrong);
    }
    let one = |e: &Entry| {
        let fields = keep.iter().filter_map(|k| Some((k.clone(), field(e, k)?.clone())));
        Some(Listed {
            path: util::value_str(field(e, &c.path)?),
            owner: c.owner.as_ref().and_then(|k| field(e, k)).map(util::value_str),
            fields: fields.collect(),
            about: About::of(e),
        })
    };
    Ok(all.iter().filter_map(one).collect())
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
            let mut v = json!({"absolute_path": util::slash_path(&p), "exists": unsaved.unwrap_or_else(|| p.is_file())});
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

/// The conditions of a request, once it is clear that the list has the fields.
fn conditions(c: &Catalog, r: &ResourceListReq, setting: &str) -> Result<Filter, String> {
    let filter = Filter::parse(r.filter.as_ref())?;
    let open: Vec<&String> = open_fields(c);
    // (what seogo knows of a video, in the registry only)
    let media = |k: &str| c.file.is_empty() && parts::is_media_field(k);
    if let Some(k) = filter.fields().into_iter().find(|k| *k != c.path && !open.iter().any(|o| o == k) && !media(k)) {
        let of_media = c.file.is_empty().then_some("media.seconds, media.width, media.height");
        let open = open.into_iter().map(String::as_str).chain(of_media).collect::<Vec<_>>().join(", ");
        return Err(format!("{}: where has the field {k:?}; it takes {open} (`fields` in [[{setting}]] adds others)", c.name));
    }
    Ok(filter)
}

/// The registered files of a kind that match, or a few of them at random.
fn registered(ws: &Workspace, rc: &ResourcesConfig, k: &ResourceKind, r: &ResourceListReq) -> Result<Value, String> {
    let c = of_kind(k);
    let filter = conditions(&c, r, "resources.kinds")?;
    let s = ws.snapshot()?;
    let owner = r.id.as_deref().map(|id| crate::bundle::resolve(&s.graph, id, &[]).map(|i| &s.graph.nodes[i])).transpose()?;
    let status = r.status.as_deref().unwrap_or("active");
    // a picture at random is of somebody who is here, unless one is asked for
    let there = |n: &crate::graph::Node| {
        let of = || s.graph.node(&n.get_str("owner_type"), &n.get_str("owner"));
        r.pick.is_none() || owner.is_some() || of().is_none_or(|i| crate::persona::working(&s.cfg, &s.graph.nodes[i]))
    };
    let nodes: Vec<_> = s
        .graph
        .of_type(&rc.node_type)
        .map(|(_, n)| n)
        .filter(|n| n.get_str("kind") == k.name && (status == "all" || n.get_str("status") == status))
        .filter(|n| owner.is_none_or(|o| n.get_str("owner") == o.id && n.get_str("owner_type") == o.ty))
        .filter(|n| there(n))
        .collect();
    // what the registry does not say of a file itself: its id, values of the
    // owner, and who looked at it
    let around: Vec<Map<String, Value>> = nodes
        .iter()
        .map(|n| {
            let mut m = Map::from_iter([("id".to_string(), json!(n.id))]);
            m.extend(pictures::shown(pictures::checked(n)));
            m.extend(parts::media_fields(n));
            if let Some(i) = s.graph.node(&n.get_str("owner_type"), &n.get_str("owner")) {
                m.extend(k.owner_fields.iter().filter_map(|f| Some((f.clone(), s.graph.nodes[i].fields.get(f)?.clone()))));
            }
            m
        })
        .collect();
    let all = around.iter().zip(&nodes).map(|(a, n)| vec![a, &n.fields]).collect();
    let node = |e: &Entry| s.graph.node(&rc.node_type, field(e, "id")?.as_str()?).map(|i| &s.graph.nodes[i]);
    let known = Known { pictures: Some(Pictures::new(ws, &s, rc, if r.pick.is_some() { AHEAD } else { 0 })), node: &node };
    answer((ws, &ws.unsaved()), &c, &Value::Null, all, &filter, r, None, &known)
}

/// The entries that match, or a few of them at random.
fn list(ws: &Workspace, c: &Catalog, r: &ResourceListReq) -> Result<Value, String> {
    let filter = conditions(c, r, "resources.catalogs")?;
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
    all.retain(|e| field(e, &c.path).is_some() && owner.as_ref().is_none_or(|(key, id)| field(e, key).is_some_and(|v| util::value_str(v) == *id)));
    // of a file that is registered too, the registry knows the description
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref();
    let mut by_path: HashMap<String, &Node> = HashMap::new();
    for (_, n) in rc.into_iter().flat_map(|rc| s.graph.of_type(&rc.node_type)).filter(|(_, n)| n.get_str("status") == "active") {
        by_path.insert(util::nfc(&n.get_str("path")).into_owned(), n);
    }
    let node = |e: &Entry| {
        let rel = crate::resources::relative(&ws.root, &util::value_str(field(e, &c.path)?))?;
        by_path.get(util::nfc(&rel).as_ref()).copied()
    };
    let known = Known { pictures: rc.map(|rc| Pictures::new(ws, &s, rc, if r.pick.is_some() { AHEAD } else { 0 })), node: &node };
    answer((ws, &waiting), c, &list, all, &filter, r, wrong.into_iter().next(), &known)
}

/// The values that entries have in the fields of a condition, the most frequent
/// first: what to ask for when nothing matched.
fn values(c: &Catalog, all: &[Entry], filter: &Filter) -> Value {
    let mut out = Map::new();
    for key in filter.fields().into_iter().filter(|k| *k != c.path && *k != "id" && *k != "description") {
        let mut n: std::collections::BTreeMap<String, usize> = Default::default();
        for v in all.iter().filter_map(|e| field(e, key)) {
            let each = v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice);
            each.iter().filter(|v| !v.is_null()).for_each(|v| *n.entry(util::value_str(v).chars().take(VALUE_CHARS).collect()).or_default() += 1);
        }
        let mut n: Vec<(String, usize)> = n.into_iter().collect();
        n.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let mut names: Vec<String> = n.iter().take(VALUES).map(|(v, _)| v.clone()).collect();
        if n.len() > VALUES {
            names.push(format!("... and {} more", n.len() - VALUES));
        }
        out.insert(key.into(), json!(names));
    }
    Value::Object(out)
}

/// What the registry knows of the entries.
struct Known<'s, 'f> {
    pictures: Option<Pictures<'s>>,
    node: &'f dyn Fn(&Entry) -> Option<&'s Node>,
}

/// Default `limit` for those that a text or `describe` finds: the first few.
const FOUND: usize = 10;

/// How many entries an answer has when the request does not say.
pub(crate) fn limit(r: &ResourceListReq) -> usize {
    if r.text.is_some() || r.describe.is_some() { FOUND } else { crate::server::RESOURCES }
}

/// The answer over a list. `wrong`: what does not fit in its settings.
#[allow(clippy::too_many_arguments)]
fn answer(
    (ws, waiting): (&Workspace, &Waiting),
    c: &Catalog,
    list: &Value,
    all: Vec<Entry>,
    filter: &Filter,
    r: &ResourceListReq,
    wrong: Option<String>,
    known: &Known,
) -> Result<Value, String> {
    let (mut all, others): (Vec<Entry>, Vec<Entry>) = all.into_iter().partition(|e| filter.eval(&|k| value(c, list, e, k)));
    let before = all.len();
    let picture = |e: &Entry| Some((known.pictures.as_ref()?, (known.node)(e)?));
    if let Some(text) = &r.text {
        let words = pictures::words(text);
        if words.is_empty() {
            return Err("text: give one or more words".into());
        }
        let of_list = |e: &Entry| open_fields(c).into_iter().filter_map(|k| field(e, k)).map(util::value_str).collect::<Vec<_>>().join("\n");
        all.retain(|e| match picture(e) {
            Some((p, n)) if c.file.is_empty() => p.says(n, &words),
            Some((p, n)) => p.says(n, &words) || pictures::has(&of_list(e), &words),
            None => pictures::has(&of_list(e), &words),
        });
    }
    if let Some(state) = r.describe.as_deref().map(State::parse).transpose()? {
        all.retain(|e| picture(e).is_some_and(|(p, n)| p.is(n, state)));
    }
    let mut v = json!({"matches": all.len()});
    let shown = |e: &Entry| {
        let mut v = shown(ws, c, waiting, e);
        if let Some((p, n)) = picture(e) {
            let here = v["exists"] == true;
            if c.file.is_empty() {
                p.tell(n, &mut v, here);
            } else {
                let mut known = json!({"id": n.id, "description": n.get_str("description")});
                p.tell(n, &mut known, here);
                v["registered"] = known;
            }
        }
        v
    };
    if all.is_empty() {
        v["note"] = json!(wrong.unwrap_or_else(|| {
            if before > 0 {
                format!("{before} files match `id` and `where`, but none of them `text` and `describe`")
            } else if c.file.is_empty() && others.is_empty() {
                format!("no {} is registered here (for this id and status)", c.name)
            } else if c.file.is_empty() {
                format!("{} files are registered, but none matches `where`", c.name)
            } else {
                format!("the list has entries, but none matches `id` and `where` (catalog {})", c.name)
            }
        }));
        let used = values(c, &others, filter);
        if before == 0 && !others.is_empty() && used.as_object().is_some_and(|u| !u.is_empty()) {
            v["values"] = used;
        }
    }
    v["resources"] = match r.pick {
        // only what the answer shows is looked for on the disk
        None => {
            let from = r.offset.unwrap_or(0);
            let page = from..from.saturating_add(r.limit.unwrap_or(limit(r)));
            all.iter().enumerate().map(|(i, e)| if page.contains(&i) { shown(e) } else { Value::Null }).collect()
        }
        Some(n) => {
            let picked = pick(ws, c, waiting, &all, n);
            if picked.is_empty() && !all.is_empty() {
                v["note"] = json!("none of the files that match is on this computer");
            } else if picked.len() < n && !all.is_empty() {
                v["note"] = json!(format!("only {} of the files that match are on this computer", picked.len()));
            }
            // they are opened next, from a disk that may need a while for each
            let files: Vec<PathBuf> = picked.iter().filter_map(|e| field(e, &c.path)).map(|p| ws.root.join(util::value_str(p))).collect();
            std::thread::spawn(move || read_ahead(&files));
            picked.iter().map(|e| shown(e)).collect()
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
    crate::util::shuffle(&mut owners);
    owners.iter_mut().for_each(|(_, files)| crate::util::shuffle(files));
    let mut folders = HashMap::new();
    let mut here = |e: &&Entry| here(ws, waiting, &path(e), &mut folders);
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
    out.extend(old.into_iter().map(|(_, e)| e).filter(&mut here).take(missing));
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

/// The answer of `resource_list` when its `kind` is a catalog, or when it finds
/// or picks among the registered files of a kind.
pub fn of(ws: &Workspace, r: &ResourceListReq) -> Result<Option<Value>, String> {
    let cfg = ws.config()?;
    let all = cfg.resources.as_ref().map(|r| r.catalogs.as_slice()).unwrap_or_default();
    let c = all.iter().find(|c| r.kind.as_ref() == Some(&c.name));
    if c.is_none() && r.filter.is_none() && r.pick.is_none() && r.text.is_none() && r.describe.is_none() {
        return Ok(None);
    }
    if r.pick.is_some_and(|n| n == 0 || n > MAX_PICK || r.offset.is_some() || r.limit.is_some()) {
        return Err(format!("pick: use 1 to {MAX_PICK}, without limit and offset"));
    }
    let Some(c) = c else {
        let kinds = cfg.resources.as_ref().map(|r| r.kinds.as_slice()).unwrap_or_default();
        let (Some(rc), Some(k)) = (&cfg.resources, kinds.iter().find(|k| r.kind.as_ref() == Some(&k.name))) else {
            let names: Vec<&str> = kinds.iter().map(|k| &k.name).chain(all.iter().map(|c| &c.name)).map(String::as_str).collect();
            return Err(format!("where, text, describe and pick need one kind of files as `kind` (there are: {})", names.join(", ")));
        };
        return registered(ws, rc, k, r).map(Some);
    };
    if r.status.is_some() {
        return Err("status is for registered resources, not for a catalog".into());
    }
    list(ws, c, r).map(Some)
}
