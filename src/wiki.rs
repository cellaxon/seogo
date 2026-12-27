//! LLM wiki layer: pages are Markdown files; links, backlinks, index, log,
//! lint and history are derived. A page moves only through `wiki_page_move`,
//! which rewrites the links to it.

use crate::accept_log::FileOp;
use crate::config::{Config, WikiConfig};
use crate::graph::{Doc, Graph, push_node};
use crate::inputs::read_wiki_page;
use crate::page::{Head, Link, Page};
use crate::perms::Caller;
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Files, Plan};
use crate::util::{self, rel, value_str};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

fn wikilink_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|[^\]]*)?\]\]").unwrap())
}
fn mdlink_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\]\(([^)\s]+?)(?:\s+[^)]*)?\)").unwrap())
}

fn page_id(path: &str) -> String {
    path.strip_suffix(".md").unwrap_or(path).to_string()
}

fn title_of(text: &str) -> Option<String> {
    if let Some(t) = crate::graph::frontmatter_value(text, "title") {
        return Some(t);
    }
    if let Some(fm) = crate::graph::frontmatter(text) {
        for l in fm.lines() {
            if let Some(t) = l.strip_prefix("title:") {
                return Some(t.trim().trim_matches('"').to_string());
            }
        }
    }
    text.lines().find_map(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string())
}

/// What a page says about itself.
pub(crate) fn head_of(text: &str) -> Head {
    Head { title: title_of(text), updated: front_field(text, "updated").filter(|d| util::is_date(d)), status: front_field(text, "status") }
}

pub(crate) fn front_field(text: &str, key: &str) -> Option<String> {
    if let Some(v) = crate::graph::frontmatter_value(text, key) {
        return Some(v);
    }
    let fm = crate::graph::frontmatter(text)?;
    fm.lines().find_map(|l| l.strip_prefix(&format!("{key}:")).map(|v| v.trim().trim_matches('"').to_string()))
}

/// Raw link targets of a page: wiki links and relative Markdown links (with
/// the line number), excluding web, mail and in-page anchors.
pub fn raw_links(text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut in_code = false;
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        for c in wikilink_re().captures_iter(line) {
            out.push((i + 1, c[1].trim().to_string(), true));
        }
        for c in mdlink_re().captures_iter(line) {
            let t = c[1].trim_matches(|ch| ch == '<' || ch == '>');
            if t.starts_with('#') || t.contains("://") || t.starts_with("mailto:") {
                continue;
            }
            let t = t.split('#').next().unwrap_or("");
            if t.is_empty() {
                continue;
            }
            out.push((i + 1, t.to_string(), false));
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'%'));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Normalise `a/./b/../c` style paths.
fn join_rel(base_dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { base_dir.split('/').filter(|p| !p.is_empty()).collect() };
    for p in target.trim_start_matches('/').split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    parts.push("..");
                }
            }
            x => parts.push(x),
        }
    }
    parts.join("/")
}

/// A file as everybody must see it: the text of a page comes from here, never
/// from the file itself, which may not have an answered write yet.
fn text_of<F: Files + ?Sized>(files: &F, path: &str) -> Result<String, String> {
    let bytes = files.now(path)?.ok_or_else(|| format!("{path}: no such file"))?;
    crate::inputs::decode(Path::new(path), bytes)
}

pub fn load_pages(cfg: &Config, root: &Path, w: &WikiConfig, g: &mut Graph) -> Result<(), String> {
    let now = util::now_secs();
    let mut seen = HashSet::new();
    // an index that is made when the writes that wait are saved
    let index = w.index.as_ref().filter(|i| crate::inputs::is_derived(&root.join(i)));
    let mut index_at = None;
    for p in w.pages.list() {
        for path in util::walk_glob(root, &p, &cfg.settings.exclude, false)? {
            let r = rel(root, &path);
            if !seen.insert(r.clone()) || !r.ends_with(".md") {
                continue;
            }
            if index == Some(&r) {
                index_at = Some(g.nodes.len());
            }
            let page = if index == Some(&r) { Page::new("") } else { read_wiki_page(&path)? };
            let head = page.head();
            let id = page_id(&r);
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let title = head.title.clone().unwrap_or_else(|| stem.clone());
            let mut f = Map::new();
            f.insert("_path".into(), json!(r));
            f.insert("_stem".into(), json!(stem));
            f.insert("title".into(), json!(title));
            let mtime = crate::inputs::mtime(&path).unwrap_or(now);
            let age_days = match &head.updated {
                Some(d) => days_since(d, now),
                None => (now - mtime) / 86400,
            };
            f.insert("updated".into(), json!(head.updated.as_deref().unwrap_or_default()));
            f.insert("age_days".into(), json!(age_days));
            f.insert("status".into(), json!(head.status.as_deref().unwrap_or("active")));
            push_node(g, &w.node_type, id, f, vec![Doc::of("page", r, page)], title);
        }
    }
    if let Some(index) = index {
        let page = Page::new(index_text(index, &listed(g, w))).keep();
        crate::inputs::put(&root.join(index), &page);
        if let Some(n) = index_at.map(|i| &mut g.nodes[i]) {
            n.label = page.head().title.clone().unwrap_or_else(|| n.get_str("_stem"));
            n.fields.insert("title".into(), json!(n.label));
            n.docs = vec![Doc::of("page", index.clone(), page)];
        }
    }
    Ok(())
}

/// Whole days from a `YYYY-MM-DD` date (checked by `util::is_date`) to `now`.
fn days_since(date: &str, now: i64) -> i64 {
    let num = |r: std::ops::Range<usize>, d: i64| date.get(r).and_then(|s| s.parse().ok()).unwrap_or(d);
    now / 86400 - util::days_from_civil(num(0..4, 1970), num(5..7, 1), num(8..10, 1))
}

struct Resolver {
    by_path: HashMap<String, usize>,
    by_stem: HashMap<String, Vec<usize>>,
    by_title: HashMap<String, Vec<usize>>,
}

fn resolver(g: &Graph, w: &WikiConfig) -> Resolver {
    let mut r = Resolver { by_path: HashMap::new(), by_stem: HashMap::new(), by_title: HashMap::new() };
    for (i, n) in g.of_type(&w.node_type) {
        r.by_path.insert(n.get_str("_path"), i);
        r.by_stem.entry(util::norm(&n.get_str("_stem"))).or_default().push(i);
        r.by_title.entry(util::norm(&n.get_str("title"))).or_default().push(i);
    }
    r
}

/// Resolve a link from a page. Ok(Some) = page, Ok(None) = existing non-page file, Err = broken.
fn resolve_link(ws: Option<&Workspace>, r: &Resolver, from_path: &str, target: &str, wiki: bool) -> Result<Option<usize>, ()> {
    if wiki {
        let k = util::norm(target);
        if let Some(i) = r.by_path.get(&format!("{target}.md")).or_else(|| r.by_path.get(target)) {
            return Ok(Some(*i));
        }
        for m in [&r.by_stem, &r.by_title] {
            if let Some(v) = m.get(&k)
                && v.len() == 1
            {
                return Ok(Some(v[0]));
            }
        }
        return Err(());
    }
    let dir = from_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let p = join_rel(dir, &pct_decode(target));
    if let Some(i) = r.by_path.get(&p) {
        return Ok(Some(*i));
    }
    match ws {
        Some(ws) if !p.starts_with("..") && ws.exists(&p) => Ok(None),
        Some(_) => Err(()),
        None => Ok(None),
    }
}

pub fn page_links(g: &Graph, w: &WikiConfig) -> Vec<(usize, usize)> {
    let r = resolver(g, w);
    let mut out = Vec::new();
    for (i, n) in g.of_type(&w.node_type) {
        let Some(d) = n.doc("page") else { continue };
        for (_, t, wiki) in d.page.links() {
            if let Ok(Some(j)) = resolve_link(None, &r, &d.path, t, *wiki) {
                out.push((i, j));
            }
        }
    }
    out
}

fn unsourced_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // a number with a unit or a large number: 12%, $3, 1,000, 3.5x ...
    R.get_or_init(|| Regex::new(r"(\d[\d,.]*\s?%|[$€£¥₩]\s?\d|\d{1,3}(,\d{3})+|\d+(\.\d+)?\s?x\b)").unwrap())
}
fn claim_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\s*(?:[-*]\s+)?\**([^:|*]{2,40}?)\**\s*[:：]\s*(.*\d.*)$").unwrap())
}

/// `http://` or `https://`, in any case.
fn has_url(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new("(?i-u)https?://").unwrap()).is_match(text)
}

/// Lint the wiki: broken links, orphans, stale pages, contradiction
/// candidates and unsourced numeric claims.
pub fn lint(s: &Snapshot, w: &WikiConfig, ws: &Workspace, limit: usize) -> Value {
    let g = &s.graph;
    let r = resolver(g, w);
    let mut broken = Vec::new();
    let mut inbound: HashMap<usize, usize> = HashMap::new();
    let mut stale = Vec::new();
    let mut unsourced = Vec::new();
    let mut claims: BTreeMap<String, Vec<(String, String, usize)>> = BTreeMap::new();
    let roots: HashSet<String> = w.roots.iter().cloned().chain(w.index.iter().cloned()).chain(w.log.iter().cloned()).collect();
    let mut pages = 0;
    crate::page::warm(g.of_type(&w.node_type).flat_map(|(_, n)| &n.docs));
    for (i, n) in g.of_type(&w.node_type) {
        pages += 1;
        let Some(d) = n.doc("page") else { continue };
        for (line, t, wiki) in d.page.links() {
            match resolve_link(Some(ws), &r, &d.path, t, *wiki) {
                Ok(Some(j)) => {
                    if j != i {
                        *inbound.entry(j).or_default() += 1;
                    }
                }
                Ok(None) => {}
                Err(()) => broken.push(json!({"page": d.path, "line": line, "target": t})),
            }
        }
        let rules = w.rules(&d.path);
        let age = n.get("age_days").and_then(|v| v.as_i64()).unwrap_or(0);
        if age > rules.stale_days as i64 && n.get_str("status") == "active" {
            stale.push(json!({"page": d.path, "age_days": age}));
        }
        // the log says what was done, not what is so (and `08:19` reads like "key: value")
        if w.log.as_ref() == Some(&d.path) {
            continue;
        }
        // A page that cites anything (markdown link, bare URL or footnote) counts as sourced.
        let text = d.text();
        let page_has_sources = has_url(&text) || text.contains("[^");
        let mut in_code = false;
        for (ln, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if in_code || line.starts_with('#') || line.trim_start().starts_with('|') && line.contains("---") {
                continue;
            }
            // Claims are "key: value" lines; inline code and keys without two letters are not claims.
            // Link definitions ("[1]: https://...") and URLs are not claims either.
            if let Some(c) = claim_re()
                .captures(line)
                .filter(|c| !line.contains('`') && !c[1].contains(['[', ']']) && !c[2].trim_start().starts_with("//") && !c[2].trim_start().starts_with("http"))
            {
                let key = util::norm(c[1].trim_start_matches(|ch: char| !ch.is_alphanumeric()));
                if key.chars().filter(|ch| ch.is_alphanumeric()).count() >= 2 {
                    claims.entry(key).or_default().push((d.path.clone(), c[2].trim().to_string(), ln + 1));
                }
            }
            if rules.lint_unsourced && unsourced_re().is_match(line) && !line.contains("](") && !line.contains("[^") && !page_has_sources {
                unsourced.push(json!({"page": d.path, "line": ln + 1, "text": line.chars().take(160).collect::<String>()}));
            }
        }
    }
    let mut orphans = Vec::new();
    for (i, n) in g.of_type(&w.node_type) {
        let p = n.get_str("_path");
        if !inbound.contains_key(&i) && !roots.contains(&p) && !p.ends_with("README.md") {
            orphans.push(json!(p));
        }
    }
    let mut contradictions = Vec::new();
    for (k, v) in claims {
        let pages: HashSet<&String> = v.iter().map(|x| &x.0).collect();
        let values: HashSet<String> = v.iter().map(|x| util::norm(&x.1)).collect();
        if pages.len() >= 2 && values.len() >= 2 {
            contradictions
                .push(json!({"key": k, "claims": v.iter().take(6).map(|(p, val, l)| json!({"page": p, "line": l, "value": val})).collect::<Vec<_>>()}));
        }
    }
    let cut = |v: Vec<Value>| -> Value {
        let n = v.len();
        json!({"count": n, "items": v.into_iter().take(limit).collect::<Vec<_>>()})
    };
    let total = broken.len() + orphans.len() + stale.len() + contradictions.len() + unsourced.len();
    json!({
        "pages": pages,
        "total": total,
        "broken_links": cut(broken),
        "orphans": cut(orphans),
        "stale": cut(stale),
        "contradiction_candidates": cut(contradictions),
        "unsourced_claims": cut(unsourced),
    })
}

pub fn lint_ws(ws: &Workspace, limit: usize) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    Ok(lint(&s, &w, ws, limit))
}

fn page_index(s: &Snapshot, w: &WikiConfig, key: &str) -> Result<usize, String> {
    let r = resolver(&s.graph, w);
    let k = key.trim_end_matches(".md");
    if let Some(i) = r.by_path.get(&format!("{k}.md")) {
        return Ok(*i);
    }
    let n = util::norm(key);
    for m in [&r.by_title, &r.by_stem] {
        match m.get(&n).map(|v| v.as_slice()) {
            Some([one]) => return Ok(*one),
            Some(many) if many.len() > 1 => {
                return Err(format!("{key} matches several pages: {}", many.iter().map(|i| s.graph.nodes[*i].get_str("_path")).collect::<Vec<_>>().join(", ")));
            }
            _ => {}
        }
    }
    Err(format!("no page matches {key:?}"))
}

pub fn page_get(ws: &Workspace, key: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let i = page_index(&s, &w, key)?;
    let n = &s.graph.nodes[i];
    let names = |v: Vec<usize>| v.into_iter().map(|j| s.graph.nodes[j].get_str("_path")).collect::<Vec<_>>();
    let path = n.get_str("_path");
    // removed since it was loaded: as after the next load
    let text = n.doc("page").and_then(|d| d.page.read()).ok_or_else(|| format!("no page matches {key:?}"))?;
    let rules = w.rules(&path);
    let mut out = json!({
        "path": path,
        "title": n.label,
        "updated": n.get_str("updated"),
        "status": n.get_str("status"),
        "area": rules.area,
        "read_only": rules.read_only,
        "sha256": txn::sha256(text.as_bytes()),
        "text": &*text,
        "links": names(s.graph.follow(i, "links_to")),
        "backlinks": names(s.graph.follow(i, "<-links_to")),
    });
    if let Some(c) = crate::resolve::of_file(&ws.root, &path) {
        out["conflict"] = c;
    }
    Ok(out)
}

pub fn page_list(ws: &Workspace, prefix: Option<&str>) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let mut out = Vec::new();
    for (i, n) in s.graph.of_type(&w.node_type) {
        let p = n.get_str("_path");
        if prefix.is_some_and(|x| !p.starts_with(x)) {
            continue;
        }
        out.push(json!({"path": p, "title": n.label, "updated": n.get_str("updated"), "backlinks": s.graph.follow(i, "<-links_to").len()}));
    }
    Ok(json!({"count": out.len(), "pages": out}))
}

/// Refuse a write to `path` when its area (or `[wiki]`) is read-only.
fn writable(w: &WikiConfig, path: &str) -> Result<(), String> {
    match w.rules(path) {
        r if !r.read_only => Ok(()),
        crate::config::WikiRules { area: Some(a), .. } => Err(format!("{path} is read-only: it is in wiki area {a:?} ([[wiki.areas]] read_only)")),
        _ => Err(format!("{path} is read-only: the wiki is read-only in this workspace ([wiki] read_only = true)")),
    }
}

/// `path` is matched by `[wiki] pages`, so a file written there is a page.
fn is_page_path(w: &WikiConfig, path: &str) -> Result<bool, String> {
    for p in w.pages.list() {
        if util::glob(&p)?.is_match(path) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Keys `wiki_page_create` writes itself.
const RESERVED_KEYS: &[&str] = &["title", "updated"];

/// Front matter lines from a key-value table: strings, numbers, booleans and
/// lists of those, each on one line (seogo and agents read it line by line).
fn frontmatter_lines(fm: &Map<String, Value>) -> Result<Vec<String>, String> {
    let key_ok =
        |k: &str| k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let scalar = |v: &Value| -> Option<String> {
        match v {
            Value::String(s) => Some(yaml_str(s)),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for (k, v) in fm {
        if !key_ok(k) {
            return Err(format!("frontmatter key {k:?}: use letters, digits, _ and - (starting with a letter or _)"));
        }
        if RESERVED_KEYS.contains(&k.as_str()) {
            return Err(format!("frontmatter key {k:?} is set by seogo: give the title as `title`; `updated` is today's date"));
        }
        if k == "status" && v.as_str() != Some("active") {
            return Err("frontmatter status: a new page is active; archive it later with wiki_page_archive".into());
        }
        let val = match v {
            Value::Array(a) => {
                let items = a
                    .iter()
                    .map(scalar)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| format!("frontmatter {k}: list items must be strings, numbers or booleans"))?;
                format!("[{}]", items.join(", "))
            }
            v => scalar(v).ok_or_else(|| format!("frontmatter {k}: use a string, number, boolean or a list of those"))?,
        };
        out.push(format!("{k}: {val}"));
    }
    Ok(out)
}

fn slugify(title: &str) -> String {
    let mut s = String::new();
    for c in title.trim().chars() {
        if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    s.trim_end_matches('-').chars().take(80).collect()
}

const GENERATED: &str = "<!-- generated by seogo; edits are overwritten -->";

/// Whether the index is a page that a person wrote: seogo changes only one
/// that it made, or an empty one.
pub(crate) fn by_hand(ws: &Workspace, index: &str) -> bool {
    crate::accept::read(ws, index).map_or(true, |now| not_made(index, now))
}

/// [`by_hand`] of an index that says `now`.
pub(crate) fn not_made(index: &str, now: Option<Vec<u8>>) -> bool {
    let Some(b) = now else { return false };
    crate::inputs::decode(Path::new(index), b).map_or(true, |t| !t.trim_matches(['\u{feff}', ' ', '\t', '\r', '\n']).is_empty() && !t.contains(GENERATED))
}

/// For `check` and the answer of a write.
pub(crate) fn by_hand_note(index: &str) -> String {
    format!(
        "{index} was not made by seogo, so it is left as it is and new pages are not added to it. To have it made, move its text to another page and delete the file, or name another file as [wiki] index"
    )
}

/// The pages the index lists: path to title.
fn listed(g: &Graph, w: &WikiConfig) -> BTreeMap<String, String> {
    let mut pages = BTreeMap::new();
    for (_, n) in g.of_type(&w.node_type) {
        let p = n.get_str("_path");
        if w.index.as_ref() != Some(&p) && w.log.as_ref() != Some(&p) && n.get_str("status") == "active" {
            pages.insert(p, n.label.clone());
        }
    }
    pages
}

fn index_text(index: &str, pages: &BTreeMap<String, String>) -> String {
    let dir = index.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut text = format!("# Index\n\n{GENERATED}\n\n");
    for (p, t) in pages {
        let link = relative(dir, p);
        text.push_str(&format!("- [{t}]({link})\n"));
    }
    text
}

/// Whether a load takes a file at this path as a page.
pub(crate) fn is_page(cfg: &Config, path: &str) -> bool {
    let Some(w) = cfg.wiki.as_ref().filter(|_| path.ends_with(".md")) else { return false };
    w.pages.list().iter().any(|p| {
        let base = util::glob_base(p);
        let below = path.strip_prefix(base.as_str()).unwrap_or(path).trim_start_matches('/');
        let hidden = dir_of(below).split('/').any(|d| cfg.settings.exclude.iter().any(|x| x == d));
        !hidden && util::glob(p).is_ok_and(|re| re.is_match(path))
    })
}

/// The index (path, text) of the graph with these files in place of what it has.
pub(crate) fn index_with(s: &Snapshot, w: &WikiConfig, files: &BTreeMap<String, Option<Vec<u8>>>) -> Result<Option<(String, String)>, String> {
    let Some(index) = &w.index else { return Ok(None) };
    let mut pages = listed(&s.graph, w);
    for (p, text) in files.iter().filter(|(p, _)| *p != index && w.log.as_ref() != Some(*p) && is_page(&s.cfg, p)) {
        pages.remove(p);
        let Some(text) = text.clone().map(|t| crate::inputs::decode(Path::new(p), t)).transpose()? else { continue };
        if front_field(&text, "status").is_none_or(|s| s == "active") {
            pages.insert(p.clone(), title_of(&text).unwrap_or_else(|| stem_of(p)));
        }
    }
    Ok(Some((index.clone(), index_text(index, &pages))))
}

fn regenerate_index(s: &Snapshot, w: &WikiConfig, plan: &mut Plan, ws: &Workspace, extra: &[(String, String)], removed: &[String]) -> Result<(), String> {
    let Some(index) = w.index.as_ref().filter(|i| !by_hand(ws, i)) else { return Ok(()) };
    let mut pages = listed(&s.graph, w);
    for (p, t) in extra {
        pages.insert(p.clone(), t.clone());
    }
    for p in removed {
        pages.remove(p);
    }
    plan.derived.insert(index.clone());
    plan.later.get_or_insert_default().files.push(FileOp::Derive { path: index.clone() });
    plan.put_text(ws, index, &index_text(index, &pages))
}

/// Put into `plan` the index made from the pages that git has (`in_git`: the
/// name in NFC -> as git has it), so that every PC with the same commits makes
/// the same one. An index that seogo
/// did not make is left alone.
pub(crate) fn index_again(ws: &Workspace, plan: &mut Plan, index: &str, in_git: &HashMap<String, String>) -> Result<(), String> {
    let mut s = ws.snapshot()?;
    // what waits to be saved is in no commit (nothing is saved while the lock is held)
    if !ws.waiting().writes().is_empty() {
        s = ws.as_saved(&ws.config()?)?;
    }
    let Some(w) = &s.cfg.wiki else { return Ok(()) };
    if !text_of(&ws.root, index)?.contains(GENERATED) {
        return Ok(());
    }
    let pages = listed(&s.graph, w).into_iter().filter_map(|(p, t)| Some((in_git.get(&*util::nfc(&p))?.clone(), t))).collect();
    plan.put_text(&ws.root, index, &index_text(index, &pages))
}

/// The log as git has it: of one PC, of the other, of their common commit and
/// after the merge.
pub(crate) struct Logs {
    pub ours: String,
    pub theirs: String,
    pub base: String,
    pub merged: String,
}

/// Put into `plan` the log without the lines that git's merge by lines has too
/// many: a line that one PC deleted comes back when the other adds one next to
/// it, and a line that a move wrote again with another link is there twice. No
/// line is added. A line that both PCs have stays at least once, and one that is
/// in none of the three stays: nobody knows where it comes from. A log that is
/// not in the folder as git has it (a filter, e.g. git-crypt) is left alone.
pub(crate) fn log_again(ws: &Workspace, plan: &mut Plan, log: &str, of: &Logs) -> Result<(), String> {
    let now = text_of(&ws.root, log)?;
    if !now.lines().eq(of.merged.lines()) {
        return Ok(());
    }
    let dir = dir_of(log);
    // a line without its link: a move changes only that
    let parts = |l: &str| -> Option<(String, String)> {
        let (label, rest) = l.strip_prefix("- ")?.split_once("](")?;
        let (link, rest) = rest.split_once(".md)")?;
        Some((format!("{label}]{rest}"), join_rel(dir, &pct_decode(&format!("{link}.md")))))
    };
    // how often a line is in: ours, theirs, base, now
    let mut times: HashMap<String, [i64; 4]> = HashMap::new();
    for (i, text) in [&of.ours, &of.theirs, &of.base, &now].into_iter().enumerate() {
        for (key, _) in text.lines().filter_map(parts) {
            times.entry(key).or_default()[i] += 1;
        }
    }
    let surplus = |[ours, theirs, base, now]: [i64; 4]| match (ours, theirs, base) {
        (0, 0, 0) => 0,
        _ => now - (ours + theirs - base).max(i64::from(ours > 0 && theirs > 0)),
    };
    let mut over: HashMap<String, i64> = times.into_iter().map(|(k, n)| (k, surplus(n))).collect();
    let mut lines: Vec<&str> = now.lines().collect();
    // first the line whose page is not there any more
    for gone in [true, false] {
        lines.retain(|l| {
            let Some((key, page)) = parts(l) else { return true };
            let n = over.entry(key).or_default();
            let drop = *n > 0 && (!gone || !ws.root.join(page).exists());
            *n -= i64::from(drop);
            !drop
        });
    }
    if lines.iter().copied().eq(now.lines()) {
        return Ok(());
    }
    plan.put_text(&ws.root, log, &(lines.join("\n") + "\n"))
}

fn relative(from_dir: &str, to: &str) -> String {
    let a: Vec<&str> = from_dir.split('/').filter(|x| !x.is_empty()).collect();
    let b: Vec<&str> = to.split('/').collect();
    let mut i = 0;
    while i < a.len() && i + 1 < b.len() && a[i] == b[i] {
        i += 1;
    }
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), a.len() - i).collect();
    parts.extend(b[i..].iter().map(|s| s.replace(' ', "%20")));
    parts.join("/")
}

/// Longest name in a line of the log (characters).
const MAX_NAME: usize = 60;

/// Append "- <date> <time> <verb> [label](link) (<actor>)<rest>" to the log; the
/// link is relative to the log's own folder. Older lines have no time and no actor.
fn log_line(plan: &mut Plan, ws: &Workspace, cfg: &Config, by: &Caller, verb: &str, page: (&str, &str), rest: &str) -> Result<(), String> {
    let Some(log) = cfg.wiki.as_ref().and_then(|w| w.log.as_ref()) else { return Ok(()) };
    let new = plan.content(ws, log)?.is_none();
    // links in it that were rewritten, line by line: both texts from one read
    let lines = |t: &Option<Vec<u8>>| -> Vec<String> {
        let t = String::from_utf8_lossy(t.as_deref().unwrap_or_default()).into_owned();
        t.split('\n').map(|l| l.trim_end_matches('\r').to_string()).collect()
    };
    let rewritten = plan.files.iter().find(|f| &f.rel == log).map(|f| lines(&f.before).into_iter().zip(lines(&f.after)));
    let replace = rewritten.into_iter().flatten().filter(|(a, b)| a != b).collect();
    if new {
        plan.put(ws, log, Some(b"# Log\n\n".to_vec()))?;
    }
    let (label, path) = page;
    let label = label.replace(['[', ']', '\n'], " ");
    let when = util::this_minute(cfg.settings.utc_offset_hours);
    // no link, code or comment in a name, one line, and not a long one (the audit
    // log has the whole name); NFC, so that no Korean letter is cut in the middle
    let who = by.actor.replace(['[', ']', '`', '<', '>'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let who = util::nfc(&who);
    let short: String = who.chars().take(MAX_NAME).collect();
    let who = match short.len() {
        0 => String::new(),
        n if n < who.len() => format!(" ({}\u{2026})", short.trim_end()),
        _ => format!(" ({short})"),
    };
    let line = format!("- {when} {verb} [{label}]({}){who}{rest}", relative(dir_of(log), path));
    // the approved dry run is some minutes older than the write. Its code has what
    // is done to which page, and for a move who does it and from which room
    let known = if verb == "move" { [verb, path, &by.actor, &by.room].join("\n") } else { [verb, path].join("\n") };
    plan.append_timed_line(ws, log, &line, &known)?;
    // saved later, the line stays as it is: its time is that of the answer
    let later = plan.later.get_or_insert_default();
    // of two that begin the log one has to come after the other
    later.all |= new;
    later.files.push(FileOp::Line { path: log.clone(), line: if new { format!("# Log\n\n{line}") } else { line }, replace });
    Ok(())
}

/// A YAML scalar that is always read back as the same string.
fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn one_line(what: &str, s: &str) -> Result<(), String> {
    if s.contains(['\n', '\r']) { Err(format!("{what} must be a single line")) } else { Ok(()) }
}

/// Text after a leading front matter block (the whole text when there is none).
fn after_frontmatter(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        let tail = &rest[end + 4..];
        return tail.split_once('\n').map(|(_, b)| b).unwrap_or("");
    }
    text
}

/// The H1 a body starts with (`# Title`, after blank lines and front matter).
fn leading_h1(body: &str) -> Option<String> {
    let first = after_frontmatter(body).lines().find(|l| !l.trim().is_empty())?;
    let t = first.trim_end().strip_prefix("# ")?;
    // closing hashes are not part of the heading (`# Title #`)
    let t = t.trim_end_matches('#').trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Set (or replace) keys in a page's frontmatter, adding one if missing.
/// A key that is already there keeps its place.
pub(crate) fn set_frontmatter(text: &str, keys: &[(&str, String)]) -> String {
    let key_of = |l: &str| l.split_once(':').map(|(k, _)| k.trim().to_string());
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        let fm = &rest[..end];
        let mut done: Vec<&str> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        for l in fm.lines() {
            match keys.iter().find(|(k, _)| key_of(l).as_deref() == Some(*k)) {
                Some((k, _)) if done.contains(k) => {}
                Some((k, v)) => {
                    done.push(k);
                    lines.push(format!("{k}: {v}"));
                }
                None => lines.push(l.to_string()),
            }
        }
        lines.extend(keys.iter().filter(|(k, _)| !done.contains(k)).map(|(k, v)| format!("{k}: {v}")));
        return format!("---\n{}{}", lines.join("\n"), &rest[end..]);
    }
    let new_lines: Vec<String> = keys.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    format!("---\n{}\n---\n\n{text}", new_lines.join("\n"))
}

pub struct WriteOpts<'a> {
    pub caller: &'a Caller,
    pub dry_run: bool,
    pub confirm: Option<&'a str>,
}

fn run(ws: &Workspace, cfg: &Config, mut plan: Plan, o: &WriteOpts, tool: &str, targets: Vec<String>) -> Result<Value, String> {
    // the global switch applies to the wiki too ([wiki] read_only and the areas are checked by each tool)
    if !cfg.write.enabled {
        return Err("writes are disabled ([write] enabled = false)".into());
    }
    plan.later.get_or_insert_default();
    if let Some(index) = cfg.wiki.as_ref().and_then(|w| w.index.as_ref()).filter(|i| by_hand(ws, i)) {
        let before = plan.says.get("notice").and_then(Value::as_str).map(|n| format!("{n}. ")).unwrap_or_default();
        plan.says.insert("notice".into(), json!(before + &by_hand_note(index)));
    }
    let wo = crate::write::Opts { caller: o.caller, tool, dry_run: o.dry_run, confirm: o.confirm, date: None };
    crate::write::finish(ws, cfg, plan, &wo, tool, targets, None)
}

/// A page to create (`wiki_page_create`).
#[derive(Default)]
pub struct NewPage<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// File name without `.md`; default: from the title.
    pub slug: Option<&'a str>,
    /// A `[[wiki.areas]]` path: the page goes under that area's page_dir.
    pub area: Option<&'a str>,
    /// Subfolder under the page_dir (`a/b`; no `..`, no absolute path).
    pub dir: Option<&'a str>,
    /// Extra front matter keys after `title` and `updated`.
    pub frontmatter: Option<&'a Map<String, Value>>,
}

pub fn page_create(ws: &Workspace, title: &str, body: &str, slug: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    page_create_with(ws, &NewPage { title, body, slug, ..Default::default() }, o)
}

pub fn page_create_with(ws: &Workspace, p: &NewPage, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || create(ws, p, o))
}

fn create(ws: &Workspace, p: &NewPage, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let title = p.title;
    let folder = target_folder(&w, p.area, p.dir)?;
    one_line("title", title)?;
    let slug = p.slug.map(String::from).unwrap_or_else(|| slugify(title));
    check_slug(&slug)?;
    let path = format!("{folder}/{slug}.md");
    writable(&w, &path)?;
    if !is_page_path(&w, &path)? {
        return Err(format!("{path} is not matched by [wiki] pages, so it would not be a wiki page: use another dir or widen pages"));
    }
    let extra = match p.frontmatter {
        Some(fm) => frontmatter_lines(fm)?,
        None => Vec::new(),
    };
    crate::secrets::refuse_secrets(&format!("{title}\n{}\n{}", extra.join("\n"), p.body), &s.cfg.settings)?;
    if crate::accept::read(ws, &path)?.is_some() {
        return Err(format!("{path} already exists"));
    }
    let today = util::today(s.cfg.settings.utc_offset_hours);
    let mut head = vec![format!("title: {}", yaml_str(title)), format!("updated: {today}")];
    head.extend(extra);
    let body = util::normalize_newlines(p.body);
    let body = body.trim_start_matches('\n').trim_end();
    // a body that already starts with an H1 keeps it: the page gets one H1
    let own_h1 = leading_h1(body);
    let text = match &own_h1 {
        Some(_) => format!("---\n{}\n---\n\n{body}\n", head.join("\n")),
        None => format!("---\n{}\n---\n\n# {title}\n\n{body}\n", head.join("\n")),
    };
    let mut plan = Plan::default();
    plan.put(ws, &path, Some(text.into_bytes()))?;
    regenerate_index(&s, &w, &mut plan, ws, &[(path.clone(), title.to_string())], &[])?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "create", (title, &path), "")?;
    let r = &mut plan.says;
    r.insert("path".into(), json!(path));
    if let Some(h) = own_h1 {
        if util::norm(&h) != util::norm(title) {
            let said = format!("the body starts with its own H1 {h:?}: kept as the page heading, no `# {title}` added (front matter title is {title:?})");
            r.insert("notice".into(), json!(said));
        }
        r.insert("h1".into(), json!(h));
    }
    run(ws, &s.cfg, plan, o, "wiki_page_create", vec![path])
}

/// A page change (`wiki_page_update`).
pub struct PageEdit<'a> {
    /// The full new page text, or only the body when `body_only`.
    pub text: &'a str,
    /// Refuse unless the page's current sha256 (from wiki_page_get) is this.
    pub expect_sha: Option<&'a str>,
    /// Keep the current front matter and replace only what follows it.
    pub body_only: bool,
    /// Set `updated` to today when the result has front matter.
    pub refresh_updated: bool,
}

impl<'a> PageEdit<'a> {
    pub fn new(text: &'a str) -> Self {
        PageEdit { text, expect_sha: None, body_only: false, refresh_updated: true }
    }
}

pub fn page_update(ws: &Workspace, key: &str, text: &str, o: &WriteOpts) -> Result<Value, String> {
    page_update_with(ws, key, &PageEdit::new(text), o)
}

pub fn page_update_with(ws: &Workspace, key: &str, e: &PageEdit, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || update(ws, key, e, o))
}

fn update(ws: &Workspace, key: &str, e: &PageEdit, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let i = page_index(&s, &w, key)?;
    let n = &s.graph.nodes[i];
    let path = n.get_str("_path");
    crate::accept::current(ws, [path.as_str()])?;
    writable(&w, &path)?;
    if w.index.as_ref() == Some(&path) || w.log.as_ref() == Some(&path) {
        return Err("the index and log pages are maintained by seogo".into());
    }
    // the file as it is now (the same text wiki_page_get hashes)
    let current = text_of(ws, &path)?;
    let given = util::normalize_newlines(e.text);
    let mut kept_h1: Option<String> = None;
    let mut new = if e.body_only {
        if given.starts_with("---\n") {
            return Err("body_only takes the body without front matter; leave body_only out to replace the whole page".into());
        }
        let body = given.trim_start_matches('\n');
        // the page keeps one H1: the body's own, or else the one it has now
        let body = match (leading_h1(body), leading_h1(&current)) {
            (None, Some(h)) if !body.trim().is_empty() => {
                kept_h1 = Some(h.clone());
                format!("# {h}\n\n{body}")
            }
            _ => body.to_string(),
        };
        match crate::graph::frontmatter(&current) {
            Some(fm) => format!("---\n{fm}---\n\n{body}"),
            None => body,
        }
    } else {
        given
    };
    if !new.is_empty() && !new.ends_with('\n') && e.body_only {
        new.push('\n');
    }
    if e.refresh_updated && crate::graph::frontmatter(&new).is_some() {
        new = set_frontmatter(&new, &[("updated", util::today(s.cfg.settings.utc_offset_hours))]);
    }
    // the page already has this text: a retry of a call that timed out at the
    // client but was written. Nothing to write or log, and no conflict
    if new == current && !o.dry_run {
        let waits = ws.waiting().paths().any(|p| p == path);
        return Ok(crate::tools::said(ws, json!({"ok": true, "changed": [], "unchanged": true}), waits));
    }
    expect_sha(&path, &current, e.expect_sha)?;
    crate::secrets::refuse_secrets(&new, &s.cfg.settings)?;
    let mut plan = Plan::default();
    let title = title_of(&new).unwrap_or_else(|| n.get_str("_stem"));
    // a body_only H1 that differs from the front matter title is worth a word
    let differs = match (e.body_only, leading_h1(&new), front_field(&new, "title")) {
        (true, Some(h), Some(t)) if kept_h1.is_none() && util::norm(&h) != util::norm(&t) => Some((h, t)),
        _ => None,
    };
    plan.put_text(ws, &path, &new)?;
    regenerate_index(&s, &w, &mut plan, ws, &[(path.clone(), title)], &[])?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "update", (&n.label, &path), "")?;
    if let Some((h, said)) = match (kept_h1, differs) {
        (Some(h), _) => Some((h, "the body has no H1, so the page keeps its heading; start the body with `# ...` to change it".to_string())),
        (None, Some((h, t))) => Some((h.clone(), format!("the body's H1 {h:?} differs from the front matter title {t:?}"))),
        _ => None,
    } {
        plan.says.extend([("h1".to_string(), json!(h)), ("notice".to_string(), json!(said))]);
    }
    run(ws, &s.cfg, plan, o, "wiki_page_update", vec![path])
}

/// Archive a page: it gets `status: archived` frontmatter and leaves the index.
pub fn page_archive(ws: &Workspace, key: &str, reason: &str, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || archive(ws, key, reason, o))
}

fn archive(ws: &Workspace, key: &str, reason: &str, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    if reason.trim().is_empty() {
        return Err("reason is required".into());
    }
    let i = page_index(&s, &w, key)?;
    let n = &s.graph.nodes[i];
    let path = n.get_str("_path");
    crate::accept::current(ws, [path.as_str()])?;
    writable(&w, &path)?;
    if w.index.as_ref() == Some(&path) || w.log.as_ref() == Some(&path) {
        return Err("the index and log pages are maintained by seogo".into());
    }
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text_of(ws, &path)?;
    let new = set_frontmatter(&util::normalize_newlines(&text), &[("status", "archived".into()), ("archived_reason", yaml_str(&reason))]);
    let mut plan = Plan::default();
    plan.put_text(ws, &path, &new)?;
    regenerate_index(&s, &w, &mut plan, ws, &[], std::slice::from_ref(&path))?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "archive", (&n.label, &path), &format!(": {reason}"))?;
    run(ws, &s.cfg, plan, o, "wiki_page_archive", vec![path])
}

/// Where to move a page (`wiki_page_move`).
#[derive(Default)]
pub struct PageMove<'a> {
    /// A `[[wiki.areas]]` path: the page goes under that area's page_dir.
    pub area: Option<&'a str>,
    /// Subfolder under the page_dir (`a/b`); none = the page_dir itself.
    pub dir: Option<&'a str>,
    /// New file name without `.md`; default: the current one.
    pub slug: Option<&'a str>,
    /// Refuse unless the page's current sha256 (from wiki_page_get) is this.
    pub expect_sha: Option<&'a str>,
}

/// The folder a page goes to: the area's page_dir (or `[wiki] page_dir`),
/// plus `dir`.
fn target_folder(w: &WikiConfig, area: Option<&str>, dir: Option<&str>) -> Result<String, String> {
    let base = match area {
        Some(a) => {
            let a = a.trim_end_matches('/');
            let Some(area) = w.areas.iter().find(|x| x.path == a) else {
                let known: Vec<&str> = w.areas.iter().map(|x| x.path.as_str()).collect();
                return Err(format!("no wiki area {a:?} (areas: {})", if known.is_empty() { "none".into() } else { known.join(", ") }));
            };
            area.page_dir.clone().unwrap_or_else(|| area.path.clone())
        }
        None => w.page_dir.clone().ok_or("[wiki] page_dir is not set; give `area`")?,
    };
    let base = base.trim_end_matches('/').to_string();
    match dir.map(|d| d.trim_end_matches('/')).filter(|d| !d.is_empty()) {
        Some(d) => {
            crate::config::check_rel_dir(&format!("dir {d:?}"), d)?;
            Ok(format!("{base}/{d}"))
        }
        None => Ok(base),
    }
}

fn check_slug(slug: &str) -> Result<(), String> {
    if slug.is_empty() || slug.contains(['/', '\\', '.', '\n', '\r']) { Err("invalid slug".into()) } else { Ok(()) }
}

fn expect_sha(path: &str, current: &str, want: Option<&str>) -> Result<(), String> {
    if let Some(want) = want {
        let have = txn::sha256(current.as_bytes());
        let want = want.trim().trim_start_matches("sha256:").to_ascii_lowercase();
        if want != have {
            return Err(format!("conflict: {path} changed since it was read (expect_sha {want}, current sha256 {have})"));
        }
    }
    Ok(())
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// A page being moved from `old` to `new` (paths with `.md`).
struct Moved<'a> {
    old: &'a str,
    new: &'a str,
    /// The page's index in the graph.
    node: usize,
    /// The new stem when the slug changes and `[[new-stem]]` names only this page.
    new_stem_link: Option<String>,
}

/// Rewrite the links of one file (`at` = its path before, `at_new` = after)
/// so they still reach the moved page, and so relative links of the moved
/// page itself still reach their targets. Code blocks are left alone.
fn rewrite_links(text: &str, at: &str, at_new: &str, r: &Resolver, m: &Moved) -> String {
    let (dir_old, dir_new) = (dir_of(at), dir_of(at_new));
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            out.push_str(line);
            continue;
        }
        if in_code {
            out.push_str(line);
            continue;
        }
        // (start, end, replacement) of the link targets to change on this line
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for c in wikilink_re().captures_iter(line) {
            let g = c.get(1).unwrap();
            let t = g.as_str().trim();
            if resolve_link(None, r, at, t, true) != Ok(Some(m.node)) {
                continue;
            }
            let rep = if t == m.old {
                Some(m.new.to_string())
            } else if t == page_id(m.old) {
                Some(page_id(m.new))
            } else if !r.by_path.contains_key(&format!("{t}.md")) && util::norm(t) == util::norm(&stem_of(m.old)) && stem_of(m.old) != stem_of(m.new) {
                // found by its file name, which changes
                Some(m.new_stem_link.clone().unwrap_or_else(|| page_id(m.new)))
            } else {
                None
            };
            if let Some(rep) = rep {
                edits.push((g.start(), g.end(), rep));
            }
        }
        for c in mdlink_re().captures_iter(line) {
            let g = c.get(1).unwrap();
            let raw = g.as_str();
            let angle = raw.starts_with('<') && raw.ends_with('>') && raw.len() >= 2;
            let inner = if angle { &raw[1..raw.len() - 1] } else { raw };
            if inner.starts_with('#') || inner.contains("://") || inner.starts_with("mailto:") {
                continue;
            }
            let (target, anchor) = match inner.split_once('#') {
                Some((t, a)) => (t, Some(a)),
                None => (inner, None),
            };
            if target.is_empty() {
                continue;
            }
            let abs = join_rel(dir_old, &pct_decode(target));
            if abs.starts_with("..") {
                continue;
            }
            let abs_new = if abs == m.old { m.new.to_string() } else { abs.clone() };
            let rooted = target.starts_with('/');
            if abs_new == abs && (dir_old == dir_new || rooted) {
                continue;
            }
            let mut link = if rooted { format!("/{abs_new}") } else { relative(dir_new, &abs_new) };
            if let Some(a) = anchor {
                link = format!("{link}#{a}");
            }
            if angle {
                link = format!("<{link}>");
            }
            if link != raw {
                edits.push((g.start(), g.end(), link));
            }
        }
        if edits.is_empty() {
            out.push_str(line);
            continue;
        }
        edits.sort_by_key(|e| e.0);
        let mut pos = 0;
        for (a, b, rep) in edits {
            if a < pos {
                continue;
            }
            out.push_str(&line[pos..a]);
            out.push_str(&rep);
            pos = b;
        }
        out.push_str(&line[pos..]);
    }
    out
}

fn stem_of(path: &str) -> String {
    page_id(path).rsplit('/').next().unwrap_or("").to_string()
}

/// Move a page to another folder (and/or file name). The links that reach it
/// are rewritten, the index is regenerated and the log says where it came
/// from; the audit entry names both paths, so `wiki_history` follows it.
pub fn page_move(ws: &Workspace, key: &str, mv: &PageMove, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || move_page(ws, key, mv, o))
}

fn move_page(ws: &Workspace, key: &str, mv: &PageMove, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    if mv.area.is_none() && mv.dir.is_none() && mv.slug.is_none() {
        return Err("give dir, area or slug: where the page goes".into());
    }
    let i = page_index(&s, &w, key)?;
    let n = &s.graph.nodes[i];
    let old = n.get_str("_path");
    crate::accept::current(ws, [old.as_str()])?;
    if w.index.as_ref() == Some(&old) || w.log.as_ref() == Some(&old) {
        return Err("the index and log pages are maintained by seogo".into());
    }
    writable(&w, &old)?;
    let current = text_of(ws, &old)?;
    expect_sha(&old, &current, mv.expect_sha)?;
    let folder = target_folder(&w, mv.area, mv.dir)?;
    let slug = mv.slug.map(|x| x.trim().to_string()).unwrap_or_else(|| stem_of(&old));
    check_slug(&slug)?;
    let new = format!("{folder}/{slug}.md");
    if new == old {
        return Err(format!("{old} is already there"));
    }
    writable(&w, &new)?;
    if !is_page_path(&w, &new)? {
        return Err(format!("{new} is not matched by [wiki] pages, so it would not be a wiki page: use another dir or widen pages"));
    }
    if w.index.as_ref() == Some(&new) || w.log.as_ref() == Some(&new) {
        return Err("the index and log pages are maintained by seogo".into());
    }
    // a case-only rename is the same file on Windows and macOS: refuse it
    // rather than write and delete one file in the same transaction
    if new.to_lowercase() == old.to_lowercase() {
        return Err(format!("{new} differs from {old} only in letter case; move it elsewhere first"));
    }
    if crate::accept::read(ws, &new)?.is_some() {
        return Err(format!("{new} already exists"));
    }
    let r = resolver(&s.graph, &w);
    let new_stem = stem_of(&new);
    let others_with_stem = r.by_stem.get(&util::norm(&new_stem)).is_some_and(|v| v.iter().any(|j| *j != i));
    let m = Moved { old: &old, new: &new, node: i, new_stem_link: (!others_with_stem).then(|| new_stem.clone()) };

    let mut plan = Plan::default();
    let mut updated: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    // the moved page itself (its relative links follow it)
    let moved_text = rewrite_links(&current, &old, &new, &r, &m);
    if moved_text != current {
        updated.push(new.clone());
    }
    plan.put(ws, &old, None)?;
    plan.put(ws, &new, Some(moved_text.into_bytes()))?;
    follow(ws, &s, &w, &mut plan, (&r, &m), &[], &mut updated, &mut skipped)?;
    let active = n.get_str("status") == "active";
    let extra = if active { vec![(new.clone(), n.label.clone())] } else { Vec::new() };
    regenerate_index(&s, &w, &mut plan, ws, &extra, std::slice::from_ref(&old))?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "move", (&n.label, &new), &format!(" from `{old}`"))?;
    // a page or a log line that came meanwhile may link to the old path too
    plan.later.get_or_insert_default().all = true;
    plan.says.extend([("path".to_string(), json!(new)), ("from".to_string(), json!(old)), ("links_updated".to_string(), json!(updated))]);
    if !skipped.is_empty() {
        plan.says.insert("notice".into(), json!(format!("these read-only pages still link to the old path: {}", skipped.join(", "))));
        plan.says.insert("links_not_updated".into(), json!(skipped));
    }
    run(ws, &s.cfg, plan, o, "wiki_page_move", vec![new, old])
}

/// Every other page that links to a moved one, and the log, link to its new path
/// (the index is regenerated, unless a person wrote it). Which pages those are
/// is known from the loaded texts; only they are read. The files in `not` stay as `plan` has them.
#[allow(clippy::too_many_arguments)]
fn follow(
    ws: &Workspace,
    s: &Snapshot,
    w: &WikiConfig,
    plan: &mut Plan,
    (r, m): (&Resolver, &Moved),
    not: &[&str],
    updated: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Result<(), String> {
    let mut files: Vec<String> = Vec::new();
    let made = w.index.as_ref().filter(|i| !by_hand(ws, i));
    crate::page::warm(s.graph.of_type(&w.node_type).flat_map(|(_, x)| &x.docs));
    for (_, x) in s.graph.of_type(&w.node_type) {
        if let Some(d) = x.doc("page").filter(|d| d.path != m.old && !not.contains(&d.path.as_str()) && made != Some(&d.path))
            && let text = d.text()
            && rewrite_links(&text, &d.path, &d.path, r, m) != *text
        {
            files.push(d.path.clone());
        }
    }
    if let Some(log) = &w.log
        && !files.contains(log)
    {
        files.push(log.clone());
    }
    for p in files {
        let Some(bytes) = crate::accept::read(ws, &p)? else { continue };
        let text = String::from_utf8_lossy(&bytes).to_string();
        let fixed = rewrite_links(&text, &p, &p, r, m);
        if fixed == text {
            continue;
        }
        if w.log.as_ref() != Some(&p) && writable(w, &p).is_err() {
            skipped.push(p);
            continue;
        }
        plan.put(ws, &p, Some(fixed.into_bytes()))?;
        updated.push(p);
    }
    Ok(())
}

/// One file of a write that was kept aside: what it said then, and what the
/// write wanted (None: no file).
pub(crate) struct Kept {
    pub path: String,
    pub person: Option<Vec<u8>>,
    pub wanted: Option<Vec<u8>>,
}

/// Whether two changes of this file can be put together line by line.
pub(crate) fn is_text(cfg: &Config, path: &str) -> bool {
    let Some(w) = &cfg.wiki else { return false };
    let made = [&w.index, &w.log].into_iter().flatten().any(|p| p == path);
    let raw = w.raw_dir.as_deref().is_some_and(|d| crate::config::in_folder(path, d.trim_end_matches('/')));
    !made && (is_page(cfg, path) || (raw && path.ends_with(".md")))
}

/// Write what was kept aside as `op`, or `text` in its place.
pub(crate) fn put_kept(ws: &Workspace, op: &str, files: Vec<Kept>, text: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || {
        let s = ws.snapshot()?;
        let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
        let made = |p: &String| w.index.as_ref() == Some(p) || w.log.as_ref() == Some(p);
        let files: Vec<&Kept> = files.iter().filter(|f| !made(&f.path)).collect();
        if let Some(f) = files.iter().find(|f| !is_text(&s.cfg, &f.path)) {
            return Err(format!("{} is no wiki page: write it with its own tool, then settle this with keep=\"person\"", f.path));
        }
        if text.is_some() && files.len() != 1 {
            return Err("this write changed several files: write each with wiki_page_update, then settle this with keep=\"person\"".into());
        }
        let mut plan = Plan::default();
        let (mut shown, mut hidden, mut about) = (Vec::new(), Vec::new(), None);
        for f in &files {
            crate::accept::current(ws, [f.path.as_str()])?;
            writable(&w, &f.path)?;
            let now = crate::accept::read(ws, &f.path)?;
            let wanted = text.map(|t| t.as_bytes().to_vec()).or(f.wanted.clone());
            // with the line ends the file has now
            let wanted = wanted.map(|t| txn::as_text(now.clone(), &util::normalize_newlines(&String::from_utf8_lossy(&t))));
            if now == wanted {
                continue;
            }
            if now != f.person {
                return Err(format!(
                    "conflict: {} changed since this write was kept aside; put the texts together with wiki_page_update, then settle this with keep=\"person\"",
                    f.path
                ));
            }
            match &wanted {
                Some(t) => {
                    let t = crate::inputs::decode(Path::new(&f.path), t.clone())?;
                    crate::secrets::refuse_secrets(&t, &s.cfg.settings)?;
                    let title = title_of(&t).unwrap_or_else(|| stem_of(&f.path));
                    about = Some((title.clone(), f.path.clone()));
                    let active = is_page(&s.cfg, &f.path) && front_field(&t, "status").is_none_or(|s| s == "active");
                    if active { shown.push((f.path.clone(), title)) } else { hidden.push(f.path.clone()) }
                }
                None => {
                    about = about.or_else(|| Some((stem_of(&f.path), f.path.clone())));
                    hidden.push(f.path.clone());
                }
            }
            plan.put(ws, &f.path, wanted)?;
        }
        let Some((title, path)) = about else {
            let waits = ws.waiting().paths().any(|p| files.iter().any(|f| f.path == p));
            return Ok(crate::tools::said(ws, json!({"ok": true, "changed": [], "unchanged": true}), waits));
        };
        regenerate_index(&s, &w, &mut plan, ws, &shown, &hidden)?;
        log_line(&mut plan, ws, &s.cfg, o.caller, "resolve", (&title, &path), &format!(" (kept aside as {op})"))?;
        let wo = crate::write::Opts { caller: o.caller, tool: crate::resolve::TOOL, dry_run: o.dry_run, confirm: o.confirm, date: None };
        if !s.cfg.write.enabled {
            return Err("writes are disabled ([write] enabled = false)".into());
        }
        // it changes a page as wiki_page_update does, so it needs the same approval
        crate::write::finish(ws, &s.cfg, plan, &wo, "wiki_page_update", files.iter().map(|f| f.path.clone()).collect(), None)
    })
}

/// What undoes a write of the wiki ([`crate::undo`]), and the gate of that. A
/// page it made is archived; a moved page goes back, and the links with it.
pub(crate) fn undo_plan(
    ws: &Workspace,
    s: &Snapshot,
    rec: &crate::undo::Record,
    texts: &crate::undo::Texts,
    by: &Caller,
) -> Result<(Plan, Vec<&'static str>), String> {
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let moved = rec.moved();
    let gone = rec.files.iter().any(|f| f.after.is_none());
    let mut plan = Plan::default();
    let (mut shown, mut hidden, mut about) = (Vec::new(), Vec::new(), None);
    let mut gate = if moved.is_some() { "wiki_page_move" } else { "wiki_page_update" };
    let reason = format!("undo of {}", rec.id);
    for f in &rec.files {
        writable(&w, &f.path)?;
        if !f.had && !gone {
            // made by the write: archived, never deleted
            let text = util::normalize_newlines(&text_of(ws, &f.path)?);
            plan.put_text(ws, &f.path, &set_frontmatter(&text, &[("status", "archived".into()), ("archived_reason", yaml_str(&reason))]))?;
            plan.says.insert("note".into(), json!("a page or source the write made is archived, not deleted"));
            gate = "wiki_page_archive";
        } else {
            crate::write::put_back(ws, &mut plan, f, texts)?;
        }
        let now = plan.content(ws, &f.path)?;
        let text = now.map(|t| crate::inputs::decode(Path::new(&f.path), t)).transpose()?;
        let title = text.as_deref().and_then(title_of).unwrap_or_else(|| stem_of(&f.path));
        let active = is_page(&s.cfg, &f.path) && text.as_deref().is_some_and(|t| front_field(t, "status").is_none_or(|s| s == "active"));
        // the line in the log names a page that is there
        if text.is_some() && about.is_none() || moved.is_some_and(|(from, _)| from == f.path) {
            about = Some((title.clone(), f.path.clone()));
        }
        if active { shown.push((f.path.clone(), title)) } else { hidden.push(f.path.clone()) }
    }
    let (title, path) = about.unwrap_or_else(|| (stem_of(&rec.files[0].path), rec.files[0].path.clone()));
    // links that were written to the new path since then follow the page back
    if let Some((from, to)) = moved
        && let Some(i) = s.graph.of_type(&w.node_type).find(|(_, n)| n.get_str("_path") == to).map(|(i, _)| i)
    {
        let r = resolver(&s.graph, &w);
        let stem = stem_of(from);
        let others = r.by_stem.get(&util::norm(&stem)).is_some_and(|v| v.iter().any(|j| *j != i));
        let m = Moved { old: to, new: from, node: i, new_stem_link: (!others).then(|| stem.clone()) };
        let not: Vec<&str> = rec.files.iter().map(|f| f.path.as_str()).collect();
        let (mut updated, mut skipped) = (Vec::new(), Vec::new());
        follow(ws, s, &w, &mut plan, (&r, &m), &not, &mut updated, &mut skipped)?;
        if !skipped.is_empty() {
            plan.says.insert("links_not_updated".into(), json!(skipped));
        }
        plan.says.extend([("path".to_string(), json!(from)), ("from".to_string(), json!(to)), ("links_updated".to_string(), json!(updated))]);
    }
    regenerate_index(s, &w, &mut plan, ws, &shown, &hidden)?;
    log_line(&mut plan, ws, &s.cfg, by, "undo", (&title, &path), &format!(" ({} {})", rec.tool, rec.id))?;
    plan.later.get_or_insert_default().all |= moved.is_some();
    Ok((plan, vec![gate]))
}

/// Ingest a raw source (text) into raw_dir and create a summary page stub.
pub fn ingest(ws: &Workspace, title: &str, content: &str, source_url: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op_on_all(ws, || ingest_source(ws, title, content, source_url, o))
}

fn ingest_source(ws: &Workspace, title: &str, content: &str, source_url: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let raw = w.raw_dir.clone().ok_or("[wiki] raw_dir is not set; ingest is disabled")?;
    one_line("title", title)?;
    crate::secrets::refuse_secrets(&format!("{title}\n{content}"), &s.cfg.settings)?;
    let slug = slugify(title);
    if slug.is_empty() {
        return Err("the title needs at least one letter or digit".into());
    }
    let today = util::today(s.cfg.settings.utc_offset_hours);
    let raw_path = format!("{}/{today}-{slug}.md", raw.trim_end_matches('/'));
    writable(&w, &raw_path)?;
    if crate::accept::read(ws, &raw_path)?.is_some() {
        return Err(format!("{raw_path} already exists"));
    }
    let mut plan = Plan::default();
    let header = source_url.map(|u| format!("source: {}\n", yaml_str(u))).unwrap_or_default();
    plan.put(ws, &raw_path, Some(format!("---\ntitle: {}\ningested: {today}\n{header}---\n\n{}\n", yaml_str(title), content.trim_end()).into_bytes()))?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "ingest", (title, &raw_path), "")?;
    let next = "summarise the source into new or existing pages with page_create/page_update and link back to the raw file";
    plan.says.extend([("raw_path".to_string(), json!(raw_path)), ("next".to_string(), json!(next))]);
    run(ws, &s.cfg, plan, o, "wiki_ingest", vec![raw_path])
}

/// History of a page from the audit log (seogo never runs git from the server).
pub fn history(ws: &Workspace, key: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let i = page_index(&s, &w, key)?;
    let path = s.graph.nodes[i].get_str("_path");
    let audit = ws.root.join(&s.cfg.write.audit_log);
    let text = crate::audit::text(&audit)?;
    // the writes that are not in it yet are the newest
    let mut entries: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let saved: HashSet<String> = entries.iter().filter_map(|e| e["op"].as_str().map(String::from)).collect();
    for w in ws.waiting().writes().iter().filter(|w| !saved.contains(&w.op)) {
        let files: Vec<Value> = w.files.iter().filter(|f| !matches!(f, FileOp::Derive { .. })).map(|f| json!({"path": f.path()})).collect();
        entries.push(json!({"time": w.at, "actor": w.actor, "room": w.room, "tool": w.tool, "targets": w.targets, "files": files}));
    }
    // newest first, so a move switches to the path the page had before it
    let mut out = Vec::new();
    let mut at = path.clone();
    let mut paths = vec![path.clone()];
    for v in entries.iter().rev() {
        if !v["files"].as_array().is_some_and(|f| f.iter().any(|x| value_str(&x["path"]) == at)) {
            continue;
        }
        let mut e = json!({"time": v.get("accepted_at").unwrap_or(&v["time"]), "actor": v["actor"], "room": v["room"], "tool": v["tool"]});
        if v["tool"] == "wiki_page_move"
            && value_str(&v["targets"][0]) == at
            && let Some(from) = v["targets"][1].as_str()
        {
            e["from"] = json!(from);
            e["to"] = json!(at);
            at = from.to_string();
            paths.push(at.clone());
        }
        out.push(e);
    }
    out.reverse();
    let n = &s.graph.nodes[i];
    Ok(
        json!({"path": path, "updated": n.get_str("updated"), "sha256": n.doc("page").map(|d| d.page.sha256()), "paths": paths, "changes_by_seogo": out, "note": "no texts are here. workspace_undo takes a write of the last 7 days back; edits made outside seogo are in git history (git log --follow for a moved page)"}),
    )
}
