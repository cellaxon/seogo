//! In-memory graph built from workspace files according to the config.

use crate::config::{CheckDef, Config, EventsDef, IdRule, RelationDef, ResourceKind, SourceDef, TableRelation, TypeDef};
use crate::filter::Filter;
use crate::inputs::read_page;
use crate::memory::MemoryItem;
use crate::names;
use crate::page::Page;
use crate::util::{self, norm, read_text, rel, value_str};
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

pub type Maps = std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

#[derive(Debug, Clone)]
pub struct Doc {
    pub name: String,
    /// Workspace-relative path ("" for virtual docs such as memory text).
    pub path: String,
    pub page: Arc<Page>,
}

impl Doc {
    pub fn new(name: &str, path: String, text: String) -> Doc {
        Doc::of(name, path, Page::new(text))
    }

    /// The text of a file this load read.
    pub fn of(name: &str, path: String, page: Arc<Page>) -> Doc {
        Doc { name: name.to_string(), path, page }
    }

    pub fn text(&self) -> Arc<str> {
        self.page.text()
    }

    /// The text in lower case.
    pub fn lower(&self) -> Arc<str> {
        self.page.lower()
    }
}

#[derive(Debug, Clone)]
pub struct Node {
    pub ty: String,
    pub id: String,
    pub fields: Map<String, Value>,
    pub docs: Vec<Doc>,
    pub label: String,
    sources: usize,
}

impl Node {
    pub fn get(&self, key: &str) -> Option<Value> {
        match key {
            "id" => Some(Value::String(self.id.clone())),
            "type" => Some(Value::String(self.ty.clone())),
            "label" => Some(Value::String(self.label.clone())),
            _ => self.fields.get(key).cloned(),
        }
    }
    pub fn get_str(&self, key: &str) -> String {
        self.get(key).map(|v| value_str(&v)).unwrap_or_default()
    }
    pub fn doc(&self, name: &str) -> Option<&Doc> {
        self.docs.iter().find(|d| d.name == name)
    }
    pub fn matches(&self, f: &Filter) -> bool {
        f.eval(&|k| self.get(k))
    }
    pub fn render(&self, tpl: &str) -> String {
        util::render_template(tpl, |k| self.get(k).map(|v| value_str(&v)))
    }
    /// Render with `{map.NAME[field]}` lookups.
    pub fn render_maps(&self, tpl: &str, maps: &Maps) -> String {
        util::render_template(tpl, |k| {
            if let Some(rest) = k.strip_prefix("map.")
                && let Some((name, field)) = rest.split_once('[')
            {
                let field = field.trim_end_matches(']');
                return maps.get(name).and_then(|m| m.get(&self.get_str(field))).cloned();
            }
            self.get(k).map(|v| value_str(&v))
        })
    }
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub rel: String,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    index: HashMap<(String, String), usize>,
    aliases: HashMap<String, Vec<usize>>,
    /// What people are called: the given or first name in an alias.
    called: HashMap<String, Vec<usize>>,
    /// Names that a node had before and has no more ([`FORMER`]).
    former: HashMap<String, Vec<usize>>,
    /// The same for each node, as they were written.
    former_of: HashMap<usize, Vec<String>>,
    pub edges: Vec<Edge>,
    pub out: Vec<Vec<usize>>,
    pub inc: Vec<Vec<usize>>,
    /// Strict relation problems, keyed by (relation, from node).
    pub rel_errors: HashMap<(String, usize), Vec<String>>,
    /// Extra workspace files referenced by bundles (pick docs).
    pub files: HashMap<String, String>,
    /// Non-fatal check results.
    pub warnings: Vec<String>,
    /// Lines of event logs and the resource registry that could not be
    /// applied (bad JSON, an id created twice, ...). They are skipped so the
    /// rest of the workspace stays readable; `check` reports them as errors
    /// and a write that adds one is refused.
    pub load_errors: Vec<String>,
    /// Ids a sections source found more than once in one file (two headings
    /// with the same `{#anchor}`, or the same title without one). The first
    /// section keeps the id; every later one becomes its own node
    /// `<id>@<line>` so no text is merged away. One message per repeat
    /// (also in `warnings`). Also the files of one source that give the same id
    /// ([`Places`]): those are one node.
    pub duplicates: Vec<String>,
    /// Files, folders, records and sections taken as a node or a part of one.
    read: usize,
    /// Sources that gave no node: the type and the place of the source in its
    /// `sources`. `check` says where it looked.
    pub unread: Vec<(String, usize)>,
    /// A note for nodes involved in a duplicate id, shown when they are read.
    pub notes: HashMap<usize, String>,
    /// (date, recorded) of the last line of each registered file.
    pub(crate) resource_times: HashMap<String, (String, String)>,
    /// Registered files that only count as archived ([`one_of_each`]).
    pub(crate) set_aside: HashSet<String>,
    /// Lines of the registry that leave open which file they are about, or what
    /// kind it is: such a file may be one that stays out of git.
    pub(crate) unclear: Vec<String>,
}

pub enum Lookup {
    Found(usize),
    Ambiguous(Vec<usize>),
    Missing,
}

/// The field of an event line that has the names somebody had before.
pub(crate) const FORMER: &str = "_former";

fn push_new<T: PartialEq>(list: &mut Vec<T>, v: T) {
    if !list.contains(&v) {
        list.push(v);
    }
}

impl Graph {
    pub fn node(&self, ty: &str, id: &str) -> Option<usize> {
        self.index.get(&(ty.to_string(), id.to_string())).copied()
    }

    /// Resolve an id or alias, optionally restricted to some types: exact id,
    /// then exact normalised alias, then a former name, then a unique substring
    /// of an alias. The first step that matches anything decides; when it matches more than
    /// one node (an id two types share, a name a room and a team share) the
    /// answer is ambiguous, never a pick.
    pub fn lookup(&self, key: &str, types: &[String]) -> Lookup {
        let ok = |i: &usize| types.is_empty() || types.contains(&self.nodes[*i].ty);
        // (the same id in several types: a later step must not pick one of them)
        let exact = self.lookup_exact(key, types);
        let k = norm(key);
        if k.is_empty() || !matches!(exact, Lookup::Missing) {
            return exact;
        }
        let mut hits = self.formerly(key, types);
        if !hits.is_empty() {
            // somebody else may be called that now
            for i in self.called.get(&k).into_iter().flatten().filter(|i| ok(i)) {
                push_new(&mut hits, *i);
            }
            hits.sort();
        } else {
            let mut set: Vec<usize> = Vec::new();
            for (alias, ids) in &self.aliases {
                if alias.contains(&k) {
                    for i in ids {
                        if ok(i) && !set.contains(i) {
                            set.push(*i);
                        }
                    }
                }
            }
            set.sort();
            hits = set;
        }
        match hits.len() {
            0 => Lookup::Missing,
            1 => Lookup::Found(hits[0]),
            _ => Lookup::Ambiguous(hits),
        }
    }

    /// Exact id or exact (normalised) alias only; no substring matching.
    /// Write tools use this so a partial name can never pick a target.
    pub fn lookup_exact(&self, key: &str, types: &[String]) -> Lookup {
        let ok = |i: &usize| types.is_empty() || types.contains(&self.nodes[*i].ty);
        let exact: Vec<usize> = self.nodes.iter().enumerate().filter(|(i, n)| n.id == key && ok(i)).map(|(i, _)| i).collect();
        if exact.len() == 1 {
            return Lookup::Found(exact[0]);
        }
        if exact.len() > 1 {
            return Lookup::Ambiguous(exact);
        }
        let k = norm(key);
        let hits: Vec<usize> =
            if k.is_empty() { Vec::new() } else { self.aliases.get(&k).map(|v| v.iter().copied().filter(|i| ok(i)).collect()).unwrap_or_default() };
        match hits.len() {
            0 => Lookup::Missing,
            1 => Lookup::Found(hits[0]),
            _ => Lookup::Ambiguous(hits),
        }
    }

    /// Who had this name before, and has it no more.
    pub fn formerly(&self, key: &str, types: &[String]) -> Vec<usize> {
        let ok = |i: &usize| types.is_empty() || types.contains(&self.nodes[*i].ty);
        self.former.get(&norm(key)).into_iter().flatten().copied().filter(ok).collect()
    }

    /// The names this node had before.
    pub fn former_names(&self, i: usize) -> &[String] {
        self.former_of.get(&i).map_or(&[], Vec::as_slice)
    }

    /// Whether one of these nodes has this name or alias now.
    pub(crate) fn is_name_of(&self, name: &str, of: &[usize]) -> bool {
        self.aliases.get(&norm(name)).is_some_and(|v| v.iter().any(|i| of.contains(i)))
    }

    /// What to say when `key` is a name from before: who has another one now, or
    /// who had this one before the node that was found.
    pub fn name_note(&self, key: &str, types: &[String], found: usize) -> Option<String> {
        let old = self.formerly(key, types);
        let who = |i: &usize| format!("{} ({} {})", self.nodes[*i].label, self.nodes[*i].ty, self.nodes[*i].id);
        if old.contains(&found) {
            return Some(format!("{key:?} is a former name: now {}. A room or text you got before may still have the old one", who(&found)));
        }
        (!old.is_empty()).then(|| format!("{key:?} was the name of somebody else before: {}", old.iter().map(who).collect::<Vec<_>>().join(", ")))
    }

    pub fn of_type<'a>(&'a self, ty: &'a str) -> impl Iterator<Item = (usize, &'a Node)> + 'a {
        self.nodes.iter().enumerate().filter(move |(_, n)| n.ty == ty)
    }

    /// Follow a relation spec from a node: "name" outgoing, "<-name" incoming.
    pub fn follow(&self, from: usize, spec: &str) -> Vec<usize> {
        let (incoming, name) = match spec.strip_prefix("<-") {
            Some(n) => (true, n),
            None => (false, spec),
        };
        let list = if incoming { &self.inc[from] } else { &self.out[from] };
        let mut out = Vec::new();
        for &e in list {
            let edge = &self.edges[e];
            if edge.rel == name {
                let other = if incoming { edge.from } else { edge.to };
                if !out.contains(&other) {
                    out.push(other);
                }
            }
        }
        out
    }

    /// Build the graph. `memories` are exposed as nodes when configured.
    pub fn build(cfg: &Config, root: &Path, memories: &[MemoryItem]) -> Result<Graph, String> {
        let mut g = Graph::default();
        crate::calllog::phase("graph.sources", || -> Result<(), String> {
            for t in &cfg.types {
                load_type(cfg, root, t, &mut g)?;
            }
            Ok(())
        })?;
        if let Some(m) = &cfg.memory {
            let private = crate::private::owners(cfg);
            for item in memories {
                let mut fields = Map::new();
                for (k, v) in item.to_fields() {
                    fields.insert(k, v);
                }
                let idx = g.nodes.len();
                g.nodes.push(Node {
                    ty: m.node_type.clone(),
                    id: item.id.clone(),
                    fields,
                    docs: vec![Doc::new("text", String::new(), item.text.clone())],
                    // a label is shown where nobody asked for the text
                    label: if crate::private::is_owner(&private, &item.owner) { crate::private::LABEL.into() } else { item.text.chars().take(60).collect() },
                    sources: 1,
                });
                g.index.insert((m.node_type.clone(), item.id.clone()), idx);
            }
        }
        if let Some(r) = &cfg.resources {
            let path = root.join(&r.registry);
            if crate::inputs::is_file(&path) {
                load_resources(&read_text(&path)?, r, &mut g);
            }
        }
        if let Some(w) = &cfg.wiki {
            crate::wiki::load_pages(cfg, root, w, &mut g)?;
        }
        g.out = vec![Vec::new(); g.nodes.len()];
        g.inc = vec![Vec::new(); g.nodes.len()];
        let mut seen = HashSet::new();
        crate::calllog::phase("graph.relations", || -> Result<(), String> {
            for r in &cfg.relations {
                build_relation(&mut g, r, &mut seen)?;
            }
            Ok(())
        })?;
        if let Some(m) = &cfg.memory {
            let owners: Vec<(usize, usize)> = g
                .of_type(&m.node_type)
                .filter_map(|(i, n)| {
                    let owner = n.get_str("owner");
                    m.owner_types.iter().find_map(|t| g.node(t, &owner)).map(|o| (i, o))
                })
                .collect();
            for (i, o) in owners {
                add_edge(&mut g, &m.owner_relation, i, o, &mut seen);
            }
        }
        if let Some(r) = &cfg.resources {
            let links: Vec<(usize, usize)> =
                g.of_type(&r.node_type).filter_map(|(i, n)| g.node(&n.get_str("owner_type"), &n.get_str("owner")).map(|o| (i, o))).collect();
            for (i, o) in links {
                add_edge(&mut g, "resource_of", i, o, &mut seen);
            }
        }
        if let Some(w) = &cfg.wiki {
            for (from, to) in crate::wiki::page_links(&g, w) {
                add_edge(&mut g, "links_to", from, to, &mut seen);
            }
        }
        for b in &cfg.bundles {
            for c in &b.cases {
                for p in &c.pick_docs {
                    let text = read_text(&root.join(p)).unwrap_or_default();
                    g.files.insert(p.clone(), text);
                }
            }
        }
        Ok(g)
    }
}

/// Add a node built outside the type loaders (resources, wiki pages).
pub fn push_node(g: &mut Graph, ty: &str, id: String, fields: Map<String, Value>, docs: Vec<Doc>, label: String) {
    g.index.insert((ty.to_string(), id.clone()), g.nodes.len());
    g.nodes.push(Node { ty: ty.to_string(), id, fields, docs, label, sources: 1 });
}

/// The registered files alone, as [`Graph::build`] has them: one file is read and not
/// the whole folder. Also what is answered and not in that file yet.
pub(crate) fn resources(ws: &crate::store::Workspace, r: &crate::config::ResourcesConfig) -> Result<Graph, String> {
    let mut g = Graph::default();
    let path = ws.root.join(&r.registry);
    match ws.read_file(&r.registry) {
        Ok(Some(b)) => load_resources(&crate::inputs::decode(&path, b)?, r, &mut g),
        Ok(None) => {}
        // (a link is read, though never written)
        Err(_) => load_resources(&read_text(&path)?, r, &mut g),
    }
    Ok(g)
}

/// Every registered file and its owner (`<type>:<id>`), as far as the registry can be read.
pub(crate) fn registered(cfg: &Config, root: &Path) -> Vec<(String, String)> {
    let Some(r) = &cfg.resources else { return Vec::new() };
    let mut g = Graph::default();
    load_resources(&std::fs::read_to_string(root.join(&r.registry)).unwrap_or_default(), r, &mut g);
    let of = |n: &Node| {
        let owner = format!("{}:{}", n.get_str("owner_type"), n.get_str("owner"));
        crate::parts::paths_of(n).into_iter().map(move |p| (p, owner.clone())).collect::<Vec<_>>()
    };
    g.nodes.iter().filter(|n| n.get_str("status") != "purged").flat_map(of).collect()
}

/// Resource registry: JSONL events register/update/archive/purge.
fn load_resources(text: &str, r: &crate::config::ResourcesConfig, g: &mut Graph) {
    macro_rules! skip {
        ($e:expr) => {{
            g.load_errors.push($e);
            continue;
        }};
    }
    macro_rules! lost {
        ($e:expr) => {{
            let e: String = $e;
            g.unclear.push(e.clone());
            skip!(e)
        }};
    }
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Map<String, Value>> = HashMap::new();
    // replay in (date, recorded, line) order so lines merged from several PCs
    // give the same registry everywhere
    let mut lines: Vec<(String, String, usize, Map<String, Value>)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let o = match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(o)) => o,
            Ok(_) => lost!(format!("{}:{}: not an object", r.registry, n + 1)),
            Err(e) => lost!(format!("{}:{}: {e}", r.registry, n + 1)),
        };
        let key = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        lines.push((key("date"), key("recorded"), n, o));
    }
    // a file is registered before anything else happens to it, also when the
    // clock of the other PC says something else
    let later = |o: &Map<String, Value>| o.get("op").and_then(Value::as_str) != Some("register");
    lines.sort_by(|a, b| (later(&a.3), &a.0, &a.1, a.2).cmp(&(later(&b.3), &b.0, &b.1, b.2)));
    // when each became active, for the kinds an owner has one of
    let mut active: HashMap<String, (String, String)> = HashMap::new();
    let of_expressions = |kind: &str| r.kinds.iter().any(|k| k.name == kind && !k.single && k.one_each());
    for (date, recorded, n, mut o) in lines {
        o.remove("recorded");
        let o = &o;
        let id = o.get("id").map(value_str).unwrap_or_default();
        let op = o.get("op").map(value_str).unwrap_or_default();
        let time = (date.clone(), recorded.clone());
        g.resource_times.entry(id.clone()).and_modify(|t| *t = time.clone().max(t.clone())).or_insert(time);
        match op.as_str() {
            "register" => {
                if let Some(f) = map.get(&id) {
                    let e = format!("{}:{}: resource {id} registered twice", r.registry, n + 1);
                    // (a merge may leave the same line twice)
                    if ["path", "kind"].iter().any(|k| f.get(*k) != o.get(*k)) {
                        lost!(e)
                    }
                    skip!(e);
                }
                let mut f = o.clone();
                f.remove("op");
                f.insert("status".into(), Value::String("active".into()));
                f.insert("registered".into(), o.get("date").cloned().unwrap_or(Value::Null));
                order.push(id.clone());
                active.insert(id.clone(), (date, recorded));
                map.insert(id, f);
            }
            "update" | "archive" | "purge" => {
                // (another name for an expression is a choice too)
                let named = || {
                    o.contains_key(ResourceKind::EXPRESSION) && map.get(&id).is_some_and(|f| of_expressions(&f.get("kind").map(value_str).unwrap_or_default()))
                };
                if o.get("status").and_then(Value::as_str) == Some("active") || (op == "update" && named()) {
                    active.insert(id.clone(), (date, recorded));
                }
                let Some(f) = map.get_mut(&id) else { lost!(format!("{}:{}: unknown resource {id}", r.registry, n + 1)) };
                for (k, v) in o {
                    if k != "op" && k != "id" {
                        f.insert(k.clone(), v.clone());
                    }
                }
                if op != "update" {
                    f.insert("status".into(), Value::String(if op == "purge" { "purged" } else { "archived" }.into()));
                }
            }
            other => {
                let e = format!("{}:{}: unknown op {other}", r.registry, n + 1);
                if !map.contains_key(&id) || o.contains_key("path") || o.contains_key("kind") {
                    lost!(e)
                }
                skip!(e)
            }
        }
    }
    one_of_each(r, &mut map, &active, g);
    for id in order {
        let mut f = map.remove(&id).unwrap();
        f.remove("id");
        let label = format!("{} {}", f.get("kind").map(value_str).unwrap_or_default(), f.get("path").map(value_str).unwrap_or_default());
        let desc = f.get("description").map(value_str).unwrap_or_default();
        push_node(g, &r.node_type, id, f, vec![Doc::new("description", String::new(), desc)], label);
    }
}

/// Of a `single` kind each owner has one active file, and one of each expression. Two PCs that each chose
/// one have both after a merge: the one chosen last counts, and at the same
/// time the one with the greater id. The place of the lines says nothing, so
/// every PC has the same one.
fn one_of_each(r: &crate::config::ResourcesConfig, map: &mut HashMap<String, Map<String, Value>>, active: &HashMap<String, (String, String)>, g: &mut Graph) {
    const NAMED: usize = 5;
    let mut left = Vec::new();
    let mut expressions = false;
    for kind in r.kinds.iter().filter(|k| k.one_each()) {
        let mut of: std::collections::BTreeMap<(String, String, String), Vec<String>> = Default::default();
        let mut no_name = Vec::new();
        for (id, f) in map.iter() {
            let get = |k: &str| f.get(k).map(value_str).unwrap_or_default();
            if get("kind") == kind.name && get("status") == "active" {
                match kind.place(f) {
                    Some(which) => of.entry((get("owner_type"), get("owner"), which)).or_default().push(id.clone()),
                    None => no_name.push(id.clone()),
                }
            }
        }
        if !no_name.is_empty() {
            no_name.sort();
            g.warnings.push(format!(
                "{}: {} file(s) of the kind {} have no name that answers can use, e.g. {}. `resource_update` with the id and `fields={{\"expression\": \"smile\"}}` gives one: {}",
                r.registry,
                no_name.len(),
                kind.name,
                no_name[0],
                crate::faces::EXPRESSION_FORM
            ));
        }
        expressions |= !kind.single && of.values().any(|ids| ids.len() > 1);
        // (each place of an owner; registering keeps to it, two computers or an older seogo may not)
        let mut places: std::collections::BTreeMap<&str, usize> = Default::default();
        of.keys().for_each(|(_, owner, _)| *places.entry(owner).or_default() += 1);
        for (owner, n) in places.into_iter().filter(|(_, n)| *n > crate::faces::MOST_EXPRESSIONS) {
            let most = crate::faces::MOST_EXPRESSIONS;
            g.warnings.push(format!("{}: {owner} has {n} expressions, and answers use the first {most} by name. `resource_delete` takes one out", r.registry));
        }
        for mut ids in of.into_values().filter(|ids| ids.len() > 1) {
            ids.sort_by_key(|id| (active.get(id), id.clone()));
            let last = ids.pop().unwrap_or_default();
            for id in ids {
                let Some(f) = map.get_mut(&id) else { continue };
                f.insert("status".into(), Value::String("archived".into()));
                f.insert("reason".into(), Value::String(format!("{last} was chosen later")));
                g.set_aside.insert(id.clone());
                left.push(format!("{id} ({}; {last} was chosen later)", kind.name));
            }
        }
    }
    if !left.is_empty() {
        let more = if left.len() > NAMED { format!(" and {} more", left.len() - NAMED) } else { String::new() };
        g.warnings.push(format!(
            "{}: an owner has one file of a kind with `single`{}, so these count as archived: {}{more}. `resource_delete` with the id writes that down",
            r.registry,
            if expressions { ", and one of each expression" } else { "" },
            left[..left.len().min(NAMED)].join(", ")
        ));
    }
}

fn add_edge(g: &mut Graph, rel: &str, from: usize, to: usize, seen: &mut HashSet<(String, usize, usize)>) {
    if from == to || !seen.insert((rel.to_string(), from, to)) {
        return;
    }
    let e = g.edges.len();
    g.edges.push(Edge { rel: rel.to_string(), from, to });
    g.out[from].push(e);
    g.inc[to].push(e);
}

fn id_from(rule: &IdRule, name: &str, stem: &str, path: &str) -> Result<Option<String>, String> {
    let src = match rule.from.as_deref().unwrap_or("name") {
        "name" => name,
        "stem" => stem,
        "path" => path,
        other => return Err(format!("id.from must be name, stem or path, got {other}")),
    };
    match &rule.pattern {
        None => Ok(Some(src.to_string())),
        Some(p) => {
            let re = util::regex(p).map_err(|e| format!("id pattern: {e}"))?;
            Ok(re.captures(src).map(|c| c.get(1).or(c.get(0)).unwrap().as_str().to_string()))
        }
    }
}

fn upsert(g: &mut Graph, ty: &str, id: String, fields: Map<String, Value>, docs: Vec<Doc>) {
    g.read += 1;
    let key = (ty.to_string(), id.clone());
    match g.index.get(&key) {
        Some(&i) => {
            let n = &mut g.nodes[i];
            for (k, v) in fields {
                n.fields.entry(k).or_insert(v);
            }
            n.docs.extend(docs);
            n.sources += 1;
        }
        None => {
            g.index.insert(key, g.nodes.len());
            g.nodes.push(Node { ty: ty.to_string(), id, fields, docs, label: String::new(), sources: 1 });
        }
    }
}

fn file_name_parts(path: &Path) -> (String, String) {
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    (name, stem)
}

fn system_fields(rel_path: &str, name: &str, stem: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("_path".into(), Value::String(rel_path.to_string()));
    m.insert("_name".into(), Value::String(name.to_string()));
    m.insert("_stem".into(), Value::String(stem.to_string()));
    m
}

/// Where the files or folders of one source lie, by the id each gives.
#[derive(Default)]
struct Places {
    of: HashMap<String, String>,
    /// Id, the first place and another one.
    twice: Vec<(String, String, String)>,
}

impl Places {
    fn add(&mut self, id: &str, place: &str) {
        match self.of.get(id) {
            None => {
                self.of.insert(id.to_string(), place.to_string());
            }
            // (two patterns may find the same file)
            Some(first) if first != place => self.twice.push((id.to_string(), first.clone(), place.to_string())),
            Some(_) => {}
        }
    }

    /// Several sources make one node on purpose. Two files of one source do so
    /// only because their names give the same id, and one hides the other.
    fn tell(self, ty: &str, g: &mut Graph) {
        const NAMED: usize = 5;
        for (id, first, other) in self.twice.iter().take(NAMED) {
            let msg = format!(
                "{ty} {id:?} is in two places, {first} and {other}, and both became one node: where they differ, only the first is seen. Rename one of them, or give the source an `id` that tells them apart"
            );
            g.warnings.push(msg.clone());
            g.duplicates.push(msg.clone());
            if let Some(i) = g.node(ty, id) {
                let note = g.notes.entry(i).or_default();
                if !note.is_empty() {
                    note.push_str("; ");
                }
                note.push_str(&msg);
            }
        }
        if self.twice.len() > NAMED {
            g.warnings.push(format!("{ty}: {} more files or folders have an id that another one of the same source has", self.twice.len() - NAMED));
        }
    }
}

/// Whether the log says that somebody has this folder.
fn folder_now(cfg: &Config, root: &Path, t: &TypeDef, name: &str) -> bool {
    t.sources.iter().any(|s| {
        let SourceDef::Events(ev) = s else { return false };
        let Some(field) = ev.write.as_ref().and_then(|w| w.folder_field.as_ref()) else { return false };
        replay(cfg, root, t, ev).is_ok_and(|(all, _)| all.iter().any(|(_, f)| f.get(field).is_some_and(|v| *v == name)))
    })
}

fn load_type(cfg: &Config, root: &Path, t: &TypeDef, g: &mut Graph) -> Result<(), String> {
    let ex = &cfg.settings.exclude;
    let start = g.nodes.len();
    for (si, src) in t.sources.iter().enumerate() {
        let before = g.read;
        let mut from = Places::default();
        match src {
            SourceDef::Files { pattern, id, doc, extract } => {
                let extracts = compile_extracts(extract)?;
                for p in pattern.list() {
                    for path in util::walk_glob(root, &p, ex, false)? {
                        let r = rel(root, &path);
                        let (name, stem) = file_name_parts(&path);
                        let Some(nid) = id_from(id, &name, &stem, &r)? else { continue };
                        let page = read_page(&path)?;
                        let text = page.text();
                        let mut fields = system_fields(&r, &name, &stem);
                        for (k, v) in parse_structured(&path, &text)? {
                            fields.entry(k).or_insert(v);
                        }
                        for (ex, re, all) in &extracts {
                            apply_extract(&mut fields, &ex.field, re, *all, &text);
                        }
                        from.add(&nid, &r);
                        upsert(g, &t.name, nid, fields, vec![Doc::of(doc, r, page)]);
                    }
                }
            }
            SourceDef::Dirs { pattern, id, docs, detail, extract } => {
                let extracts = compile_extracts(extract)?;
                // what another program still has open there
                let left = crate::moves::left_behind(root, cfg);
                for p in pattern.list() {
                    for path in util::walk_glob(root, &p, ex, true)? {
                        let r = rel(root, &path);
                        let (name, _) = file_name_parts(&path);
                        if left.contains(&r) && !folder_now(cfg, root, t, &name) {
                            continue;
                        }
                        let Some(nid) = id_from(id, &name, &name, &r)? else { continue };
                        let mut list = Vec::new();
                        for d in docs {
                            let f = path.join(d);
                            if crate::inputs::is_file(&f) {
                                list.push(Doc::of(d, rel(root, &f), read_page(&f)?));
                            }
                        }
                        for d in detail {
                            for f in util::walk_glob(&path, d, ex, false)? {
                                list.push(Doc::of(&rel(&path, &f), rel(root, &f), read_page(&f)?));
                            }
                        }
                        let mut fields = system_fields(&r, &name, &name);
                        for (ex, re, all) in &extracts {
                            let text = ex.doc.as_ref().and_then(|d| list.iter().find(|x| &x.name == d)).map(Doc::text).unwrap_or_default();
                            apply_extract(&mut fields, &ex.field, re, *all, &text);
                        }
                        from.add(&nid, &r);
                        upsert(g, &t.name, nid, fields, list);
                    }
                }
            }
            SourceDef::Records { path, key, pointer, filter } => {
                let rf = Filter::parse(filter.as_ref())?;
                let full = root.join(path);
                let text = read_text(&full).map_err(|e| no_file(t, path, &full, e))?;
                let records: Vec<Value> = if path.ends_with(".jsonl") {
                    text.lines()
                        .filter(|l| !l.trim().is_empty())
                        .enumerate()
                        .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("{path}:{}: {e}", i + 1)))
                        .collect::<Result<_, _>>()?
                } else {
                    let doc = parse_document(&full, &text)?;
                    let target = match pointer {
                        Some(p) => doc.pointer(p).cloned().ok_or_else(|| format!("{path}: pointer {p} not found"))?,
                        None => doc,
                    };
                    match target {
                        Value::Array(a) => a,
                        _ => return Err(format!("{path}: records must be an array")),
                    }
                };
                for (i, rec) in records.into_iter().enumerate() {
                    let Value::Object(obj) = rec else { return Err(format!("{path}: record {} is not an object", i + 1)) };
                    if !rf.eval(&|k| obj.get(k).cloned()) {
                        continue;
                    }
                    let k = record_key(&obj, key).ok_or_else(|| format!("{path}: record {} has no {key}", i + 1))?;
                    let mut fields = obj;
                    fields.insert("_path".into(), Value::String(path.clone()));
                    upsert(g, &t.name, k, fields, Vec::new());
                }
            }
            SourceDef::Inline { key, records } => {
                for (i, rec) in records.iter().enumerate() {
                    let Value::Object(obj) = rec else { return Err(format!("type {}: inline record {} is not an object", t.name, i + 1)) };
                    let k = record_key(obj, key).ok_or_else(|| format!("type {}: inline record {} has no {key}", t.name, i + 1))?;
                    upsert(g, &t.name, k, obj.clone(), Vec::new());
                }
            }
            SourceDef::Sections { path, levels, .. } => {
                let full = root.join(path);
                let text = read_text(&full).map_err(|e| no_file(t, path, &full, e))?;
                let mut secs = Vec::new();
                for (raw, level, body, line) in split_sections(&text, levels) {
                    // `## Title {#anchor}`: the anchor is a stable id that survives
                    // renaming the title; the title stays available as `heading`
                    let (heading, id, body) = match section_anchor(&raw) {
                        Some((title, anchor)) => {
                            let body = body.replacen(&raw, &title, 1);
                            (title, anchor, body)
                        }
                        None => (raw.clone(), raw.clone(), body),
                    };
                    secs.push((raw, heading, id, body, level, line));
                }
                // id -> line of the first heading (in file order) that has it
                let mut first_line: HashMap<String, usize> = HashMap::new();
                for s in &secs {
                    let e = first_line.entry(s.2.clone()).or_insert(s.5);
                    *e = (*e).min(s.5);
                }
                let mut dups: Vec<(String, String, String)> = Vec::new();
                for (raw, heading, id, body, level, line) in secs {
                    // a repeated id would merge two sections into one node and
                    // hide the later text: keep the first, give the later its
                    // own id and say so
                    let (id, dup) = match first_line.get(&id).copied().filter(|f| *f != line) {
                        Some(first) => {
                            let moved = format!("{id}@{line}");
                            let what = if raw == heading { "title" } else { "anchor" };
                            let msg = format!(
                                "{} {path}:{line} repeats the {what} {id:?} of {path}:{first}; the first keeps the id, this section is {} {moved:?} until it gets its own {what}",
                                t.name, t.name
                            );
                            g.warnings.push(msg.clone());
                            g.duplicates.push(msg.clone());
                            (moved, Some((id, msg)))
                        }
                        None => (id, None),
                    };
                    let mut fields = system_fields(path, &id, &id);
                    fields.insert("heading".into(), Value::String(heading));
                    fields.insert("level".into(), Value::from(level));
                    upsert(g, &t.name, id.clone(), fields, vec![Doc::new("body", path.clone(), body)]);
                    if let Some((orig, msg)) = dup {
                        dups.push((orig, id, msg));
                    }
                }
                // every node involved notes the repeat when it is read
                for (orig, moved, msg) in dups {
                    for k in [orig, moved] {
                        if let Some(i) = g.node(&t.name, &k) {
                            let note = g.notes.entry(i).or_default();
                            if !note.is_empty() {
                                note.push_str("; ");
                            }
                            note.push_str(&msg);
                        }
                    }
                }
            }
            SourceDef::Events(ev) => {
                let (records, problems) = replay(cfg, root, t, ev).map_err(|e| no_file(t, &ev.path, &root.join(&ev.path), e))?;
                g.load_errors.extend(problems);
                for (k, fields) in records {
                    upsert(g, &t.name, k, fields, Vec::new());
                }
            }
        }
        from.tell(&t.name, g);
        if g.read == before {
            g.unread.push((t.name.clone(), si));
        }
    }
    let n_src = t.sources.len();
    let range = start..g.nodes.len();
    if t.require_all_sources {
        let bad: Vec<String> = g.nodes[range.clone()].iter().filter(|n| n.sources != n_src).map(|n| n.id.clone()).collect();
        if !bad.is_empty() {
            // reported, not fatal: the rest of the workspace stays readable
            g.load_errors.push(format!("type {}: nodes missing from some source, or found twice in one {bad:?}", t.name));
        }
    }
    // derived fields
    for d in &t.derive {
        let re = util::regex(&d.pattern).map_err(|e| format!("derive {}: {e}", d.field))?;
        for n in &mut g.nodes[range.clone()] {
            if let Some(v) = n.fields.get(&d.from).map(value_str)
                && let Some(c) = re.captures(&v)
            {
                let mut out = String::new();
                c.expand(&d.replace, &mut out);
                n.fields.insert(d.field.clone(), Value::String(out));
            }
        }
    }
    let label = t.label.clone().unwrap_or_else(|| "{id}".into());
    for n in &mut g.nodes[range.clone()] {
        n.label = n.render(&label);
    }
    // checks
    for c in &t.checks {
        if let Err((msg, warn)) = run_check(c, &g.nodes[range.clone()], &t.name, root, &cfg.maps) {
            if warn {
                g.warnings.push(msg);
            } else {
                return Err(msg);
            }
        }
    }
    // aliases
    let split = t.alias_split.as_deref().map(util::regex).transpose().map_err(|e| format!("alias_split: {e}"))?;
    for i in range {
        let old = g.nodes[i].fields.remove(FORMER);
        let n = &g.nodes[i];
        let mut keys: Vec<String> = vec![n.id.clone(), n.get_str("_name")];
        for a in &t.aliases {
            match n.get(a) {
                Some(Value::Array(items)) => keys.extend(items.iter().map(value_str)),
                Some(v) => keys.push(value_str(&v)),
                None => {}
            }
        }
        let mut extra = Vec::new();
        if let Some(re) = &split {
            for k in &keys {
                extra.extend(re.split(k).map(|s| s.trim().to_string()));
            }
        }
        keys.extend(extra);
        let called: Vec<String> = keys.iter().filter_map(|k| names::called_by(k)).map(|k| norm(&k)).collect();
        let keys: Vec<String> = keys.iter().map(|k| norm(k)).filter(|k| !k.is_empty()).collect();
        for w in old.iter().filter_map(Value::as_array).flatten().map(value_str) {
            let k = norm(&w);
            if !k.is_empty() && !keys.contains(&k) && !called.contains(&k) {
                push_new(g.former.entry(k).or_default(), i);
                push_new(g.former_of.entry(i).or_default(), w);
            }
        }
        for (list, words) in [(&mut g.called, called), (&mut g.aliases, keys)] {
            for k in words {
                push_new(list.entry(k).or_default(), i);
            }
        }
    }
    Ok(())
}

fn run_check(c: &CheckDef, nodes: &[Node], ty: &str, root: &Path, maps: &Maps) -> Result<(), (String, bool)> {
    let parse = |f: &Option<Value>, warn: bool| Filter::parse(f.as_ref()).map_err(|e| (e, warn));
    match c {
        CheckDef::Pattern { field, pattern, template, filter, warn } => {
            let f = parse(filter, *warn)?;
            for n in nodes.iter().filter(|n| n.matches(&f)) {
                let pat = match template {
                    Some(t) => n.render_maps(t, maps),
                    None => pattern.clone(),
                };
                let re = util::regex(&pat).map_err(|e| (format!("check pattern: {e}"), *warn))?;
                if !re.is_match(&n.get_str(field)) {
                    return Err((format!("{ty} {}: field {field} does not match {pat}", n.id), *warn));
                }
            }
        }
        CheckDef::Unique { field, filter, warn } => {
            let f = parse(filter, *warn)?;
            let mut seen = HashSet::new();
            for n in nodes.iter().filter(|n| n.matches(&f)) {
                let v = n.get_str(field);
                if !v.is_empty() && !seen.insert(v.clone()) {
                    return Err((format!("{ty}: duplicate {field} {v}"), *warn));
                }
            }
        }
        CheckDef::CountPerGroup { group, scope, filter, count, warn } => {
            let s = parse(scope, *warn)?;
            let f = parse(filter, *warn)?;
            let mut counts: Vec<(String, usize)> = Vec::new();
            for n in nodes.iter().filter(|n| n.matches(&s)) {
                let g = n.get_str(group);
                let hit = n.matches(&f) as usize;
                match counts.iter_mut().find(|(k, _)| *k == g) {
                    Some(e) => e.1 += hit,
                    None => counts.push((g, hit)),
                }
            }
            for (g, n) in counts {
                if n != *count {
                    return Err((format!("{ty}: group {group}={g} has {n} matching nodes, expected {count}"), *warn));
                }
            }
        }
        CheckDef::EqualFields { fields, filter, warn } => {
            let f = parse(filter, *warn)?;
            for n in nodes.iter().filter(|n| n.matches(&f)) {
                let vals: Vec<String> = fields.iter().map(|x| n.get_str(x)).collect();
                if vals.windows(2).any(|w| w[0] != w[1]) {
                    return Err((format!("{ty} {}: fields {fields:?} differ {vals:?}", n.id), *warn));
                }
            }
        }
        CheckDef::RequireFiles { files, filter, warn } => {
            let f = parse(filter, *warn)?;
            let mut missing = Vec::new();
            for n in nodes.iter().filter(|n| n.matches(&f)) {
                let base = root.join(n.get_str("_path"));
                for file in files {
                    if !crate::inputs::is_file(&base.join(file)) {
                        missing.push(format!("{}/{file}", n.get_str("_path")));
                    }
                }
            }
            if !missing.is_empty() {
                return Err((format!("{ty}: missing files {missing:?}"), *warn));
            }
        }
        CheckDef::DocSize { doc, max_lines, max_bytes, filter, warn } => {
            let f = parse(filter, *warn)?;
            let mut big = Vec::new();
            for n in nodes.iter().filter(|n| n.matches(&f)) {
                if let Some(d) = n.doc(doc) {
                    let lines = d.text().lines().count();
                    if max_lines.is_some_and(|m| lines > m) || max_bytes.is_some_and(|m| d.page.bytes() > m) {
                        big.push(n.id.clone());
                    }
                }
            }
            if !big.is_empty() {
                return Err((format!("{ty}: {doc} over size limit for {big:?}"), *warn));
            }
        }
    }
    Ok(())
}

type Extract<'a> = (&'a crate::config::ExtractDef, std::sync::Arc<Regex>, bool);

fn compile_extracts(list: &[crate::config::ExtractDef]) -> Result<Vec<Extract<'_>>, String> {
    list.iter().map(|e| Ok((e, util::regex(&format!("(?m){}", e.pattern)).map_err(|x| format!("extract {}: {x}", e.field))?, e.all))).collect()
}

fn apply_extract(fields: &mut Map<String, Value>, field: &str, re: &Regex, all: bool, text: &str) {
    let caps: Vec<String> = re.captures_iter(text).map(|c| c.get(1).or(c.get(0)).unwrap().as_str().trim().to_string()).collect();
    if all {
        fields.insert(field.to_string(), Value::Array(caps.into_iter().map(Value::String).collect()));
    } else if let Some(first) = caps.into_iter().next() {
        fields.insert(field.to_string(), Value::String(first));
    }
}

pub(crate) fn record_key(obj: &Map<String, Value>, key: &str) -> Option<String> {
    let k = if key.contains('{') { util::render_template(key, |f| obj.get(f).map(value_str)) } else { obj.get(key).map(value_str).unwrap_or_default() };
    (!k.is_empty()).then_some(k)
}

/// `Title {#anchor}` -> (Title, anchor).
pub fn section_anchor(heading: &str) -> Option<(String, String)> {
    let h = heading.trim_end();
    let rest = h.strip_suffix('}')?;
    let at = rest.rfind("{#")?;
    let anchor = &rest[at + 2..];
    if anchor.is_empty() || !anchor.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    Some((rest[..at].trim_end().to_string(), anchor.to_string()))
}

/// Split Markdown into (heading, level, text, 1-based heading line) sections,
/// in the order they close (a section after the sections inside it). Fenced
/// code is skipped.
pub fn split_sections(text: &str, levels: &[usize]) -> Vec<(String, usize, String, usize)> {
    let mut out: Vec<(String, usize, String, usize)> = Vec::new();
    let mut fence = false;
    let mut open: Vec<(String, usize, Vec<&str>, usize)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        let level = if fence { 0 } else { line.chars().take_while(|c| *c == '#').count() };
        if level > 0 && line[level..].starts_with(' ') {
            while open.last().is_some_and(|(_, l, _, _)| *l >= level) {
                let (h, l, body, at) = open.pop().unwrap();
                out.push((h, l, body.join("\n") + "\n", at));
            }
            if levels.contains(&level) {
                open.push((line[level..].trim().to_string(), level, Vec::new(), n + 1));
            }
        }
        for (_, _, body, _) in &mut open {
            body.push(line);
        }
    }
    while let Some((h, l, body, at)) = open.pop() {
        out.push((h, l, body.join("\n") + "\n", at));
    }
    out
}

/// In the error about a file that is not there.
pub(crate) const NO_FILE: &str = "there is no such file";

/// The error of reading a file that a source names. When it is not there, that
/// is a matter of the settings, and the error says of which.
fn no_file(t: &TypeDef, path: &str, full: &Path, e: String) -> String {
    if crate::inputs::expired() || crate::inputs::is_file(full) {
        return e;
    }
    format!("{path}: {NO_FILE}. seogo.toml names it in the sources of type {}: make the file, or correct seogo.toml", t.name)
}

/// Replayed records: (key, fields) in first-seen order.
pub type Replayed = Vec<(String, Map<String, Value>)>;

/// The field with the name of a node: `name`, or else the one its label is or its
/// first alias.
pub(crate) fn name_field(t: &TypeDef) -> Option<&str> {
    let label = t.label.as_deref().unwrap_or("");
    if t.aliases.iter().any(|a| a == "name") || label.contains("{name}") {
        return Some("name");
    }
    let only = label.strip_prefix('{').and_then(|l| l.strip_suffix('}')).filter(|l| !l.contains(['{', '[', '.']) && *l != "id");
    only.or_else(|| t.aliases.first().map(String::as_str))
}

/// The names that a line takes from a node: those it lists itself, else the old
/// name, what the node was called and the parts of its aliases that have that
/// name in them. Other parts are a team or a role.
fn names_before(t: &TypeDef, split: Option<&Regex>, before: &Map<String, Value>, data: &Map<String, Value>, told: Option<Value>) -> Vec<String> {
    if let Some(told) = told {
        return told.as_array().into_iter().flatten().map(value_str).collect();
    }
    let Some(field) = name_field(t) else { return Vec::new() };
    let old = before.get(field).map(value_str).unwrap_or_default();
    if util::is_blank(&old) || data.get(field).is_none_or(|new| value_str(new) == old) {
        return Vec::new();
    }
    let mut out = vec![old.clone()];
    out.extend(names::called_by(&old));
    for a in &t.aliases {
        let values = match before.get(a) {
            Some(Value::Array(v)) => v.iter().map(value_str).collect(),
            Some(v) => vec![value_str(v)],
            None => vec![],
        };
        for v in values {
            let parts = split.into_iter().flat_map(|re| re.split(&v)).map(|p| p.trim().to_string());
            for p in parts.chain([v.clone()]).filter(|p| p.contains(&old)).collect::<Vec<_>>() {
                push_new(&mut out, p);
            }
        }
    }
    out
}

/// Replay an append-only event log into (key, fields) in first-seen order. The
/// names that a node had before are its field [`FORMER`].
/// A line that cannot be applied is skipped and its problem returned in the
/// second list; only an unreadable file is an error.
pub fn replay(cfg: &Config, root: &Path, t: &TypeDef, ev: &EventsDef) -> Result<(Replayed, Vec<String>), String> {
    let mut problems: Vec<String> = Vec::new();
    macro_rules! skip {
        ($e:expr) => {{
            problems.push($e);
            continue;
        }};
    }
    let path = root.join(&ev.path);
    let text = read_text(&path)?;
    let today = util::today(cfg.settings.utc_offset_hours);
    let mut order: Vec<String> = Vec::new();
    let mut state: HashMap<String, Map<String, Value>> = HashMap::new();
    let mut created_at: HashMap<String, String> = HashMap::new();
    let mut former: HashMap<String, Vec<String>> = HashMap::new();
    let split = t.alias_split.as_deref().map(util::regex).transpose().map_err(|e| format!("alias_split: {e}"))?;
    let status = &ev.status_field;
    // parse every line first, then replay in (date, recorded, event id, line)
    // order: lines merged from several PCs give the same result on every PC
    let mut events: Vec<(String, String, Map<String, Value>)> = Vec::new();
    let mut seen_ids: HashMap<String, String> = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let at = format!("{}:{}", ev.path, i + 1);
        if line.trim().is_empty() {
            continue;
        }
        let obj: Map<String, Value> = match serde_json::from_str::<Value>(line) {
            Ok(Value::Object(o)) => o,
            Ok(_) => skip!(format!("{at} event must be an object")),
            Err(e) => skip!(format!("{at} {e}")),
        };
        if has_duplicate_keys(line) {
            skip!(format!("{at} duplicate JSON key"));
        }
        let mut sort = String::new();
        if let Some(of) = &ev.order {
            let d = obj.get(of).and_then(Value::as_str).unwrap_or("");
            if !util::is_date(d) || (ev.no_future && d > today.as_str()) {
                skip!(format!("{at} invalid {of} {d:?}"));
            }
            sort.push_str(d);
        }
        sort.push('\u{1}');
        if let Some(f) = &ev.recorded {
            sort.push_str(obj.get(f).and_then(Value::as_str).unwrap_or(""));
        }
        sort.push('\u{1}');
        if let Some(f) = &ev.event_id
            && let Some(id) = obj.get(f).map(value_str).filter(|s| !s.is_empty())
        {
            if let Some(prev) = seen_ids.insert(id.clone(), at.clone()) {
                skip!(format!("{at} event {f} {id} also at {prev} (the same event twice)"));
            }
            sort.push_str(&id);
        }
        sort.push_str(&format!("\u{1}{i:010}"));
        events.push((sort, at, obj));
    }
    if ev.order.is_some() || ev.recorded.is_some() || ev.event_id.is_some() {
        events.sort_by(|a, b| a.0.cmp(&b.0));
    }
    for (_, at, obj) in events {
        let Some(op) = obj.get(&ev.op).and_then(Value::as_str).map(String::from) else { skip!(format!("{at} missing {}", ev.op)) };
        if ev.skip.contains(&op) {
            continue;
        }
        let Some(key) = obj.get(&ev.key).map(value_str).filter(|s| !s.is_empty()) else { skip!(format!("{at} missing {}", ev.key)) };
        let mut data = obj.clone();
        data.remove(&ev.op);
        for f in [&ev.order, &ev.event_id, &ev.recorded].into_iter().flatten() {
            data.remove(f);
        }
        data.remove(&ev.key);
        for x in &ev.exclude_fields {
            data.remove(x);
        }
        let active = state.get(&key).map(|f| f.get(status).and_then(Value::as_str) == Some(&ev.active_value));
        let apply = |target: &mut Map<String, Value>, data: Map<String, Value>| {
            for (k, v) in data {
                if ev.clear_value.as_ref().is_some_and(|c| v.as_str() == Some(c)) {
                    let prefix = format!("{k}_");
                    target.retain(|f, _| f != &k && !f.starts_with(&prefix));
                } else {
                    target.insert(k, v);
                }
            }
        };
        if ev.create.contains(&op) {
            if active.is_some() {
                let first = created_at.get(&key).cloned().unwrap_or_default();
                skip!(format!(
                    "{at} {} {key} is created again (first at {first}); if two computers added it before a sync, give one of them a new {}",
                    ev.key, ev.key
                ));
            }
            created_at.insert(key.clone(), at.clone());
            let mut f = Map::new();
            f.insert(ev.key.clone(), Value::String(key.clone()));
            data.remove(FORMER);
            apply(&mut f, data);
            f.insert(status.clone(), Value::String(ev.active_value.clone()));
            order.push(key.clone());
            state.insert(key, f);
        } else if ev.suspend.contains(&op) || ev.resume.contains(&op) {
            let Some(f) = state.get_mut(&key) else { skip!(format!("{at} unknown {} {key}", ev.key)) };
            let cur = f.get(status).and_then(Value::as_str).unwrap_or("").to_string();
            let (need, next) = if ev.suspend.contains(&op) { (&ev.active_value, &ev.dormant_value) } else { (&ev.dormant_value, &ev.active_value) };
            if &cur != need {
                skip!(format!("{at} {op} not allowed while {cur}"));
            }
            // suspend/resume only change the state (a reason is allowed via exclude_fields)
            if !data.is_empty() {
                skip!(format!("{at} {op} must not change fields"));
            }
            f.insert(status.clone(), Value::String(next.clone()));
        } else if ev.update.contains(&op) || ev.end.contains(&op) || ev.reopen.contains(&op) {
            let cur = state.get(&key).map(|f| f.get(status).and_then(Value::as_str).unwrap_or("").to_string());
            let Some(cur) = cur else { skip!(format!("{at} unknown {} {key}", ev.key)) };
            // update and end: while active or dormant; reopen: only once ended
            let current = cur == ev.active_value || cur == ev.dormant_value;
            let reopen = ev.reopen.contains(&op);
            if current == reopen {
                skip!(format!("{at} {op} not allowed while {}", if current { cur.as_str() } else { "inactive" }));
            }
            if ev.update.contains(&op) && data.is_empty() {
                skip!(format!("{at} empty {op}"));
            }
            if ev.end.contains(&op) && !data.is_empty() {
                skip!(format!("{at} {op} must not change fields"));
            }
            let f = state.get_mut(&key).unwrap();
            let told = data.remove(FORMER);
            for w in names_before(t, split.as_deref(), f, &data, told) {
                push_new(former.entry(key.clone()).or_default(), w);
            }
            apply(f, data);
            // an update keeps the state (a dormant node stays dormant)
            let new_status = if ev.end.contains(&op) {
                ev.ended_value.clone()
            } else if reopen {
                ev.active_value.clone()
            } else {
                cur
            };
            f.insert(status.clone(), Value::String(new_status));
        } else {
            skip!(format!("{at} unknown op {op}"));
        }
    }
    let records = order
        .into_iter()
        .map(|k| {
            let mut f = state.remove(&k).unwrap();
            if let Some(old) = former.remove(&k) {
                f.insert(FORMER.into(), Value::from(old));
            }
            (k, f)
        })
        .collect();
    Ok((records, problems))
}

/// Detect duplicate keys at the top level of a single-line JSON object.
fn has_duplicate_keys(line: &str) -> bool {
    struct Keys(Vec<String>);
    impl<'de> serde::Deserialize<'de> for Keys {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Keys;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Keys, A::Error> {
                    let mut keys = Vec::new();
                    while let Some(k) = m.next_key::<String>()? {
                        let _: serde::de::IgnoredAny = m.next_value()?;
                        keys.push(k);
                    }
                    Ok(Keys(keys))
                }
            }
            d.deserialize_map(V)
        }
    }
    match serde_json::from_str::<Keys>(line) {
        Ok(Keys(k)) => {
            let set: HashSet<&String> = k.iter().collect();
            set.len() != k.len()
        }
        Err(_) => false,
    }
}

/// Fields of a structured file: Markdown frontmatter or a whole TOML/YAML/JSON object.
fn parse_structured(path: &Path, text: &str) -> Result<Map<String, Value>, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let v = match ext.as_str() {
        "md" | "markdown" => match frontmatter(text) {
            Some(fm) => yaml_to_json(fm).map_err(|e| format!("{}: frontmatter {e}", path.display()))?,
            None => return Ok(Map::new()),
        },
        "toml" | "yaml" | "yml" | "json" => parse_document(path, text)?,
        _ => return Ok(Map::new()),
    };
    Ok(match v {
        Value::Object(o) => o,
        _ => Map::new(),
    })
}

fn parse_document(path: &Path, text: &str) -> Result<Value, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "toml" => toml::from_str::<Value>(text).map_err(|e| format!("{}: {e}", path.display())),
        "yaml" | "yml" => yaml_to_json(text).map_err(|e| format!("{}: {e}", path.display())),
        "json" => serde_json::from_str(text).map_err(|e| format!("{}: {e}", path.display())),
        _ => Err(format!("{}: unsupported structured format", path.display())),
    }
}

/// The YAML block between leading `---` lines, if any.
pub fn frontmatter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---\n").map(|e| e + 1).or_else(|| rest.strip_suffix("\n---").map(|r| r.len() + 1))?;
    Some(&rest[..end])
}

/// Frontmatter parsed as YAML (None when missing or invalid).
pub fn frontmatter_value(text: &str, key: &str) -> Option<String> {
    let v = yaml_to_json(frontmatter(text)?).ok()?;
    v.get(key).filter(|x| !x.is_null()).map(value_str)
}

fn yaml_to_json(text: &str) -> Result<Value, String> {
    let docs = yaml_rust2::YamlLoader::load_from_str(text).map_err(|e| e.to_string())?;
    Ok(docs.into_iter().next().map(conv_yaml).unwrap_or(Value::Null))
}

fn conv_yaml(y: yaml_rust2::Yaml) -> Value {
    use yaml_rust2::Yaml;
    match y {
        Yaml::Real(s) => s.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).unwrap_or(Value::String(s)),
        Yaml::Integer(i) => Value::from(i),
        Yaml::String(s) => Value::String(s),
        Yaml::Boolean(b) => Value::Bool(b),
        Yaml::Array(a) => Value::Array(a.into_iter().map(conv_yaml).collect()),
        Yaml::Hash(h) => Value::Object(
            h.into_iter()
                .map(|(k, v)| {
                    (
                        match conv_yaml(k) {
                            Value::String(s) => s,
                            o => o.to_string(),
                        },
                        conv_yaml(v),
                    )
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn type_nodes(g: &Graph, ty: &str, f: &Filter) -> Vec<usize> {
    g.of_type(ty).filter(|(_, n)| n.matches(f)).map(|(i, _)| i).collect()
}

fn build_relation(g: &mut Graph, r: &RelationDef, seen: &mut HashSet<(String, usize, usize)>) -> Result<(), String> {
    match r {
        RelationDef::Field { name, from, to, field, target_field, from_where, to_where } => {
            let ff = Filter::parse(from_where.as_ref())?;
            let tf = Filter::parse(to_where.as_ref())?;
            let mut targets: HashMap<String, Vec<usize>> = HashMap::new();
            for t in type_nodes(g, to, &tf) {
                if let Some(v) = g.nodes[t].get(target_field) {
                    targets.entry(value_str(&v)).or_default().push(t);
                }
            }
            for f in type_nodes(g, from, &ff) {
                let vals: Vec<String> = match g.nodes[f].get(field) {
                    Some(Value::Array(a)) => a.iter().map(value_str).collect(),
                    Some(v) => vec![value_str(&v)],
                    None => vec![],
                };
                for v in vals {
                    for &t in targets.get(&v).map(|x| x.as_slice()).unwrap_or(&[]) {
                        add_edge(g, name, f, t, seen);
                    }
                }
            }
        }
        RelationDef::SameField { name, from, to, field, from_where, to_where } => {
            let ff = Filter::parse(from_where.as_ref())?;
            let tf = Filter::parse(to_where.as_ref())?;
            let mut targets: HashMap<String, Vec<usize>> = HashMap::new();
            for t in type_nodes(g, to, &tf) {
                if let Some(v) = g.nodes[t].get(field) {
                    targets.entry(value_str(&v)).or_default().push(t);
                }
            }
            for f in type_nodes(g, from, &ff) {
                let Some(v) = g.nodes[f].get(field) else { continue };
                for &t in targets.get(&value_str(&v)).map(|x| x.as_slice()).unwrap_or(&[]) {
                    add_edge(g, name, f, t, seen);
                }
            }
        }
        RelationDef::Table(t) => build_table(g, t, seen)?,
        RelationDef::Cross { name, from, to, from_where, to_where } => {
            let ff = Filter::parse(from_where.as_ref())?;
            let tf = Filter::parse(to_where.as_ref())?;
            let tos = type_nodes(g, to, &tf);
            for f in type_nodes(g, from, &ff) {
                for &t in &tos {
                    add_edge(g, name, f, t, seen);
                }
            }
        }
        RelationDef::Links { name, from, to, doc } => {
            let mut by_path: HashMap<String, usize> = HashMap::new();
            for (i, n) in g.of_type(to) {
                by_path.insert(n.get_str("_path"), i);
                for d in &n.docs {
                    if !d.path.is_empty() {
                        by_path.insert(d.path.clone(), i);
                    }
                }
            }
            let mut add = Vec::new();
            for (i, n) in g.of_type(from) {
                for d in n.docs.iter().filter(|d| doc.as_ref().is_none_or(|x| x == &d.name) && !d.path.is_empty()) {
                    for target in d.page.targets() {
                        let base = Path::new(&d.path).parent().map(|p| p.to_path_buf()).unwrap_or_default();
                        if let Some(resolved) = join_rel(&base, target)
                            && let Some(&t) = by_path.get(&resolved)
                        {
                            add.push((i, t));
                        }
                    }
                }
            }
            for (a, b) in add {
                add_edge(g, name, a, b, seen);
            }
        }
        RelationDef::Parent { name, from, to } => {
            let mut dirs: HashMap<String, usize> = HashMap::new();
            for (i, n) in g.of_type(to) {
                dirs.insert(n.get_str("_path"), i);
            }
            let mut add = Vec::new();
            for (i, n) in g.of_type(from) {
                let p = n.get_str("_path");
                let mut cur = Path::new(&p).parent();
                while let Some(dir) = cur {
                    let key = dir.to_string_lossy().replace('\\', "/");
                    if let Some(&t) = dirs.get(&key)
                        && t != i
                    {
                        add.push((i, t));
                        break;
                    }
                    cur = dir.parent();
                }
            }
            for (a, b) in add {
                add_edge(g, name, a, b, seen);
            }
        }
    }
    Ok(())
}

/// The files a text links to (`[..](target)`), without web and mail links.
pub(crate) fn link_targets(text: &str) -> Vec<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[[^\]]*\]\(([^)\s]+)\)").unwrap())
        .captures_iter(text)
        .map(|c| c[1].split('#').next().unwrap_or("").to_string())
        .filter(|t| !t.is_empty() && !t.contains("://") && !t.starts_with("mailto:"))
        .collect()
}

/// Join a relative link onto a workspace-relative base, refusing to leave the root.
fn join_rel(base: &Path, link: &str) -> Option<String> {
    let mut parts: Vec<String> = base.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    for seg in link.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s.to_string()),
        }
    }
    Some(parts.join("/"))
}

fn build_table(g: &mut Graph, t: &TableRelation, seen: &mut HashSet<(String, usize, usize)>) -> Result<(), String> {
    let ff = Filter::parse(t.from_where.as_ref())?;
    let tf = Filter::parse(t.to_where.as_ref())?;
    let re = util::regex(&t.pattern).map_err(|e| format!("table pattern: {e}"))?;
    let mut targets: HashMap<String, usize> = HashMap::new();
    for i in type_nodes(g, &t.to, &tf) {
        targets.insert(g.nodes[i].get_str(&t.target_field), i);
    }
    let mut add = Vec::new();
    let mut errors: Vec<((String, usize), Vec<String>)> = Vec::new();
    for f in type_nodes(g, &t.from, &ff) {
        let Some(doc) = g.nodes[f].doc(&t.doc) else { continue };
        let mut errs = Vec::new();
        let mut used = HashSet::new();
        for line in doc.text().lines() {
            if !line.starts_with('|') || t.skip_rows.iter().any(|p| line.starts_with(p.as_str())) {
                continue;
            }
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            if t.strict && (t.cells.is_some_and(|n| cells.len() != n) || cells.last().is_none_or(|c| c.is_empty())) {
                errs.push(format!("table row malformed: {line}"));
                continue;
            }
            let Some(cell) = cells.get(t.cell) else { continue };
            let Some(c) = re.captures(cell) else {
                if t.strict {
                    errs.push(format!("table reference malformed: {cell}"));
                }
                continue;
            };
            let key = c.get(1).or(c.get(0)).unwrap().as_str().to_string();
            let Some(&to) = targets.get(&key) else {
                if t.strict {
                    errs.push(format!("table reference not found or excluded: {key}"));
                }
                continue;
            };
            if !used.insert(to) {
                if t.strict {
                    errs.push(format!("table reference duplicated: {key}"));
                }
                continue;
            }
            for v in &t.verify {
                let got = cells.get(v.cell).copied().unwrap_or("");
                if !v.any_of.iter().any(|tpl| g.nodes[to].render(tpl) == got) {
                    errs.push(format!("table cell {} for {key} does not match ({got})", v.cell));
                }
            }
            add.push((f, to));
        }
        if !errs.is_empty() {
            errors.push(((t.name.clone(), f), errs));
        }
    }
    for (a, b) in add {
        add_edge(g, &t.name, a, b, seen);
    }
    for (k, v) in errors {
        g.rel_errors.entry(k).or_default().extend(v);
    }
    Ok(())
}
