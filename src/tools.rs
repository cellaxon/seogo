//! Tool implementations shared by the MCP server and the CLI.
//! Every function returns JSON (or Markdown for bundles).

use crate::bundle::{self, LookupError};
use crate::fail::{Fail, Kind};
use crate::filter::Filter;
use crate::graph::{Graph, Lookup, Node};
use crate::memory::{Change, ListFilter, MemoryItem};
use crate::search;
use crate::speaker::Ask;
use crate::store::{Snapshot, Workspace};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub fn snap(ws: &Workspace) -> Result<Arc<Snapshot>, String> {
    ws.snapshot()
}

/// What the registry of files notes for seogo itself.
const NOTES: [&str; 4] = [crate::pictures::CHECKED, crate::keep::FROM, crate::media::MEDIA, crate::parts::PARTS];

pub fn node_json(g: &Graph, i: usize, fields: &[String], docs: &[String], with_rel: bool) -> Value {
    let n = &g.nodes[i];
    let mut f = Map::new();
    for (k, v) in &n.fields {
        // (told as `checked`, `media` and `preview`)
        if fields.contains(k) || (fields.is_empty() && !NOTES.contains(&k.as_str())) {
            f.insert(k.clone(), v.clone());
        }
    }
    let mut out = json!({"type": n.ty, "id": n.id, "label": n.label, "fields": f});
    let old = g.former_names(i);
    if !old.is_empty() && (fields.is_empty() || fields.iter().any(|f| f == "former_names")) {
        out["former_names"] = json!(old);
    }
    // a section whose id was repeated in its file: say so where it is read
    if let Some(note) = g.notes.get(&i) {
        out["warning"] = json!(note);
    }
    // asking for fields means: only those (no doc list, no relations)
    let only_fields = !fields.is_empty();
    if !only_fields {
        let list: Vec<Value> = n.docs.iter().map(|d| json!({"name": d.name, "path": d.path, "bytes": d.page.bytes()})).collect();
        out["docs"] = Value::Array(list);
    }
    if !docs.is_empty() {
        let mut texts = Map::new();
        for d in docs {
            if let Some(doc) = n.doc(d) {
                texts.insert(d.clone(), Value::String(doc.text().to_string()));
            }
        }
        out["text"] = Value::Object(texts);
    }
    if with_rel && !only_fields {
        let mut rels: Map<String, Value> = Map::new();
        for &e in &g.out[i] {
            let ed = &g.edges[e];
            let k = ed.rel.clone();
            let entry = rels.entry(k).or_insert_with(|| Value::Array(vec![]));
            entry.as_array_mut().unwrap().push(json!(format!("{}:{}", g.nodes[ed.to].ty, g.nodes[ed.to].id)));
        }
        // somebody may have thousands of photos: how many, not each of them
        let mut files: std::collections::BTreeMap<String, usize> = Default::default();
        let mut any = false;
        for &e in &g.inc[i] {
            let ed = &g.edges[e];
            if ed.rel == "resource_of" {
                any = true;
                let n = &g.nodes[ed.from];
                if n.get_str("status") == "active" {
                    *files.entry(n.get_str("kind")).or_default() += 1;
                }
                continue;
            }
            let k = format!("<-{}", ed.rel);
            let entry = rels.entry(k).or_insert_with(|| Value::Array(vec![]));
            entry.as_array_mut().unwrap().push(json!(format!("{}:{}", g.nodes[ed.from].ty, g.nodes[ed.from].id)));
        }
        out["relations"] = Value::Object(rels);
        if any {
            out["resources"] =
                json!({"count": files, "hint": format!("resource_list with id=\"{}\" and kind lists them; status=\"archived\" those of before", n.id)});
        }
    }
    out
}

/// Every node type: the configured ones, then memory, wiki and resources.
fn type_names(s: &Snapshot) -> Vec<String> {
    let mut names: Vec<String> = s.cfg.types.iter().map(|t| t.name.clone()).collect();
    if let Some(m) = &s.cfg.memory {
        names.push(m.node_type.clone());
    }
    if let Some(w) = &s.cfg.wiki {
        names.push(w.node_type.clone());
    }
    if let Some(r) = &s.cfg.resources {
        names.push(r.node_type.clone());
    }
    names.dedup();
    names
}

pub fn list_types(ws: &Workspace) -> Result<Value, String> {
    let s = snap(ws)?;
    let mut types = Vec::new();
    for name in type_names(&s) {
        let nodes: Vec<&Node> = s.graph.of_type(&name).map(|(_, n)| n).collect();
        let mut fields: Vec<String> = nodes.iter().flat_map(|n| n.fields.keys().cloned()).collect();
        fields.sort();
        fields.dedup();
        let desc = s.cfg.types.iter().find(|t| t.name == name).map(|t| t.description.clone()).unwrap_or_default();
        let mut about = json!({"name": name, "description": desc, "count": nodes.len(), "fields": fields});
        let writes = s.cfg.types.iter().filter(|t| t.name == name).flat_map(|t| &t.sources).filter_map(|s| match s {
            crate::config::SourceDef::Events(e) => e.write.as_ref(),
            _ => None,
        });
        let lists: Vec<&String> = writes.flat_map(|w| w.fields.iter().filter(|(_, f)| f.list).map(|(k, _)| k)).collect();
        if !lists.is_empty() {
            about["lists"] = json!(lists);
        }
        types.push(about);
    }
    let mut rels: Vec<Value> = s.cfg.relations.iter().map(|r| json!({"name": r.name(), "from": r.ends().0, "to": r.ends().1})).collect();
    // relations seogo adds by itself
    if let Some(w) = &s.cfg.wiki {
        rels.push(json!({"name": "links_to", "from": w.node_type, "to": w.node_type, "builtin": true}));
    }
    if let Some(r) = &s.cfg.resources {
        let owners: Vec<String> = r.kinds.iter().flat_map(|k| k.owner_types.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        rels.push(json!({"name": "resource_of", "from": r.node_type, "to": owners, "builtin": true}));
    }
    if let Some(m) = &s.cfg.memory {
        rels.push(json!({"name": m.owner_relation, "from": m.node_type, "to": m.owner_types, "builtin": true}));
    }
    let bundles: Vec<Value> = s.cfg.bundles.iter().map(|b| json!({"name": b.name, "target": b.target, "description": b.description})).collect();
    let mut v =
        json!({"types": types, "relations": rels, "bundles": bundles, "warnings": s.graph.warnings, "loaded_at": s.loaded_at, "load_ms": s.load_ms as u64});
    let catalogs: Vec<Value> = s.cfg.resources.iter().flat_map(|r| &r.catalogs).map(crate::catalog::about).collect();
    if !catalogs.is_empty() {
        v["catalogs"] = json!(catalogs);
    }
    let kinds: Vec<Value> = s.cfg.resources.iter().flat_map(|r| &r.kinds).filter_map(crate::resources::about).collect();
    if !kinds.is_empty() {
        v["resource_kinds"] = json!(kinds);
    }
    if let Some(p) = crate::persona::prepare(&s.cfg, Some(&s.graph), None) {
        v["prepare"] = json!(p);
        let mut rooms = crate::persona::rooms(&s.cfg, &s.graph);
        if rooms.len() > crate::persona::MAX_ROOMS {
            v["rooms_more"] = json!(rooms.len() - crate::persona::MAX_ROOMS);
            rooms.truncate(crate::persona::MAX_ROOMS);
        }
        v["rooms"] = json!(rooms);
    }
    Ok(v)
}

/// One node by id, alias or partial name. Nothing, or several nodes, is an
/// error; an ambiguous one lists the candidates.
pub fn get(ws: &Workspace, id: &str, ty: Option<&str>, fields: &[String], docs: &[String]) -> Result<Value, LookupError> {
    let s = snap(ws)?;
    let g = &s.graph;
    let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
    match g.lookup(id, &types) {
        Lookup::Found(i) => {
            crate::names::note(g.name_note(id, &types, i));
            let docs = if docs.is_empty() && fields.is_empty() { default_docs(&s, &g.nodes[i]) } else { docs.to_vec() };
            let mut v = node_json(g, i, fields, &docs, true);
            presence(ws, &s, i, &mut v);
            if v.get("present").is_some() && fields.is_empty() {
                crate::write::verify_hash(ws, &g.nodes[i], &mut v);
                if let Some(rc) = &s.cfg.resources {
                    let here = v["present"] == true;
                    crate::pictures::Pictures::new(ws, &s, rc, rc.max_bytes).tell(&g.nodes[i], &mut v, here);
                }
            }
            Ok(v)
        }
        Lookup::Missing => Err(format!("nothing matches {id:?}").into()),
        Lookup::Ambiguous(c) => Err(bundle::ambiguity(g, id, &c)),
    }
}

/// Registered resources say whether their file is on this PC.
fn presence(ws: &Workspace, s: &Snapshot, i: usize, v: &mut Value) {
    let n = &s.graph.nodes[i];
    if s.cfg.resources.as_ref().is_some_and(|r| r.node_type == n.ty) {
        let rel = n.get_str("path");
        let path = ws.root.join(&rel);
        let here = ws.is_file(&rel);
        v["present"] = json!(here);
        v["absolute_path"] = json!(crate::util::slash_path(&path));
        if !here {
            v["note"] = json!("missing on this PC");
        } else if ws.waiting().has(&rel) {
            v["note"] = json!(crate::write::NOT_YET);
        }
    }
}

fn default_docs(s: &Snapshot, n: &Node) -> Vec<String> {
    s.cfg.types.iter().find(|t| t.name == n.ty).map(|t| t.default_docs.clone()).unwrap_or_default()
}

pub fn get_many(
    ws: &Workspace,
    ids: &[String],
    ty: Option<&str>,
    filter: Option<&Value>,
    fields: &[String],
    docs: &[String],
    limit: usize,
) -> Result<Value, LookupError> {
    let s = snap(ws)?;
    let g = &s.graph;
    let mut out = Vec::new();
    let (private, mut left_out) = (crate::private::owners(&s.cfg), false);
    if !ids.is_empty() {
        let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
        for id in ids {
            let i = bundle::resolve_read(g, id, &types)?;
            let mut v = node_json(g, i, fields, docs, false);
            presence(ws, &s, i, &mut v);
            out.push(v);
        }
    } else {
        let ty = ty.ok_or("give ids or type")?;
        let f = Filter::parse(filter)?;
        for (i, n) in g.of_type(ty) {
            if n.matches(&f) {
                if crate::private::hidden(&s.cfg, &private, &f, n) {
                    left_out = true;
                    continue;
                }
                let mut v = node_json(g, i, fields, docs, false);
                presence(ws, &s, i, &mut v);
                out.push(v);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    let mut v = json!({"count": out.len(), "nodes": out});
    if left_out {
        v["private_note"] = json!(crate::private::left_out_note(&private));
    }
    Ok(v)
}

pub fn query(ws: &Workspace, ty: &str, filter: Option<&Value>, fields: &[String], limit: usize) -> Result<Value, String> {
    get_many(ws, &[], Some(ty), filter, fields, &[], limit).map_err(String::from)
}

pub fn search(ws: &Workspace, text: &str, ty: Option<&str>, filter: Option<&Value>, limit: usize) -> Result<Value, String> {
    let s = snap(ws)?;
    if let Some(t) = ty {
        let known = type_names(&s);
        if !known.iter().any(|k| k == t) {
            return Err(format!("unknown type {t:?} (known: {})", known.join(", ")));
        }
    }
    let f = Filter::parse(filter)?;
    let private = crate::private::owners(&s.cfg);
    let wanted = |n: &Node| n.matches(&f) && !crate::private::hidden(&s.cfg, &private, &f, n);
    let find = |types: &[String], limit| search::search(&s.graph, text, types, wanted, limit, s.cfg.settings.snippet_chars);
    // (whether one of them holds the words is not said)
    let left_out = s.graph.nodes.iter().any(|n| ty.is_none_or(|t| t == n.ty) && crate::private::hidden(&s.cfg, &private, &f, n));
    let noted = |mut v: Value| {
        if left_out {
            v["private_note"] = json!(crate::private::left_out_note(&private));
        }
        v
    };
    let files = s.cfg.resources.as_ref().map(|r| &r.node_type).filter(|t| ty.is_none() && s.graph.of_type(t).next().is_some());
    let Some(files) = files else {
        let hits = find(&ty.map(|t| vec![t.to_string()]).unwrap_or_default(), limit);
        return Ok(noted(json!({"count": hits.len(), "hits": hits})));
    };
    // thousands of photos would hide the people and the wiki: they are only counted
    let others: std::collections::BTreeSet<String> = s.graph.nodes.iter().map(|n| &n.ty).filter(|t| *t != files).cloned().collect();
    let others: Vec<String> = others.into_iter().collect();
    let hits = if others.is_empty() { Vec::new() } else { find(&others, limit) };
    let mut v = json!({"count": hits.len(), "hits": hits});
    let n = find(std::slice::from_ref(files), usize::MAX).len();
    if n > 0 {
        v["note"] = json!(format!("{n} registered file(s), e.g. photos, match too and are not in hits: resource_list with kind and text finds them"));
    }
    Ok(noted(v))
}

pub fn related(ws: &Workspace, id: &str, ty: Option<&str>, relation: Option<&str>, depth: usize) -> Result<Value, LookupError> {
    related_of_type(ws, id, ty, relation, depth, None)
}

/// [`related`], keeping only nodes of `related_type` in the answer. The walk
/// still goes through nodes of other types, so with depth 2 a person reaches
/// the other members of their rooms.
pub fn related_of_type(
    ws: &Workspace,
    id: &str,
    ty: Option<&str>,
    relation: Option<&str>,
    depth: usize,
    related_type: Option<&str>,
) -> Result<Value, LookupError> {
    let s = snap(ws)?;
    let g = &s.graph;
    if let Some(t) = related_type {
        let known = type_names(&s);
        if !known.iter().any(|k| k == t) {
            return Err(LookupError {
                message: format!("unknown type {t:?} in related_type (known: {})", known.join(", ")),
                hint: Some("use one of the type names workspace_types lists".into()),
                candidates: vec![],
            });
        }
    }
    let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
    let start = bundle::resolve_read(g, id, &types)?;
    // "name" = outgoing edges of that relation, "<-name" = incoming, none = both
    let (rel, dir) = match relation {
        Some(r) => match r.strip_prefix("<-") {
            Some(x) => (Some(x), Some(false)),
            None => (Some(r), Some(true)),
        },
        None => (None, None),
    };
    let mut seen = std::collections::HashSet::from([start]);
    let mut frontier = vec![start];
    let mut out = Vec::new();
    for d in 1..=depth.clamp(1, 10) {
        if frontier.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for &n in &frontier {
            let edges = g.out[n].iter().map(|e| (e, true)).chain(g.inc[n].iter().map(|e| (e, false)));
            for (&e, outgoing) in edges {
                let ed = &g.edges[e];
                if rel.is_some_and(|r| r != ed.rel) || dir.is_some_and(|o| o != outgoing) {
                    continue;
                }
                let other = if outgoing { ed.to } else { ed.from };
                if !seen.insert(other) {
                    continue;
                }
                next.push(other);
                let o = &g.nodes[other];
                if related_type.is_some_and(|t| t != o.ty) {
                    continue;
                }
                let via = &g.nodes[n];
                out.push(json!({"type": o.ty, "id": o.id, "label": o.label, "status": o.get_str("status"), "relation": ed.rel, "direction": if outgoing {"out"} else {"in"}, "depth": d, "via": via.id, "via_type": via.ty}));
            }
        }
        frontier = next;
    }
    let hint = match rel {
        Some(rel) if out.is_empty() => why_none(&s, start, rel, dir == Some(true)),
        _ => None,
    };
    let mut v = json!({"from": {"type": g.nodes[start].ty, "id": g.nodes[start].id, "label": g.nodes[start].label}, "count": out.len(), "related": out});
    if let Some(h) = hint {
        v["hint"] = json!(h);
    }
    Ok(v)
}

/// Why a node has nothing of this relation, when the question itself is the reason.
fn why_none(s: &Snapshot, node: usize, rel: &str, outgoing: bool) -> Option<String> {
    let g = &s.graph;
    let has = |list: &[usize]| list.iter().filter(|e| g.edges[**e].rel == rel).count();
    let (n, call) = if outgoing { (has(&g.inc[node]), format!("<-{rel}")) } else { (has(&g.out[node]), rel.to_string()) };
    if n > 0 {
        return Some(format!("this relation goes the other way here, to {n} node(s): call it with relation={call:?}"));
    }
    let known: std::collections::BTreeSet<&str> = s.cfg.relations.iter().map(|r| r.name()).chain(g.edges.iter().map(|e| e.rel.as_str())).collect();
    let names = known.iter().copied().collect::<Vec<_>>().join(", ");
    (!known.contains(rel)).then(|| format!("there is no relation {rel:?} here (known: {names}; \"<-\" before a name asks the other way)"))
}

pub fn bundle(ws: &Workspace, name: &str, target: &str, people: &[String], include: &[String]) -> Result<String, String> {
    bundle_with(ws, &bundle::Request { name, target, people, include, ..Default::default() })
}

pub fn bundle_with(ws: &Workspace, req: &bundle::Request) -> Result<String, String> {
    bundle_chosen(ws, req, &Ask::default()).map(|c| c.text)
}

/// A bundle's text, with the speakers seogo chose.
pub struct Chosen {
    pub text: String,
    /// The ids of the speakers, when seogo chose them.
    pub ids: Option<Vec<String>>,
    /// The bytes of the card in `text`.
    pub card: usize,
    /// The text that a call with `ids` gives. It differs only in the card, which
    /// does not say how they were chosen.
    pub steady: String,
}

impl Chosen {
    /// The place in `steady` of a place in `text` behind the card.
    pub fn steady_offset(&self, at: usize) -> usize {
        (at + self.steady.len()).saturating_sub(self.text.len())
    }
}

/// Render a bundle; [`crate::speaker::choose`] says who speaks.
pub fn bundle_chosen(ws: &Workspace, req: &bundle::Request, ask: &Ask) -> Result<Chosen, String> {
    let s = snap(ws)?;
    let kept = crate::resolve::warning(&ws.root).map(|w| format!("> {w}\n\n")).unwrap_or_default();
    crate::calllog::phase("bundle.render", || {
        let Some(choice) = crate::speaker::choose(&s.cfg, &s.graph, req, ask)? else {
            let text = kept + &bundle::render(&s.cfg, &s.graph, req)?;
            return Ok(Chosen { steady: text.clone(), text, ids: None, card: 0 });
        };
        let req = bundle::Request { people: &choice.ids, ..*req };
        let steady = bundle::render(&s.cfg, &s.graph, &req)?;
        let r = bundle::render_marked(&s.cfg, &s.graph, &bundle::Request { choice: Some(&choice), ..req })?;
        let card: usize = r.stretches().filter(|(m, _)| m.part == bundle::Part::Card).map(|(_, t)| t.len()).sum();
        Ok(Chosen { text: format!("{kept}{}", r.text), ids: Some(choice.ids), card: kept.len() + card, steady: kept + &steady })
    })
}

/// Bytes and characters (Korean text has 3 bytes per character).
#[derive(Default, Clone, Copy)]
struct Size {
    bytes: usize,
    chars: usize,
}

impl Size {
    fn add(&mut self, text: &str) {
        self.bytes += text.len();
        self.chars += text.chars().count();
    }
}

/// Sizes by key, in the order the keys first came.
fn sum_by<'a, K: PartialEq>(items: impl Iterator<Item = (K, &'a str)>) -> Vec<(K, Size)> {
    let mut out: Vec<(K, Size)> = Vec::new();
    for (k, text) in items {
        let at = out.iter().position(|(x, _)| *x == k).unwrap_or_else(|| {
            out.push((k, Size::default()));
            out.len() - 1
        });
        out[at].1.add(text);
    }
    out
}

/// How large one bundle text is and what takes the room. The `parts` add up
/// to the whole. With `detail`, also each rule and doc, and each member.
fn size_json(g: &Graph, t: usize, r: &bundle::Rendered, warn: Option<usize>, detail: bool) -> Value {
    let by_part = sum_by(r.stretches().map(|(m, s)| (m.part, s)));
    let parts: Vec<Value> = bundle::Part::ALL
        .iter()
        .filter_map(|p| by_part.iter().find(|(x, _)| x == p))
        .map(|(p, s)| {
            let mut v = json!({"part": p.name(), "bytes": s.bytes, "chars": s.chars});
            let items = sum_by(r.stretches().filter(|(m, _)| m.part == *p && !m.name.is_empty()).map(|(m, s)| (m.name.as_str(), s)));
            if detail && !items.is_empty() {
                v["items"] = items.iter().map(|(n, s)| json!({"name": n, "bytes": s.bytes, "chars": s.chars})).collect();
            }
            v
        })
        .collect();
    let n = &g.nodes[t];
    let mut v = json!({"id": n.id, "label": n.label, "bytes": r.text.len(), "chars": r.text.chars().count(), "parts": parts});
    if let Some(w) = warn {
        v["warn_bytes"] = json!(w);
        v["over"] = json!(r.text.len() > w);
    }
    let members = sum_by(r.stretches().filter_map(|(m, s)| m.member.map(|i| (i, s))));
    if detail && !members.is_empty() {
        v["members"] = members.iter().map(|(i, s)| json!({"id": g.nodes[*i].id, "label": g.nodes[*i].label, "bytes": s.bytes, "chars": s.chars})).collect();
    }
    v
}

/// Sizes of a bundle: of one target in detail, or (no `target`) of every
/// target the bundle has a case for.
pub fn bundle_sizes(ws: &Workspace, name: &str, target: Option<&str>, req: &bundle::Request) -> Result<Value, String> {
    let s = snap(ws)?;
    let g = &s.graph;
    let ty = bundle::find(&s.cfg, name)?.target.clone();
    let size = |t: usize, detail: bool| -> Result<Value, Fail> {
        let r = bundle::render_marked(&s.cfg, g, &bundle::Request { name, target: &g.nodes[t].id, ..*req })?;
        Ok(size_json(g, t, &r, bundle::warn_bytes(&s.cfg, g, name, t)?, detail))
    };
    let targets = match target {
        Some(t) => vec![size(bundle::resolve(g, t, std::slice::from_ref(&ty))?, true)?],
        None => g
            .of_type(&ty)
            .filter_map(|(i, n)| match size(i, false) {
                Ok(v) => Some(v),
                Err(e) if e.is(Kind::NoCase) => None,
                Err(e) => Some(json!({"id": n.id, "label": n.label, "error": e.text})),
            })
            .collect(),
    };
    Ok(json!({"bundle": name, "targets": targets}))
}

/// The warning for people without a doc that `require_docs` asks for.
fn missing_doc(doc: &str, who: &std::collections::BTreeSet<&str>) -> String {
    const NAMED: usize = 5;
    let names: Vec<&str> = who.iter().take(NAMED).copied().collect();
    let more = if who.len() > NAMED { format!(" and {} more", who.len() - NAMED) } else { String::new() };
    format!("{doc} is missing or empty for {}{more}: a room goes on without it and says so. Write it, or take it out of `docs` of the bundle", names.join(", "))
}

/// The warning for a bundle text over its `warn_bytes`: how large, and the
/// parts that take the most.
fn large_bundle(name: &str, n: &crate::graph::Node, r: &bundle::Rendered, warn: usize) -> String {
    let mut parts = sum_by(r.stretches().map(|(m, s)| (m.part, s)));
    parts.sort_by_key(|(_, s)| std::cmp::Reverse(s.bytes));
    let top: Vec<String> = parts.iter().take(3).map(|(p, s)| format!("{} {}", p.name(), s.bytes)).collect();
    format!(
        "bundle {name} {} ({}): {} bytes ({} characters), more than warn_bytes = {warn}; most of it: {}. `seogo bundle {name} {} --size` shows every part",
        n.id,
        n.label,
        r.text.len(),
        r.text.chars().count(),
        top.join(", "),
        n.id
    )
}

/// The warning for members over `warn_member_bytes`, one line for a bundle.
fn large_members(g: &Graph, name: &str, warn: usize, sizes: &std::collections::BTreeMap<usize, usize>) -> Option<String> {
    let mut over: Vec<(usize, usize)> = sizes.iter().map(|(i, n)| (*i, *n)).filter(|(_, n)| *n > warn).collect();
    over.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let top: Vec<String> = over.iter().take(3).map(|(i, n)| format!("{} ({}) {n}", g.nodes[*i].label, g.nodes[*i].id)).collect();
    (!over.is_empty()).then(|| {
        format!(
            "bundle {name}: the texts of {} of {} members have more than warn_member_bytes = {warn}; the largest: {}. Keep in `docs` what every answer needs and move the rest to files in `docs_on_demand` or `optional_docs`",
            over.len(),
            sizes.len(),
            top.join(", ")
        )
    })
}

/// Longest a git question in `check` may take (git normally answers in milliseconds).
const CHECK_GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Folders the wiki settings name that are not there: a typo, or a folder that
/// was moved. One warning per folder, with every setting that names it.
fn missing_folders(ws: &Workspace, w: &crate::config::WikiConfig) -> Vec<String> {
    let mut named: Vec<(String, String)> = Vec::new();
    named.extend(w.pages.list().iter().map(|g| (crate::util::glob_base(g), format!("wiki.pages {g:?}"))));
    named.extend(w.page_dir.iter().map(|d| (d.clone(), "wiki.page_dir".into())));
    named.extend(w.raw_dir.iter().map(|d| (d.clone(), "wiki.raw_dir".into())));
    for a in &w.areas {
        named.push((a.path.clone(), "wiki.areas path".into()));
        named.extend(a.page_dir.iter().map(|d| (d.clone(), "wiki.areas page_dir".into())));
    }
    let mut missing: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (dir, key) in named {
        let dir = dir.trim_end_matches('/').to_string();
        if !dir.is_empty() && !(ws.root.join(&dir).is_dir() || ws.exists(&dir)) {
            missing.entry(dir).or_default().push(key);
        }
    }
    missing
        .into_iter()
        .map(|(d, keys)| {
            format!(
                "{}: the folder {d:?} does not exist; correct the setting, or create the folder (the first page or source seogo puts there does)",
                keys.join(", ")
            )
        })
        .collect()
}

/// Whether a folder has a file seogo could have been meant to read. A
/// placeholder that only keeps an empty folder in git (`.gitkeep`, a README)
/// does not count.
fn holds_files(dir: &std::path::Path, exclude: &[String]) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !exclude.contains(&name) {
                    stack.push(e.path());
                }
            } else if !name.starts_with('.') && !name.to_ascii_lowercase().starts_with("readme") {
                return true;
            }
        }
    }
    false
}

/// Types (and the wiki) with a source that gave nothing, and where seogo
/// looked: a folder with another name, or files the pattern does not match,
/// would otherwise look like a workspace without problems. A place that is
/// there and empty is left empty on purpose, so it is named only when
/// nothing was read at all.
fn unread_sources(root: &std::path::Path, cfg: &crate::config::Config, g: &crate::graph::Graph) -> Vec<String> {
    use crate::config::SourceDef;
    let wiki = cfg.wiki.as_ref();
    let nothing = cfg.types.iter().map(|t| &t.name).chain(wiki.map(|w| &w.node_type)).all(|t| g.of_type(t).next().is_none());
    let globs = |list: Vec<String>, what: &str, say_missing: bool| -> Vec<String> {
        let place = |p: String| {
            let base = crate::util::glob_base(&p);
            let dir = root.join(&base);
            if !dir.is_dir() {
                say_missing.then(|| format!("{p:?} (there is no folder {base:?})"))
            } else if holds_files(&dir, &cfg.settings.exclude) {
                Some(format!("{p:?} (no {what} there fits)"))
            } else {
                nothing.then(|| format!("{p:?} (no {what} there)"))
            }
        };
        list.into_iter().filter_map(place).collect()
    };
    let file = |p: &str, what: &str| -> Vec<String> {
        let empty = crate::util::read_text(&root.join(p)).is_ok_and(|t| t.trim().is_empty());
        if empty && !nothing { Vec::new() } else { vec![format!("{p:?} (no {what} in it)")] }
    };
    let mut out = Vec::new();
    for t in &cfg.types {
        let places: Vec<String> = g
            .unread
            .iter()
            .filter(|(ty, _)| *ty == t.name)
            .flat_map(|(_, i)| match &t.sources[*i] {
                SourceDef::Files { pattern, .. } => globs(pattern.list(), "file", true),
                SourceDef::Dirs { pattern, .. } => globs(pattern.list(), "folder", true),
                SourceDef::Records { path, filter: Some(_), .. } => file(path, "record that passes `where`"),
                // without a filter only an empty list has no record
                SourceDef::Records { path, .. } => {
                    if nothing {
                        file(path, "record")
                    } else {
                        Vec::new()
                    }
                }
                SourceDef::Sections { path, levels, .. } => {
                    file(path, &format!("heading of level {}", levels.iter().map(usize::to_string).collect::<Vec<_>>().join(" or ")))
                }
                SourceDef::Events(ev) => file(&ev.path, "record"),
                SourceDef::Inline { .. } => Vec::new(),
            })
            .collect();
        if !places.is_empty() {
            out.push(format!(
                "type {:?}: nothing was read from {}; correct the source in the config, or put the files there (paths are relative to {})",
                t.name,
                places.join(", "),
                crate::util::display_path(root)
            ));
        }
    }
    // a folder of the wiki that is missing has its own warning
    if let Some(w) = wiki.filter(|w| g.of_type(&w.node_type).next().is_none()) {
        let places = globs(w.pages.list(), "file", false);
        if !places.is_empty() {
            out.push(format!("wiki: no page was read from {}; correct wiki.pages, or put the pages there", places.join(", ")));
        }
    }
    out
}

/// Rule sections with an anchor (`{#id}`) that no bundle shows: a rule
/// somebody wrote and no room gets. Only types with sections that some bundle
/// shows are looked at, and a section inside a shown one is shown with it.
/// The sections seogo wrote into an AGENTS.md are read there, not in a room.
/// `not_in_bundles` of the source names the ones left out on purpose.
fn unlisted_rules(root: &std::path::Path, cfg: &crate::config::Config, g: &crate::graph::Graph) -> Vec<String> {
    use crate::config::SourceDef;
    let by_config = bundle::shown_rules(cfg, g);
    // a rule that only a room asks for may be in `not_in_bundles`: rooms come and go
    let mut shown = bundle::attached_rules(cfg, g);
    shown.extend(&by_config);
    let mut out = Vec::new();
    for t in &cfg.types {
        // a type no bundle takes rules from holds something else
        if !shown.iter().any(|i| g.nodes[*i].ty == t.name) {
            continue;
        }
        for src in &t.sources {
            let SourceDef::Sections { path, levels, not_in_bundles } = src else { continue };
            let Ok(text) = crate::util::read_text(&root.join(path)) else { continue };
            let marked = crate::agents::marked_lines(&text);
            let by_seogo = |line: usize| marked.iter().any(|(from, to)| (*from..=*to).contains(&line));
            let mut secs = crate::graph::split_sections(&text, levels);
            secs.sort_by_key(|s| s.3);
            // (id, has an anchor, first line, last line, shown by a bundle)
            let mut all: Vec<(String, bool, usize, usize, bool)> = Vec::new();
            for (raw, _, body, line) in secs {
                let anchor = crate::graph::section_anchor(&raw).map(|(_, a)| a);
                let anchored = anchor.is_some();
                let id = anchor.unwrap_or(raw);
                // a repeated id has its own warning, and the node has another id
                let repeated = all.iter().any(|s| s.0 == id);
                let id = if repeated { format!("{id}@{line}") } else { id };
                let is_shown = g.node(&t.name, &id).is_some_and(|i| shown.contains(&i));
                all.push((id, anchored && !repeated, line, line + body.lines().count() - 1, is_shown));
            }
            let covered = |s: &(String, bool, usize, usize, bool)| all.iter().any(|o| o.4 && o.2 <= s.2 && s.3 <= o.3);
            let by_bundle = |s: &(String, bool, usize, usize, bool)| {
                all.iter().any(|o| o.2 <= s.2 && s.3 <= o.3 && g.node(&t.name, &o.0).is_some_and(|i| by_config.contains(&i)))
            };
            let missing: Vec<String> = all
                .iter()
                .filter(|s| s.1 && !by_seogo(s.2) && !covered(s) && !not_in_bundles.contains(&s.0))
                .map(|s| format!("{:?} (line {})", s.0, s.2))
                .collect();
            if !missing.is_empty() {
                out.push(format!(
                    "{path}: no bundle has the section{} {} in its rules, so a room prepared with seogo does not get {}; add {} to `rules` or `rules_on_demand` of a bundle with `wrap`, or to `not_in_bundles` of the type {:?} when that is on purpose",
                    if missing.len() == 1 { "" } else { "s" },
                    missing.join(", "),
                    if missing.len() == 1 { "it" } else { "them" },
                    if missing.len() == 1 { "it" } else { "them" },
                    t.name
                ));
            }
            for id in not_in_bundles {
                match all.iter().find(|s| &s.0 == id) {
                    None => out.push(format!("type {:?}: not_in_bundles names {id:?}, but {path} has no such section; correct or remove it", t.name)),
                    Some(s) if covered(s) && by_bundle(s) => {
                        out.push(format!("type {:?}: not_in_bundles names {id:?}, but a bundle shows it; remove it there", t.name))
                    }
                    Some(_) => {}
                }
            }
        }
    }
    out
}

/// Most owners, and entries of one, that [`lost_memories`] names.
const LOST_OWNERS: usize = 5;
const LOST_ENTRIES: usize = 3;

/// Active memories whose owner is no node any more, e.g. after its id was
/// changed: they are stored, but no bundle shows them. Somebody who left is
/// still a node. Archived ones are not in use, so they do not count.
fn lost_memories(cfg: &crate::config::Config, g: &Graph) -> Option<String> {
    let m = cfg.memory.as_ref()?;
    let mut lost: std::collections::BTreeMap<String, Vec<&str>> = Default::default();
    for (_, n) in g.of_type(&m.node_type).filter(|(_, n)| n.get_str("status") == crate::memory::ACTIVE) {
        let owner = n.get_str("owner");
        if !m.owner_types.iter().any(|t| g.node(t, &owner).is_some()) {
            lost.entry(owner).or_default().push(&n.id);
        }
    }
    let total: usize = lost.values().map(Vec::len).sum();
    if total == 0 {
        return None;
    }
    let more = |all: usize, shown: usize| if all > shown { format!(" and {} more", all - shown) } else { String::new() };
    let owners: Vec<String> = lost
        .iter()
        .take(LOST_OWNERS)
        .map(|(owner, ids)| {
            // the type was taken out of the setting, or never was in it
            let other = g.nodes.iter().find(|n| &n.id == owner && n.ty != m.node_type);
            let why = other.map(|n| format!(", a {} whose type is not in memory.owner_types", n.ty)).unwrap_or_default();
            format!("{owner:?}{why} ({}: {}{})", ids.len(), ids[..ids.len().min(LOST_ENTRIES)].join(", "), more(ids.len(), LOST_ENTRIES))
        })
        .collect();
    Some(format!(
        "memory: {total} active {} an owner that is not there, so no bundle shows them; owners: {}{}. Give the owner its old id again (or put its type into memory.owner_types). To move an entry, add its text, date and tags to the right owner with memory_add, then archive the old one with memory_forget; archive also what nobody needs. `seogo memory list` shows the texts",
        if total == 1 { "entry has" } else { "entries have" },
        owners.join("; "),
        more(lost.len(), LOST_OWNERS)
    ))
}

pub fn check(ws: &Workspace) -> Result<Value, String> {
    // a check looks at the files as they are now, not at a snapshot a watcher
    // has not updated yet
    let s = crate::store::fresh(|| snap(ws))?;
    let g = &s.graph;
    let mut errors: Vec<String> = g.load_errors.clone();
    for ((rel, i), errs) in &g.rel_errors {
        for e in errs {
            errors.push(format!("{rel} {}: {e}", g.nodes[*i].id));
        }
    }
    // every bundle on every target must render; a text over its `warn_bytes` is a warning
    let mut large: Vec<String> = Vec::new();
    let mut omits = std::collections::BTreeSet::new();
    let mut members: Vec<String> = Vec::new();
    // doc -> who does not have it
    let mut no_doc: std::collections::BTreeMap<String, std::collections::BTreeSet<&str>> = Default::default();
    crate::calllog::phase("check.bundles", || {
        for b in &s.cfg.bundles {
            // by limit: a case may have its own
            let mut sizes: std::collections::BTreeMap<usize, std::collections::BTreeMap<usize, usize>> = Default::default();
            for (i, n) in g.of_type(&b.target).filter(|(_, n)| !crate::persona::ended(&s.cfg, n)) {
                if let Ok(Some((warn, list))) = bundle::member_sizes(&s.cfg, g, &b.name, i) {
                    // somebody in several rooms: where their texts are largest
                    let sizes = sizes.entry(warn).or_default();
                    for (m, n) in list {
                        let largest = sizes.entry(m).or_default();
                        *largest = n.max(*largest);
                    }
                }
                let req = bundle::Request { name: &b.name, target: &n.id, ..Default::default() };
                match bundle::render_marked(&s.cfg, g, &req) {
                    Ok(r) => {
                        for (m, doc) in bundle::missing_docs(&s.cfg, g, &b.name, i).unwrap_or_default() {
                            no_doc.entry(doc).or_default().insert(&g.nodes[m].label);
                        }
                        for d in &n.docs {
                            omits.extend(bundle::omit_problem(&d.text()).map(|p| format!("{} {} ({}): {p}; nothing is left out", n.ty, n.id, d.name)));
                        }
                        if let Ok(Some(warn)) = bundle::warn_bytes(&s.cfg, g, &b.name, i)
                            && r.text.len() > warn
                        {
                            large.push(large_bundle(&b.name, n, &r, warn));
                        }
                    }
                    Err(e) if e.is(Kind::NoCase) => {}
                    Err(e) => errors.push(format!("bundle {} {}: {e}", b.name, n.id)),
                }
            }
            members.extend(sizes.iter().filter_map(|(warn, list)| large_members(g, &b.name, *warn, list)));
        }
    });
    let mut wiki_total = 0;
    if let Some(w) = &s.cfg.wiki {
        let lint = crate::calllog::phase("check.wiki_lint", || crate::wiki::lint(&s, w, ws, 0));
        wiki_total = lint.get("total").and_then(Value::as_u64).unwrap_or(0);
    }
    errors.sort();
    let mut warnings = g.warnings.clone();
    warnings.extend(crate::swap::waiting(&ws.root));
    let kept = crate::saver::conflicts(&ws.root);
    if !kept.is_empty() {
        warnings.push(format!(
            "{} conflict(s) of answered writes with someone else's changes wait in .seogo/local/conflicts/; they are not in the files (write_resolve settles them)",
            kept.len()
        ));
    }
    let no_doc: Vec<String> = no_doc.iter().map(|(doc, who)| missing_doc(doc, who)).collect();
    warnings.extend(no_doc.iter().cloned());
    warnings.extend(large.iter().cloned());
    warnings.extend(members.iter().cloned());
    warnings.extend(omits);
    warnings.extend(s.cfg.wiki.iter().flat_map(|w| missing_folders(ws, w)));
    let index = s.cfg.wiki.as_ref().and_then(|w| w.index.as_ref());
    warnings.extend(index.filter(|i| crate::wiki::by_hand(ws, i)).map(|i| crate::wiki::by_hand_note(i)));
    warnings.extend(unread_sources(&ws.root, &s.cfg, g));
    let unlisted = unlisted_rules(&ws.root, &s.cfg, g);
    warnings.extend(unlisted.iter().cloned());
    let lost = lost_memories(&s.cfg, g);
    warnings.extend(lost.iter().cloned());
    warnings.extend(bundle::target_problems(&s.cfg, g));
    warnings.extend(s.cfg.resources.iter().flat_map(|r| crate::catalog::problems(ws, r)));
    warnings.extend(s.cfg.files.iter().flat_map(|f| crate::files::problems(&ws.root, f)));
    let long = crate::persona::long_instructions(&crate::server::instructions(&s.cfg, Some(g)));
    warnings.extend(long.iter().cloned());
    let local = crate::local::path(&ws.root);
    if s.cfg.schema_version.is_none() {
        warnings.push(format!("add `schema_version = {}` at the top of the config", crate::config::SCHEMA_VERSION));
    }
    for c in &s.cfg.permissions.confirm {
        if let Some((old, new)) = crate::perms::OLD_GATES.iter().find(|(o, _)| o == c) {
            warnings.push(format!("permissions.confirm: {old:?} is the old name of {new:?}; use the new name"));
        }
    }
    // per-PC state must never be committed
    let git = |args: &[&str]| crate::git::git_output(&ws.root, args, &[], None, CHECK_GIT_TIMEOUT);
    let in_git = crate::calllog::phase("check.git_rev_parse", || git(&["rev-parse", "--git-dir"])).is_ok_and(|o| o.code == Some(0));
    // those that seogo may write: nobody else is changing them
    let mut git_files = Vec::new();
    if in_git {
        match crate::calllog::phase("check.git_check_ignore", || git(&["check-ignore", "-q", "--no-index", ".seogo/local/probe"])) {
            Ok(o) if o.code == Some(0) => {}
            Ok(o) if o.code == Some(1) => {
                warnings.push("add `/.seogo/local/` to .gitignore: it holds per-PC locks, journals, approvals and the audit log".into())
            }
            Ok(o) => warnings.push(format!("could not ask git whether .seogo/local/ is ignored: {}", String::from_utf8_lossy(&o.stderr).trim())),
            Err(e) => warnings.push(format!("could not ask git whether .seogo/local/ is ignored: {e}")),
        }
        match crate::calllog::phase("check.git_blocks", || crate::sync::blocks_to_write(ws)) {
            Ok((ours, theirs)) => {
                let all: Vec<&str> = [".gitignore", ".gitattributes"].into_iter().filter(|f| ours.iter().chain(&theirs).any(|x| x == f)).collect();
                if !all.is_empty() {
                    warnings.push(format!(
                        "the seogo block in {} is missing or out of date (append-only logs need merge=union to sync without conflicts); `seogo sync` or `seogo setup --apply` updates it",
                        all.join(", ")
                    ));
                }
                git_files = ours;
            }
            Err(e) => errors.push(e),
        }
        errors.extend(crate::ingit::gone(ws, &s.cfg, false));
        warnings.extend(crate::calllog::phase("check.git_resources", || crate::ingit::problems(&s, ws)));
    }
    // what is said about private memory; a report that others read has only their number
    let mut private: std::collections::HashSet<String> = Default::default();
    let mut names = crate::private::Names::of(&ws.root, &s.cfg);
    let (wrong, open) = crate::calllog::phase("check.private", || crate::private::problems(&s, ws));
    private.extend(wrong.iter().chain(&open).cloned());
    errors.extend(wrong);
    warnings.extend(open);
    if !s.cfg.hooks.on_change.is_empty() || !s.cfg.hooks.on_commit.is_empty() || !s.cfg.hooks.on_conflict.is_empty() {
        warnings.push(format!(
            "[hooks] in the workspace config is ignored (a pulled change must not add commands); put hooks in {}",
            crate::util::display_path(&local)
        ));
    }
    if let Err(e) = crate::local::load(&ws.root) {
        errors.push(format!("local config: {e}"));
    }
    let mut conflicts = Vec::new();
    if let Ok(Some(svc)) = ws.memory() {
        for p in crate::calllog::phase("check.memory", || svc.backend.problems()) {
            let e = format!("memory: {p}");
            // (whose entry it is may not be readable)
            private.extend(names.is_some().then(|| e.clone()));
            errors.push(e);
        }
        conflicts = svc.backend.export_status().map(|s| s.conflicts).unwrap_or_default();
        let told: Vec<String> = conflicts.iter().map(crate::memory::export::Conflict::describe).collect();
        private.extend(names.iter().flat_map(|_| told.iter().cloned()));
        warnings.extend(told);
    }
    for (d, status) in crate::calllog::phase("check.journals", || crate::txn::leftover_status(&ws.root, &crate::write::protected_paths(ws, &s.cfg))) {
        use crate::txn::Leftover;
        warnings.push(match status {
            Leftover::CleanupPending => format!("{d}: a finished write left its journal folder; the next write removes it (nothing is blocked)"),
            Leftover::Recoverable => {
                format!("{d}: an interrupted write; the next write or server start rolls it back by itself, once no other program has its files open")
            }
            Leftover::NeedsPerson(why) => format!(
                "{d}: {why}; {} until a person resolves it. Compare the backups with the current files, restore what you need, then delete the folder",
                crate::txn::BLOCKED
            ),
        });
    }
    if let (Some(names), Some(m)) = (&mut names, &s.cfg.memory) {
        let owners = crate::private::owners(&s.cfg);
        g.of_type(&m.node_type).filter(|(_, n)| crate::private::is_owner(&owners, &n.get_str("owner"))).for_each(|(_, n)| names.add(&n.id));
    }
    // a check that is new and forgets to say so is found by the names
    let about = |all: &[String]| -> Vec<usize> {
        let is = |t: &String| private.contains(t) || names.as_ref().is_some_and(|n| n.in_text(t));
        all.iter().enumerate().filter(|(_, t)| is(t)).map(|(i, _)| i).collect()
    };
    let about = json!({"errors": about(&errors), "warnings": about(&warnings)});
    let mut out = json!({"ok": errors.is_empty(), "errors": errors, "warnings": warnings, "duplicate_ids": g.duplicates, "wiki_lint_findings": wiki_total, "nodes": g.nodes.len(), "edges": g.edges.len(), "load_ms": s.load_ms as u64, "local_config": crate::util::display_path(&local)});
    out["private"] = about;
    out["git_files"] = json!(git_files);
    if let Some(sync) = ws.memory_sync_status() {
        out["memory_sync"] = sync;
    }
    if !conflicts.is_empty() {
        out["memory_conflicts"] = json!(conflicts);
    }
    if !large.is_empty() {
        out["large_bundles"] = json!(large);
    }
    if !members.is_empty() {
        out["large_members"] = json!(members);
    }
    if !no_doc.is_empty() {
        out["missing_docs"] = json!(no_doc);
    }
    if let Some(w) = long {
        out["long_instructions"] = json!(w);
    }
    if !unlisted.is_empty() {
        out["unlisted_rules"] = json!(unlisted);
    }
    if let Some(w) = lost {
        out["lost_memories"] = json!(w);
    }
    Ok(out)
}

/// Add the memory store's sync state (pending writes, last write to the
/// file, conflicts) to a write answer, when the store writes to its file later.
fn with_sync(svc: &crate::memory::MemoryService, mut v: Value) -> Value {
    if let Some(s) = svc.backend.sync_status() {
        v["memory_sync"] = s;
    }
    if let Some(s) = svc.backend.export_status().filter(|s| !s.conflicts.is_empty()) {
        v["memory_conflicts"] = json!(s.conflicts.len());
    }
    v
}

// ---------- memory ----------

/// Memory entries were written: the next read sees them.
fn wrote<'a>(ws: &Workspace, items: impl IntoIterator<Item = &'a MemoryItem>) {
    ws.wrote(crate::store::Written { memories: items.into_iter().cloned().collect(), ..Default::default() }, None);
}

fn memsvc(ws: &Workspace) -> Result<Arc<crate::memory::MemoryService>, String> {
    let _ = crate::swap::go_on(&ws.root, std::time::Duration::ZERO);
    ws.memory()?.ok_or_else(|| "no [memory] store configured".into())
}

/// Resolve a memory owner (for reads; partial names allowed) to the canonical node id.
pub fn memory_owner(ws: &Workspace, owner: &str) -> Result<String, String> {
    let s = snap(ws)?;
    let types = s.cfg.memory.as_ref().map(|m| m.owner_types.clone()).unwrap_or_default();
    let i = bundle::resolve(&s.graph, owner, &types)?;
    Ok(s.graph.nodes[i].id.clone())
}

/// Resolve a memory owner for a write: exact id or alias only. Returns (id, target json).
pub fn memory_owner_exact(ws: &Workspace, owner: &str) -> Result<(String, Value), String> {
    let s = snap(ws)?;
    let types = s.cfg.memory.as_ref().map(|m| m.owner_types.clone()).unwrap_or_default();
    let i = match bundle::resolve_exact(&s.graph, owner, &types) {
        Ok(i) => i,
        Err(e) => {
            // the event logs may name an owner the snapshot does not have yet
            crate::write::current_records(ws, &s.cfg)?;
            return Err(e);
        }
    };
    crate::private::refuse_unkept(&s.cfg, &s.graph.nodes[i])?;
    Ok((s.graph.nodes[i].id.clone(), bundle::target_json(&s.graph.nodes[i])))
}

fn items_json(items: &[MemoryItem]) -> Value {
    json!({"count": items.len(), "items": items})
}

/// Built-in secret patterns: (name, regex). Prefixes that services always
/// write in one letter case are matched case-sensitively, and every pattern
/// starts at a word boundary, so "risk-management-..." is not an `sk-` key.
const SECRET_PATTERNS: &[(&str, &str)] = &[
    ("GitHub token", r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})"),
    ("GitLab token", r"\bgl(?:pat|dt|rt)-[A-Za-z0-9_-]{20,}"),
    ("API key (sk-)", r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}"),
    ("Slack token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
    ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}"),
    ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    ("private key", r"-----BEGIN [A-Z ]*PRIVATE KEY"),
    ("JWT", r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+"),
    ("bearer token", r"(?i)\bbearer\s+[a-z0-9._~+/=-]{20,}"),
    ("password", r"(?i)\b(?:password|passwd|pwd)\s*[:=]\s*\S{6,}"),
];

/// Secrets are never stored. `settings.secret_builtin = false` turns the
/// built-in patterns off; `settings.secret_patterns` are always used. The
/// error names the pattern and where it matched, so the caller can fix the
/// text.
pub fn refuse_secrets(text: &str, settings: &crate::config::Settings) -> Result<(), String> {
    let refuse = |name: &str, at: usize| {
        Err(format!(
            "refused: the text looks like a secret ({name}, at character {}); remove it or, if it is ordinary text, see settings.secret_builtin",
            text[..at].chars().count()
        ))
    };
    match secrets(text, settings, false).first() {
        Some((name, at)) => refuse(name, at.start),
        None => Ok(()),
    }
}

/// What looks like a secret in a text: the name of the pattern and where. Only
/// the first one unless `all`.
fn secrets(text: &str, settings: &crate::config::Settings, all: bool) -> Vec<(String, std::ops::Range<usize>)> {
    static BUILTIN: std::sync::LazyLock<Vec<(&str, regex::Regex)>> =
        std::sync::LazyLock::new(|| SECRET_PATTERNS.iter().map(|(n, p)| (*n, regex::Regex::new(p).unwrap())).collect());
    static CARD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\b\d{4}(?:[- ]?\d{4}){3}\b").unwrap());
    let mut out: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    let mut look = |name: &str, re: &regex::Regex, really: fn(&str) -> bool| {
        if all || out.is_empty() {
            let hits = re.find_iter(text).filter(|m| !(all && m.is_empty()) && really(m.as_str()));
            out.extend(hits.take(if all { usize::MAX } else { 1 }).map(|m| (name.to_string(), m.range())));
        }
    };
    if settings.secret_builtin {
        for (name, re) in BUILTIN.iter() {
            look(name, re, |_| true);
        }
        // a card number passes the Luhn check; an order number usually does not
        look("card number", &CARD, luhn);
    }
    for (i, p) in settings.secret_patterns.iter().enumerate() {
        if let Ok(re) = crate::util::regex(p) {
            look(&format!("settings.secret_patterns[{i}]"), &re, |_| true);
        }
    }
    out
}

/// What a line with a secret says instead.
pub const HIDDEN: &str = "[seogo: this line looks like a secret and is not shown]";

/// The text with [`HIDDEN`] for every line that holds (a part of) a secret,
/// and how many there are. The other lines keep their numbers.
pub(crate) fn hide_secrets(text: String, settings: &crate::config::Settings) -> (String, usize) {
    let mut found: Vec<std::ops::Range<usize>> = secrets(&text, settings, true)
        .into_iter()
        .map(|(name, at)| {
            // the key itself is in the lines after its first one
            let end = if name == "private key" { text[at.end..].find("-----END").map_or(text.len(), |i| at.end + i + 1) } else { at.end };
            at.start..end
        })
        .collect();
    if found.is_empty() {
        return (text, 0);
    }
    found.sort_by_key(|r| r.start);
    let (mut out, mut hidden, mut at, mut k, mut until) = (String::with_capacity(text.len()), 0, 0, 0, 0);
    for line in text.split_inclusive('\n') {
        let (start, end) = (at, at + line.len());
        at = end;
        while found.get(k).is_some_and(|r| r.start < end) {
            until = until.max(found[k].end);
            k += 1;
        }
        if until > start {
            hidden += 1;
            out.push_str(HIDDEN);
            out.push_str(&line[line.trim_end_matches('\n').len()..]);
        } else {
            out.push_str(line);
        }
    }
    (out, hidden)
}

fn luhn(s: &str) -> bool {
    let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = d.iter().rev().enumerate().map(|(i, &x)| if i % 2 == 1 { if x * 2 > 9 { x * 2 - 9 } else { x * 2 } } else { x }).sum();
    sum.is_multiple_of(10)
}

fn secret_settings(ws: &Workspace) -> crate::config::Settings {
    ws.config().map(|c| c.settings.clone()).unwrap_or_default()
}

/// Arguments of [`memory_add`].
#[derive(Default)]
pub struct NewMemory<'a> {
    pub owner: &'a str,
    pub text: &'a str,
    pub tags: &'a [String],
    pub date: Option<&'a str>,
    pub expires: Option<&'a str>,
    pub source: &'a str,
    pub dry_run: bool,
    /// Who adds it, for the audit log (None: no audit entry).
    pub caller: Option<&'a crate::perms::Caller>,
}

pub fn memory_add(ws: &Workspace, m: NewMemory) -> Result<Value, String> {
    crate::accept::op(ws, || add_memory(ws, &m))
}

fn add_memory(ws: &Workspace, m: &NewMemory) -> Result<Value, String> {
    let NewMemory { owner, text, tags, date, expires, source, dry_run, caller } = *m;
    refuse_secrets(text, &secret_settings(ws))?;
    let svc = memsvc(ws)?;
    let (owner, target) = memory_owner_exact(ws, owner)?;
    let alone = crate::accept::alone(ws);
    let later = if dry_run { None } else { later(ws, &svc, &owner) };
    if !dry_run {
        crate::private::settle(ws, &svc, &owner)?;
    }
    let _writer = if dry_run || later.is_some() { None } else { Some(crate::accept::writer(ws, alone)?) };
    // idempotent: same owner, date and normalised text; nothing can be added
    // between the look and the write
    let adding = if dry_run { None } else { Some(svc.add_lock(&owner)?) };
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let day = date.map(String::from).unwrap_or_else(|| crate::util::today(svc.utc_offset_hours));
    let from = later.map(|s| s.number());
    let mut same = crate::calllog::phase("memory.owner", || svc.backend.of_owner(&owner))?;
    same.retain(|m| m.status == crate::memory::ACTIVE && m.date == day && norm(&m.text) == norm(text));
    if let Some(m) = same.into_iter().min_by_key(|m| m.sort_key()) {
        let v = json!({"duplicate": true, "item": m, "target": target});
        // a database may still have it in its own log only
        let waits = svc.backend.kind() != "markdown" || ws.waiting().paths().any(|p| p.ends_with(&format!("/{}.md", m.id)));
        return Ok(if dry_run { v } else { said(ws, v, waits) });
    }
    // the same checks for dry runs and real writes; one write with the expiry
    let item = svc.plan_add(&owner, text, tags, Some(&day), expires, source)?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would_add": item, "target": target}));
    }
    let v = json!({"item": item, "target": target});
    if let Some((s, from)) = later.zip(from) {
        let changes = [Change::Insert(item)];
        let accepted = accept_memory(ws, &svc, s, from, caller, "memory_add", &owner, &changes, v)?;
        drop(adding);
        // nothing is accepted any more: write it now
        return accepted.map_or_else(|| add_memory(ws, m), Ok);
    }
    let v = fenced(ws, &svc, &owner, v);
    svc.insert(&item)?;
    wrote(ws, [&item]);
    let v = undoable(ws, said_saved(ws, with_sync(&svc, v)), "memory_add", caller, &owner, &[Change::Insert(item.clone())]);
    Ok(audited(ws, v, caller, "memory_add", &owner, &[&item.id], &Default::default()))
}

/// Most times a memory write is planned again because another one came first.
const ROUNDS: usize = 5;

/// Who accepts a memory write now and saves it later, when that is how this
/// server answers. A store in a protected folder is written as before: the
/// saver would refuse its files. A private entry is never accepted: its text would be
/// in a log, and in a file of its own when it meets another change.
fn later<'a>(ws: &'a Workspace, svc: &crate::memory::MemoryService, owner: &str) -> Option<&'a Arc<crate::saver::Saver>> {
    if crate::private::is_owner(&svc.private, owner) {
        return None;
    }
    let cfg = ws.config().ok()?;
    let file = format!("{}/x/x.md", cfg.memory.as_ref()?.path.trim_end_matches('/'));
    let free = || crate::txn::protected(&file, &crate::write::protected_paths(ws, &cfg)).is_none();
    ws.saver().filter(|s| svc.backend.kind() == "markdown" && !svc.read_only && s.accepting() && free())
}

/// The owner of an entry ("" when there is none: the write says so).
fn owner_of(svc: &crate::memory::MemoryService, id: &str) -> Result<String, String> {
    Ok(svc.backend.get(id)?.map(|m| m.owner).unwrap_or_default())
}

/// Before a private entry is written: the rules of the workspace that keep it out of
/// git. The answer says when they could not be put in place; the store has its own
/// check. The caller has the writer lock.
fn fenced(ws: &Workspace, svc: &crate::memory::MemoryService, owner: &str, mut v: Value) -> Value {
    if crate::private::is_owner(&svc.private, owner) {
        v["private"] = json!(true);
        if let Some(w) = ws.config().ok().and_then(|cfg| crate::private::rules_in_place(ws, &cfg)) {
            v["private_note"] = json!(w);
        }
    }
    v
}

/// Have a planned memory write accepted. None: plan it again, or write it now
/// when nothing is accepted any more.
#[allow(clippy::too_many_arguments)]
fn accept_memory(
    ws: &Workspace,
    svc: &crate::memory::MemoryService,
    saver: &crate::saver::Saver,
    from: u64,
    caller: Option<&crate::perms::Caller>,
    tool: &str,
    owner: &str,
    changes: &[Change],
    mut answer: Value,
) -> Result<Option<Value>, String> {
    use crate::saver::No;
    let Some(files) = svc.backend.plan(owner, changes)? else { return Ok(None) };
    let date = crate::util::today(svc.utc_offset_hours);
    if let Some(n) = crate::undo::keep_memory(ws, tool, caller, owner, changes) {
        answer["undo_note"] = json!(n);
    }
    match crate::saver::answer_first(
        saver,
        from,
        None,
        crate::saver::Later { tool, records: false, caller, targets: vec![owner.into()], files, date, confirm: None, answer },
    ) {
        Ok(answer) => Ok(Some(answer)),
        Err(No::Again | No::Closed(_)) => Ok(None),
        Err(no) => {
            let e = no.text();
            crate::undo::failed(ws, &e);
            Err(e)
        }
    }
}

/// Where some writes are answered early, every answer says which kind it is.
fn said_saved(ws: &Workspace, v: Value) -> Value {
    // a sqlite store has it in its own log on disk until then
    let waits = v["memory_sync"]["pending"].as_u64().is_some_and(|n| n > 0);
    said(ws, v, waits)
}

pub(crate) fn said(ws: &Workspace, mut v: Value, waits: bool) -> Value {
    if ws.saver().is_some_and(|s| s.accepting()) {
        (v["status"], v["saved"]) = (json!(if waits { "accepted" } else { "saved" }), json!(!waits));
    }
    v
}

/// Record a memory write that is in place for `seogo commit`. A failure is
/// reported in the answer instead of failing the call.
fn audited(
    ws: &Workspace,
    mut v: Value,
    caller: Option<&crate::perms::Caller>,
    tool: &str,
    owner: &str,
    ids: &[&str],
    before: &std::collections::BTreeMap<String, Option<String>>,
) -> Value {
    if let Some(Err(e)) = caller.map(|c| audit_memory(ws, c, tool, owner, ids, before)) {
        v["warning"] = json!(format!("written, but the audit log could not be updated ({e}); `seogo commit` will not pick this change up"));
    }
    v
}

/// Wait up to `wait` for the owner's memory lock and let it go again: lets a
/// command give up sooner than the store's own wait. Only the Markdown store
/// has a per-owner lock file; SQLite waits on its own (a few seconds).
pub fn memory_lock_free(ws: &Workspace, owner: &str, wait: std::time::Duration) -> Result<(), String> {
    let svc = memsvc(ws)?;
    if svc.backend.kind() != "markdown" {
        return Ok(());
    }
    let d = svc.backend.location().join(".locks");
    crate::memory::lock_dir(&d)?;
    crate::txn::lock_file(&d.join(format!("{owner}.lock")), wait)?;
    Ok(())
}

pub fn memory_update(ws: &Workspace, id: &str, text: &str, dry_run: bool, caller: Option<&crate::perms::Caller>) -> Result<Value, String> {
    refuse_secrets(text, &secret_settings(ws))?;
    let svc = memsvc(ws)?;
    let alone = crate::accept::alone(ws);
    if !dry_run && let Some(s) = later(ws, &svc, &owner_of(&svc, id)?) {
        for _ in 0..ROUNDS {
            let from = s.number();
            let (new, old, changes) = svc.plan_update(id, text)?;
            let owner = new.owner.clone();
            match accept_memory(ws, &svc, s, from, caller, "memory_update", &owner, &changes, json!({"item": new, "archived": old}))? {
                Some(v) => return Ok(v),
                None if s.accepting() => {}
                None => break,
            }
        }
    }
    if !dry_run {
        crate::private::settle(ws, &svc, &owner_of(&svc, id)?)?;
    }
    let _writer = if dry_run { None } else { Some(crate::accept::writer(ws, alone)?) };
    let before = if dry_run { Default::default() } else { memory_files_before(ws, &[id]) };
    let (new, old, changes) = svc.plan_update(id, text)?;
    if dry_run {
        let mode = if changes.len() == 1 { "replace" } else { "append" };
        return Ok(json!({"dry_run": true, "mode": mode, "item": new, "archived": old}));
    }
    let v = fenced(ws, &svc, &new.owner, json!({"item": new, "archived": old}));
    svc.backend.apply(&new.owner, &changes)?;
    wrote(ws, [Some(&new), old.as_ref()].into_iter().flatten());
    let v = undoable(ws, said_saved(ws, with_sync(&svc, v)), "memory_update", caller, &new.owner, &changes);
    Ok(audited(ws, v, caller, "memory_update", &new.owner, &[&new.id, id], &before))
}

/// `memory_forget` with `purge = true` ([`crate::private::purge`]).
pub fn memory_purge(ws: &Workspace, id: &str, dry_run: bool, confirm: Option<&str>, caller: Option<&crate::perms::Caller>) -> Result<Value, String> {
    crate::private::purge(ws, id, dry_run, confirm, caller)
}

pub fn memory_forget(ws: &Workspace, id: &str, reason: &str, dry_run: bool, caller: Option<&crate::perms::Caller>) -> Result<Value, String> {
    let svc = memsvc(ws)?;
    let alone = crate::accept::alone(ws);
    if !dry_run && let Some(s) = later(ws, &svc, &owner_of(&svc, id)?) {
        for _ in 0..ROUNDS {
            let from = s.number();
            let (item, change) = svc.plan_forget(id, reason)?;
            let owner = item.owner.clone();
            match accept_memory(ws, &svc, s, from, caller, "memory_forget", &owner, &[change], json!({"archived": item}))? {
                Some(v) => return Ok(v),
                None if s.accepting() => {}
                None => break,
            }
        }
    }
    if !dry_run {
        crate::private::settle(ws, &svc, &owner_of(&svc, id)?)?;
    }
    let _writer = if dry_run { None } else { Some(crate::accept::writer(ws, alone)?) };
    let before = if dry_run { Default::default() } else { memory_files_before(ws, &[id]) };
    let (item, change) = svc.plan_forget(id, reason)?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would_archive": item}));
    }
    let v = fenced(ws, &svc, &item.owner, json!({"archived": item}));
    svc.backend.apply(&item.owner, std::slice::from_ref(&change))?;
    wrote(ws, [&item]);
    let v = undoable(ws, said_saved(ws, with_sync(&svc, v)), "memory_forget", caller, &item.owner, &[change]);
    Ok(audited(ws, v, caller, "memory_forget", &item.owner, &[id], &before))
}

/// Keep what a memory write in place needs to be undone.
fn undoable(ws: &Workspace, mut v: Value, tool: &str, caller: Option<&crate::perms::Caller>, owner: &str, changes: &[Change]) -> Value {
    if let Some(n) = crate::undo::keep_memory(ws, tool, caller, owner, changes) {
        v["undo_note"] = json!(n);
    }
    v
}

/// Undo a memory write ([`crate::undo`]) with the same changes as the memory
/// tools make: an entry it added is archived, and one it archived is added again
/// as it was. `check`: whether the entries are still what the write made them.
pub(crate) fn memory_undo(
    ws: &Workspace,
    r: &crate::undo::Record,
    check: &dyn Fn() -> Result<(), String>,
    o: &crate::wiki::WriteOpts,
) -> Result<Value, String> {
    let svc = memsvc(ws)?;
    let owner = r.targets.first().cloned().unwrap_or_default();
    let undone = json!({"id": r.id, "tool": r.tool, "what": crate::undo::said(r, &svc.private)});
    let plan = || -> Result<Vec<Change>, String> {
        check()?;
        let mut out = Vec::new();
        for m in &r.memory {
            if m.after.status == crate::memory::ACTIVE {
                match &m.before {
                    // the text was changed in place
                    Some(b) if b.status == crate::memory::ACTIVE => {
                        refuse_secrets(&b.text, &secret_settings(ws))?;
                        out.push(svc.plan_back(&m.after.id, b)?);
                    }
                    _ => out.push(svc.plan_forget(&m.after.id, &format!("undo of {}", r.id))?.1),
                }
            } else if let Some(b) = m.before.as_ref().filter(|b| b.status == crate::memory::ACTIVE) {
                refuse_secrets(&b.text, &secret_settings(ws))?;
                let same = |x: &MemoryItem| x.status == crate::memory::ACTIVE && x.date == b.date && x.text == b.text;
                if let Some(x) = svc.backend.of_owner(&owner)?.into_iter().find(same) {
                    return Err(format!("cannot undo {}: memory {} has the same text already; nothing was changed", r.id, x.id));
                }
                let mut new = svc.plan_add(&owner, &b.text, &[], None, Some(&b.expires), &format!("undo-of:{}", b.id))?;
                // as they were: what may be written now may be less
                (new.tags, new.date) = (b.tags.clone(), b.date.clone());
                out.push(Change::Insert(new));
            }
        }
        Ok(out)
    };
    let items = |c: &[Change]| -> Vec<MemoryItem> {
        c.iter()
            .map(|c| match c {
                Change::Insert(i) | Change::Replace { item: i, .. } => i.clone(),
            })
            .collect()
    };
    let answer = |c: &[Change]| json!({"ok": true, "changed": [owner], "items": items(c), "undone": undone});
    if o.dry_run {
        return Ok(json!({"dry_run": true, "would_change": items(&plan()?), "undone": undone}));
    }
    let caller = Some(o.caller);
    let alone = crate::accept::alone(ws);
    if let Some(s) = later(ws, &svc, &owner) {
        for _ in 0..ROUNDS {
            let from = s.number();
            let changes = plan()?;
            match accept_memory(ws, &svc, s, from, caller, crate::undo::TOOL, &owner, &changes, answer(&changes))? {
                Some(v) => return Ok(v),
                None if s.accepting() => {}
                None => break,
            }
        }
    }
    crate::private::settle(ws, &svc, &owner)?;
    let _writer = crate::accept::writer(ws, alone)?;
    let changes = plan()?;
    let items = items(&changes);
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let before = memory_files_before(ws, &ids);
    let v = fenced(ws, &svc, &owner, answer(&changes));
    svc.backend.apply(&owner, &changes)?;
    wrote(ws, &items);
    let v = undoable(ws, said_saved(ws, with_sync(&svc, v)), crate::undo::TOOL, caller, &owner, &changes);
    Ok(audited(ws, v, caller, crate::undo::TOOL, &owner, &ids, &before))
}

pub fn memory_list(ws: &Workspace, owner: Option<&str>, f: &ListFilter) -> Result<Value, String> {
    let svc = memsvc(ws)?;
    let owner = owner.map(|o| memory_owner(ws, o)).transpose()?;
    let mut v = items_json(&svc.list(owner.as_deref(), f)?);
    say_left_out(&svc, owner.as_deref(), &mut v)?;
    Ok(v)
}

/// Without an owner private entries are left out, and the answer says so when there are any.
fn say_left_out(svc: &crate::memory::MemoryService, owner: Option<&str>, v: &mut Value) -> Result<(), String> {
    if owner.is_none() && svc.has_private()? {
        v["private_note"] = json!(crate::private::left_out_note(&svc.private));
    }
    Ok(())
}

pub fn memory_search(ws: &Workspace, text: &str, owner: Option<&str>, include_archived: bool) -> Result<Value, String> {
    let svc = memsvc(ws)?;
    let owner = owner.map(|o| memory_owner(ws, o)).transpose()?;
    let (items, similar) = svc.search_or_similar(text, owner.as_deref(), include_archived)?;
    let mut v = items_json(&items);
    if similar {
        v["similar"] = json!(true);
        v["note"] = json!("No entry holds every word of the search as written. These are similar ones: check that they answer the question.");
    }
    say_left_out(&svc, owner.as_deref(), &mut v)?;
    Ok(v)
}

/// Content hashes of the files that hold these existing entries, taken
/// before a memory write, for [`audit_memory`] (markdown backend only).
/// `seogo commit` compares them with HEAD so it never commits a file that had
/// someone's uncommitted edits before seogo changed it.
pub fn memory_files_before(ws: &Workspace, ids: &[&str]) -> std::collections::BTreeMap<String, Option<String>> {
    let mut out = std::collections::BTreeMap::new();
    let (Ok(cfg), Ok(Some(svc))) = (ws.config(), ws.memory()) else { return out };
    let Some(m) = &cfg.memory else { return out };
    if m.backend != "markdown" {
        return out;
    }
    let dir = m.path.trim_end_matches('/');
    for id in ids {
        let Ok(Some(item)) = svc.backend.get(id) else { continue };
        for rel in [format!("{dir}/{}/{id}.md", item.owner), format!("{dir}/{}.md", item.owner)] {
            let hash = std::fs::read(ws.root.join(&rel)).ok().map(|d| crate::txn::sha256(&d));
            out.insert(rel, hash);
        }
    }
    out
}

/// Record a memory write in the audit log so `seogo commit` can pick up the
/// owner's file (markdown backend only; a database file is never committed).
/// `before` comes from [`memory_files_before`]; a file missing there was new.
pub fn audit_memory(
    ws: &Workspace,
    caller: &crate::perms::Caller,
    tool: &str,
    owner: &str,
    ids: &[&str],
    before: &std::collections::BTreeMap<String, Option<String>>,
) -> Result<(), String> {
    let cfg = ws.config()?;
    let Some(m) = &cfg.memory else { return Ok(()) };
    if m.backend != "markdown" {
        return Ok(());
    }
    let dir = m.path.trim_end_matches('/');
    // one file per entry; entries written before the per-entry layout stay in `<owner>.md`
    let mut rels: Vec<String> = ids.iter().map(|id| format!("{dir}/{owner}/{id}.md")).filter(|r| ws.root.join(r).is_file()).collect();
    let legacy = format!("{dir}/{owner}.md");
    if let Ok(t) = std::fs::read_to_string(ws.root.join(&legacy))
        && ids.iter().any(|id| t.contains(id))
    {
        rels.push(legacy);
    }
    let files: Vec<Value> = rels
        .iter()
        .map(|rel| {
            json!({"path": rel, "before": before.get(rel).cloned().flatten(), "after": std::fs::read(ws.root.join(rel)).ok().map(|d| crate::txn::sha256(&d))})
        })
        .collect();
    let entry = json!({"time": crate::util::now_rfc3339(), "actor": caller.actor, "room": caller.room, "tool": tool, "targets": [owner], "files": files});
    crate::txn::append_audit(&ws.root, &cfg.write.audit_log, &entry)
}
