//! LLM wiki layer: pages are Markdown files; links, backlinks, index, log,
//! lint and history are derived. A page moves only through `wiki_page_move`,
//! which rewrites the links to it.

use crate::config::{Config, WikiConfig};
use crate::graph::{Doc, Graph, push_node};
use crate::perms::Caller;
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Plan};
use crate::util::{self, read_text, rel, value_str};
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

fn title_of(text: &str, fallback: &str) -> String {
    if let Some(t) = crate::graph::frontmatter_value(text, "title") {
        return t;
    }
    if let Some(fm) = crate::graph::frontmatter(text) {
        for l in fm.lines() {
            if let Some(t) = l.strip_prefix("title:") {
                return t.trim().trim_matches('"').to_string();
            }
        }
    }
    text.lines().find_map(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string()).unwrap_or_else(|| fallback.to_string())
}

fn front_field(text: &str, key: &str) -> Option<String> {
    if let Some(v) = crate::graph::frontmatter_value(text, key) {
        return Some(v);
    }
    let fm = crate::graph::frontmatter(text)?;
    fm.lines().find_map(|l| l.strip_prefix(&format!("{key}:")).map(|v| v.trim().trim_matches('"').to_string()))
}

/// Raw link targets of a page: wiki links and relative Markdown links (with
/// the line number), excluding web, mail and in-page anchors.
pub fn raw_links(text: &str) -> Vec<(usize, String, bool)> {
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

/// A page as the write that is planned on this thread sees it.
fn text_of(ws: &Workspace, path: &str) -> Result<String, String> {
    let bytes = crate::accept::read(&ws.root, path)?.ok_or_else(|| format!("{path}: no such file"))?;
    crate::inputs::decode(Path::new(path), bytes)
}

pub fn load_pages(cfg: &Config, root: &Path, w: &WikiConfig, g: &mut Graph) -> Result<(), String> {
    let now = util::now_secs();
    let mut seen = HashSet::new();
    for p in w.pages.list() {
        for path in util::walk_glob(root, &p, &cfg.settings.exclude, false)? {
            let r = rel(root, &path);
            if !seen.insert(r.clone()) || !r.ends_with(".md") {
                continue;
            }
            let text = read_text(&path)?;
            let id = page_id(&r);
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let title = title_of(&text, &stem);
            let mut f = Map::new();
            f.insert("_path".into(), json!(r));
            f.insert("_stem".into(), json!(stem));
            f.insert("title".into(), json!(title));
            let mtime = crate::inputs::mtime(&path).unwrap_or(now);
            let updated = front_field(&text, "updated").filter(|d| util::is_date(d));
            let age_days = match &updated {
                Some(d) => days_since(d, now),
                None => (now - mtime) / 86400,
            };
            f.insert("updated".into(), json!(updated.unwrap_or_default()));
            f.insert("age_days".into(), json!(age_days));
            f.insert("status".into(), json!(front_field(&text, "status").unwrap_or_else(|| "active".into())));
            push_node(g, &w.node_type, id, f, vec![Doc::new("page", r, text)], title);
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
fn resolve_link(root: Option<&Path>, r: &Resolver, from_path: &str, target: &str, wiki: bool) -> Result<Option<usize>, ()> {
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
    match root {
        Some(root) if !p.starts_with("..") && root.join(&p).exists() => Ok(None),
        Some(_) => Err(()),
        None => Ok(None),
    }
}

pub fn page_links(g: &Graph, w: &WikiConfig) -> Vec<(usize, usize)> {
    let r = resolver(g, w);
    let mut out = Vec::new();
    for (i, n) in g.of_type(&w.node_type) {
        let Some(d) = n.doc("page") else { continue };
        for (_, t, wiki) in raw_links(&d.text) {
            if let Ok(Some(j)) = resolve_link(None, &r, &d.path, &t, wiki) {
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

/// Lint the wiki: broken links, orphans, stale pages, contradiction
/// candidates and unsourced numeric claims.
pub fn lint(s: &Snapshot, w: &WikiConfig, root: &Path, limit: usize) -> Value {
    let g = &s.graph;
    let r = resolver(g, w);
    let mut broken = Vec::new();
    let mut inbound: HashMap<usize, usize> = HashMap::new();
    let mut stale = Vec::new();
    let mut unsourced = Vec::new();
    let mut claims: BTreeMap<String, Vec<(String, String, usize)>> = BTreeMap::new();
    let roots: HashSet<String> = w.roots.iter().cloned().chain(w.index.iter().cloned()).chain(w.log.iter().cloned()).collect();
    let mut pages = 0;
    for (i, n) in g.of_type(&w.node_type) {
        pages += 1;
        let Some(d) = n.doc("page") else { continue };
        for (line, t, wiki) in raw_links(&d.text) {
            match resolve_link(Some(root), &r, &d.path, &t, wiki) {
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
        let page_has_sources = d.lower.contains("http://") || d.lower.contains("https://") || d.text.contains("[^");
        let mut in_code = false;
        for (ln, line) in d.text.lines().enumerate() {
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
    Ok(lint(&s, &w, &ws.root, limit))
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
    let text = n.doc("page").map(|d| d.text.clone()).unwrap_or_default();
    let path = n.get_str("_path");
    let rules = w.rules(&path);
    Ok(json!({
        "path": path,
        "title": n.label,
        "updated": n.get_str("updated"),
        "status": n.get_str("status"),
        "area": rules.area,
        "read_only": rules.read_only,
        "sha256": txn::sha256(text.as_bytes()),
        "text": text,
        "links": names(s.graph.follow(i, "links_to")),
        "backlinks": names(s.graph.follow(i, "<-links_to")),
    }))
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

fn regenerate_index(s: &Snapshot, w: &WikiConfig, plan: &mut Plan, root: &Path, extra: &[(String, String)], removed: &[String]) -> Result<(), String> {
    let Some(index) = w.index.as_ref().filter(|i| !by_hand(root, i)) else { return Ok(()) };
    let mut pages = listed(s, w);
    for (p, t) in extra {
        pages.insert(p.clone(), t.clone());
    }
    for p in removed {
        pages.remove(p);
    }
    plan.derived.insert(index.clone());
    plan.put_text(root, index, &index_text(index, &pages))
}

const GENERATED: &str = "<!-- generated by seogo; edits are overwritten -->";

/// Whether the index is a page that a person wrote: seogo changes only one
/// that it made, or an empty one.
pub(crate) fn by_hand(root: &Path, index: &str) -> bool {
    match crate::accept::read(root, index) {
        Ok(None) => false,
        Ok(Some(b)) => crate::inputs::decode(Path::new(index), b)
            .map_or(true, |t| !t.trim_matches(['\u{feff}', ' ', '\t', '\r', '\n']).is_empty() && !t.contains(GENERATED)),
        Err(_) => true,
    }
}

/// For `check` and the answer of a write.
pub(crate) fn by_hand_note(index: &str) -> String {
    format!(
        "{index} was not made by seogo, so it is left as it is and new pages are not added to it. To have it made, move its text to another page and delete the file, or name another file as [wiki] index"
    )
}

/// Add to what an answer says in `notice`.
fn notice(r: &mut Value, text: String) {
    r["notice"] = json!(match r["notice"].as_str() {
        Some(before) => format!("{before}. {text}"),
        None => text,
    });
}

/// The pages an index lists: path -> title.
fn listed(s: &Snapshot, w: &WikiConfig) -> BTreeMap<String, String> {
    let page = |p: &String| w.index.as_ref() != Some(p) && w.log.as_ref() != Some(p);
    let nodes = s.graph.of_type(&w.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") == "active");
    nodes.map(|n| (n.get_str("_path"), n.label.clone())).filter(|(p, _)| page(p)).collect()
}

fn index_text(index: &str, pages: &BTreeMap<String, String>) -> String {
    let dir = index.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut text = format!("# Index\n\n{GENERATED}\n\n");
    for (p, t) in pages {
        text.push_str(&format!("- [{t}]({})\n", relative(dir, p)));
    }
    text
}

/// Put into `plan` the index made from the pages that git has (`in_git`: the
/// name in NFC -> as git has it), so that every PC with the same commits makes
/// the same one. An index that seogo
/// did not make is left alone.
pub(crate) fn index_again(ws: &Workspace, plan: &mut Plan, index: &str, in_git: &HashMap<String, String>) -> Result<(), String> {
    let s = ws.snapshot()?;
    let Some(w) = &s.cfg.wiki else { return Ok(()) };
    if !text_of(ws, index)?.contains(GENERATED) {
        return Ok(());
    }
    let pages = listed(&s, w).into_iter().filter_map(|(p, t)| Some((in_git.get(&*util::nfc(&p))?.clone(), t))).collect();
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
    let now = text_of(ws, log)?;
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
    let root = &ws.root;
    if crate::accept::read(root, log)?.is_none() && plan.content(root, log)?.is_none() {
        plan.put(root, log, Some(b"# Log\n\n".to_vec()))?;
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
    plan.append_timed_line(root, log, &line, &known)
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
fn set_frontmatter(text: &str, keys: &[(&str, String)]) -> String {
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

fn run(ws: &Workspace, cfg: &Config, plan: Plan, o: &WriteOpts, tool: &str, targets: Vec<String>) -> Result<Value, String> {
    // the global switch applies to the wiki too ([wiki] read_only and the areas are checked by each tool)
    if !cfg.write.enabled {
        return Err("writes are disabled ([write] enabled = false)".into());
    }
    let wo = crate::write::Opts { caller: o.caller, tool, dry_run: o.dry_run, confirm: o.confirm, date: None };
    let mut r = crate::write::finish(ws, cfg, plan, &wo, tool, targets, None)?;
    if let Some(index) = cfg.wiki.as_ref().and_then(|w| w.index.as_ref()).filter(|i| by_hand(&ws.root, i)) {
        notice(&mut r, by_hand_note(index));
    }
    Ok(r)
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
    crate::accept::op(ws, || create(ws, p, o))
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
    crate::tools::refuse_secrets(&format!("{title}\n{}\n{}", extra.join("\n"), p.body), &s.cfg.settings)?;
    if crate::accept::read(&ws.root, &path)?.is_some() {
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
    plan.put(&ws.root, &path, Some(text.into_bytes()))?;
    regenerate_index(&s, &w, &mut plan, &ws.root, &[(path.clone(), title.to_string())], &[])?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "create", (title, &path), "")?;
    let mut r = run(ws, &s.cfg, plan, o, "wiki_page_create", vec![path.clone()])?;
    r["path"] = json!(path);
    if let Some(h) = own_h1 {
        if util::norm(&h) != util::norm(title) {
            notice(&mut r, format!("the body starts with its own H1 {h:?}: kept as the page heading, no `# {title}` added (front matter title is {title:?})"));
        }
        r["h1"] = json!(h);
    }
    Ok(r)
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
    crate::accept::op(ws, || update(ws, key, e, o))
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
        return Ok(json!({"ok": true, "changed": [], "unchanged": true}));
    }
    expect_sha(&path, &current, e.expect_sha)?;
    crate::tools::refuse_secrets(&new, &s.cfg.settings)?;
    let mut plan = Plan::default();
    let title = title_of(&new, &n.get_str("_stem"));
    // a body_only H1 that differs from the front matter title is worth a word
    let differs = match (e.body_only, leading_h1(&new), front_field(&new, "title")) {
        (true, Some(h), Some(t)) if kept_h1.is_none() && util::norm(&h) != util::norm(&t) => Some((h, t)),
        _ => None,
    };
    plan.put_text(&ws.root, &path, &new)?;
    regenerate_index(&s, &w, &mut plan, &ws.root, &[(path.clone(), title)], &[])?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "update", (&n.label, &path), "")?;
    let mut r = run(ws, &s.cfg, plan, o, "wiki_page_update", vec![path])?;
    if let Some(h) = kept_h1 {
        r["h1"] = json!(h);
        notice(&mut r, "the body has no H1, so the page keeps its heading; start the body with `# ...` to change it".into());
    } else if let Some((h, t)) = differs {
        r["h1"] = json!(h);
        notice(&mut r, format!("the body's H1 {h:?} differs from the front matter title {t:?}"));
    }
    Ok(r)
}

/// Archive a page: it gets `status: archived` frontmatter and leaves the index.
pub fn page_archive(ws: &Workspace, key: &str, reason: &str, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op(ws, || archive(ws, key, reason, o))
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
    let text = n.doc("page").map(|d| d.text.clone()).unwrap_or_default();
    let new = set_frontmatter(&util::normalize_newlines(&text), &[("status", "archived".into()), ("archived_reason", yaml_str(&reason))]);
    let mut plan = Plan::default();
    plan.put_text(&ws.root, &path, &new)?;
    regenerate_index(&s, &w, &mut plan, &ws.root, &[], std::slice::from_ref(&path))?;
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
    crate::accept::op(ws, || move_page(ws, key, mv, o))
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
    if crate::accept::read(&ws.root, &new)?.is_some() {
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
    plan.put(&ws.root, &old, None)?;
    plan.put(&ws.root, &new, Some(moved_text.into_bytes()))?;
    // every other page that links to it, and the log (the index is regenerated,
    // unless a person wrote it).
    // Which pages those are is known from the loaded texts; only they are read
    let mut files: Vec<String> = Vec::new();
    let made = w.index.as_ref().filter(|i| !by_hand(&ws.root, i));
    for (_, x) in s.graph.of_type(&w.node_type) {
        if let Some(d) = x.doc("page").filter(|d| d.path != old && made != Some(&d.path))
            && rewrite_links(&d.text, &d.path, &d.path, &r, &m) != d.text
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
        let Some(bytes) = crate::accept::read(&ws.root, &p)? else { continue };
        let text = String::from_utf8_lossy(&bytes).to_string();
        let fixed = rewrite_links(&text, &p, &p, &r, &m);
        if fixed == text {
            continue;
        }
        if w.log.as_ref() != Some(&p) && writable(&w, &p).is_err() {
            skipped.push(p);
            continue;
        }
        plan.put(&ws.root, &p, Some(fixed.into_bytes()))?;
        updated.push(p);
    }
    let active = n.get_str("status") == "active";
    let extra = if active { vec![(new.clone(), n.label.clone())] } else { Vec::new() };
    regenerate_index(&s, &w, &mut plan, &ws.root, &extra, std::slice::from_ref(&old))?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "move", (&n.label, &new), &format!(" from `{old}`"))?;
    let mut out = run(ws, &s.cfg, plan, o, "wiki_page_move", vec![new.clone(), old.clone()])?;
    out["path"] = json!(new);
    out["from"] = json!(old);
    out["links_updated"] = json!(updated);
    if !skipped.is_empty() {
        notice(&mut out, format!("these read-only pages still link to the old path: {}", skipped.join(", ")));
        out["links_not_updated"] = json!(skipped);
    }
    Ok(out)
}

/// Ingest a raw source (text) into raw_dir and create a summary page stub.
pub fn ingest(ws: &Workspace, title: &str, content: &str, source_url: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    crate::accept::op(ws, || ingest_source(ws, title, content, source_url, o))
}

fn ingest_source(ws: &Workspace, title: &str, content: &str, source_url: Option<&str>, o: &WriteOpts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let raw = w.raw_dir.clone().ok_or("[wiki] raw_dir is not set; ingest is disabled")?;
    one_line("title", title)?;
    crate::tools::refuse_secrets(&format!("{title}\n{content}"), &s.cfg.settings)?;
    let slug = slugify(title);
    if slug.is_empty() {
        return Err("the title needs at least one letter or digit".into());
    }
    let today = util::today(s.cfg.settings.utc_offset_hours);
    let raw_path = format!("{}/{today}-{slug}.md", raw.trim_end_matches('/'));
    writable(&w, &raw_path)?;
    if crate::accept::read(&ws.root, &raw_path)?.is_some() {
        return Err(format!("{raw_path} already exists"));
    }
    let mut plan = Plan::default();
    let header = source_url.map(|u| format!("source: {}\n", yaml_str(u))).unwrap_or_default();
    plan.put(&ws.root, &raw_path, Some(format!("---\ntitle: {}\ningested: {today}\n{header}---\n\n{}\n", yaml_str(title), content.trim_end()).into_bytes()))?;
    log_line(&mut plan, ws, &s.cfg, o.caller, "ingest", (title, &raw_path), "")?;
    let mut r = run(ws, &s.cfg, plan, o, "wiki_ingest", vec![raw_path.clone()])?;
    r["raw_path"] = json!(raw_path);
    r["next"] = json!("summarise the source into new or existing pages with page_create/page_update and link back to the raw file");
    Ok(r)
}

/// History of a page from the audit log (seogo never runs git from the server).
pub fn history(ws: &Workspace, key: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let w = s.cfg.wiki.clone().ok_or("no [wiki] configured")?;
    let i = page_index(&s, &w, key)?;
    let path = s.graph.nodes[i].get_str("_path");
    let audit = ws.root.join(&s.cfg.write.audit_log);
    let text = crate::audit::text(&audit)?;
    // newest first, so a move switches to the path the page had before it
    let mut out = Vec::new();
    let mut at = path.clone();
    let mut paths = vec![path.clone()];
    for l in text.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if !v["files"].as_array().is_some_and(|f| f.iter().any(|x| value_str(&x["path"]) == at)) {
            continue;
        }
        let mut e = json!({"time": v["time"], "actor": v["actor"], "room": v["room"], "tool": v["tool"]});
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
        json!({"path": path, "updated": n.get_str("updated"), "sha256": n.doc("page").map(|d| txn::sha256(d.text.as_bytes())), "paths": paths, "changes_by_seogo": out, "note": "edits made outside seogo are in git history (git log --follow for a moved page)"}),
    )
}
