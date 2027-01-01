//! Another name for a person, a room or whatever else has an event log: `node_rename`.
//!
//! The number stays, so memories, photos and relations stay with them. What
//! changes is everything that says the name: the fields, the folder and the
//! names of the files in it, the texts, the registry and the memories. A name
//! is only replaced where it is certain that it is theirs ([`crate::names`]); every
//! other place is shown with its number, for a person to choose.
//!
//! The files change all at once or not at all ([`crate::txn`]). The memories may
//! be in a database, which no transaction of files can take back: they come after
//! that, one by one, and a stop in between is gone on with ([`go_on`]).

use crate::config::{Config, EventWrite, EventsDef, SourceDef, TypeDef, in_folder};
use crate::graph::{self, Node};
use crate::memory::{self, MemoryItem};
use crate::moves;
use crate::names::{self, Kind, Place, Spot, Word, Words};
use crate::perms::Caller;
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Move, Plan};
use crate::util::{self, value_str};
use crate::write::{self, Opts};
use crate::{accept, bundle, persona, private, resources};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The tool, and the gate of it.
pub const TOOL: &str = "node_rename";
/// Most who get another name at once.
const MOST: usize = 20;
/// How many lines an answer shows; `offset` goes on.
const SHOWN: usize = 50;
/// Most files in the folders of one person.
const MOST_FILES: usize = 20_000;
/// Larger texts are not changed.
const MOST_TEXT: u64 = 1 << 20;
/// Longest reading of the files before the write itself starts to count its time.
const READING: Duration = Duration::from_secs(120);
/// The source of the memory that says it; a later change of the name leaves it alone.
pub(crate) const SOURCE: &str = "rename";

#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// Exact id or current name.
    pub id: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    /// The new name. Leave it out to change only the folder or other words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The name in the name of the folder: lowercase letters, digits and `-`. You make it from the new name, in the style of the folder now, and show it to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// Old word -> new word, for every word that the first answer lists; null leaves a word as it is.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub words: Map<String, Value>,
    /// Whole new values of fields where more changes than the words.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
}

/// What is asked for.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Req {
    pub changes: Vec<Change>,
    /// Numbers of the places to change, or "all" or "none".
    pub choose: Option<Value>,
    /// Files and folders that stay as they are.
    pub skip: Vec<String>,
    /// Records of the past to change as well: "dated", or paths.
    pub past: Vec<String>,
    /// "memory": only the memories on this PC, by the last change of the name.
    pub scope: Option<String>,
    /// The user says that the other PCs are ready for it.
    pub old_pcs: bool,
    pub offset: usize,
}

/// Whether a caller may write to this group (and node type).
pub type May<'a> = &'a dyn Fn(&str, Option<&str>) -> Result<(), String>;

// ------------------------------------------------------------ who

/// A word of somebody and what it becomes.
struct Row {
    kind: Kind,
    old: String,
    /// None: somebody has to say it, or it stays (`stays`).
    new: Option<String>,
    /// The caller said it.
    said: bool,
    stays: bool,
}

struct Who<'a> {
    ty: String,
    id: String,
    t: &'a TypeDef,
    ev: &'a EventsDef,
    w: &'a EventWrite,
    name: Option<&'a str>,
    old: String,
    new: String,
    old_slug: Option<String>,
    new_slug: Option<String>,
    /// The folder now: where it lies, and its own name.
    folder: Option<(String, String)>,
    words: Vec<Row>,
    given: Map<String, Value>,
}

fn events(t: &TypeDef) -> Option<&EventsDef> {
    t.sources.iter().find_map(|s| if let SourceDef::Events(e) = s { Some(&**e) } else { None })
}

fn plain(what: &str, s: &str) -> Result<String, String> {
    let s = util::nfc(s.trim()).into_owned();
    if s.is_empty() || s.chars().count() > 100 || s.chars().any(|c| c.is_control() || matches!(c, '|' | '<' | '>')) {
        return Err(format!("{what} must be one line of 1 to 100 characters without '|', '<' and '>'"));
    }
    Ok(s)
}

fn is_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !s.starts_with('-') && !s.ends_with('-')
}

/// The `{slug}` of a folder with this name. None: the template has none, or the
/// folder is not named by it.
fn slug_in(w: &EventWrite, n: &Node, folder: &str) -> Option<String> {
    const AT: &str = "\u{1}";
    let tpl = w.folder.as_deref().filter(|t| t.contains("{slug}"))?;
    let name = util::render_template(tpl, |k| Some(if k == "slug" { AT.into() } else { n.get_str(k) }));
    let (a, b) = name.split_once(AT)?;
    folder.strip_prefix(a)?.strip_suffix(b).filter(|s| is_slug(s)).map(String::from)
}

/// The parts of a value that may be names: what stands between brackets, dots and dashes.
pub(crate) fn parts(t: &TypeDef, v: &str) -> Vec<String> {
    let mut out: Vec<String> = v.split(['(', ')', '[', ']', ',', '/', '\u{B7}', '\u{2014}', ':']).map(|p| p.trim().to_string()).collect();
    if let Some(re) = t.alias_split.as_deref().and_then(|p| util::regex(p).ok()) {
        out.extend(re.split(v).map(|p| p.trim().to_string()));
    }
    out.retain(|p| !p.is_empty());
    out
}

pub(crate) fn texts_of(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec![],
    }
}

/// The pieces of a slug, and those of a name in other letters.
fn pieces(s: &str) -> Vec<String> {
    s.split(['-', ' ']).filter(|p| !p.is_empty()).map(str::to_lowercase).collect()
}

/// Whether these words are the pieces of the slug, in any order.
fn spells(name: &str, slug: &str) -> bool {
    let (mut a, mut b) = (pieces(name), pieces(slug));
    a.sort();
    b.sort();
    a.len() > 1 && a == b
}

/// `old` in other letters (`Yun Haram`) with the pieces of the new slug in their place.
fn respell(old: &str, from: &str, to: &str) -> Option<String> {
    let (from, to) = (pieces(from), pieces(to));
    if from.len() != to.len() || from.iter().collect::<HashSet<_>>().len() != from.len() {
        return None;
    }
    let one = |w: &str| {
        let new = &to[from.iter().position(|p| *p == w.to_lowercase())?];
        Some(if w.chars().all(char::is_uppercase) {
            new.to_uppercase()
        } else if w.starts_with(char::is_uppercase) {
            new[..1].to_uppercase() + &new[1..]
        } else {
            new.clone()
        })
    };
    let words: Option<Vec<String>> = old.split(' ').filter(|w| !w.is_empty()).map(one).collect();
    Some(words?.join(" "))
}

/// The names that a node goes by: for those who keep theirs.
fn forms(cfg: &Config, n: &Node) -> Vec<String> {
    let Some(t) = cfg.types.iter().find(|t| t.name == n.ty) else { return Vec::new() };
    let mut out = Vec::new();
    out.extend(graph::name_field(t).map(|f| n.get_str(f)));
    let folder = n.get_str("_path").rsplit('/').next().unwrap_or_default().to_string();
    if let Some(slug) = events(t).and_then(|e| e.write.as_ref()).and_then(|w| slug_in(w, n, &folder)) {
        for a in &t.aliases {
            out.extend(texts_of(&n.fields.get(a).cloned().unwrap_or_default()).iter().flat_map(|v| parts(t, v)).filter(|p| spells(p, &slug)));
        }
        out.push(slug);
    }
    out.retain(|x| !x.is_empty());
    out
}

fn who<'a>(s: &'a Snapshot, c: &Change) -> Result<(usize, Who<'a>), String> {
    let types: Vec<String> = c.ty.iter().cloned().collect();
    let i = bundle::resolve_exact(&s.graph, &c.id, &types)?;
    let n = &s.graph.nodes[i];
    let t = s.cfg.types.iter().find(|t| t.name == n.ty).ok_or_else(|| format!("unknown type {}", n.ty))?;
    let ev = events(t).ok_or_else(|| format!("type {} has no event log, so its names are only in files: change those with your own tools", n.ty))?;
    let w = ev.write.as_ref().ok_or_else(|| format!("type {}: events.write is not configured", n.ty))?;
    if n.get_str(&ev.status_field) == ev.ended_value {
        return Err(format!("{} ({}) is {} now, and its log takes no change; bring it back first (node_restore)", n.label, n.id, ev.ended_value));
    }
    let name = graph::name_field(t);
    let old = name.map(|f| n.get_str(f)).filter(|v| !v.is_empty()).unwrap_or_else(|| n.label.clone());
    let new = c.name.as_deref().map_or(Ok(old.clone()), |x| plain("name", x))?;
    let path = n.get_str("_path");
    let folder = w
        .folder_field
        .as_ref()
        .filter(|_| !path.is_empty())
        .map(|_| path.rsplit_once('/').map_or((String::new(), path.clone()), |(d, f)| (d.into(), f.into())));
    let old_slug = folder.as_ref().and_then(|(_, f)| slug_in(w, n, f));
    if let Some(slug) = &c.slug {
        if !is_slug(slug) {
            return Err(format!("slug {slug:?} must be lowercase ascii letters, digits and '-'"));
        }
        if old_slug.is_none() {
            return Err(format!(
                "{} ({}): its folder has no such name to change ({}); leave slug out",
                n.label,
                n.id,
                folder.as_ref().map_or("it has none", |(_, f)| f)
            ));
        }
    }
    if old == new && c.slug.as_ref().is_none_or(|s| Some(s) == old_slug.as_ref()) && c.words.is_empty() && c.fields.is_empty() {
        return Err(format!("{} ({}): give name, slug or words: what is to change", n.label, n.id));
    }
    let who = Who {
        ty: n.ty.clone(),
        id: n.id.clone(),
        t,
        ev,
        w,
        name,
        new_slug: c.slug.clone().or_else(|| old_slug.clone().filter(|_| old == new)),
        old,
        new,
        old_slug,
        folder,
        words: Vec::new(),
        given: c.fields.clone(),
    };
    Ok((i, who))
}

/// Every word of somebody that is a name, with what it may become.
fn table(cfg: &Config, n: &Node, w: &Who, c: &Change, files: &[String]) -> Result<(Vec<Row>, Vec<String>), String> {
    let mut rows: Vec<Row> = Vec::new();
    let mut add = |kind: Kind, old: String, new: Option<String>, said: bool| {
        if !old.is_empty() && !rows.iter().any(|r| r.old == old) {
            rows.push(Row { kind, stays: new.as_ref() == Some(&old), old, new, said });
        }
    };
    let person = persona::types(cfg).contains(&n.ty) || persona::people_types(cfg).contains(&n.ty);
    add(Kind::Full, w.old.clone(), Some(w.new.clone()), true);
    if person && let Some(called) = names::called_by(&w.old) {
        let new = names::called_by(&w.new).or_else(|| (w.old == w.new).then(|| called.clone()));
        add(Kind::Given, called, new, w.old == w.new);
    }
    let slugs = w.old_slug.as_deref().map(|o| (o, w.new_slug.as_deref()));
    if let Some((old, new)) = slugs {
        add(Kind::Slug, old.into(), new.map(String::from), true);
    }
    let fields: BTreeSet<&str> = w.t.aliases.iter().map(String::as_str).chain(w.name).filter(|f| Some(*f) != w.w.folder_field.as_deref()).collect();
    let all: Vec<String> = fields.iter().flat_map(|f| texts_of(&n.fields.get(*f).cloned().unwrap_or_default())).flat_map(|v| parts(w.t, &v)).collect();
    if let Some((old, new)) = slugs {
        for p in all.iter().filter(|p| spells(p, old)) {
            add(Kind::Full, p.clone(), new.and_then(|new| respell(p, old, new)), new == Some(old));
        }
        // a piece that stands alone in the name of a file of theirs
        let (from, to) = (pieces(old), new.map(pieces));
        for (i, p) in from.iter().enumerate().filter(|(_, p)| p.len() > 1 && !p.bytes().all(|b| b.is_ascii_digit()) && **p != old) {
            let alone = |f: &String| {
                let f = f.to_lowercase().replace(old, " ");
                f.split(|c: char| !c.is_ascii_alphanumeric()).any(|x| x.trim_end_matches(|c: char| c.is_ascii_digit()) == p)
            };
            if files.iter().any(alone) {
                add(Kind::Part, p.clone(), to.as_ref().filter(|t| t.len() == from.len()).map(|t| t[i].clone()), new == Some(old));
            }
        }
    }
    // other names with an old one in them, which none of these words reaches
    let known: Vec<Word> = rows.iter().map(|r| Word { who: 0, kind: r.kind, old: r.old.clone(), new: "\u{2}".into(), shared: false }).collect();
    let known = Words::new(&known, []);
    let short: Vec<String> = rows.iter().filter(|r| r.kind == Kind::Given).map(|r| r.old.clone()).chain([w.old.clone()]).collect();
    let mut not_names = Vec::new();
    for p in all {
        let r = known.rewrite(&p, Place { of: Some(0), sure: true }, |_| false);
        if r.count == 0 && person && w.old != w.new && short.iter().any(|s| p.contains(s.as_str())) && p.chars().count() <= 40 {
            rows.push(Row { kind: Kind::Alias, old: p, new: None, said: false, stays: false });
        } else if r.count == 0 && !rows.iter().any(|x| x.old == p) && p.chars().any(char::is_alphanumeric) && !not_names.contains(&p) {
            not_names.push(p);
        }
    }
    for (old, new) in &c.words {
        let old = plain("a word", old)?;
        let new = match new {
            Value::Null => None,
            Value::String(s) => Some(plain("the new word", s)?),
            _ => return Err(format!("words: {old:?} needs a text, or null to leave it as it is")),
        };
        let i = match rows.iter().position(|r| r.old == old) {
            Some(i) => i,
            None => {
                let kind = match () {
                    _ if old.contains(' ') => Kind::Full,
                    _ if is_slug(&old) => Kind::Part,
                    _ => Kind::Alias,
                };
                not_names.retain(|p| *p != old);
                rows.push(Row { kind, old: old.clone(), new: None, said: false, stays: false });
                rows.len() - 1
            }
        };
        let r = &mut rows[i];
        if matches!(r.kind, Kind::Slug | Kind::Part) && new.as_ref().is_some_and(|n| !is_slug(n)) {
            return Err(format!("words: {old:?} is in the names of files, so the new word must be lowercase ascii letters, digits and '-'"));
        }
        if r.said && r.kind != Kind::Part && new.is_some() && r.new != new && r.new.is_some() {
            return Err(format!("words: {old:?} becomes {:?} by name or slug, not {:?}", r.new.clone().unwrap_or_default(), new.unwrap_or_default()));
        }
        (r.stays, r.said) = (new.is_none() || new.as_ref() == Some(&old), true);
        r.new = new;
    }
    Ok((rows, not_names))
}

// ------------------------------------------------------------ files

/// A folder of somebody.
struct Theirs {
    who: usize,
    from: String,
    to: String,
}

/// One file in such a folder.
struct Lies {
    who: usize,
    from: String,
    to: String,
}

/// The files under a folder, and the folders in it. A link in it is refused: what
/// it leads to is not in the folder.
pub(crate) fn walk(root: &Path, dir: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let (mut files, mut dirs, mut next) = (Vec::new(), vec![dir.to_string()], vec![dir.to_string()]);
    while let Some(d) = next.pop() {
        let path = txn::safe_path(root, &d)?;
        for e in std::fs::read_dir(&path).map_err(|e| format!("{d}: {e}"))? {
            let e = e.map_err(|e| format!("{d}: {e}"))?;
            let name = e.file_name().into_string().map_err(|_| format!("{d}: the name of a file in it is not Unicode"))?;
            let (rel, ty) = (format!("{d}/{name}"), e.file_type().map_err(|e| format!("{d}/{name}: {e}"))?);
            if ty.is_symlink() {
                return Err(format!("{rel} is a link: seogo moves no folder with a link in it; take the link away, or name the folder in `skip`"));
            }
            if ty.is_dir() {
                if name == ".git" {
                    return Err(format!("{rel}: a folder with a git repository in it is not moved; name {dir} in `skip`"));
                }
                dirs.push(rel.clone());
                next.push(rel);
            } else {
                files.push(rel);
            }
            if files.len() > MOST_FILES {
                return Err(format!("{dir} has more than {MOST_FILES} files; name it in `skip`"));
            }
        }
    }
    files.sort();
    dirs.sort();
    Ok((files, dirs))
}

/// Whether a name begins with a date.
fn dated_name(name: &str) -> bool {
    util::regex(r"^(19|20)\d\d(-(0[1-9]|1[0-2])|(0[1-9]|1[0-2])([0-2]\d|3[01]))([^0-9]|$)").is_ok_and(|re| re.is_match(name))
}

/// Whether a file or folder in the folder of somebody keeps its name whatever is in it: a
/// hidden one, and a record of the past. `rel`: its path in that folder.
fn keeps_name(rel: &str, file: bool) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.starts_with('.') || if file { crate::files::media(name).is_none() && dated(rel, None) } else { dated_name(name) }
}

/// The new path of a file in the folder of `who`, where nobody is asked.
pub(crate) fn inside(words: &Words, who: usize, rel: &str, skip: impl Fn(&str) -> bool) -> String {
    let ends = rel.match_indices('/').map(|(i, _)| (i, false)).chain([(rel.len(), true)]);
    let new = ends.map(|(end, file)| {
        let path = &rel[..end];
        let name = path.rsplit('/').next().unwrap_or(path);
        if keeps_name(path, file) || skip(path) { name.to_string() } else { names::file_name(words, name, who).0 }
    });
    new.collect::<Vec<_>>().join("/")
}

/// A record of the past: a date is how its name or that of a folder of it begins,
/// or it says `date` at its top.
pub(crate) fn dated(path: &str, text: Option<&str>) -> bool {
    path.split('/').any(dated_name) || text.and_then(|t| crate::wiki::front_field(t, "date")).is_some_and(|d| !d.trim().is_empty())
}

/// The folders of each: their own, and those of their registered files.
fn folders(s: &Snapshot, ws: &Workspace, all: &[(usize, Who)], skip: &dyn Fn(&str) -> bool) -> Vec<Theirs> {
    let mut out: Vec<Theirs> = Vec::new();
    let rc = s.cfg.resources.as_ref();
    let files: Vec<&Node> = rc.iter().flat_map(|rc| s.graph.of_type(&rc.node_type)).map(|(_, n)| n).collect();
    for (k, (i, w)) in all.iter().enumerate() {
        let n = &s.graph.nodes[*i];
        let mut add = |from: String, name: &str| {
            let to = from.rsplit_once('/').map_or(name.to_string(), |(d, _)| format!("{d}/{name}"));
            if !skip(&from) && !out.iter().any(|t| in_folder(&from, &t.from)) && ws.root.join(&from).is_dir() {
                out.push(Theirs { who: k, from, to });
            }
        };
        let new_folder = w.folder.as_ref().map(|(d, f)| (d, f, new_folder(w, n)));
        if let Some((d, f, new)) = &new_folder {
            add(if d.is_empty() { f.to_string() } else { format!("{d}/{f}") }, new);
        }
        // what a folder of theirs may be called: folder, slug, name, id
        let names: Vec<(String, String)> = [
            new_folder.as_ref().map(|(_, f, new)| (f.to_string(), new.clone())),
            w.old_slug.clone().zip(w.new_slug.clone().or(w.old_slug.clone())),
            Some((w.old.clone(), w.new.clone())),
            Some((w.id.clone(), w.id.clone())),
        ]
        .into_iter()
        .flatten()
        .collect();
        let of = |n: &&&Node| n.get_str("owner") == w.id && n.get_str("owner_type") == w.ty;
        let mut above: BTreeSet<String> = BTreeSet::new();
        for (f, mine) in files.iter().filter(|n| n.get_str("owner_type") == w.ty).flat_map(|n| crate::parts::paths_of(n).into_iter().map(move |p| (p, of(&n))))
        {
            let dirs: Vec<&str> = f.split('/').collect();
            for at in 1..dirs.len() {
                let folder = dirs[..at].join("/");
                let theirs = |x: &str| if mine { names.iter().any(|(o, _)| o == x) } else { all.iter().any(|(_, o)| o.id == x) || owner_folder(s, &w.ty, x) };
                if theirs(dirs[at - 1]) {
                    if mine {
                        let new = &names.iter().find(|(o, _)| o == dirs[at - 1]).unwrap().1;
                        add(folder, new);
                    } else {
                        above.insert(dirs[..at - 1].join("/"));
                    }
                    break;
                }
            }
        }
        // where the photos of the others are, there may be some of this one that nobody registered
        for d in above {
            for (old, new) in &names {
                add(if d.is_empty() { old.clone() } else { format!("{d}/{old}") }, new);
            }
        }
    }
    out
}

/// A folder goes only to a place that is nobody's. In a folder without a number nobody could
/// tell afterwards whose the photos are, and another PC that finds those of somebody before
/// in it would mix them.
fn free_folders(root: &Path, all: &[(usize, Who)], theirs: &[Theirs], sure: bool) -> Result<(), String> {
    let low = |p: &str| p.to_lowercase();
    for t in theirs.iter().filter(|t| low(&t.from) != low(&t.to)) {
        let me = &all[t.who].1;
        if let Some(o) = theirs.iter().find(|o| o.who != t.who && low(&o.from) == low(&t.to)) {
            let other = &all[o.who].1;
            return Err(format!(
                "{} of {} ({}) would become {}, which {} ({}) has until this change. There is no number in this name, so the other computers could not tell whose photos are in it. Do it one after the other: first give {} another folder name (`slug`), one that nobody has, and let every computer sync; then change {}. Or name the folder in `skip`. Nothing was written",
                t.from, me.old, me.id, t.to, other.old, other.id, other.old, me.old
            ));
        }
        if std::fs::symlink_metadata(root.join(&t.to)).is_ok() && walk(root, &t.to).map_or(true, |(files, _)| !files.is_empty()) {
            return Err(format!(
                "{} is there already and has files in it, and {} of {} ({}) would be mixed with them. Look whose they are and move them away, take another `slug`, or name {} in `skip`; nothing was written",
                t.to, t.from, me.old, me.id, t.from
            ));
        }
        if let Some((node, at)) = moves::had_by_another(root, &format!("{}:{}", me.ty, me.id), &t.to)
            && !sure
            && !moves::settled_everywhere(root, &at)
        {
            let (ty, id) = node.split_once(':').unwrap_or(("", &node));
            return Err(format!(
                "{} was the folder of {ty} {id} until {}. A computer that did not receive that change yet still has their photos in it, and would mix them with those of {} ({}). Let every computer sync first, this one too. When the user says that all of them did, call again with old_pcs = true; nothing was written",
                t.to,
                at.get(..10).unwrap_or(&at),
                me.old,
                me.id
            ));
        }
    }
    Ok(())
}

/// Whether somebody of this type has a folder with this name, or it is their name.
fn owner_folder(s: &Snapshot, ty: &str, name: &str) -> bool {
    s.graph.of_type(ty).any(|(_, n)| {
        let path = n.get_str("_path");
        n.id == name || (!path.is_empty() && path.rsplit('/').next() == Some(name)) || forms(&s.cfg, n).iter().any(|f| f == name)
    })
}

fn new_folder(w: &Who, n: &Node) -> String {
    let old = w.folder.as_ref().map(|(_, f)| f.clone()).unwrap_or_default();
    let (Some(tpl), Some(was), Some(slug)) = (&w.w.folder, &w.old_slug, &w.new_slug) else { return old };
    if was == slug {
        return old;
    }
    util::render_template(tpl, |k| match k {
        "slug" => Some(slug.clone()),
        k if Some(k) == w.name => Some(w.new.clone()),
        k => Some(value_str(w.given.get(k).unwrap_or(&n.get(k).unwrap_or_default()))),
    })
}

// ------------------------------------------------------------ asking

enum Choose {
    Some(BTreeSet<usize>),
    All,
}

impl Choose {
    fn of(v: Option<&Value>) -> Result<Choose, String> {
        let number = |v: &Value| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()).map(|n| n as usize);
        let bad = || "choose must be a list of the numbers shown, or \"all\" or \"none\"".to_string();
        Ok(match v {
            None | Some(Value::Null) => Choose::Some(BTreeSet::new()),
            Some(Value::String(s)) if s == "all" => Choose::All,
            Some(Value::String(s)) if s == "none" => Choose::Some(BTreeSet::new()),
            Some(Value::Array(a)) => Choose::Some(a.iter().map(number).collect::<Option<_>>().ok_or_else(bad)?),
            Some(v) => Choose::Some([number(v).ok_or_else(bad)?].into()),
        })
    }
}

/// Numbers the places that are not certain, in the order they are looked at.
struct Asked {
    choose: Choose,
    n: usize,
    shown: Vec<Value>,
    left: usize,
}

impl Asked {
    fn ask(&mut self, place: Value, s: &Spot) -> bool {
        self.n += 1;
        let yes = match &self.choose {
            Choose::All => true,
            Choose::Some(c) => c.contains(&self.n),
        };
        let mut v = place;
        v["n"] = json!(self.n);
        v["before"] = json!(cut(&s.before));
        v["after"] = json!(cut(&s.after));
        v["why"] = json!(s.why);
        v["chosen"] = json!(yes);
        self.shown.push(v);
        self.left += usize::from(!yes);
        yes
    }
}

fn cut(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= 200 { s.into() } else { s.chars().take(200).chain(['\u{2026}']).collect() }
}

// ------------------------------------------------------------ the plan

/// Hashes of files that did not change since.
#[derive(Default)]
struct Hashed(RefCell<HashMap<Seen, String>>);

/// A file as it was then: path, length, time.
type Seen = (String, u64, Option<SystemTime>);

impl Hashed {
    fn of(&self, root: &Path, rel: &str) -> Result<String, String> {
        let path = txn::safe_path(root, rel)?;
        let m = std::fs::metadata(&path).map_err(|e| format!("{rel}: {e}"))?;
        let key = (rel.to_string(), m.len(), m.modified().ok());
        if let Some(h) = self.0.borrow().get(&key) {
            return Ok(h.clone());
        }
        let h = txn::sha256_file(&path, u64::MAX)?.0;
        self.0.borrow_mut().insert(key, h.clone());
        Ok(h)
    }
}

/// A memory with the new words.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Edit {
    pub id: String,
    pub owner: String,
    /// The text it must still have.
    pub before: String,
    pub text: String,
}

/// A memory that becomes the version of a backup, which is the later one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Swap {
    pub before: MemoryItem,
    pub after: MemoryItem,
}

/// Which write left a [`Rest`]. A file without this is from 0.5.0, which knows only a change of a
/// name; it finishes what a pack leaves in the same way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum After {
    #[default]
    Rename,
    /// A pack came in ([`crate::pack::import`]).
    Pack,
    /// People came back from a backup ([`crate::backup::people`]).
    Backup,
}

impl After {
    /// Why its memories are archived when it is undone.
    pub fn undone(self) -> &'static str {
        match self {
            After::Rename => "the change of the name was undone",
            After::Pack => "taking in the pack was undone",
            After::Backup => "bringing it back from the backup was undone",
        }
    }

    /// It brings new memories, and what somebody writes into them since is theirs.
    pub fn brings(self) -> bool {
        self != After::Rename
    }
}

/// What is to be done once the files are in place ([`txn::aside`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rest {
    pub after: After,
    pub record: Option<moves::Record>,
    pub edits: Vec<Edit>,
    pub facts: Vec<MemoryItem>,
    pub swaps: Vec<Swap>,
    /// Of an undo: memories that are archived.
    pub forget: Vec<MemoryItem>,
    /// Lists of people that a script may make again, and what a caller has to be
    /// allowed to write: for whoever undoes it.
    pub lists: Vec<String>,
    pub needs: Vec<(String, Option<String>)>,
    pub role: String,
    pub room: String,
    pub actor: String,
    pub tool: String,
}

impl Rest {
    pub fn caller(&self) -> Caller {
        Caller { role: self.role.clone(), room: self.room.clone(), actor: self.actor.clone() }
    }

    /// What undoes it.
    fn reversed(&self, root: &Path, o: &Caller) -> Rest {
        let back = |r: &moves::Record| {
            let words = r.words.iter().map(|w| Word { old: w.new.clone(), new: w.old.clone(), ..w.clone() }).collect();
            moves::Record::new(root, r.nodes.clone(), r.rooms.clone(), words, r.folders.iter().map(moves::Folder::turned).collect())
        };
        Rest {
            record: self.record.as_ref().map(back),
            edits: self.edits.iter().map(|e| Edit { before: e.text.clone(), text: e.before.clone(), ..e.clone() }).collect(),
            after: self.after,
            facts: self.forget.clone(),
            swaps: self.swaps.iter().map(|s| Swap { before: s.after.clone(), after: s.before.clone() }).collect(),
            forget: self.facts.clone(),
            lists: self.lists.clone(),
            needs: self.needs.clone(),
            role: o.role.clone(),
            room: o.room.clone(),
            actor: o.actor.clone(),
            tool: crate::undo::TOOL.into(),
        }
    }
}

fn turned(m: &Move) -> Move {
    Move { from: m.to.clone(), to: m.from.clone() }
}

#[derive(Default)]
struct Kept(BTreeMap<&'static str, BTreeSet<String>>);

impl Kept {
    fn add(&mut self, why: &'static str, what: impl Into<String>) {
        self.0.entry(why).or_default().insert(what.into());
    }
    fn json(&self) -> Value {
        let one = |(why, all): (&&str, &BTreeSet<String>)| json!({"why": why, "count": all.len(), "first": all.iter().take(10).collect::<Vec<_>>()});
        self.0.iter().map(one).collect()
    }
}

const PAST: &str = "a record of the past (its name or its top has a date); `past` takes it in";
const READ_ONLY: &str = "a page that the settings keep read-only";
const RAW: &str = "a source of the wiki, kept as it came";
const SKIPPED: &str = "named in skip";
const NO_TEXT: &str = "no UTF-8 text, or larger than 1 MB";
const GENERATED: &str = "made by a program; make it again afterwards";
const RECORDS: &str = "records that something else keeps; seogo does not write such a file";
const PROTECTED: &str = "protected by the settings";
const ENDED: &str = "the fields of somebody who is not active; their log takes no change";

struct Made {
    plan: Plan,
    rest: Rest,
    shown: Value,
    /// What still has to be said before there is a code.
    open: Vec<String>,
    needs: BTreeSet<(String, Option<String>)>,
}

/// A text: whose folder it lies in, where it goes, and the type and name of the document it is.
type Job = (Option<usize>, String, Option<(String, String)>);

fn small_text(root: &Path, rel: &str) -> Result<Option<String>, String> {
    if crate::files::media(rel).is_some() {
        return Ok(None);
    }
    let path = txn::safe_path(root, rel)?;
    if std::fs::metadata(&path).map_err(|e| format!("{rel}: {e}"))?.len() > MOST_TEXT {
        return Ok(None);
    }
    let b = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
    Ok(String::from_utf8(b).ok().filter(|t| !t.contains('\0')))
}

/// The lines that a check compares with a field: every name in them is replaced.
fn compared(cfg: &Config, ty: &str, doc: &str, text: &str) -> HashSet<usize> {
    let mut out = HashSet::new();
    let of = |e: &crate::config::ExtractDef| e.doc.as_deref().is_none_or(|d| d == doc);
    let all = cfg.types.iter().filter(|t| t.name == ty).flat_map(|t| &t.sources).flat_map(|s| match s {
        SourceDef::Dirs { extract, .. } | SourceDef::Files { extract, .. } => extract.as_slice(),
        _ => &[],
    });
    for e in all.filter(|e| of(e)) {
        let Ok(re) = regex::RegexBuilder::new(&e.pattern).multi_line(true).build() else { continue };
        for m in re.captures_iter(text).filter_map(|c| c.get(1)) {
            out.insert(text[..m.start()].matches('\n').count() + 1);
        }
    }
    out
}

#[allow(clippy::too_many_lines)]
fn make(ws: &Workspace, s: &Snapshot, r: &Req, o: &Opts, hashed: &Hashed) -> Result<Made, String> {
    let cfg = &s.cfg;
    let root = ws.root.as_path();
    let mut all: Vec<(usize, Who)> = r.changes.iter().map(|c| who(s, c)).collect::<Result<_, _>>()?;
    for (k, (i, w)) in all.iter().enumerate() {
        if all[..k].iter().any(|(j, _)| i == j) {
            return Err(format!("{} {} is in changes twice", w.ty, w.id));
        }
    }
    rooms_of_grants(cfg, &all)?;
    let folded: Vec<String> = r.skip.iter().map(|p| crate::files::fold(p.trim_end_matches('/'))).collect();
    let skip = |p: &str| folded.iter().any(|x| in_folder(&crate::files::fold(p), x));

    // the folders, and which words are in the names of their files
    let theirs = folders(s, ws, &all, &skip);
    free_folders(root, &all, &theirs, r.old_pcs)?;
    let mut trees = Vec::new();
    for t in &theirs {
        trees.push(walk(root, &t.from)?);
    }
    let mut not_names = Vec::new();
    for (k, c) in r.changes.iter().enumerate() {
        let inner = theirs.iter().zip(&trees).filter(|(t, _)| t.who == k);
        let inside: Vec<String> =
            inner.flat_map(|(t, (files, dirs))| files.iter().chain(dirs).filter_map(|f| f.strip_prefix(&t.from)).map(String::from)).collect();
        let (i, w) = &all[k];
        let (rows, others) = table(cfg, &s.graph.nodes[*i], w, c, &inside)?;
        all[k].1.words = rows;
        not_names.push(others);
    }
    let renamed: HashSet<usize> = all.iter().map(|(i, _)| *i).collect();
    let person = |ty: &String| persona::people_types(cfg).contains(ty) || all.iter().any(|(_, w)| w.ty == *ty);
    let same = |k: usize, r: &Row| {
        s.graph.nodes.iter().enumerate().filter(|(i, n)| *i != all[k].0 && person(&n.ty)).any(|(i, n)| {
            let f = cfg.types.iter().find(|t| t.name == n.ty).and_then(graph::name_field).map(|f| n.get_str(f)).unwrap_or_default();
            f == r.old || names::called_by(&f).as_ref() == Some(&r.old) || s.graph.former_names(i).contains(&r.old)
        })
    };
    let mut words: Vec<Word> = Vec::new();
    for (k, (_, w)) in all.iter().enumerate() {
        for row in w.words.iter().filter(|r| !r.stays) {
            let Some(new) = &row.new else { continue };
            let shared = !matches!(row.kind, Kind::Slug | Kind::Part) && same(k, row);
            words.push(Word { who: k, kind: row.kind, old: row.old.clone(), new: new.clone(), shared });
        }
    }
    let mine = Words::new(&words, []);
    // the names of everybody else, and of what is named after them
    let mut others: Vec<String> = Vec::new();
    let mut after_them = Vec::new();
    for (i, n) in s.graph.nodes.iter().enumerate().filter(|(i, _)| !renamed.contains(i)) {
        if person(&n.ty) {
            others.extend(forms(cfg, n));
            continue;
        }
        let Some(t) = cfg.types.iter().find(|t| t.name == n.ty) else { continue };
        let name = graph::name_field(t).map(|f| n.get_str(f)).unwrap_or_default();
        if name.is_empty() || name.chars().count() > 80 || !mine.may_be_in(&name) || events(t).is_none() {
            continue;
        }
        let new = mine.rewrite(&name, Place { of: None, sure: true }, |_| false);
        if new.count > 0 {
            after_them.push(json!({"type": n.ty, "id": n.id, "name": name, "could_be": new.text}));
            others.push(name);
        }
        let _ = i;
    }
    // a path that stays is no place for a new word
    others.extend(r.skip.iter().map(|p| p.trim_end_matches('/').to_string()).filter(|p| p.contains('/')));
    let words_all = words.clone();
    let words = Words::new(&words, others);

    let mut asked = Asked { choose: Choose::of(r.choose.as_ref())?, n: 0, shown: Vec::new(), left: 0 };
    let mut plan = Plan { later: Some(txn::Later { records: true, ..Default::default() }), ..Default::default() };
    let mut kept = Kept::default();
    let mut read = Vec::new();
    let mut needs: BTreeSet<(String, Option<String>)> = all.iter().map(|(_, w)| ("persona".to_string(), Some(w.ty.clone()))).collect();

    // (one that is as bad already is no worse with another name in it)
    let fits = |old: &str, new: &str| -> Result<(), String> {
        txn::portable_name(new)?;
        match txn::not_on_windows(new).filter(|_| txn::not_on_windows(old).is_none()) {
            Some(why) => Err(format!("{new:?} is no name for a file on Windows: {why}")),
            None => Ok(()),
        }
    };
    // ---- where every file goes
    let mut lies: Vec<Lies> = Vec::new();
    let mut shown_folders = Vec::new();
    for (t, (files, dirs)) in theirs.iter().zip(&trees) {
        if t.from != t.to {
            let last = |p: &str| p.rsplit('/').next().unwrap_or_default().to_string();
            fits(&last(&t.from), &last(&t.to))?;
        }
        let w = &all[t.who].1;
        let own = w.folder.as_ref().is_some_and(|(d, f)| t.from == if d.is_empty() { f.clone() } else { format!("{d}/{f}") });
        let docs: HashSet<&str> =
            w.t.sources.iter().flat_map(|s| if let SourceDef::Dirs { docs, .. } = s { docs.as_slice() } else { &[] }).map(String::as_str).collect();
        let mut places: HashMap<String, String> = HashMap::from([(t.from.clone(), t.to.clone())]);
        let mut inside = 0;
        for (path, file) in dirs.iter().map(|d| (d, false)).chain(files.iter().map(|f| (f, true))) {
            if places.contains_key(path) {
                continue;
            }
            let (dir, name) = path.rsplit_once('/').unwrap();
            let rel = &path[t.from.len() + 1..];
            let stays = keeps_name(rel, file) || skip(path) || (own && docs.contains(rel));
            let new = if stays {
                name.to_string()
            } else {
                let place = Place { of: Some(t.who), sure: true };
                words.rewrite(name, place, |spot| asked.ask(json!({"file": path}), spot)).text
            };
            fits(name, &new)?;
            inside += usize::from(new != name);
            let to = format!("{}/{new}", places[dir]);
            if file {
                lies.push(Lies { who: t.who, from: path.clone(), to });
            } else {
                places.insert(path.clone(), to);
            }
        }
        if t.from != t.to || inside > 0 {
            shown_folders.push(json!({"from": t.from, "to": t.to, "files": files.len(), "renamed_inside": inside}));
            // (a folder that keeps its name does not go)
            let go = |d: &&String| places[*d] != **d;
            plan.moving.old_dirs.extend(dirs.iter().filter(go).cloned());
            plan.moving.new_dirs.extend(dirs.iter().filter(go).map(|d| places[d].clone()));
        }
    }
    let leaving: HashSet<&str> = lies.iter().filter(|l| l.from != l.to).map(|l| l.from.as_str()).collect();
    let mut taken: HashMap<String, &str> = HashMap::new();
    for l in &lies {
        if let Some(other) = taken.insert(l.to.to_lowercase(), &l.from) {
            return Err(format!("{} and {other} would both become {}; name one of them in `skip`, or give other words", l.from, l.to));
        }
        if l.from != l.to && !leaving.contains(l.to.as_str()) && root.join(&l.to).exists() && l.from.to_lowercase() != l.to.to_lowercase() {
            return Err(format!("{} is there already, and {} would take its place; nothing was written", l.to, l.from));
        }
    }

    // ---- the event logs
    let protected = write::protected_paths(ws, cfg);
    let mut fields_shown = Vec::new();
    let mut former: Vec<Vec<String>> = Vec::new();
    let mut new_fields: HashMap<usize, Map<String, Value>> = HashMap::new();
    for (k, (i, w)) in all.iter().enumerate() {
        let n = &s.graph.nodes[*i];
        let (records, _) = graph::replay(cfg, root, w.t, w.ev)?;
        let now = records.into_iter().find(|(id, _)| *id == w.id).map(|(_, f)| f).unwrap_or_default();
        let mut new = Map::new();
        for (f, v) in now.iter().filter(|(f, _)| !f.starts_with('_') && **f != w.ev.key && **f != w.ev.status_field && Some(*f) != w.w.folder_field.as_ref()) {
            let place = Place { of: Some(k), sure: true };
            let mut one = |t: &str| words.rewrite(t, place, |spot| asked.ask(json!({"type": w.ty, "id": w.id, "field": f}), spot)).text;
            let after = match v {
                _ if w.given.contains_key(f) => continue,
                Value::String(_) if Some(f.as_str()) == w.name => json!(w.new),
                Value::String(t) => json!(one(t)),
                Value::Array(a) => a.iter().map(|x| x.as_str().map_or(x.clone(), |t| json!(one(t)))).collect(),
                _ => continue,
            };
            if after != *v {
                new.insert(f.clone(), after);
            }
        }
        new.extend(w.given.iter().filter(|(f, v)| now.get(*f) != Some(*v)).map(|(f, v)| (f.clone(), v.clone())));
        write::check_event_fields(w.ev, w.w, &new).map_err(|e| format!("{} {}: {e}; give the whole new value in `fields`", w.ty, w.id))?;
        for v in new.values().flat_map(texts_of) {
            crate::secrets::refuse_secrets(&v, &cfg.settings)?;
        }
        for (f, v) in &new {
            fields_shown.push(json!({"type": w.ty, "id": w.id, "field": f, "before": now.get(f), "after": v}));
        }
        if let (Some(ff), Some((d, f))) = (&w.w.folder_field, &w.folder) {
            let folder = new_folder(w, n);
            let path = if d.is_empty() { f.clone() } else { format!("{d}/{f}") };
            if folder != *f && !skip(&path) {
                fields_shown.push(json!({"type": w.ty, "id": w.id, "field": ff, "before": f, "after": folder}));
                new.insert(ff.clone(), json!(folder));
            }
        }
        let old: Vec<String> = words_all.iter().filter(|x| x.who == k).map(|x| x.old.clone()).collect();
        if new.is_empty() && old.is_empty() {
            former.push(old);
            continue;
        }
        new_fields.insert(*i, new.clone());
        new.insert(graph::FORMER.into(), json!(old));
        former.push(old);
        let e = write::event(&mut plan, w.ev, &write::today(cfg), &w.w.update, &w.id, new);
        write::add_event(ws, &mut plan, &w.ev.path, &write::event_line(&e))?;
    }
    for t in &cfg.types {
        let Some(ev) = events(t) else { continue };
        let (records, _) = graph::replay(cfg, root, t, ev)?;
        for (id, now) in records {
            if all.iter().any(|(_, w)| w.ty == t.name && w.id == id) || !mine.may_be_in(&json!(now).to_string()) {
                continue;
            }
            let Some(w) = &ev.write else { continue };
            let mut new = Map::new();
            for (f, v) in now
                .iter()
                .filter(|(f, _)| !f.starts_with('_') && **f != ev.key && Some(f.as_str()) != graph::name_field(t) && Some(*f) != w.folder_field.as_ref())
            {
                let mut one = |x: &str| words.rewrite(x, Place::default(), |spot| asked.ask(json!({"type": t.name, "id": id, "field": f}), spot)).text;
                let after = match v {
                    Value::String(x) => json!(one(x)),
                    Value::Array(a) => a.iter().map(|x| x.as_str().map_or(x.clone(), |t| json!(one(t)))).collect(),
                    _ => continue,
                };
                if after != *v {
                    new.insert(f.clone(), after);
                }
            }
            if new.is_empty() {
                continue;
            }
            if value_str(now.get(&ev.status_field).unwrap_or(&Value::Null)) == ev.ended_value {
                kept.add(ENDED, format!("{} {id}", t.name));
                continue;
            }
            write::check_event_fields(ev, w, &new).map_err(|e| format!("{} {id}: {e}", t.name))?;
            for (f, v) in &new {
                fields_shown.push(json!({"type": t.name, "id": id, "field": f, "before": now.get(f), "after": v}));
            }
            needs.insert(("persona".into(), Some(t.name.clone())));
            if let Some(i) = s.graph.node(&t.name, &id) {
                new_fields.insert(i, new.clone());
            }
            let e = write::event(&mut plan, ev, &write::today(cfg), &w.update, &id, new);
            write::add_event(ws, &mut plan, &ev.path, &write::event_line(&e))?;
        }
    }

    // ---- the registry
    let goes: HashMap<&str, &str> = lies.iter().filter(|l| l.from != l.to).map(|l| (l.from.as_str(), l.to.as_str())).collect();
    let mut registered = 0;
    if let Some(rc) = &cfg.resources {
        let (mut lines, mut known) = (Vec::new(), Vec::new());
        for (_, n) in s.graph.of_type(&rc.node_type).filter(|(_, n)| n.get_str("status") != "purged") {
            let mut e = Map::new();
            let path = n.get_str("path");
            // (a file that is not on this PC goes with its folder too)
            let to = |path: &str| goes.get(path).map(|t| t.to_string()).or_else(|| gone_with(&theirs, &words, path, &skip));
            if let Some(to) = to(&path).filter(|t| *t != path) {
                e.insert("path".into(), json!(to));
            }
            if let Some(parts) = crate::parts::moved(n, to) {
                e.insert(crate::parts::PARTS.into(), parts);
            }
            let owner = all.iter().position(|(_, w)| n.get_str("owner") == w.id && n.get_str("owner_type") == w.ty);
            let about = n.get_str("description");
            let new = words.rewrite(&about, Place { of: owner, sure: false }, |spot| asked.ask(json!({"resource": n.id, "field": "description"}), spot));
            if new.count > 0 {
                e.insert("description".into(), json!(new.text));
            }
            if e.is_empty() {
                continue;
            }
            let (date, at) = resources::after(s, [&n.id]);
            let mut line = json!({"date": date, "recorded": at, "op": "update", "id": n.id}).as_object().unwrap().clone();
            line.extend(e);
            lines.push(write::event_line(&line));
            line.insert("recorded".into(), json!(""));
            known.push(write::event_line(&line));
        }
        registered = lines.len();
        if !lines.is_empty() {
            needs.insert(("resource".into(), None));
            write::add_timed_events(ws, &mut plan, &rc.registry, &lines, &known.join("\n"))?;
        }
    }

    // ---- the texts
    let mut jobs: BTreeMap<String, Job> = BTreeMap::new();
    for l in &lies {
        jobs.insert(l.from.clone(), (Some(l.who), l.to.clone(), None));
    }
    let closed: HashSet<&str> = cfg.types.iter().filter_map(events).map(|e| e.path.as_str()).chain(cfg.resources.iter().map(|r| r.registry.as_str())).collect();
    let memory = cfg.memory.as_ref().map(|m| m.node_type.clone());
    // in the documents of somebody who keeps the name it is theirs
    let mut theirs_in: HashMap<&str, usize> = HashMap::new();
    for (i, n) in s.graph.nodes.iter().enumerate().filter(|(_, n)| memory.as_ref() != Some(&n.ty)) {
        for d in n.docs.iter().filter(|d| !d.path.is_empty()) {
            if person(&n.ty) && !renamed.contains(&i) {
                theirs_in.insert(d.path.as_str(), i);
            }
            let e = jobs.entry(d.path.clone()).or_insert_with(|| (None, d.path.clone(), None));
            e.2 = Some((n.ty.clone(), d.name.clone()));
        }
    }
    for f in open_files(ws, cfg)? {
        jobs.entry(f.clone()).or_insert((None, f, None));
    }
    let past = |p: &str| r.past.iter().any(|x| x == "dated" || in_folder(p, x.trim_end_matches('/')));
    let everybody: Vec<String> =
        s.graph.nodes.iter().filter(|n| persona::people_types(cfg).contains(&n.ty)).filter_map(|n| forms(cfg, n).into_iter().next()).collect();
    let (mut shown_texts, mut lines_shown, mut lists, mut wiki) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // (from, to, text before, text after)
    let mut puts: Vec<(String, String, String, String)> = Vec::new();
    let mut moved: Vec<Move> = Vec::new();
    // (an SVG that a picture was drawn from is no text of the folder: it stays as it is registered)
    let sources = crate::parts::sources(s);
    for (path, (of, to, doc)) in &jobs {
        let goes = path != to;
        let mut stay = |why: &'static str, kept: &mut Kept| {
            kept.add(why, path.clone());
            if goes {
                moved.push(Move { from: path.clone(), to: to.clone() });
            }
        };
        if closed.contains(path.as_str()) || cfg.wiki.as_ref().is_some_and(|w| w.log.as_ref() == Some(path)) {
            continue;
        }
        let picture = crate::files::media(path).is_some() || sources.contains(path);
        let text = if picture { None } else { small_text(root, path).or_else(|e| if goes { Err(e) } else { Ok(None) })? };
        let Some(text) = text else {
            if goes {
                moved.push(Move { from: path.clone(), to: to.clone() });
            } else if !picture && root.join(path).is_file() {
                kept.add(NO_TEXT, path.clone());
            }
            continue;
        };
        let has = words.may_be_in(&text) || words.may_be_in(&util::nfc(&text));
        if !has {
            if goes {
                moved.push(Move { from: path.clone(), to: to.clone() });
            }
            continue;
        }
        // whether there is anything at all, before it is said that it stays
        let any = words.rewrite(&text, Place { of: *of, sure: false }, |_| true).count > 0;
        if !any {
            if goes {
                moved.push(Move { from: path.clone(), to: to.clone() });
            }
            continue;
        }
        let page = cfg.wiki.as_ref().filter(|_| crate::wiki::is_page(cfg, path));
        let raw = cfg.wiki.as_ref().and_then(|w| w.raw_dir.as_deref()).is_some_and(|d| in_folder(path, d.trim_end_matches('/')));
        let rel = theirs.iter().find_map(|t| path.strip_prefix(&t.from)?.strip_prefix('/')).unwrap_or(path);
        if skip(path) {
            stay(SKIPPED, &mut kept);
            continue;
        }
        if raw {
            stay(RAW, &mut kept);
            continue;
        }
        if page.is_some_and(|w| w.rules(path).read_only) {
            stay(READ_ONLY, &mut kept);
            continue;
        }
        if txn::protected(path, &protected).is_some() {
            stay(PROTECTED, &mut kept);
            continue;
        }
        if page.is_some_and(|w| w.index.as_ref() == Some(path)) && !crate::wiki::by_hand(ws, path) {
            continue;
        }
        if text.lines().take(10).any(|l| l.contains("<!-- generated")) {
            stay(GENERATED, &mut kept);
            continue;
        }
        if dated(rel, Some(&text)) && !past(path) {
            stay(PAST, &mut kept);
            continue;
        }
        let own: Vec<String> = theirs_in.get(path.as_str()).map(|i| forms(cfg, &s.graph.nodes[*i])).unwrap_or_default();
        let own: Vec<String> = own.iter().filter_map(|n| names::called_by(n)).chain(own.iter().cloned()).collect();
        let sure = doc.as_ref().filter(|_| of.is_some()).map(|(ty, name)| compared(cfg, ty, name, &text)).unwrap_or_default();
        let new = words.rewrite_lines(&text, Place { of: *of, sure: false }, &sure, |spot| {
            !own.contains(&spot.word) && asked.ask(json!({"path": path, "line": spot.line}), spot)
        });
        read.extend(new.read.iter().map(|l| json!({"path": to, "line": cut(l)})));
        if new.count == 0 {
            if goes {
                moved.push(Move { from: path.clone(), to: to.clone() });
            }
            continue;
        }
        let first = |t: &String| t.chars().count() > 1 && text.contains(t.as_str());
        if of.is_none()
            && page.is_none()
            && doc.as_ref().is_none_or(|(ty, _)| !cfg.bundles.iter().any(|b| b.target == *ty))
            && everybody.len() > 1
            && everybody.iter().filter(|t| first(t)).count() >= everybody.len().min(5)
        {
            lists.push(path.clone());
        }
        if page.is_some() {
            wiki.push(path.clone());
        } else if let Some((ty, _)) = doc {
            needs.insert(("persona".into(), Some(ty.clone())));
        }
        shown_texts.push(json!({"path": to, "places": new.count}));
        for (n, (a, b)) in text.lines().zip(new.text.lines()).enumerate().filter(|(_, (a, b))| a != b) {
            lines_shown.push(json!({"path": path, "line": n + 1, "before": cut(a), "after": cut(b)}));
        }
        puts.push((path.clone(), to.clone(), text, new.text));
    }
    // files of records that nothing above changes
    let sure_place = Place { of: None, sure: true };
    let mut records: Vec<String> = Vec::new();
    for path in cfg.types.iter().flat_map(|t| &t.sources).filter_map(|x| if let SourceDef::Records { path, .. } = x { Some(path) } else { None }) {
        let done = closed.contains(path.as_str()) || puts.iter().any(|p| p.0 == *path) || records.contains(path);
        if !done && root.join(path).is_file() && small_text(root, path)?.is_some_and(|t| words.rewrite(&t, sure_place, |_| false).count > 0) {
            kept.add(RECORDS, path.clone());
            records.push(path.clone());
        }
    }
    let lost = lost_relations(s, &renamed, &new_fields, &puts.iter().map(|p| p.0.as_str()).collect());
    // two ways to change one path do not go together: then every text is written
    let from_moved: HashSet<&str> = moved.iter().map(|m| m.from.as_str()).collect();
    let from_puts: HashSet<&str> = puts.iter().filter(|p| p.0 != p.1).map(|p| p.0.as_str()).collect();
    if moved.iter().any(|m| from_puts.contains(m.to.as_str())) || puts.iter().any(|p| from_moved.contains(p.1.as_str())) {
        let (texts, files): (Vec<Move>, Vec<Move>) = moved.into_iter().partition(|m| small_text(root, &m.from).is_ok_and(|t| t.is_some()));
        for m in texts {
            let t = small_text(root, &m.from)?.unwrap_or_default();
            puts.push((m.from, m.to, t.clone(), t));
        }
        moved = files;
    }
    for (from, to, ..) in puts.iter().filter(|p| p.0 != p.1) {
        plan.put(root, from, None)?;
        let _ = to;
    }
    for (_, to, _, text) in &puts {
        plan.put(root, to, Some(text.clone().into_bytes()))?;
    }
    if !wiki.is_empty() {
        needs.insert(("wiki".into(), None));
        new_index(ws, s, &mut plan)?;
    }
    for f in plan.paths() {
        if let Some(p) = txn::protected(f, &protected) {
            return Err(format!("{f} is inside protected path {p}; name it in `skip`"));
        }
    }
    plan.moving.files = moved;
    hashes(root, &mut plan, hashed)?;
    let not_in_git = plan.moving.files.len() - plan.moving.hashes.len();

    // ---- the memories
    let (edits, memory_shown) = memories(
        ws,
        cfg,
        &words,
        &mut asked,
        |owner| all.iter().position(|(_, w)| w.id == owner && cfg.memory.as_ref().is_some_and(|m| m.owner_types.contains(&w.ty))),
        r,
    )?;
    if !edits.is_empty() {
        needs.insert(("memory".into(), None));
    }
    let facts = facts(ws, cfg, &all)?;

    // ---- what is said
    let mut open = Vec::new();
    let mut shown = Vec::new();
    for ((_, w), others) in all.iter().zip(&not_names) {
        if w.old_slug.is_some() && w.new_slug.is_none() {
            open.push(format!(
                "{} {}: slug, the name in the name of the folder (now {:?}). Make it from the new name in the same style, and show it to the user",
                w.ty,
                w.id,
                w.old_slug.as_deref().unwrap_or_default()
            ));
        }
        for x in w.words.iter().filter(|x| !x.said && x.kind != Kind::Slug) {
            open.push(match &x.new {
                Some(n) => format!("{} {}: words {:?}, perhaps {n:?}", w.ty, w.id, x.old),
                None => format!("{} {}: words {:?} (null leaves it as it is)", w.ty, w.id, x.old),
            });
        }
        let rows: Vec<Value> = w
            .words
            .iter()
            .map(|x| {
                let state = if x.stays {
                    "stays"
                } else if x.said {
                    "said"
                } else if x.new.is_some() {
                    "suggested"
                } else {
                    "open"
                };
                json!({"old": x.old, "new": if x.stays { Some(&x.old) } else { x.new.as_ref() }, "kind": x.kind, "state": state})
            })
            .collect();
        shown.push(json!({
            "type": w.ty, "id": w.id, "name": {"before": w.old, "after": w.new},
            "slug": {"before": w.old_slug, "after": w.new_slug}, "words": rows, "taken_for_no_name": others,
        }));
    }
    let (folder_moves, named) = told_folders(s, root, &theirs, &lies, &words_all, |path| gone_with(&theirs, &words, path, &skip), &plan.moving.hashes);
    let page_of = |v: Vec<Value>| -> (usize, Vec<Value>) { (v.len(), v.into_iter().skip(r.offset).take(SHOWN).collect()) };
    let (texts, texts_shown) = (shown_texts.len(), shown_texts.iter().take(200).cloned().collect::<Vec<_>>());
    let (line_count, lines) = page_of(lines_shown);
    let (spot_count, spots) = page_of(std::mem::take(&mut asked.shown));
    let mut v = json!({
        "changes": shown,
        "fields": fields_shown,
        "folders": shown_folders,
        "moved_files": {"count": plan.moving.files.len() + puts.iter().filter(|p| p.0 != p.1).count(), "not_in_git": not_in_git},
        "texts": {"count": texts, "files": texts_shown},
        "lines": {"count": line_count, "shown": lines},
        "choose": {"count": spot_count, "not_chosen": asked.left, "shown": spots},
        "registry": registered,
        "memories": memory_shown,
        "stays": kept.json(),
    });
    let left = |n: usize| n > r.offset + SHOWN;
    if left(line_count) || left(spot_count) {
        v["next_offset"] = json!(r.offset + SHOWN);
    }
    if !named.is_empty() {
        v["names_in_git"] = json!({
            "why": "somebody chose what becomes of these files, which the other computers could not tell. So their old and new names are written into .seogo/moves, which git has, though git has neither the files nor a registry with their names. Say so before the yes",
            "count": named.len(), "files": named.iter().take(SHOWN).collect::<Vec<_>>()
        });
    }
    if !read.is_empty() {
        v["read_these"] = json!({"why": "how the new name sounds at its end cannot be told, so the ending behind it was left as it is", "lines": read.iter().take(SHOWN).collect::<Vec<_>>()});
    }
    if !after_them.is_empty() {
        v["named_after"] = json!({"why": "these have the old name in their own name. Ask the user whether they get another one too; if so add them to changes", "nodes": after_them});
    }
    let mut todo = to_do(ws, cfg, &words, &all);
    if !lists.is_empty() {
        v["lists"] = json!(lists);
        todo.push(format!("lists of people that a script may make: {}. They are changed now; if a script makes them, run it afterwards", lists.join(", ")));
    }
    if !records.is_empty() {
        todo.push(format!(
            "records with the old name: {}. seogo does not write them; change the name there yourself, in the program that makes them if there is one",
            records.join(", ")
        ));
    }
    if !lost.is_empty() {
        todo.push(format!(
            "{} relation(s) by the old name are gone after this until the other side has the new name too (`lost_relations`): tell the user before the yes",
            lost.len()
        ));
        v["lost_relations"] = json!(lost.iter().take(SHOWN).collect::<Vec<_>>());
    }
    let titled: Vec<&String> = jobs
        .keys()
        .filter(|p| crate::wiki::is_page(cfg, p) && words.rewrite(p.rsplit('/').next().unwrap_or(p), Place { of: None, sure: true }, |_| false).count > 0)
        .collect();
    if !titled.is_empty() {
        v["pages_named_after"] = json!(titled);
        todo.push("wiki pages with the old name in the name of their file: wiki_page_move with a new slug moves each with its links".into());
    }
    if !folder_moves.is_empty() {
        if let Some(p) = moves::others(root, plan.moving.files.iter().any(|m| !plan.moving.hashes.contains_key(&m.from)), r.old_pcs)? {
            v["other_pcs"] = p;
        }
        if let Some(n) = moves::unseen(root) {
            v["notice"] = json!(n);
        }
    }
    let rooms = rooms_with(s, &renamed, &puts.iter().map(|p| p.0.as_str()).collect());
    if !rooms.is_empty() {
        if let Some(program) = crate::connect::told_in(root) {
            v["chats"] = json!(format!(
                "the yes to this is also one to telling the open chats of these rooms in {program}: `next` of the last answer has the command. In each the agent prepares the room again and answers once; say so"
            ));
        }
        v["rooms"] = json!(rooms.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>());
        todo.push("prepare the rooms again in chats that are open: they still have the old name".into());
    }
    if !todo.is_empty() {
        v["afterwards"] = json!(todo);
    }
    // for `seogo approve`
    let mut files: Vec<Value> = shown_folders.iter().map(|f| json!({"path": f["from"], "action": "rename", "to": f["to"], "diff": ""})).collect();
    files.extend(shown_texts.iter().map(|f| json!({"path": f["path"], "action": "modify", "diff": ""})));
    v["files"] = json!(files);
    let nodes = all.iter().map(|(_, w)| format!("{}:{}", w.ty, w.id)).collect();
    let record = moves::Record::new(root, nodes, rooms.into_iter().map(|(id, _)| id).collect(), words_all.clone(), folder_moves);
    record.fits()?;
    let rest = Rest {
        record: Some(record),
        edits,
        facts,
        swaps: Vec::new(),
        forget: Vec::new(),
        lists: lists.clone(),
        needs: needs.iter().cloned().collect(),
        role: o.caller.role.clone(),
        room: o.caller.room.clone(),
        actor: o.caller.actor.clone(),
        tool: TOOL.into(),
        after: After::Rename,
    };
    plan.also = json!({"words": words_all, "edits": rest.edits, "changes": r.changes, "fields": fields_shown}).to_string();
    if let Some(why) = crate::undo::too_much(&plan) {
        v["undo"] = json!(format!("{} cannot take this back ({why}); node_rename with the old name does", crate::undo::TOOL));
    }
    Ok(Made { plan, rest, shown: v, open, needs })
}

/// The index of the wiki as it is with the new texts.
fn new_index(ws: &Workspace, s: &Snapshot, plan: &mut Plan) -> Result<(), String> {
    let files: BTreeMap<String, Option<Vec<u8>>> = plan.files.iter().map(|f| (f.rel.clone(), f.after.clone())).collect();
    if let Some(w) = &s.cfg.wiki
        && let Some((index, text)) = crate::wiki::index_with(s, w, &files)?
        && !crate::wiki::by_hand(ws, &index)
    {
        plan.put_text(ws, &index, &text)?;
        plan.derived.insert(index);
    }
    Ok(())
}

/// What seogo commits needs the hashes of the moved files; of what git leaves out
/// nothing is said.
fn hashes(root: &Path, plan: &mut Plan, hashed: &Hashed) -> Result<(), String> {
    let from: Vec<String> = plan.moving.files.iter().map(|m| m.from.clone()).collect();
    if !from.is_empty() && root.ancestors().any(|d| d.join(".git").exists()) {
        for f in private::not_ignored(root, &from)? {
            let h = hashed.of(root, &f)?;
            plan.moving.hashes.insert(f, h);
        }
    }
    Ok(())
}

/// Where a registered file goes that is not on this PC, with the folder it would lie in.
fn gone_with(theirs: &[Theirs], words: &Words, path: &str, skip: &dyn Fn(&str) -> bool) -> Option<String> {
    let t = theirs.iter().find(|t| path != t.from && in_folder(path, &t.from))?;
    let rel = inside(words, t.who, &path[t.from.len() + 1..], |p| skip(&format!("{}/{p}", t.from)));
    Some(format!("{}/{rel}", t.to))
}

/// What the other PCs are told of the folders ([`moves::Folder`]): where every registered
/// file went, and each other one that did not go by the rule. The names of photos that
/// nobody registered are otherwise not written into a file that git has, nor are those of
/// registered ones when git does not have the registry. Also those that are written all the
/// same, for a person.
fn told_folders(
    s: &Snapshot,
    root: &Path,
    theirs: &[Theirs],
    lies: &[Lies],
    words: &[Word],
    gone: impl Fn(&str) -> Option<String>,
    in_git: &HashMap<String, String>,
) -> (Vec<moves::Folder>, Vec<String>) {
    if theirs.is_empty() {
        return Default::default();
    }
    let rule = moves::by_rule(root, &s.cfg, words);
    let known = s.cfg.resources.iter().flat_map(|rc| s.graph.of_type(&rc.node_type)).filter(|(_, n)| n.get_str("status") != "purged");
    let mut known: BTreeSet<String> = known.flat_map(|(_, n)| crate::parts::paths_of(n)).collect();
    let git = root.ancestors().any(|d| d.join(".git").exists());
    let registry: Vec<String> = s.cfg.resources.iter().map(|rc| rc.registry.clone()).collect();
    if git && !crate::private::not_ignored(root, &registry).is_ok_and(|had| had == registry) {
        known.clear();
    }
    let mut named = Vec::new();
    let here: HashSet<&str> = lies.iter().map(|l| l.from.as_str()).collect();
    let mut out = Vec::new();
    for t in theirs {
        let inner = |p: &str, dir: &str| p.strip_prefix(dir).and_then(|p| p.strip_prefix('/')).map(String::from);
        let mut files = BTreeMap::new();
        let mut any = t.from != t.to;
        for l in lies {
            let (Some(a), Some(b)) = (inner(&l.from, &t.from), inner(&l.to, &t.to)) else { continue };
            any |= a != b;
            if !in_git.contains_key(&l.from) && (known.contains(&l.from) || rule(t.who, &a) != b) {
                if git && !known.contains(&l.from) {
                    named.push(l.from.clone());
                }
                files.insert(a, b);
            }
        }
        for p in known.iter().filter(|p| !here.contains(p.as_str())) {
            if let (Some(a), Some(b)) = (inner(p, &t.from), gone(p).and_then(|b| inner(&b, &t.to))) {
                any |= a != b;
                files.insert(a, b);
            }
        }
        if any {
            out.push(moves::Folder { who: t.who, from: t.from.clone(), to: t.to.clone(), files });
        }
    }
    (out, named)
}

/// Relations by a name that would be gone afterwards: what one side says stays in a file
/// that is not changed.
fn lost_relations(s: &Snapshot, renamed: &HashSet<usize>, new: &HashMap<usize, Map<String, Value>>, changed: &HashSet<&str>) -> Vec<Value> {
    use crate::config::RelationDef;
    let nodes = &s.graph.nodes;
    // None: it is read from a text, which has the new name then
    let values = |i: usize, f: &str| -> Option<Vec<String>> {
        let n = &nodes[i];
        let known = renamed.contains(&i)
            || s.cfg.types.iter().filter(|t| t.name == n.ty).flat_map(|t| &t.sources).any(|x| match x {
                SourceDef::Records { path, .. } => !changed.contains(path.as_str()),
                SourceDef::Events(_) | SourceDef::Inline { .. } => true,
                _ => false,
            });
        let v = new.get(&i).and_then(|m| m.get(f).cloned()).or_else(|| n.get(f));
        known.then(|| match v {
            Some(Value::Array(a)) => a.iter().map(value_str).collect(),
            v => v.iter().map(value_str).collect(),
        })
    };
    let mut out = Vec::new();
    for e in s.graph.edges.iter().filter(|e| renamed.contains(&e.from) || renamed.contains(&e.to)) {
        let by = s.cfg.relations.iter().find_map(|r| match r {
            RelationDef::Field { name, field, target_field, .. } if *name == e.rel => Some((field, target_field)),
            RelationDef::SameField { name, field, .. } if *name == e.rel => Some((field, field)),
            _ => None,
        });
        let Some((a, b)) = by.and_then(|(a, b)| Some((values(e.from, a)?, values(e.to, b)?))) else { continue };
        if !a.iter().any(|v| b.contains(v)) {
            let of = |i: usize| format!("{} {}", nodes[i].ty, nodes[i].id);
            out.push(json!({"relation": e.rel, "from": of(e.from), "to": of(e.to)}));
        }
    }
    out
}

/// The text files in the folders that are open to agents.
fn open_files(ws: &Workspace, cfg: &std::sync::Arc<Config>) -> Result<Vec<String>, String> {
    let Ok(open) = crate::files::Open::of(ws, cfg) else { return Ok(Vec::new()) };
    let (mut out, mut next) = (Vec::new(), cfg.files.iter().flat_map(|f| f.roots.clone()).collect::<Vec<_>>());
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(ws.root.join(&d)).into_iter().flatten().flatten() {
            let (Ok(name), Ok(ty)) = (e.file_name().into_string(), e.file_type()) else { continue };
            let rel = if d.is_empty() || d == "." { name } else { format!("{}/{name}", d.trim_end_matches('/')) };
            if ty.is_dir() && open.has(&rel) {
                next.push(rel);
            } else if ty.is_file() && crate::files::media(&rel).is_none() && open.has(&rel) {
                out.push(rel);
            }
            if out.len() > MOST_FILES {
                return Err(format!("[files] roots have more than {MOST_FILES} files"));
            }
        }
    }
    Ok(out)
}

/// The memories with the new words, and what the answer says of them: of private
/// ones only how many.
fn memories(
    ws: &Workspace,
    cfg: &Config,
    words: &Words,
    asked: &mut Asked,
    who: impl Fn(&str) -> Option<usize>,
    r: &Req,
) -> Result<(Vec<Edit>, Value), String> {
    let Some(m) = &cfg.memory else { return Ok((Vec::new(), json!({"count": 0}))) };
    let svc = ws.memory()?.ok_or("no [memory] store configured")?;
    let mut items = svc.backend.all()?;
    items.sort_by(|a, b| (&a.owner, a.sort_key()).cmp(&(&b.owner, b.sort_key())));
    let (mut edits, mut shown, mut hidden, mut hidden_ask, mut long) = (Vec::new(), Vec::new(), 0, 0, Vec::new());
    for i in items.iter().filter(|i| i.source != SOURCE && !r.skip.contains(&i.id) && (i.status == memory::ACTIVE || !r.skip.iter().any(|s| s == "archived"))) {
        let secret = private::is_owner(&svc.private, &i.owner);
        let new = words.rewrite(&i.text, Place { of: who(&i.owner), sure: false }, |spot| {
            if secret {
                hidden_ask += 1;
                return false;
            }
            asked.ask(json!({"memory": i.id, "owner": i.owner}), spot)
        });
        if new.count == 0 {
            continue;
        }
        if new.text.chars().count() > svc.max_chars {
            long.push(i.id.clone());
            continue;
        }
        if secret {
            hidden += 1;
        } else {
            shown.push(json!({"id": i.id, "owner": i.owner, "before": cut(&i.text), "after": cut(&new.text)}));
        }
        edits.push(Edit { id: i.id.clone(), owner: i.owner.clone(), before: i.text.clone(), text: new.text });
    }
    if m.read_only && !edits.is_empty() {
        return Ok((
            Vec::new(),
            json!({"count": 0, "note": format!("{} memories have the old name, and the settings keep the memory read-only", edits.len())}),
        ));
    }
    let mut v = json!({"count": edits.len(), "shown": shown.into_iter().skip(r.offset).take(SHOWN).collect::<Vec<_>>()});
    if hidden + hidden_ask > 0 {
        v["private"] = json!({"count": hidden, "places_left": hidden_ask, "note": "private memory: only counted here"});
    }
    if !long.is_empty() {
        v["too_long"] = json!(long);
    }
    Ok((edits, v))
}

/// One memory for each whose name changes: when, and what it was.
fn facts(ws: &Workspace, cfg: &Config, all: &[(usize, Who)]) -> Result<Vec<MemoryItem>, String> {
    let Some(m) = cfg.memory.as_ref().filter(|m| !m.read_only) else { return Ok(Vec::new()) };
    let svc = ws.memory()?.ok_or("no [memory] store configured")?;
    let day = write::today(cfg);
    let mut out = Vec::new();
    for (_, w) in all.iter().filter(|(_, w)| w.old != w.new && m.owner_types.contains(&w.ty)) {
        let korean = [&w.old, &w.new].iter().any(|n| n.chars().any(names::is_hangul));
        let text = if korean {
            let last = w.new.chars().last().unwrap_or(' ');
            let to = names::ending("\u{B85C}", last).unwrap_or_else(|| "\u{B85C}".into());
            format!("{day}\u{C5D0} \u{C774}\u{B984}\u{C774} {}\u{C5D0}\u{C11C} {}{to} \u{BC14}\u{B00C}\u{C5C8}\u{B2E4}.", w.old, w.new)
        } else {
            format!("The name changed from {} to {} on {day}.", w.old, w.new)
        };
        // (where every entry needs a tag, the log alone says it)
        out.extend(svc.plan_add(&w.id, &text, &[], Some(&day), None, SOURCE).ok());
    }
    Ok(out)
}

/// The rooms that have one of these as a member, or whose text comes from one of these
/// files: (id, name).
fn rooms_with(s: &Snapshot, who: &HashSet<usize>, files: &HashSet<&str>) -> Vec<(String, String)> {
    let targets: HashSet<&str> = persona::bundles(&s.cfg).iter().map(|b| b.target.as_str()).collect();
    let active = |n: &Node| {
        let ev = s.cfg.types.iter().find(|t| t.name == n.ty).and_then(events);
        ev.is_none_or(|e| n.get_str(&e.status_field) != e.ended_value)
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, n) in s.graph.nodes.iter().enumerate().filter(|(_, n)| targets.contains(n.ty.as_str()) && active(n)) {
        let near = s.graph.edges.iter().any(|e| (e.from == i && who.contains(&e.to)) || (e.to == i && who.contains(&e.from)));
        if near || who.contains(&i) || bundle::reads_one_of(&s.cfg, &s.graph, i, files) {
            out.push((n.id.clone(), n.label.clone()));
        }
    }
    out
}

/// A new name that `[permissions]` gives something to is refused: nobody gets more by a name.
fn rooms_of_grants(cfg: &Config, all: &[(usize, Who)]) -> Result<(), String> {
    let of = |name: &str| cfg.permissions.rooms.iter().any(|r| util::norm(&r.room) == util::norm(name));
    match all.iter().find(|(_, w)| w.old != w.new && !of(&w.old) && of(&w.new)) {
        Some((_, w)) => Err(format!(
            "{:?} is the name of a room in [[permissions.rooms]], and whoever has it gets what is allowed there; take another name, or change the settings first",
            w.new
        )),
        None => Ok(()),
    }
}

/// What a person has to do by hand.
fn to_do(ws: &Workspace, cfg: &Config, words: &Words, all: &[(usize, Who)]) -> Vec<String> {
    let mut out = Vec::new();
    let text = std::fs::read_to_string(&ws.config_path).unwrap_or_default();
    // (a whole name of one word is a question elsewhere; here a person looks at the line)
    let whole = |spot: &Spot| all.iter().any(|(_, w)| w.old == spot.word);
    let lines: Vec<String> =
        text.lines().enumerate().filter(|(_, l)| words.rewrite(l, Place::default(), whole).count > 0).map(|(n, _)| (n + 1).to_string()).collect();
    if !lines.is_empty() {
        out.push(format!("seogo.toml has the old name in line {}: seogo does not change the settings by itself", lines.join(", ")));
    }
    for (_, w) in all.iter().filter(|(_, w)| w.old != w.new && cfg.permissions.rooms.iter().any(|r| util::norm(&r.room) == util::norm(&w.old))) {
        out.push(format!(
            "[[permissions.rooms]] and the room token file name the room {:?}: until both have the new name, writes from that room are refused",
            w.old
        ));
    }
    let catalogs: Vec<&str> = cfg
        .resources
        .iter()
        .flat_map(|r| &r.catalogs)
        .filter(|c| std::fs::read_to_string(ws.root.join(&c.file)).is_ok_and(|t| words.may_be_in(&t)))
        .map(|c| c.name.as_str())
        .collect();
    if !catalogs.is_empty() {
        out.push(format!("lists of files that something else keeps have old paths or names: {}", catalogs.join(", ")));
    }
    out
}

// ------------------------------------------------------------ the tool

/// Another name for somebody. Without the code of what it showed it writes nothing.
pub fn rename(ws: &Workspace, r: &Req, may: May, o: &Opts) -> Result<Value, String> {
    match r.scope.as_deref() {
        None | Some("all") => {}
        Some("memory") => return only_memories(ws, r, may, o),
        Some(x) => return Err(format!("scope {x:?} is not one of: all, memory")),
    }
    if r.changes.is_empty() || r.changes.len() > MOST {
        return Err(format!("changes needs 1 to {MOST} entries, each with id and what is to change"));
    }
    let hashed = Hashed::default();
    save_first(ws)?;
    // reading all of it takes longer than a write may wait
    accept::reading(READING, |_| -> Result<(), String> {
        let s = ws.before_write()?;
        write::writable(&s.cfg)?;
        make(ws, &s, r, o, &hashed).map(|_| ())
    })?;
    let done = RefCell::new((Value::Null, None));
    let mut v = accept::op_on_all(ws, || {
        let s = ws.snapshot()?;
        write::writable(&s.cfg)?;
        write::current_records(ws, &s.cfg)?;
        let Made { mut plan, rest, mut shown, open, needs } = make(ws, &s, r, o, &hashed)?;
        needs.iter().try_for_each(|(g, t)| may(g, t.as_deref()))?;
        accept::current(ws, plan.files.iter().map(|f| f.rel.as_str()))?;
        if !open.is_empty() {
            shown["dry_run"] = json!(true);
            shown["needs"] = json!(open);
            shown["next"] = json!(
                "nothing was changed. Show the user the words and what would change, ask what is open, then call again with all of `words` (and `choose` for the numbered places). The code comes with that answer"
            );
            return Ok(shown);
        }
        let last = "ask the user once whether all of this is right. Then call again with the same values and `confirm`";
        shown["next"] = json!(if o.confirm.is_none() || o.dry_run { last } else { "the files or the values changed since that code: show this again" });
        plan.shown = Some(shown);
        let targets: Vec<String> = rest.record.iter().flat_map(|r| r.nodes.clone()).collect();
        plan.moving.aside = Some(serde_json::to_string(&rest).map_err(|e| e.to_string())?);
        *done.borrow_mut() = (plan.shown.clone().unwrap_or_default(), rest.record);
        write::finish(ws, &s.cfg, plan, o, TOOL, targets, None)
    })?;
    if v["ok"] == true {
        let (mut shown, record) = done.into_inner();
        v["id"] = json!(record.map(|r| r.id));
        // where an old name still is, and what is left to a person
        shown["not_chosen"] = shown["choose"]["not_chosen"].take();
        for k in ["stays", "not_chosen", "read_these", "named_after", "pages_named_after", "lists", "rooms", "names_in_git", "afterwards", "undo"] {
            if !shown[k].is_null() {
                v[k] = shown[k].take();
            }
        }
        after(ws, &mut v);
    }
    Ok(v)
}

/// What the record of such a write keeps besides the texts and the fields: enough to
/// go back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Moved {
    pub files: Vec<Move>,
    /// Folders that went, and those that came.
    gone: Vec<String>,
    came: Vec<String>,
    pub rest: Rest,
}

impl Moved {
    /// None: this plan changes no name.
    pub fn of(plan: &Plan) -> Option<Moved> {
        let rest = serde_json::from_str(plan.moving.aside.as_deref()?).ok()?;
        let m = &plan.moving;
        let gone = m.old_dirs.iter().filter(|d| !m.new_dirs.contains(d)).cloned().collect();
        // (a file that seogo wrote for the plan has nowhere to go back to: it stays)
        let files = m.files.iter().filter(|f| !txn::is_incoming(&f.from)).cloned().collect();
        Some(Moved { files, gone, came: m.new_dirs.clone(), rest })
    }

    /// Why it cannot go back now. What was written since would be lost or left alone in
    /// a folder that nobody has any more.
    pub fn blocked(&self, ws: &Workspace, texts: &[crate::undo::FileRec]) -> Result<Option<String>, String> {
        let root = &ws.root;
        let to: HashSet<&str> = self.files.iter().map(|m| m.to.as_str()).collect();
        for m in &self.files {
            if !txn::safe_path(root, &m.to)?.is_file() {
                return Ok(Some(format!("{} is not there any more", m.to)));
            }
            if !to.contains(m.from.as_str()) && txn::safe_path(root, &m.from)?.exists() && m.from.to_lowercase() != m.to.to_lowercase() {
                return Ok(Some(format!("{} is there again", m.from)));
            }
        }
        let known: HashSet<&str> = to.into_iter().chain(texts.iter().map(|f| f.path.as_str())).collect();
        for m in self.rest.record.iter().flat_map(|r| &r.folders).filter(|m| m.from != m.to) {
            if !txn::safe_path(root, &m.to)?.is_dir() {
                return Ok(Some(format!("the folder {} is not there any more", m.to)));
            }
            if let Some(new) = walk(root, &m.to)?.0.into_iter().find(|f| !known.contains(f.as_str())) {
                return Ok(Some(format!("{new} came after it")));
            }
        }
        if let Some(svc) = ws.memory()? {
            for e in &self.rest.edits {
                if svc.backend.get(&e.id)?.is_none_or(|i| i.text != e.text) {
                    return Ok(Some(format!("memory {} {}", e.id, crate::undo::AGAIN)));
                }
            }
            for x in self.rest.swaps.iter().map(|x| &x.after) {
                if svc.backend.get(&x.id)?.is_none_or(|i| i.text != x.text || i.status != x.status) {
                    return Ok(Some(format!("memory {} {}", x.id, crate::undo::AGAIN)));
                }
            }
        }
        Ok(None)
    }

    /// Make the plan of an undo go back whole.
    pub fn back(&self, ws: &Workspace, s: &Snapshot, plan: &mut Plan, o: &Caller) -> Result<(), String> {
        plan.moving.files = self.files.iter().map(turned).collect();
        (plan.moving.old_dirs, plan.moving.new_dirs) = (self.came.clone(), self.gone.clone());
        hashes(&ws.root, plan, &Hashed::default())?;
        if plan.files.iter().any(|f| crate::wiki::is_page(&s.cfg, &f.rel)) {
            new_index(ws, s, plan)?;
        }
        let folders: Vec<Move> = self.rest.record.iter().flat_map(|r| &r.folders).map(|f| Move { from: f.to.clone(), to: f.from.clone() }).collect();
        plan.says.insert("moved_back".into(), json!({"files": self.files.len(), "folders": folders}));
        let mut rest = self.rest.reversed(&ws.root, o);
        // what somebody changed or removed since is not taken back, so it is not brought back later either
        if let Some(svc) = ws.memory()?.filter(|_| rest.after.brings()) {
            let mut here = Vec::new();
            for f in rest.forget {
                if svc.backend.get(&f.id)?.is_some_and(|i| i.status == memory::ACTIVE) {
                    here.push(f);
                }
            }
            rest.forget = here;
        }
        plan.also = json!({"edits": rest.edits, "swaps": rest.swaps}).to_string();
        plan.moving.aside = Some(serde_json::to_string(&rest).map_err(|e| e.to_string())?);
        Ok(())
    }

    /// The names that `ty:id` has no more once it went back.
    pub fn former(&self, ty: &str, id: &str) -> Vec<String> {
        let Some(r) = &self.rest.record else { return Vec::new() };
        let who = r.nodes.iter().position(|n| n.split_once(':') == Some((ty, id)));
        r.words.iter().filter(|w| Some(w.who) == who).map(|w| w.new.clone()).collect()
    }
}

/// The answered writes have to be in the files: the texts are read from there.
pub(crate) fn save_first(ws: &Workspace) -> Result<(), String> {
    let Some(s) = ws.saver() else { return Ok(()) };
    let left = s.flush_until(ws, crate::saver::PATIENCE, accept::look_until(0.8));
    match ws.waiting().paths().next() {
        Some(_) => Err(accept::not_accepted(&format!("answered writes have to be saved first ({})", value_str(&left["error"])))),
        None => Ok(()),
    }
}

/// Do what comes after the files, and say how it went.
pub(crate) fn after(ws: &Workspace, v: &mut Value) {
    match go_on(ws) {
        Ok(d) => {
            v["memories"] = json!(d.changed);
            if let Some(next) = d.ids.last().and_then(|id| crate::connect::tell_note(ws, Some(id))) {
                v["next"] = json!(next);
            }
            if !d.other.is_empty() {
                v["memories_changed_meanwhile"] = json!(d.other);
            }
        }
        Err(e) => v["notice"] = json!(format!("the files are done; the memories follow by themselves as soon as it is possible ({e})")),
    }
}

/// Only the memories on this PC: another PC changed the name, and private memories
/// and those in a database do not come with git.
fn only_memories(ws: &Workspace, r: &Req, may: May, o: &Opts) -> Result<Value, String> {
    may("memory", None)?;
    let s = ws.snapshot()?;
    let mut who = Vec::new();
    for c in &r.changes {
        let types: Vec<String> = c.ty.iter().cloned().collect();
        let n = &s.graph.nodes[bundle::resolve_exact(&s.graph, &c.id, &types)?];
        who.push(format!("{}:{}", n.ty, n.id));
    }
    let words = moves::words_of(&ws.root, &who);
    if words.is_empty() {
        return Err("no change of a name with node_rename is on record for them (.seogo/moves)".into());
    }
    let owners: Vec<&str> = who.iter().filter_map(|w| Some(w.split_once(':')?.1)).collect();
    let renamed: HashSet<&str> = owners.iter().copied().collect();
    let others: Vec<String> = s
        .graph
        .nodes
        .iter()
        .filter(|n| persona::people_types(&s.cfg).contains(&n.ty) && !renamed.contains(n.id.as_str()))
        .flat_map(|n| forms(&s.cfg, n))
        .collect();
    let mut asked = Asked { choose: Choose::of(r.choose.as_ref())?, n: 0, shown: Vec::new(), left: 0 };
    let (edits, shown) = memories(ws, &s.cfg, &Words::new(&words, others), &mut asked, |x| owners.iter().position(|o| *o == x), r)?;
    let code = txn::sha256(json!({"edits": edits}).to_string().as_bytes())[..32].to_string();
    if o.dry_run || o.confirm != Some(code.as_str()) || edits.is_empty() {
        let mut v = json!({"dry_run": true, "memories": shown, "choose": {"count": asked.shown.len(), "not_chosen": asked.left, "shown": asked.shown.iter().skip(r.offset).take(SHOWN).collect::<Vec<_>>()}});
        if !edits.is_empty() {
            v["confirm"] = json!(code);
            v["next"] = json!("ask the user, then call again with the same values and `confirm`");
        }
        return Ok(v);
    }
    let c = o.caller;
    let rest = Rest { edits, role: c.role.clone(), room: c.room.clone(), actor: c.actor.clone(), tool: TOOL.into(), ..Default::default() };
    let text = serde_json::to_string(&rest).map_err(|e| e.to_string())?;
    txn::local_folder(&ws.root, &[], true)?;
    util::replace_file(&txn::aside(&ws.root, &util::ulid()), text.as_bytes())?;
    let mut v = json!({"ok": true, "changed": []});
    after(ws, &mut v);
    Ok(v)
}

/// How many memories that git does not bring still have a name of before of these
/// (`<type>:<id>`).
pub(crate) fn memories_left(ws: &Workspace, who: &[String]) -> Result<usize, String> {
    let words = if who.is_empty() { Vec::new() } else { moves::words_of(&ws.root, who) };
    let cfg = ws.config()?;
    let (Some(m), false) = (&cfg.memory, words.is_empty()) else { return Ok(0) };
    let Some(svc) = ws.memory()? else { return Ok(0) };
    let words = Words::new(&words, []);
    let here = |i: &MemoryItem| (m.backend == "sqlite" && m.export_dir().is_none()) || private::is_owner(&svc.private, &i.owner);
    let old = |i: &MemoryItem| words.rewrite(&i.text, Place::default(), |_| true).count > 0;
    Ok(svc.backend.all()?.iter().filter(|i| i.source != SOURCE && here(i) && old(i)).count())
}

/// How many memories were changed, and those that say something else by now.
#[derive(Debug, Default)]
pub struct Done {
    pub changed: usize,
    pub other: Vec<String>,
    /// The numbers of the changes it finished.
    pub ids: Vec<String>,
}

/// Whether a change of a name still has to be finished here.
pub fn pending(root: &Path) -> Vec<(std::path::PathBuf, String)> {
    let dir = txn::local_dir(root);
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path(), e.file_name().to_str()?.strip_prefix(txn::ASIDE)?.strip_suffix(".json")?.to_string())))
        .filter(|(p, _)| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        .collect();
    out.sort();
    out
}

/// Finish what comes after the files of a change of a name. It only goes forward,
/// and doing it twice does no harm.
pub fn go_on(ws: &Workspace) -> Result<Done, String> {
    let mut done = Done::default();
    if pending(&ws.root).is_empty() {
        return Ok(done);
    }
    accept::aside(|| {
        // one at a time: a server and a command may both see it
        let _one = txn::lock_file(&txn::local_dir(&ws.root).join("rename.lock"), txn::command_wait())?;
        for (path, stamp) in pending(&ws.root) {
            {
                // (whoever has the lock may be in the middle of that write)
                let _writer = txn::write_lock(&ws.root)?;
                let cfg = ws.config()?;
                txn::recover_locked(&ws.root, &cfg.write.audit_log, &write::protected_paths(ws, &cfg))?;
                if !txn::counts(&ws.root, &stamp) {
                    continue;
                }
            }
            if !path.exists() {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
            let rest: Rest = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
            if let Some(r) = &rest.record {
                moves::write(&ws.root, &*ws.config()?, r, &rest.caller())?;
                done.ids.push(r.id.clone());
            }
            txn::fault::run("rename_record");
            for e in &rest.edits {
                match edit(ws, &rest, e)? {
                    true => done.changed += 1,
                    false => done.other.push(e.id.clone()),
                }
                txn::fault::run("rename_memory");
            }
            for f in &rest.facts {
                let added = add(ws, &rest, f)?;
                done.changed += usize::from(added && rest.after.brings());
                txn::fault::run("pack_fact");
            }
            for x in &rest.swaps {
                match swap(ws, &rest, x)? {
                    true => done.changed += 1,
                    false => done.other.push(x.after.id.clone()),
                }
                txn::fault::run("restore_memory");
            }
            for f in &rest.forget {
                match forget(ws, &rest, f)? {
                    true => done.changed += usize::from(rest.after.brings()),
                    false => done.other.push(f.id.clone()),
                }
            }
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
        }
        Ok(done)
    })
}

/// Write one change of an owner's memory, as the memory tools do.
fn apply(ws: &Workspace, rest: &Rest, owner: &str, plan: &dyn Fn(&memory::MemoryService) -> Result<Option<memory::Change>, String>) -> Result<(), String> {
    let svc = ws.memory()?.ok_or("no [memory] store configured")?;
    save_first(ws)?;
    private::settle(ws, &svc, owner)?;
    let _writer = txn::write_lock(&ws.root)?;
    let Some(change) = plan(&svc)? else { return Ok(()) };
    let id = change.id().to_string();
    let before = crate::tools::change_memory(ws, &svc, owner, &[change], &[&id])?;
    crate::tools::audit_memory(ws, &rest.caller(), &rest.tool, owner, &[&id], &before)
}

/// False: somebody changed the entry meanwhile.
fn edit(ws: &Workspace, rest: &Rest, e: &Edit) -> Result<bool, String> {
    let ours = std::cell::Cell::new(true);
    apply(ws, rest, &e.owner, &|svc| {
        let Some(old) = svc.backend.get(&e.id)? else {
            ours.set(false);
            return Ok(None);
        };
        if old.text == e.text {
            return Ok(None);
        }
        if old.text != e.before {
            ours.set(false);
            return Ok(None);
        }
        let item = MemoryItem { text: e.text.clone(), updated: util::now_rfc3339(), ..old.clone() };
        Ok(Some(memory::Change::Replace { item, old: Box::new(old) }))
    })?;
    Ok(ours.get())
}

/// False: the owner has the same text from elsewhere already, e.g. from the pack that came in again.
fn add(ws: &Workspace, rest: &Rest, item: &MemoryItem) -> Result<bool, String> {
    let ours = std::cell::Cell::new(true);
    apply(ws, rest, &item.owner, &|svc| {
        let twin = |x: &MemoryItem| x.status == memory::ACTIVE && x.text == item.text && !rest.facts.iter().any(|f| f.id == x.id);
        if rest.after == After::Pack && svc.backend.of_owner(&item.owner)?.iter().any(twin) {
            ours.set(false);
            return Ok(None);
        }
        Ok(match svc.backend.get(&item.id)? {
            None => Some(memory::Change::Insert(item.clone())),
            // (what an undo archived is there again when that is undone)
            Some(old) if old.status != memory::ACTIVE => {
                Some(memory::Change::Replace { item: MemoryItem { updated: util::now_rfc3339(), ..item.clone() }, old: Box::new(old) })
            }
            Some(_) => None,
        })
    })?;
    Ok(ours.get())
}

/// False: somebody changed the entry meanwhile.
fn swap(ws: &Workspace, rest: &Rest, x: &Swap) -> Result<bool, String> {
    let ours = std::cell::Cell::new(true);
    let same = |a: &MemoryItem, b: &MemoryItem| a.text == b.text && a.status == b.status && a.tags == b.tags && a.date == b.date;
    apply(ws, rest, &x.after.owner, &|svc| match svc.backend.get(&x.after.id)? {
        Some(now) if same(&now, &x.after) => Ok(None),
        Some(now) if same(&now, &x.before) => {
            // (whatever other PCs have, this is the last word)
            let updated = if rest.tool == crate::undo::TOOL || x.after.updated.is_empty() { util::now_rfc3339() } else { x.after.updated.clone() };
            Ok(Some(memory::Change::Replace { item: MemoryItem { updated, ..x.after.clone() }, old: Box::new(now) }))
        }
        _ => {
            ours.set(false);
            Ok(None)
        }
    })?;
    Ok(ours.get())
}

/// False: what somebody wrote into the entry since is theirs, and stays.
fn forget(ws: &Workspace, rest: &Rest, was: &MemoryItem) -> Result<bool, String> {
    let ours = std::cell::Cell::new(true);
    apply(ws, rest, &was.owner, &|svc| {
        let Some(item) = svc.backend.get(&was.id)?.filter(|i| i.status == memory::ACTIVE) else { return Ok(None) };
        if rest.after.brings() && item.text != was.text {
            ours.set(false);
            return Ok(None);
        }
        Ok(Some(svc.plan_forget(&was.id, rest.after.undone())?.1))
    })?;
    Ok(ours.get())
}

/// Whether one of these fields is what a node of this type is called.
pub(crate) fn is_name<'a>(ws: &Workspace, ty: &str, mut fields: impl Iterator<Item = &'a String>) -> bool {
    let name = |cfg: &Config| cfg.types.iter().find(|t| t.name == ty).and_then(graph::name_field).map(String::from);
    ws.config().ok().and_then(|cfg| name(&cfg)).is_some_and(|n| fields.any(|f| *f == n))
}

/// The files that changed may be thousands: an answer names the first ones.
pub fn shorten(v: &mut Value) {
    for k in ["changed", "files"] {
        if let Some(a) = v[k].as_array_mut()
            && a.len() > SHOWN
        {
            let all = a.len();
            a.truncate(SHOWN);
            v[format!("{k}_count")] = json!(all);
        }
    }
}

/// How much of the old names is left: `seogo rename --left`. It changes nothing.
pub fn left(ws: &Workspace, id: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let i = bundle::resolve_exact(&s.graph, id, &[])?;
    let old = s.graph.former_names(i);
    let words: Vec<Word> =
        old.iter().map(|w| Word { who: 0, kind: if is_slug(w) { Kind::Slug } else { Kind::Full }, old: w.clone(), new: "-".into(), shared: false }).collect();
    let others: Vec<String> = s
        .graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(j, n)| *j != i && persona::people_types(&s.cfg).contains(&n.ty))
        .flat_map(|(_, n)| forms(&s.cfg, n))
        .collect();
    let words = Words::new(&words, others);
    let mut files: BTreeSet<String> = s.graph.nodes.iter().flat_map(|n| &n.docs).map(|d| d.path.clone()).filter(|p| !p.is_empty()).collect();
    files.extend(open_files(ws, &s.cfg)?);
    let (mut out, mut count) = (Vec::new(), 0);
    for f in files {
        let Ok(Some(text)) = small_text(&ws.root, &f) else { continue };
        for (n, l) in text.lines().enumerate() {
            let r = words.rewrite(l, Place::default(), |_| true);
            if r.count > 0 {
                count += r.count;
                out.push(json!({"path": f, "line": n + 1, "text": cut(l)}));
            }
        }
    }
    let memories = match ws.memory()? {
        Some(svc) => svc.backend.all()?.iter().filter(|m| m.source != SOURCE && words.rewrite(&m.text, Place::default(), |_| true).count > 0).count(),
        None => 0,
    };
    let n = &s.graph.nodes[i];
    Ok(
        json!({"target": bundle::target_json(n), "former_names": old, "places": count, "lines": out.iter().take(SHOWN).collect::<Vec<_>>(), "memories": memories}),
    )
}
