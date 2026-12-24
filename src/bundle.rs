//! Context bundles: one Markdown text with everything a session needs.

use crate::config::{BundleDef, CaseDef, Config, OnDemand};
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
    render_marked(cfg, g, req).map(|r| r.text)
}

/// What a stretch of a bundle's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// Rule sections.
    Rules,
    /// The target's own doc.
    Target,
    /// Files shown in pick mode.
    PickDocs,
    /// Member docs, with their headings.
    Docs,
    /// Active memories.
    Memories,
    /// The lines that name rules and docs to read when needed.
    OnDemand,
    /// Member headings, the member table, `intro` and `footer`.
    Layout,
}

impl Part {
    pub const ALL: [Part; 7] = [Part::Rules, Part::Target, Part::PickDocs, Part::Docs, Part::Memories, Part::OnDemand, Part::Layout];

    pub fn name(self) -> &'static str {
        match self {
            Part::Rules => "rules",
            Part::Target => "target",
            Part::PickDocs => "pick_docs",
            Part::Docs => "docs",
            Part::Memories => "memories",
            Part::OnDemand => "on_demand",
            Part::Layout => "layout",
        }
    }
}

/// From byte `at` up to the next mark, the text is `part` (so the marks
/// always add up to the whole text).
#[derive(Debug, Clone)]
pub struct Mark {
    pub at: usize,
    pub part: Part,
    /// The rule or doc ("" when the part has only one).
    pub name: String,
    /// The member (graph index) it belongs to.
    pub member: Option<usize>,
}

/// A bundle's text and what its stretches are.
#[derive(Default)]
pub struct Rendered {
    pub text: String,
    pub marks: Vec<Mark>,
}

impl Rendered {
    fn mark(&mut self, part: Part, name: &str, member: Option<usize>) {
        self.marks.push(Mark { at: self.text.len(), part, name: name.to_string(), member });
    }

    /// Blocks separated by a blank line; the separator counts for the block before it.
    fn block(&mut self, part: Part, name: &str, member: Option<usize>, text: &str) {
        if !self.marks.is_empty() {
            self.text.push_str("\n\n");
        }
        self.mark(part, name, member);
        self.text.push_str(text);
    }

    /// End with exactly one line feed.
    fn end_line(&mut self) {
        self.text.truncate(self.text.trim_end_matches('\n').len());
        for m in &mut self.marks {
            m.at = m.at.min(self.text.len());
        }
        self.text.push('\n');
    }

    fn append(&mut self, other: Rendered) {
        let base = self.text.len();
        self.text.push_str(&other.text);
        self.marks.extend(other.marks.into_iter().map(|m| Mark { at: m.at + base, ..m }));
    }

    /// Each mark with its stretch of the text.
    pub fn stretches(&self) -> impl Iterator<Item = (&Mark, &str)> {
        self.marks.iter().enumerate().map(|(k, m)| (m, &self.text[m.at..self.marks.get(k + 1).map_or(self.text.len(), |n| n.at)]))
    }
}

/// The `warn_bytes` that counts for a target.
pub fn warn_bytes(cfg: &Config, g: &Graph, name: &str, t: usize) -> Result<Option<usize>, String> {
    let b = find(cfg, name)?;
    Ok(pick_case(b, &g.nodes[t])?.warn_bytes.or(b.warn_bytes))
}

pub fn render_marked(cfg: &Config, g: &Graph, req: &Request) -> Result<Rendered, String> {
    render_depth(cfg, g, req, 0)
}

fn render_depth(cfg: &Config, g: &Graph, req: &Request, depth: usize) -> Result<Rendered, String> {
    if depth > cfg.bundles.len() {
        return Err(format!("bundle {}: wrap loop", req.name));
    }
    let b = find(cfg, req.name)?;
    let t = resolve(g, req.target, std::slice::from_ref(&b.target))?;
    let case = pick_case(b, &g.nodes[t])?;
    if let Some(inner) = &b.wrap {
        let mut out = rules_text(g, case)?;
        if !out.text.is_empty() {
            out.text.push('\n');
        }
        out.append(render_depth(cfg, g, &Request { name: inner, ..*req }, depth + 1)?);
        return Ok(out);
    }
    render_case(cfg, g, t, case, req)
}

pub fn find<'a>(cfg: &'a Config, name: &str) -> Result<&'a BundleDef, String> {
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

pub fn pick_case<'a>(b: &'a BundleDef, target: &Node) -> Result<&'a CaseDef, String> {
    for c in &b.cases {
        if target.matches(&Filter::parse(c.when.as_ref())?) {
            return Ok(c);
        }
    }
    Err(format!("bundle {}: no case for {} {}", b.name, target.ty, target.id))
}

/// The node a name in `rules` or `rules_on_demand` means.
pub fn rule_node(g: &Graph, case: &CaseDef, name: &str) -> Result<usize, String> {
    match g.node(&case.rule_type, name) {
        Some(i) => Ok(i),
        None => resolve(g, name, std::slice::from_ref(&case.rule_type)),
    }
}

/// Every rule node that some bundle shows or names. Only a bundle with `wrap`
/// renders its rules ([`render_marked`]).
pub fn shown_rules(cfg: &Config, g: &Graph) -> std::collections::HashSet<usize> {
    let cases = cfg.bundles.iter().filter(|b| b.wrap.is_some()).flat_map(|b| &b.cases);
    let names = cases.flat_map(|c| c.rules.iter().chain(c.rules_on_demand.iter().map(|r| &r.name)).map(move |n| (c, n)));
    names.filter_map(|(c, n)| rule_node(g, c, n).ok()).collect()
}

fn rules_text(g: &Graph, case: &CaseDef) -> Result<Rendered, String> {
    let find = |r: &str| rule_node(g, case, r);
    let mut out = Rendered::default();
    for r in &case.rules {
        let n = &g.nodes[find(r)?];
        if let Some(d) = n.docs.first() {
            out.block(Part::Rules, &n.id, None, d.text.trim_end_matches('\n'));
        }
    }
    let mut lines = String::new();
    for r in &case.rules_on_demand {
        let n = &g.nodes[find(&r.name)?];
        if let Some(d) = n.docs.first() {
            let title = Some(n.get_str("heading")).filter(|h| !h.is_empty()).unwrap_or_else(|| n.label.clone());
            lines.push_str(&on_demand_line(&title, r, n, &d.name, &d.text));
        }
    }
    if !lines.is_empty() {
        out.block(Part::OnDemand, "", None, &format!("{ON_DEMAND_INTRO}{lines}"));
    }
    if !out.marks.is_empty() {
        out.text.push('\n');
    }
    Ok(out)
}

const ON_DEMAND_INTRO: &str = "## Read when needed\n\nThese rules count too, but only their titles are here. Read a rule before you do what it is about (command line: `seogo get <id> --type <type> --docs <doc>`).\n";

/// Longest first line shown for a text without an `about` (characters).
const ABOUT_CHARS: usize = 120;

/// `- title: about. Read: node_get(...)`.
fn on_demand_line(title: &str, d: &OnDemand, n: &Node, doc: &str, text: &str) -> String {
    let about = match &d.about {
        Some(a) => a.split_whitespace().collect::<Vec<_>>().join(" "),
        None => first_line(text),
    };
    let about = if about.is_empty() { String::new() } else { format!(": {about}") };
    let q = |s: &str| serde_json::Value::from(s).to_string();
    format!("\n- {title}{about} Read: `node_get(id={}, type={}, docs=[{}])`", q(&n.id), q(&n.ty), q(doc))
}

/// The first line of a text that says something: no heading, table, code
/// fence, comment or rule; without list and quote marks.
fn first_line(text: &str) -> String {
    let mut fence = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence || l.starts_with(['#', '|']) || l.starts_with("<!--") || l.starts_with("---") {
            continue;
        }
        let l = l.trim_start_matches(['>', ' ']);
        let l = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).unwrap_or(l).trim();
        if l.is_empty() {
            continue;
        }
        return match l.char_indices().nth(ABOUT_CHARS) {
            Some((i, _)) => format!("{}...", l[..i].trim_end()),
            None => l.to_string(),
        };
    }
    String::new()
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

fn render_case(cfg: &Config, g: &Graph, t: usize, case: &CaseDef, req: &Request) -> Result<Rendered, String> {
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
            let mut out = Rendered::default();
            out.block(Part::Target, "", None, target_text.trim_end_matches('\n'));
            for p in &case.pick_docs {
                out.block(Part::PickDocs, p, None, &format!("# {p}\n\n{}", g.files.get(p).map(|s| s.trim_end_matches('\n')).unwrap_or("(missing)")));
            }
            let more = format!(
                "<!-- {} members available. Call context_bundle again with the same name and id and ids=[...] to load the chosen ones (command line: --people). -->",
                all.len()
            );
            out.block(Part::Layout, "", None, &more);
            out.text.push('\n');
            return Ok(out);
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
        let named = || case.docs_on_demand.iter().map(|d| &d.name);
        if !case.optional_docs.contains(inc) && !named().any(|d| d == inc) {
            let allowed: Vec<&str> = case.optional_docs.iter().chain(named()).map(String::as_str).collect();
            return Err(format!("include {inc} not allowed here (allowed: {})", allowed.join(", ")));
        }
        if !docs.contains(inc) {
            docs.push(inc.clone());
        }
    }
    let mut body = Rendered::default();
    if !case.intro.is_empty() {
        body.block(Part::Layout, "", None, &case.intro);
    }
    if case.summary {
        let mut s = String::from("| member | id | lead/status |\n|---|---|---|");
        for &i in &chosen {
            let n = &g.nodes[i];
            s.push_str(&format!("\n| {} | {} | {} |", n.label, n.id, n.get_str("status")));
        }
        body.block(Part::Layout, "", None, &s);
    }
    let mem_type = cfg.memory.as_ref().map(|m| (m.node_type.clone(), m.owner_relation.clone()));
    for &i in &chosen {
        let n = &g.nodes[i];
        body.block(Part::Layout, "", Some(i), &n.render_maps(&case.item_heading, &cfg.maps));
        let find_doc = |d: &str| {
            let doc = n.doc(d);
            if case.require_docs && doc.is_none_or(|x| util::is_blank(&x.text)) {
                return Err(format!("{}: {d} missing or empty", n.label));
            }
            Ok(doc)
        };
        for d in &docs {
            let Some(doc) = find_doc(d)? else { continue };
            let heading = util::render_template(&case.doc_heading, |k| if k == "doc" { Some(d.clone()) } else { n.get(k).map(|v| util::value_str(&v)) });
            body.block(Part::Docs, d, Some(i), &heading);
            body.block(Part::Docs, d, Some(i), &doc.text);
        }
        let mut lines = String::new();
        for d in case.docs_on_demand.iter().filter(|d| !docs.contains(&d.name)) {
            if let Some(doc) = find_doc(&d.name)? {
                lines.push_str(&on_demand_line(&d.name, d, n, &d.name, &doc.text));
            }
        }
        if !lines.is_empty() {
            body.block(Part::OnDemand, "", Some(i), &format!("## Read when needed\n{lines}"));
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
                body.block(Part::Memories, "", Some(i), &s);
            }
        }
    }
    body.end_line();
    let mut out = Rendered::default();
    out.mark(Part::Target, "", None);
    out.text = target_text;
    out.text.push('\n');
    out.append(body);
    if !case.footer.is_empty() {
        out.mark(Part::Layout, "", None);
        out.text.push('\n');
        out.text.push_str(&case.footer);
        out.text.push('\n');
    }
    Ok(out)
}
