//! The seogo sections of a workspace's agent instructions file (AGENTS.md).
//!
//! `templates/AGENTS.md` holds sections between marker comments:
//!
//! ```text
//! <!-- seogo:agents begin id=tools v=2 sha=0123456789ab -->
//! ## seogo tools and write rights {#seogo-tools}
//! ...
//! <!-- seogo:agents end id=tools -->
//! ```
//!
//! `v` is the section's template version; `sha` is written by seogo and is
//! the hash of the body it wrote. A section is replaced only when its text is
//! one an earlier seogo shipped ([`SHIPPED`]); any other text is an edit
//! (reported with a diff, never replaced), also when the `sha` fits: up to
//! 0.3.1 seogo wrote that for edited sections too. Text outside the markers is never changed. The
//! `values` section holds the workspace's own values and is written once.
//!
//! The current tool names come from the server's tool router; [`TOOL_RENAMES`]
//! is the one table of old names, used by `seogo doctor` to say what an old
//! name became. The tests keep the template, this table and the tool list in
//! step.

use crate::store::Workspace;
use regex::Regex;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::LazyLock;

/// The template, as shipped with this seogo.
pub const TEMPLATE: &str = include_str!("../templates/AGENTS.md");

/// The section seogo writes once and never replaces.
pub const VALUES_SECTION: &str = "values";

/// The file `[agents]` manages when it names none.
pub const DEFAULT_FILE: &str = "AGENTS.md";

/// Tool names that were renamed: (old name, current tool, how to call it).
/// Add a line here whenever a tool is renamed, and bump the version of the
/// template sections that name it.
pub const TOOL_RENAMES: &[(&str, &str, &str)] = &[
    ("list_types", "workspace_types", ""),
    ("get", "node_get", ""),
    ("get_many", "node_get", "with ids"),
    ("query", "node_get", "with type and filter"),
    ("node_query", "node_get", "with type and filter"),
    ("resource_get", "node_get", "with id"),
    ("search", "node_search", ""),
    ("related", "node_related", ""),
    ("bundle", "context_bundle", ""),
    ("check", "workspace_check", ""),
    ("node_replace", "node_update", "with replace=true"),
    ("node_delete", "node_end", ""),
];

/// The sections of earlier releases: (id, version, [`sha`] of the text). When
/// the text of a template section changes, raise its `v` and add the one it had.
pub const SHIPPED: &[(&str, u32, &str)] = &[
    ("room-prep", 1, "b1e1498e3b02"),
    ("room-prep", 2, "ff5914bbdd3c"),
    ("room-prep", 3, "e999cbf0c409"),
    ("tools", 1, "0ff8e4c3251b"),
    ("tools", 2, "1b8c79781a57"),
    ("tools", 3, "349264f34c51"),
    ("tools", 4, "e4d94f59b25c"),
    ("tools", 5, "a6b9db603366"),
    ("tools", 6, "0ab3ba49723b"),
    ("outage", 1, "48f6bf278522"),
    ("outage", 2, "efb090d14556"),
    ("memory", 1, "fe5552ac2886"),
];

/// Prefixes of tool names: an unknown name with one of them is reported.
const TOOL_FAMILIES: &[&str] = &["workspace_", "node_", "context_", "memory_", "resource_", "wiki_", "file_"];

static BEGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<!-- seogo:agents begin id=([a-z0-9-]+) v=([0-9]+)(?: sha=([0-9a-f]+))? -->\s*$").unwrap());
static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<!-- seogo:agents end id=([a-z0-9-]+) -->\s*$").unwrap());
/// A code span holding one name, optionally `name:variant` or `name(...)`.
static CODE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([a-z][a-z0-9_]*)(:[a-z]+)?(\([^`]*\))?`").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[A-Z][A-Z0-9_]+>").unwrap());

/// One marked section of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub id: String,
    pub v: u32,
    pub sha: Option<String>,
    /// The lines between the markers, joined with '\n', without a trailing newline.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    /// Free text, exactly as in the file.
    Text(String),
    /// A section, and its lines (markers included) exactly as in the file.
    /// None: seogo writes it anew.
    Section(Section, Option<String>),
}

/// A file split into free text and marked sections. What seogo does not
/// replace keeps every byte, line ends included.
#[derive(Debug, Clone)]
pub struct Doc {
    parts: Vec<Part>,
}

impl Doc {
    pub fn parse(text: &str) -> Result<Doc, String> {
        let mut parts = Vec::new();
        let mut free = String::new();
        // the open section as it is in the file
        let mut raw = String::new();
        // (id, version, sha, body lines, line of the begin marker)
        type Open<'a> = (String, u32, Option<String>, Vec<&'a str>, usize);
        let mut open: Option<Open> = None;
        let mut seen = std::collections::HashSet::new();
        for (n, line) in text.split_inclusive('\n').enumerate() {
            let bare = line.strip_suffix('\n').map_or(line, |l| l.strip_suffix('\r').unwrap_or(l));
            raw.push_str(line);
            if let Some(c) = BEGIN.captures(bare) {
                if let Some((id, ..)) = &open {
                    return Err(format!("line {}: a section begins inside section {id}", n + 1));
                }
                let id = c[1].to_string();
                if !seen.insert(id.clone()) {
                    return Err(format!("line {}: section {id} appears twice", n + 1));
                }
                let v = c[2].parse().map_err(|_| format!("line {}: bad version", n + 1))?;
                if !free.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut free)));
                }
                raw = line.to_string();
                open = Some((id, v, c.get(3).map(|m| m.as_str().to_string()), Vec::new(), n + 1));
            } else if let Some(c) = END.captures(bare) {
                let Some((id, v, sha, body, _)) = open.take() else {
                    return Err(format!("line {}: section end {} without a begin", n + 1, &c[1]));
                };
                if c[1] != id {
                    return Err(format!("line {}: section {id} ends as {}", n + 1, &c[1]));
                }
                parts.push(Part::Section(Section { id, v, sha, body: body.join("\n") }, Some(std::mem::take(&mut raw))));
                // the end marker's newline belongs to the section
            } else if let Some((.., body, _)) = open.as_mut() {
                body.push(bare);
            } else if bare.contains("seogo:agents") && bare.trim_start().starts_with("<!--") && bare.trim_end().ends_with("-->") {
                return Err(format!("line {}: a seogo:agents marker seogo cannot read", n + 1));
            } else {
                free.push_str(line);
            }
        }
        if let Some((id, .., at)) = open {
            return Err(format!("line {at}: section {id} has no end marker"));
        }
        if !free.is_empty() {
            parts.push(Part::Text(free));
        }
        Ok(Doc { parts })
    }

    pub fn sections(&self) -> impl Iterator<Item = &Section> {
        self.parts.iter().filter_map(|p| match p {
            Part::Section(s, _) => Some(s),
            Part::Text(_) => None,
        })
    }

    pub fn section(&self, id: &str) -> Option<&Section> {
        self.sections().find(|s| s.id == id)
    }

    /// The text of the file. A section seogo writes anew gets its sha and the
    /// line ends `eol`.
    fn render(&self, eol: &str) -> String {
        self.parts
            .iter()
            .map(|p| match p {
                Part::Text(t) | Part::Section(_, Some(t)) => t.clone(),
                Part::Section(s, None) => s.render(eol),
            })
            .collect()
    }
}

impl Section {
    /// The section between its markers, with the sha of its body.
    fn render(&self, eol: &str) -> String {
        let body = if self.body.is_empty() { String::new() } else { format!("{}\n", self.body) };
        let text = format!("<!-- seogo:agents begin id={} v={} sha={} -->\n{body}<!-- seogo:agents end id={} -->\n", self.id, self.v, sha(&self.body), self.id);
        text.replace('\n', eol)
    }
}

/// The lines (from 1) between the markers of a text, markers included.
pub fn marked_lines(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut open = None;
    for (n, line) in text.lines().enumerate() {
        if BEGIN.is_match(line) {
            open = Some(n + 1);
        } else if END.is_match(line)
            && let Some(from) = open.take()
        {
            out.push((from, n + 1));
        }
    }
    out
}

/// The hash seogo records for a section body: 12 hex digits of SHA-256 over
/// the body with '\n' newlines and no trailing whitespace on its lines.
pub fn sha(body: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(normalized(body).as_bytes());
    h.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// '\n' newlines, no trailing whitespace on lines or at the end.
fn normalized(body: &str) -> String {
    body.replace("\r\n", "\n").lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_string()
}

fn same_body(a: &str, b: &str) -> bool {
    normalized(a) == normalized(b)
}

/// The template's sections, in order.
pub fn template() -> Doc {
    // (a checkout may have written the template with CRLF)
    Doc::parse(&TEMPLATE.replace("\r\n", "\n")).expect("templates/AGENTS.md has valid markers")
}

/// The whole template with section hashes, for a new file.
pub fn render_template() -> String {
    render_new(template())
}

fn render_new(mut doc: Doc) -> String {
    for p in &mut doc.parts {
        if let Part::Section(_, raw) = p {
            *raw = None;
        }
    }
    doc.render("\n")
}

/// What to do with one template section in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Not in the file: added at the end.
    Missing,
    /// Same as this seogo's template.
    Current,
    /// The text of an earlier seogo, and the template has changed: replaced.
    Outdated,
    /// Edited by hand: left alone, the diff to the template is shown.
    Modified,
    /// Of a newer seogo than this one: left alone.
    Newer,
    /// The workspace's own values: written once, never replaced.
    Values,
    /// In the file, but this seogo's template has no such section: left alone.
    Retired,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Missing => "missing",
            Status::Current => "current",
            Status::Outdated => "outdated",
            Status::Modified => "modified",
            Status::Newer => "newer",
            Status::Values => "values",
            Status::Retired => "retired",
        }
    }
}

/// One section's state: (id, status, version in the file, template version, diff).
#[derive(Debug, Clone)]
pub struct SectionPlan {
    pub id: String,
    pub status: Status,
    pub have: Option<u32>,
    pub want: Option<u32>,
    /// Outdated and modified sections: the change from the file's text to the template's.
    pub diff: Option<String>,
}

/// The plan for one file.
#[derive(Debug, Clone)]
pub struct Plan {
    pub exists: bool,
    pub sections: Vec<SectionPlan>,
    /// The new file content, when anything changes. Only the sections seogo
    /// adds or replaces differ from the file, line ends included.
    pub new_text: Option<String>,
}

impl Plan {
    pub fn count(&self, st: Status) -> usize {
        self.sections.iter().filter(|s| s.status == st).count()
    }

    pub fn to_json(&self) -> Value {
        let secs: Vec<Value> = self
            .sections
            .iter()
            .map(|s| {
                let mut v = json!({"id": s.id, "status": s.status.as_str()});
                if let Some(h) = s.have {
                    v["have"] = json!(h);
                }
                if let Some(w) = s.want {
                    v["want"] = json!(w);
                }
                if let Some(d) = &s.diff {
                    v["diff"] = json!(d);
                }
                v
            })
            .collect();
        json!({"exists": self.exists, "changes": self.new_text.is_some(), "sections": secs})
    }

    /// One line for setup and doctor.
    pub fn summary(&self) -> String {
        let mut bits = Vec::new();
        if !self.exists {
            bits.push("create the file from the template".to_string());
        }
        for (st, what) in [
            (Status::Missing, "add"),
            (Status::Outdated, "update"),
            (Status::Modified, "edited by hand, left alone (diff shown)"),
            (Status::Newer, "from a newer seogo, left alone"),
        ] {
            let ids: Vec<String> = self.sections.iter().filter(|s| s.status == st).map(fmt_section).collect();
            if !ids.is_empty() && (self.exists || st != Status::Missing) {
                bits.push(format!("{what}: {}", ids.join(", ")));
            }
        }
        if bits.is_empty() { "seogo sections are current".into() } else { bits.join("; ") }
    }
}

fn fmt_section(s: &SectionPlan) -> String {
    match (s.have, s.want) {
        (Some(h), Some(w)) if h != w => format!("{} (v{h} -> v{w})", s.id),
        (_, Some(w)) => format!("{} (v{w})", s.id),
        _ => s.id.clone(),
    }
}

/// Compare a file's text (None: no file) with this seogo's template.
pub fn plan_text(text: Option<&str>) -> Result<Plan, String> {
    plan_with(text, &[])
}

/// [`plan_text`]; when the section with the values is written anew, these go into its places.
fn plan_with(text: Option<&str>, values: &[(&str, String)]) -> Result<Plan, String> {
    let mut tpl = template();
    if let Some(mut s) = tpl.section(VALUES_SECTION).cloned() {
        for (place, value) in values {
            s.body = s.body.replace(place, value);
        }
        set_section(&mut tpl, s);
    }
    let tpl = tpl;
    let Some(text) = text else {
        let sections = tpl.sections().map(|s| SectionPlan { id: s.id.clone(), status: Status::Missing, have: None, want: Some(s.v), diff: None }).collect();
        return Ok(Plan { exists: false, sections, new_text: Some(render_new(tpl)) });
    };
    let bom = text.starts_with('\u{feff}');
    let mut doc = Doc::parse(text.strip_prefix('\u{feff}').unwrap_or(text))?;
    let eol = crate::txn::line_end(text.as_bytes());
    let mut plans = Vec::new();
    let mut missing = Vec::new();
    let mut changed = false;
    for t in tpl.sections() {
        let Some(cur) = doc.section(&t.id).cloned() else {
            plans.push(SectionPlan { id: t.id.clone(), status: Status::Missing, have: None, want: Some(t.v), diff: None });
            missing.push(t);
            changed = true;
            continue;
        };
        let now = sha(&cur.body);
        let change = || Some(crate::txn::line_diff(Some(cur.body.as_bytes()), Some(t.body.as_bytes())).text);
        let (status, diff) = if t.id == VALUES_SECTION {
            (Status::Values, None)
        } else if cur.v > t.v {
            (Status::Newer, None)
        } else if same_body(&cur.body, &t.body) {
            if cur.v != t.v || cur.sha.as_ref() != Some(&now) {
                // same text, old marker: refresh the marker only
                set_section(&mut doc, t.clone());
                changed = true;
            }
            (Status::Current, None)
        } else if SHIPPED.contains(&(t.id.as_str(), cur.v, now.as_str())) {
            set_section(&mut doc, t.clone());
            changed = true;
            (Status::Outdated, change())
        } else {
            (Status::Modified, change())
        };
        plans.push(SectionPlan { id: t.id.clone(), status, have: Some(cur.v), want: Some(t.v), diff });
    }
    for s in doc.sections() {
        if tpl.section(&s.id).is_none() {
            plans.push(SectionPlan { id: s.id.clone(), status: Status::Retired, have: Some(s.v), want: None, diff: None });
        }
    }
    let new_text = changed.then(|| {
        let mut out = doc.render(eol);
        // appended after a blank line, in template order
        for s in missing {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(eol);
            }
            if !out.is_empty() && !out.ends_with("\n\n") && !out.ends_with("\n\r\n") {
                out.push_str(eol);
            }
            out.push_str(&s.render(eol));
        }
        if bom {
            out.insert(0, '\u{feff}');
        }
        out
    });
    Ok(Plan { exists: true, sections: plans, new_text })
}

/// Replace a section by one that seogo writes anew.
fn set_section(doc: &mut Doc, new: Section) {
    for p in &mut doc.parts {
        if let Part::Section(s, raw) = p
            && s.id == new.id
        {
            (*s, *raw) = (new, None);
            return;
        }
    }
}

/// `text` with the section `id` replaced by `new`. Without one `new` goes
/// before the first heading of level 2 that has a text before it (what a file
/// begins with says what it is), else to the end.
pub(crate) fn with_section(text: &str, id: &str, new: Section) -> Result<String, String> {
    let (bom, rest) = text.strip_prefix('\u{feff}').map_or(("", text), |r| ("\u{feff}", r));
    let eol = crate::txn::line_end(rest.as_bytes());
    let mut doc = Doc::parse(rest)?;
    let there = doc.parts.iter_mut().find(|p| matches!(p, Part::Section(s, _) if s.id == id));
    if let Some(p) = there {
        *p = Part::Section(new, None);
        return Ok(format!("{bom}{}", doc.render(eol)));
    }
    let at = first_heading(rest).unwrap_or(rest.len());
    let (before, after) = rest.split_at(at);
    let gap = if before.is_empty() || before.ends_with("\n\n") || before.ends_with("\n\r\n") {
        String::new()
    } else if before.ends_with('\n') {
        eol.to_string()
    } else {
        eol.repeat(2)
    };
    let end = if after.is_empty() { "" } else { eol };
    Ok(format!("{bom}{before}{gap}{}{end}{after}", new.render(eol)))
}

/// `text` without the section `id` and the blank line after it.
pub(crate) fn without_section(text: &str, id: &str) -> Result<String, String> {
    let mut doc = Doc::parse(text.strip_prefix('\u{feff}').unwrap_or(text))?;
    let i = doc.parts.iter().position(|p| matches!(p, Part::Section(s, _) if s.id == id)).ok_or_else(|| format!("no section {id}"))?;
    doc.parts.remove(i);
    if let Some(Part::Text(t)) = doc.parts.get_mut(i)
        && let Some(rest) = t.strip_prefix("\r\n").or_else(|| t.strip_prefix('\n'))
    {
        *t = rest.to_string();
    }
    let bom = if text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    Ok(format!("{bom}{}", doc.render("\n")))
}

/// Where the first `## ` heading begins that is in no code block and has a paragraph before it.
fn first_heading(text: &str) -> Option<usize> {
    let (mut at, mut fence, mut said) = (0, None, false);
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        match fence {
            Some(f) if t.starts_with(f) => fence = None,
            Some(_) => {}
            None if t.starts_with("```") => fence = Some("```"),
            None if t.starts_with("~~~") => fence = Some("~~~"),
            None if line.starts_with("## ") && said => return Some(at),
            None => said |= !t.is_empty() && !t.starts_with('#') && !t.starts_with("<!--"),
        }
        at += line.len();
    }
    None
}

/// Check that a configured file name stays inside the workspace.
pub fn check_file_name(file: &str) -> Result<(), String> {
    if file.is_empty() || file.starts_with('/') || file.contains('\\') || file.split('/').any(|c| c == ".." || c.is_empty()) || Path::new(file).is_absolute() {
        return Err(format!("agents.file {file:?} must be a workspace-relative path with '/'"));
    }
    Ok(())
}

/// What a new section with the values says about this folder, by its places. Whoever knows better
/// changes it there: seogo writes that section once.
fn values(ws: &Workspace) -> Result<Vec<(&'static str, String)>, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let first = |ty: &String| g.of_type(ty).filter(|(_, n)| crate::persona::working(cfg, n)).map(|(i, n)| (n.id.clone(), i)).min();
    let people = crate::persona::people_types(cfg);
    let targets: Vec<String> = crate::persona::bundles_of(cfg, &people).iter().map(|b| b.target.clone()).collect();
    let home = targets.iter().find_map(first).map(|(_, i)| crate::persona::names(g, &[i]));
    let owners = cfg.memory.as_ref().map(|m| m.owner_types.as_slice()).unwrap_or_default();
    let id = people.iter().chain(owners).find_map(first).map(|(id, _)| id);
    let rooms: Vec<&str> = cfg.permissions.rooms.iter().map(|r| r.room.as_str()).collect();
    let write = match rooms.as_slice() {
        [] if !cfg.write.enabled => "none, the people and rooms of this folder are only read here".to_string(),
        [] => "every room, none needs a token here".to_string(),
        rooms => rooms.join(", "),
    };
    Ok(vec![
        ("<APPROVER>", "the owner of this folder".into()),
        ("<HOME_ROOM>", home.unwrap_or_else(|| "the chat you are in".into())),
        ("<WRITE_ROOMS>", write),
        ("<OWNER_ID_FORMAT>", id.map_or("the `id` as the tools show it".into(), |id| format!("the `id` as the tools show it, here like `{id}`"))),
        ("<WORKSPACE_DOC>", format!("`seogo.toml` and `{}`", crate::setup::SETUP_FILE)),
    ])
}

/// The plan for `<root>/<file>`.
pub fn plan(ws: &Workspace, file: &str) -> Result<Plan, String> {
    check_file_name(file)?;
    let p = ws.root.join(file);
    let text = match std::fs::read(&p) {
        Ok(b) => Some(String::from_utf8(b).map_err(|_| format!("{file}: not UTF-8 text"))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{file}: {e}")),
    };
    let plan = |values: &[(&str, String)]| plan_with(text.as_deref(), values).map_err(|e| format!("{file}: {e}"));
    let new = plan(&[])?;
    if !new.sections.iter().any(|s| s.id == VALUES_SECTION && s.status == Status::Missing) {
        return Ok(new);
    }
    // (a folder that cannot be read gets the places, and `seogo doctor` names them)
    values(ws).map_or(Ok(new), |v| plan(&v))
}

/// Carry a plan out: write the new text (a new file must still be missing,
/// an existing one must still hold what the plan read).
pub fn apply(ws: &Workspace, file: &str) -> Result<Plan, String> {
    let plan = plan(ws, file)?;
    if let Some(text) = &plan.new_text {
        let p = ws.root.join(file);
        if plan.exists {
            crate::util::replace_file(&p, text.as_bytes())?;
        } else {
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{file}: {e}"))?;
            }
            crate::util::write_new_file(&p, text.as_bytes()).map_err(|e| format!("{file}: {e}"))?;
        }
    }
    Ok(plan)
}

/// A tool name found in a text.
#[derive(Debug, Clone, PartialEq)]
pub struct NameUse {
    pub line: usize,
    pub name: String,
    /// "current", "old" or "unknown".
    pub kind: &'static str,
    /// Old names: what to write instead.
    pub instead: Option<String>,
}

/// The tool names in a text: code spans that hold exactly one name
/// (`node_get`, `node_end:purge`, `node_get(...)`). Old names say what
/// replaced them; names with a tool prefix (`node_`, `memory_`, ...) that are
/// no tool are "unknown". Where a name could be a plain word or a config key
/// (`get`, `node_type`), it counts only as a call (`get(...)`), with a
/// variant (`x:purge`) or on a line about tools: one that says "tool" or
/// names a current tool. Lines about renames or old names, and an old name
/// on a line that also names its replacement, are skipped.
pub fn scan_tool_names(text: &str, tools: &[String]) -> Vec<NameUse> {
    let is_tool = |n: &str| tools.iter().any(|t| t == n);
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        // (the tool that renames says nothing about old names of tools)
        let low = line.to_lowercase().replace(crate::rename::TOOL, "");
        if low.contains("rename") || low.contains("old name") {
            continue;
        }
        let spans: Vec<regex::Captures> = CODE_NAME.captures_iter(line).collect();
        let tool_line = low.contains("tool") || spans.iter().any(|c| is_tool(&c[1]));
        for c in spans {
            let name = &c[1];
            let sure = c.get(2).is_some() || c.get(3).is_some() || tool_line;
            if is_tool(name) {
                out.push(NameUse { line: n + 1, name: name.into(), kind: "current", instead: None });
            } else if let Some((_, new, how)) = TOOL_RENAMES.iter().find(|(old, ..)| *old == name) {
                // a line that names the replacement too documents the rename
                let documents = line.contains(&format!("`{new}`"));
                if (name.contains('_') || sure) && !documents {
                    let instead = if how.is_empty() { (*new).to_string() } else { format!("{new} {how}") };
                    out.push(NameUse { line: n + 1, name: name.into(), kind: "old", instead: Some(instead) });
                }
            } else if sure && TOOL_FAMILIES.iter().any(|f| name.starts_with(f) && name.len() > f.len()) {
                out.push(NameUse { line: n + 1, name: name.into(), kind: "unknown", instead: None });
            }
        }
    }
    out
}

/// Placeholders (`<APPROVER>`) still in the values section.
pub fn placeholders(doc: &Doc) -> Vec<String> {
    doc.section(VALUES_SECTION).map(|s| PLACEHOLDER.find_iter(&s.body).map(|m| m.as_str().to_string()).collect()).unwrap_or_default()
}

/// `seogo doctor` items for an agent instructions file. `managed`: the file
/// is named in `[agents]` (missing sections are then worth a warning).
pub fn doctor_items(root: &Path, file: &str, managed: bool, tools: &[String]) -> Vec<Value> {
    let item = |status: &str, detail: String| json!({"check": file, "code": "agents_file", "status": status, "detail": detail});
    let mut items = Vec::new();
    let text = match std::fs::read(root.join(file)) {
        Ok(b) => String::from_utf8_lossy(&b).to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if managed {
                items.push(item("warn", "missing; `seogo setup` shows it, `seogo setup --apply` creates it from the template".into()));
            }
            return items;
        }
        Err(e) => return vec![item("error", e.to_string())],
    };
    // tool names
    let uses = scan_tool_names(&text, tools);
    let bad: Vec<String> = uses
        .iter()
        .filter(|u| u.kind != "current")
        .map(|u| match &u.instead {
            Some(new) => format!("line {}: `{}` is an old tool name, now `{new}`", u.line, u.name),
            None => format!("line {}: `{}` is not a seogo tool", u.line, u.name),
        })
        .collect();
    let current = uses.iter().filter(|u| u.kind == "current").count();
    if bad.is_empty() {
        if current > 0 {
            items.push(item("ok", format!("{current} tool name(s), all current")));
        }
    } else {
        items.push(item("warn", bad.join("; ")));
    }
    // sections
    let doc = match Doc::parse(&text) {
        Ok(d) => d,
        Err(e) => {
            items.push(item("error", format!("seogo section markers: {e}; fix them by hand, `seogo setup` does not touch the file until then")));
            return items;
        }
    };
    if !managed && doc.sections().next().is_none() {
        return items;
    }
    match plan_text(Some(&text)) {
        Ok(p) => {
            let behind: Vec<String> =
                p.sections.iter().filter(|s| s.status == Status::Outdated || (s.status == Status::Modified && s.have < s.want)).map(fmt_section).collect();
            let missing: Vec<String> = p.sections.iter().filter(|s| s.status == Status::Missing).map(fmt_section).collect();
            let edited: Vec<String> = p.sections.iter().filter(|s| s.status == Status::Modified).map(|s| s.id.clone()).collect();
            let retired: Vec<String> = p.sections.iter().filter(|s| s.status == Status::Retired).map(|s| s.id.clone()).collect();
            if !behind.is_empty() {
                items.push(item("warn", format!("template sections behind this seogo: {}; `seogo setup` shows the update", behind.join(", "))));
            }
            if !missing.is_empty() && managed {
                items.push(item("warn", format!("template sections missing: {}; `seogo setup --apply` adds them", missing.join(", "))));
            }
            if !edited.is_empty() {
                items.push(item("info", format!("sections edited by hand (kept; `seogo setup` shows the difference): {}", edited.join(", "))));
            }
            if p.count(Status::Newer) > 0 {
                let newer: Vec<String> = p.sections.iter().filter(|s| s.status == Status::Newer).map(|s| s.id.clone()).collect();
                items.push(item("info", format!("sections from a newer seogo (kept; upgrade this one): {}", newer.join(", "))));
            }
            if !retired.is_empty() {
                items.push(item("info", format!("sections this seogo no longer ships (kept): {}", retired.join(", "))));
            }
            if behind.is_empty() && missing.is_empty() && edited.is_empty() {
                items.push(item("ok", "seogo sections are current".into()));
            }
        }
        Err(e) => items.push(item("error", e)),
    }
    let ph = placeholders(&doc);
    if !ph.is_empty() {
        let at = |p: &String| text.lines().position(|l| l.contains(p.as_str())).map(|n| format!("{p} (line {})", n + 1)).unwrap_or_else(|| p.clone());
        let detail = format!("values to fill in: {}", ph.iter().map(at).collect::<Vec<_>>().join(", "));
        items.push(json!({"check": file, "code": "agents_values", "status": "warn", "detail": detail}));
    }
    items
}
