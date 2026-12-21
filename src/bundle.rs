//! Context bundles: one Markdown text with everything a session needs.

use crate::config::{BundleDef, CaseDef, Config};
use crate::filter::Filter;
use crate::graph::{Graph, Lookup, Node};
use crate::util;
use std::collections::BTreeSet;

pub struct Request<'a> {
    pub name: &'a str,
    pub target: &'a str,
    pub people: &'a [String],
    pub include: &'a [String],
    /// Keep only the latest N memories per member (None = all).
    pub recent_memories: Option<usize>,
}

/// Every `wrap` names a bundle and no chain of wraps comes back to itself
/// (checked when the config loads; a loop would recurse forever).
pub fn check_wrap(bundles: &[BundleDef]) -> Result<(), String> {
    for b in bundles {
        let mut seen = vec![b.name.as_str()];
        let mut cur = b;
        while let Some(next) = &cur.wrap {
            cur = bundles.iter().find(|x| &x.name == next).ok_or_else(|| format!("bundle {}: wrap names unknown bundle {next}", cur.name))?;
            if seen.contains(&cur.name.as_str()) {
                seen.push(&cur.name);
                return Err(format!("bundle wrap loop: {}", seen.join(" -> ")));
            }
            seen.push(&cur.name);
        }
    }
    Ok(())
}

pub fn render(cfg: &Config, g: &Graph, req: &Request) -> Result<String, String> {
    render_depth(cfg, g, req, 0)
}

fn render_depth(cfg: &Config, g: &Graph, req: &Request, depth: usize) -> Result<String, String> {
    if depth > cfg.bundles.len() {
        return Err(format!("bundle {}: wrap loop", req.name));
    }
    let b = find(cfg, req.name)?;
    let t = resolve(g, req.target, std::slice::from_ref(&b.target))?;
    let case = pick_case(b, &g.nodes[t])?;
    if let Some(inner) = &b.wrap {
        let rules = rules_text(g, case)?;
        let inner_out = render_depth(cfg, g, &Request { name: inner, ..*req }, depth + 1)?;
        return Ok(if rules.is_empty() { inner_out } else { format!("{rules}\n{inner_out}") });
    }
    render_case(cfg, g, t, case, req)
}

fn find<'a>(cfg: &'a Config, name: &str) -> Result<&'a BundleDef, String> {
    cfg.bundles.iter().find(|b| b.name == name).ok_or_else(|| {
        let names: Vec<&str> = cfg.bundles.iter().map(|b| b.name.as_str()).collect();
        format!("unknown bundle {name} (known: {})", names.join(", "))
    })
}

pub fn resolve(g: &Graph, key: &str, types: &[String]) -> Result<usize, String> {
    resolve_read(g, key, types).map_err(|a| a.message)
}

/// Most candidates an ambiguity lists.
const MAX_CANDIDATES: usize = 20;

/// A lookup that did not find exactly one node. `candidates` (`{type, id,
/// label, status}`) is empty when nothing matched.
#[derive(Debug)]
pub struct LookupError {
    pub message: String,
    pub hint: Option<String>,
    pub candidates: Vec<serde_json::Value>,
}

impl From<String> for LookupError {
    fn from(message: String) -> LookupError {
        LookupError { message, hint: None, candidates: vec![] }
    }
}

impl From<&str> for LookupError {
    fn from(message: &str) -> LookupError {
        message.to_string().into()
    }
}

impl From<LookupError> for String {
    fn from(e: LookupError) -> String {
        e.message
    }
}

/// Resolve a read target (partial names allowed). An ambiguous key is an
/// error that lists the candidates and says how to pick one: with `type` when
/// they differ in type, else with an id.
pub fn resolve_read(g: &Graph, key: &str, types: &[String]) -> Result<usize, LookupError> {
    match g.lookup(key, types) {
        Lookup::Found(i) => Ok(i),
        Lookup::Missing => {
            let what = if types.is_empty() { "node".to_string() } else { types.join("/") };
            Err(LookupError { message: format!("no {what} matches {key:?}"), hint: None, candidates: vec![] })
        }
        Lookup::Ambiguous(c) => Err(ambiguity(g, key, &c)),
    }
}

/// The error for a key that matched several nodes.
pub fn ambiguity(g: &Graph, key: &str, c: &[usize]) -> LookupError {
    let mut kinds: Vec<&str> = Vec::new();
    for i in c {
        if !kinds.contains(&g.nodes[*i].ty.as_str()) {
            kinds.push(&g.nodes[*i].ty);
        }
    }
    let names: Vec<String> = c.iter().take(10).map(|i| format!("{} {} ({})", g.nodes[*i].ty, g.nodes[*i].id, g.nodes[*i].label)).collect();
    let more = if c.len() > 10 { format!(" and {} more", c.len() - 10) } else { String::new() };
    let (how, hint) = if kinds.len() > 1 {
        (format!("give type ({})", kinds.join(" or ")), format!("call again with type set to one of: {}", kinds.join(", ")))
    } else {
        ("use the id of one".to_string(), "call again with the id of one candidate".to_string())
    };
    let candidates = c
        .iter()
        .take(MAX_CANDIDATES)
        .map(|i| {
            let n = &g.nodes[*i];
            serde_json::json!({"type": n.ty, "id": n.id, "label": n.label, "status": n.get_str("status")})
        })
        .collect();
    LookupError { message: format!("{key:?} is ambiguous: it matches {}{more}; {how}", names.join(", ")), hint: Some(hint), candidates }
}

/// Resolve a write target: exact id or registered alias only. On failure the
/// error lists what a read lookup would have matched, as candidates.
pub fn resolve_exact(g: &Graph, key: &str, types: &[String]) -> Result<usize, String> {
    let label = |i: &usize| format!("{} ({} {})", g.nodes[*i].label, g.nodes[*i].ty, g.nodes[*i].id);
    match g.lookup_exact(key, types) {
        Lookup::Found(i) => Ok(i),
        Lookup::Ambiguous(c) => Err(ambiguity(g, key, &c).message),
        Lookup::Missing => {
            let cands: Vec<usize> = match g.lookup(key, types) {
                Lookup::Found(i) => vec![i],
                Lookup::Ambiguous(c) => c,
                Lookup::Missing => vec![],
            };
            let what = if types.is_empty() { "node".to_string() } else { types.join("/") };
            if cands.is_empty() {
                Err(format!("no {what} has the id or alias {key:?}"))
            } else {
                Err(format!(
                    "no {what} has the id or alias {key:?}; writes need an exact id or alias. Did you mean: {}",
                    cands.iter().take(10).map(label).collect::<Vec<_>>().join(", ")
                ))
            }
        }
    }
}

/// `{type, id, label}` of a node, returned by write tools.
pub fn target_json(n: &crate::graph::Node) -> serde_json::Value {
    serde_json::json!({"type": n.ty, "id": n.id, "label": n.label})
}

fn pick_case<'a>(b: &'a BundleDef, target: &Node) -> Result<&'a CaseDef, String> {
    for c in &b.cases {
        if target.matches(&Filter::parse(c.when.as_ref())?) {
            return Ok(c);
        }
    }
    Err(format!("bundle {}: no case for {} {}", b.name, target.ty, target.id))
}

fn rules_text(g: &Graph, case: &CaseDef) -> Result<String, String> {
    let mut parts = Vec::new();
    for r in &case.rules {
        let i = match g.node(&case.rule_type, r) {
            Some(i) => i,
            None => resolve(g, r, std::slice::from_ref(&case.rule_type))?,
        };
        if let Some(d) = g.nodes[i].docs.first() {
            parts.push(d.text.trim_end_matches('\n').to_string());
        }
    }
    Ok(if parts.is_empty() { String::new() } else { parts.join("\n\n") + "\n" })
}

/// Members of a target for a case (before `people` selection).
pub fn members(g: &Graph, t: usize, case: &CaseDef) -> Result<Vec<usize>, String> {
    let mut out: Vec<usize> = Vec::new();
    let push = |i: usize, out: &mut Vec<usize>| {
        if !out.contains(&i) {
            out.push(i);
        }
    };
    if !case.members_ids.is_empty() {
        let ty = case.members_type.clone().into_iter().collect::<Vec<_>>();
        for id in &case.members_ids {
            push(resolve(g, id, &ty)?, &mut out);
        }
    }
    if case.self_member {
        push(t, &mut out);
    }
    if let Some(ty) = &case.members_all {
        for (i, _) in g.of_type(ty) {
            push(i, &mut out);
        }
    }
    for spec in &case.members {
        let rel = spec.trim_start_matches("<-");
        if let Some(errs) = g.rel_errors.get(&(rel.to_string(), t)) {
            return Err(format!("{} {}: {}", rel, g.nodes[t].id, errs.join("; ")));
        }
        for i in g.follow(t, spec) {
            push(i, &mut out);
        }
    }
    let f = Filter::parse(case.member_where.as_ref())?;
    Ok(out.into_iter().filter(|i| g.nodes[*i].matches(&f)).collect())
}

fn render_case(cfg: &Config, g: &Graph, t: usize, case: &CaseDef, req: &Request) -> Result<String, String> {
    let target = &g.nodes[t];
    let all = members(g, t, case)?;
    if !case.consistent_with.is_empty() {
        let mut listed: BTreeSet<usize> = BTreeSet::new();
        for spec in &case.consistent_with {
            listed.extend(g.follow(t, spec));
        }
        let have: BTreeSet<usize> = all.iter().copied().collect();
        if listed != have {
            let missing: Vec<&str> = have.difference(&listed).map(|i| g.nodes[*i].label.as_str()).collect();
            let extra: Vec<&str> = listed.difference(&have).map(|i| g.nodes[*i].label.as_str()).collect();
            return Err(format!(
                "{} lists members that differ from the source of truth (not listed: {missing:?}, listed but not members: {extra:?}); regenerate it",
                target.get_str("_path")
            ));
        }
    }
    if all.len() < case.min_members {
        return Err(format!("{}: fewer than {} members", target.id, case.min_members));
    }
    let target_text = target.doc(&case.target_doc).map(|d| d.text.clone()).unwrap_or_default();
    if let Some(p) = &case.count_pattern {
        let want = p.replace("{n}", &all.len().to_string());
        if !target_text.contains(&want) {
            return Err(format!("{}: member count line {want:?} not found", target.get_str("_path")));
        }
    }
    let types: Vec<String> = all.iter().map(|i| g.nodes[*i].ty.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let chosen: Vec<usize> = if req.people.is_empty() {
        if case.pick {
            let mut out = vec![target_text.trim_end_matches('\n').to_string()];
            for p in &case.pick_docs {
                out.push(format!("# {p}\n\n{}", g.files.get(p).map(|s| s.trim_end_matches('\n')).unwrap_or("(missing)")));
            }
            out.push(format!("<!-- {} members available. Call bundle again with people=[...] to load the chosen ones. -->", all.len()));
            return Ok(out.join("\n\n") + "\n");
        }
        all.clone()
    } else {
        let mut v = Vec::new();
        for p in req.people {
            let i = resolve(g, p, &types)?;
            if !all.contains(&i) {
                return Err(format!("{} is not a member of {}", g.nodes[i].label, target.label));
            }
            if !v.contains(&i) {
                v.push(i);
            }
        }
        v
    };
    let mut docs = case.docs.clone();
    for inc in req.include {
        if !case.optional_docs.contains(inc) {
            return Err(format!("include {inc} not allowed here (allowed: {})", case.optional_docs.join(", ")));
        }
        if !docs.contains(inc) {
            docs.push(inc.clone());
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if !case.intro.is_empty() {
        parts.push(case.intro.clone());
    }
    if case.summary {
        let mut s = String::from("| member | id | lead/status |\n|---|---|---|");
        for &i in &chosen {
            let n = &g.nodes[i];
            s.push_str(&format!("\n| {} | {} | {} |", n.label, n.id, n.get_str("status")));
        }
        parts.push(s);
    }
    let mem_type = cfg.memory.as_ref().map(|m| (m.node_type.clone(), m.owner_relation.clone()));
    for &i in &chosen {
        let n = &g.nodes[i];
        parts.push(n.render_maps(&case.item_heading, &cfg.maps));
        for d in &docs {
            let doc = n.doc(d);
            if case.require_docs && doc.is_none_or(|x| util::is_blank(&x.text)) {
                return Err(format!("{}: {d} missing or empty", n.label));
            }
            let Some(doc) = doc else { continue };
            parts.push(util::render_template(&case.doc_heading, |k| if k == "doc" { Some(d.clone()) } else { n.get(k).map(|v| util::value_str(&v)) }));
            parts.push(doc.text.clone());
        }
        if case.memories
            && let Some((mt, rel)) = &mem_type
        {
            let mut mems: Vec<&Node> =
                g.follow(i, &format!("<-{rel}")).into_iter().map(|m| &g.nodes[m]).filter(|m| &m.ty == mt && m.get_str("status") == "active").collect();
            if !mems.is_empty() {
                mems.sort_by_key(|m| (m.get_str("date"), m.get_str("created"), m.id.clone()));
                let total = mems.len();
                if let Some(n) = req.recent_memories
                    && total > n
                {
                    mems.drain(..total - n);
                }
                let mut s = if mems.len() < total {
                    format!("## memories (latest {} of {total}; memory_list for the rest)", mems.len())
                } else {
                    String::from("## memories")
                };
                for m in mems {
                    let tags = m.get("tags").and_then(|v| v.as_array().cloned()).unwrap_or_default();
                    let tags: Vec<String> = tags.iter().map(util::value_str).collect();
                    s.push_str(&format!("\n- {} {} [{}] ({})", m.get_str("date"), m.doc("text").map(|d| d.text.as_str()).unwrap_or(""), tags.join(","), m.id));
                }
                parts.push(s);
            }
        }
    }
    let body = parts.join("\n\n").trim_end_matches('\n').to_string() + "\n";
    let mut out = format!("{target_text}\n{body}");
    if !case.footer.is_empty() {
        out.push('\n');
        out.push_str(&case.footer);
        out.push('\n');
    }
    Ok(out)
}
