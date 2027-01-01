//! Context bundles: one Markdown text with everything a session needs.

use crate::config::{BundleDef, CaseDef, Config, OnDemand};
use crate::fail::{Fail, Kind};
use crate::filter::Filter;
use crate::graph::{Graph, Lookup, Node};
use crate::{names, util};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Request<'a> {
    pub name: &'a str,
    pub target: &'a str,
    pub people: &'a [String],
    pub include: &'a [String],
    /// Keep only the latest N memories per member, besides those the case
    /// always shows (None = what the case says, else all).
    pub recent_memories: Option<usize>,
    /// What this conversation has already: "room", or members.
    pub have: &'a [String],
    /// An agent did not say that it has nothing: see [`only_people`].
    pub brief: bool,
    /// How seogo chose `people`, for the card.
    pub choice: Option<&'a crate::speaker::Choice>,
    /// The folder, for a text that somebody answers with: only that one has the faces ([`crate::faces`]).
    pub faces: Option<&'a std::path::Path>,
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
    Ok(render_marked(cfg, g, req)?.text)
}

/// What a stretch of a bundle's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// The card at the start of a room with people ([`crate::persona`]).
    Card,
    /// Rule sections.
    Rules,
    /// The target's own doc.
    Target,
    /// Files shown in pick mode.
    PickDocs,
    /// Member docs, with their headings.
    Docs,
    /// The lines about who can speak.
    People,
    /// Active memories.
    Memories,
    /// The lines that name rules and docs to read when needed.
    OnDemand,
    /// Member headings, the member table, `intro` and `footer`.
    Layout,
}

impl Part {
    pub const ALL: [Part; 9] = [Part::Card, Part::Rules, Part::Target, Part::People, Part::PickDocs, Part::Docs, Part::Memories, Part::OnDemand, Part::Layout];

    pub fn name(self) -> &'static str {
        match self {
            Part::Card => "card",
            Part::Rules => "rules",
            Part::Target => "target",
            Part::PickDocs => "pick_docs",
            Part::Docs => "docs",
            Part::People => "people",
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

pub fn render_marked(cfg: &Config, g: &Graph, req: &Request) -> Result<Rendered, Fail> {
    let (t, cases) = chain(cfg, g, req.name, req.target)?;
    let (inner, outer) = cases.split_last().ok_or("a bundle without a case")?;
    let mut rules = rules_around(g, outer, t)?;
    let r = render_case(cfg, g, t, inner, req, find(cfg, req.name)?, &rules.text)?;
    if r.has_room {
        rules = Rendered::default();
    }
    let mut out = Rendered::default();
    let Some(text) = r.card else {
        out.append(rules);
        out.append(r.target);
        out.append(r.rest);
        return Ok(out);
    };
    // what an answer needs first comes first: a long text arrives in parts
    let mut card = Rendered::default();
    card.block(Part::Card, "", None, &text);
    let mut heading = Rendered::default();
    if !rules.text.is_empty() {
        heading.block(Part::Layout, "", None, "# Rules");
    }
    for mut part in [card, r.target, heading, rules, r.rest] {
        if util::is_blank(&part.text) {
            continue;
        }
        if !out.text.is_empty() {
            out.text.push('\n');
        }
        part.end_line();
        out.append(part);
    }
    Ok(out)
}

/// The rules of the bundles around the one that has the members.
fn rules_around(g: &Graph, outer: &[&CaseDef], t: usize) -> Result<Rendered, String> {
    let mut rules = Rendered::default();
    for case in outer {
        let r = rules_text(g, case, t)?;
        if !r.text.is_empty() {
            rules.append(r);
            rules.text.push('\n');
        }
    }
    Ok(rules)
}

/// The id of a room and the code of its text as it is now, without the texts of its people. None: it
/// has no card, or cannot be made.
pub(crate) fn room_code(cfg: &Config, g: &Graph, name: &str, target: &str) -> Option<(String, String)> {
    let (t, cases) = chain(cfg, g, name, target).ok()?;
    let (case, outer) = cases.split_last()?;
    let rules = rules_around(g, outer, t).ok()?;
    let (all, target_text) = checked(g, t, case).ok()?;
    if !crate::persona::has_card(cfg, g, find(cfg, name).ok()?, &all) {
        return None;
    }
    let people = crate::persona::people(cfg, g, case, t, &here(cfg, g, true, &all)).ok()?;
    let room_text = crate::guide::without_offer(cfg, g, without_omitted(&target_text).0);
    Some((g.nodes[t].id.clone(), code_of(g, case, &room_text, &rules.text, &people)))
}

/// The bundle that a card names for the texts of more people: the one that `b` wraps, when a call of
/// it with `ids` brings nothing else ([`only_people`]).
fn for_people<'a>(cfg: &'a Config, g: &Graph, b: &'a BundleDef, target: &str) -> Option<&'a str> {
    let inner = b.wrap.as_deref()?;
    let room = room(cfg, g, inner, target).ok()?;
    (room.card && crate::persona::bundles(cfg).iter().any(|x| x.name == b.name)).then_some(inner)
}

/// Whether a call gets the texts of people and nothing of the room, and then the line that says so and
/// where the rules are. This is the one place that decides it.
///
/// Agents asked for one person after another and left out `have`, and each time the whole room came
/// again. So the bundle that another one wraps brings only the people, named or found with `for` and
/// `pick`: it has no rules, so it never prepared a room. The people may also be guests from another
/// room than the one of the chat, so the line never asks for this room: the rules are those of the
/// card in the conversation, and without one (it may have been summarized) the chat's own room comes first.
///
/// Everything comes as before when the caller says that it has nothing (`have=[]`) or another text of
/// the room than the one of now, asks for nobody, or when no other bundle prepares this room.
fn only_people(cfg: &Config, g: &Graph, req: &Request, t: usize) -> Option<String> {
    if !req.brief || (req.people.is_empty() && req.choice.is_none()) {
        return None;
    }
    let wraps = |b: &BundleDef| {
        let mut cur = b;
        while let Some(next) = cur.wrap.as_deref().and_then(|n| find(cfg, n).ok()) {
            if next.name == req.name {
                return true;
            }
            cur = next;
        }
        false
    };
    let code = |name: &str| room_code(cfg, g, name, &g.nodes[t].id).map(|(_, code)| code);
    let with: Vec<(&BundleDef, String)> = crate::persona::bundles(cfg).into_iter().filter(|b| wraps(b)).filter_map(|b| Some((b, code(&b.name)?))).collect();
    let (name, _) = with.first()?;
    let mut old = req.have.iter().filter(|h| is_room_code(h)).peekable();
    if old.peek().is_some() && !old.any(|h| with.iter().any(|(_, c)| c == h) || code(req.name).as_ref() == Some(h)) {
        return None;
    }
    Some(format!(
        "{ONLY_PEOPLE} the room \"{}\" and its rules. The room of this chat may be another one: follow the Room card that this conversation shows, whichever room it is, also for how name labels look. Only when it shows none (a summary does not count), first prepare the room of this chat: context_bundle(name={}, id=<its name>, ids=[<everyone who speaks>]).",
        g.nodes[t].label,
        serde_json::Value::from(name.name.as_str()),
    ))
}

/// How the line of [`only_people`] begins.
const ONLY_PEOPLE: &str = "This brings people only, not";

/// Whether a text is one of [`only_people`]: the code in it is not that of a room it brings.
pub(crate) fn is_only_people(text: &str) -> bool {
    text.split("\n\n").take(3).any(|p| p.strip_prefix("- ").is_some_and(|p| p.starts_with(ONLY_PEOPLE)))
}

/// `room:<8 hex>` of all in the text of a room but the texts of single people.
fn code_of(g: &Graph, case: &CaseDef, room_text: &str, rules: &str, people: &str) -> String {
    let lists: Vec<String> = case.pick_docs.iter().filter(|_| case.pick).map(|p| pick_doc(g, p)).collect();
    let parts = [room_text, rules, people, &case.intro, &case.footer];
    let all: Vec<&str> = parts.into_iter().chain(lists.iter().map(String::as_str)).collect();
    format!("{HAVE_ROOM}:{}", &crate::agents::sha(&all.join("\0"))[..8])
}

/// The people of a bundle's target.
pub struct Room<'a> {
    pub target: usize,
    /// The case that has the members (of the bundle that is wrapped last).
    pub case: &'a CaseDef,
    pub members: Vec<usize>,
    /// Without a choice the texts of all of them come.
    pub everyone: bool,
    /// The text starts with a card.
    pub card: bool,
}

pub fn room<'a>(cfg: &'a Config, g: &Graph, name: &str, target: &str) -> Result<Room<'a>, String> {
    let (t, cases) = chain(cfg, g, name, target)?;
    let case = *cases.last().ok_or("a bundle without a case")?;
    let members = members(g, t, case)?;
    let card = crate::persona::has_card(cfg, g, find(cfg, name)?, &members);
    let everyone = takes_everyone(case, card, here(cfg, g, card, &members).len());
    Ok(Room { target: t, case, members, everyone, card })
}

/// The members a text is about: with a card the ones who work now.
fn here(cfg: &Config, g: &Graph, card: bool, all: &[usize]) -> Vec<usize> {
    all.iter().copied().filter(|i| !card || crate::persona::working(cfg, &g.nodes[*i])).collect()
}

/// Whether the texts of all members come when nobody is named.
fn takes_everyone(case: &CaseDef, card: bool, members: usize) -> bool {
    // with one member there is nobody to choose
    if card { case.people.as_deref() == Some("full") || members == 1 } else { !case.pick }
}

fn types_of(g: &Graph, all: &[usize]) -> Vec<String> {
    all.iter().map(|i| g.nodes[*i].ty.clone()).collect::<BTreeSet<_>>().into_iter().collect()
}

/// The members of a target that these ids or names mean.
pub fn named(cfg: &Config, g: &Graph, name: &str, t: usize, all: &[usize], names: &[String]) -> Result<Vec<usize>, String> {
    let types = types_of(g, all);
    let mut out = Vec::new();
    for p in names {
        let i = resolve(g, p, &types)?;
        if !all.contains(&i) {
            return Err(format!("{} is not a member of {}{}", g.nodes[i].label, g.nodes[t].label, elsewhere(cfg, g, name, t, i).unwrap_or_default()));
        }
        if !out.contains(&i) {
            out.push(i);
        }
    }
    Ok(out)
}

/// How to bring somebody who is a member of another room: with the inner bundle, so without that
/// room's rules.
fn elsewhere(cfg: &Config, g: &Graph, name: &str, t: usize, i: usize) -> Option<String> {
    let inner = find(cfg, name).ok()?.wrap.as_deref().unwrap_or(name);
    let there = |r: usize| r != t && !crate::persona::ended(cfg, &g.nodes[r]) && room(cfg, g, inner, &g.nodes[r].id).is_ok_and(|x| x.members.contains(&i));
    let (_, r) = g.of_type(&g.nodes[t].ty).find(|(r, _)| there(*r))?;
    let q = |s: &str| serde_json::Value::from(s);
    Some(format!(", but of {}: context_bundle(name={}, id={}, ids=[{}]) brings them as a guest", r.label, q(inner), q(&r.id), q(&g.nodes[i].id)))
}

fn is_room_code(have: &str) -> bool {
    have == HAVE_ROOM || have.starts_with("room:")
}

/// The members among what a conversation has already (`have`).
pub fn had(g: &Graph, all: &[usize], have: &[String]) -> Result<Vec<usize>, String> {
    let types = types_of(g, all);
    let mut out = Vec::new();
    for h in have.iter().filter(|h| !is_room_code(h)) {
        let i = resolve(g, h, &types)?;
        // a guest of another room is not one of this room's
        if all.contains(&i) && !out.contains(&i) {
            out.push(i);
        }
    }
    Ok(out)
}

/// Members (graph index) and the bytes of their texts.
pub type MemberSizes = Vec<(usize, usize)>;

/// The `warn_member_bytes` of a target and how much each member's docs and
/// memories take. None: no limit is set.
pub fn member_sizes(cfg: &Config, g: &Graph, name: &str, t: usize) -> Result<Option<(usize, MemberSizes)>, String> {
    let b = find(cfg, name)?;
    let Some(warn) = pick_case(b, &g.nodes[t])?.warn_member_bytes.or(b.warn_member_bytes) else { return Ok(None) };
    let id = &g.nodes[t].id;
    let r = room(cfg, g, name, id)?;
    let mut body = Rendered::default();
    member_texts(cfg, g, r.case, &Request { name, target: id, ..Default::default() }, &r.case.docs, &r.members, &mut body)?;
    let mut sizes: MemberSizes = r.members.iter().map(|i| (*i, 0)).collect();
    for (m, text) in body.stretches() {
        if let Some(s) = sizes.iter_mut().find(|(i, _)| m.member == Some(*i)) {
            s.1 += text.len();
        }
    }
    Ok(Some((warn, sizes)))
}

/// Members (graph index) without one of the docs that `require_docs` asks for, except
/// the first of `docs`: without that one the bundle fails.
pub(crate) fn missing_docs(cfg: &Config, g: &Graph, name: &str, t: usize) -> Result<Vec<(usize, String)>, String> {
    if !pick_case(find(cfg, name)?, &g.nodes[t])?.require_docs {
        return Ok(Vec::new());
    }
    let r = room(cfg, g, name, &g.nodes[t].id)?;
    let docs: Vec<&String> = r.case.docs.iter().skip(1).chain(r.case.docs_on_demand.iter().map(|d| &d.name)).collect();
    let of = |i: &usize| docs.iter().filter(|d| is_missing(&g.nodes[*i], d)).map(|d| (*i, d.to_string())).collect::<Vec<_>>();
    Ok(r.members.iter().flat_map(of).collect())
}

fn is_missing(n: &Node, doc: &str) -> bool {
    n.doc(doc).is_none_or(|x| util::is_blank(&x.text()))
}

/// The target of a bundle and the case of it and of each bundle it wraps,
/// the innermost last.
pub(crate) fn chain<'a>(cfg: &'a Config, g: &Graph, name: &str, target: &str) -> Result<(usize, Vec<&'a CaseDef>), Fail> {
    let mut b = find(cfg, name)?;
    let mut t = find_target(cfg, g, target, &b.target)?;
    let mut cases = vec![pick_case(b, &g.nodes[t])?];
    while let Some(inner) = &b.wrap {
        if cases.len() > cfg.bundles.len() {
            return Err(format!("bundle {name}: wrap loop").into());
        }
        b = find(cfg, inner)?;
        t = find_target(cfg, g, target, &b.target)?;
        cases.push(pick_case(b, &g.nodes[t])?);
    }
    Ok((t, cases))
}

/// The node a caller names. A name that an ended node has too (a closed room)
/// means the one that is still open.
fn find_target(cfg: &Config, g: &Graph, name: &str, ty: &String) -> Result<usize, String> {
    let ty = std::slice::from_ref(ty);
    if let Lookup::Ambiguous(c) = g.lookup_exact(name, ty) {
        let open: Vec<usize> = c.into_iter().filter(|i| !crate::persona::ended(cfg, &g.nodes[*i])).collect();
        if let [i] = open[..] {
            return Ok(i);
        }
    }
    resolve(g, name, ty)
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
        Lookup::Found(i) => {
            names::note(g.name_note(key, types, i));
            Ok(i)
        }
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

/// Who has this name now, or else the only one who had it before: for names in a
/// text that is older than the change.
pub fn resolve_former(g: &Graph, key: &str, types: &[String]) -> Option<usize> {
    let found = match g.lookup_exact(key, types) {
        Lookup::Missing if !g.formerly(key, types).is_empty() => g.lookup(key, types),
        l => l,
    };
    if let Lookup::Found(i) = found { Some(i) } else { None }
}

/// Resolve a write target: exact id or registered alias only. On failure the
/// error lists what a read lookup would have matched, as candidates.
pub fn resolve_exact(g: &Graph, key: &str, types: &[String]) -> Result<usize, String> {
    let label = |i: &usize| format!("{} ({} {})", g.nodes[*i].label, g.nodes[*i].ty, g.nodes[*i].id);
    match g.lookup_exact(key, types) {
        Lookup::Found(i) => Ok(i),
        Lookup::Ambiguous(c) => Err(ambiguity(g, key, &c).message),
        Lookup::Missing if !g.formerly(key, types).is_empty() => {
            let old = g.formerly(key, types);
            Err(format!(
                "{key:?} is a former name, and a write does not take one: now {}. Call again with the id",
                old.iter().map(label).collect::<Vec<_>>().join(", ")
            ))
        }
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

pub fn pick_case<'a>(b: &'a BundleDef, target: &Node) -> Result<&'a CaseDef, Fail> {
    for c in &b.cases {
        if target.matches(&Filter::parse(c.when.as_ref())?) {
            return Ok(c);
        }
    }
    Err(Kind::NoCase.with(format!("bundle {}: no case for {} {}", b.name, target.ty, target.id)))
}

/// The node a name in `rules` or `rules_on_demand` means.
pub fn rule_node(g: &Graph, case: &CaseDef, name: &str) -> Result<usize, String> {
    match g.node(&case.rule_type, name) {
        Some(i) => Ok(i),
        None => resolve(g, name, std::slice::from_ref(&case.rule_type)),
    }
}

/// The names in a field of a target: a list, or one name.
pub fn names_in(target: &Node, field: Option<&String>) -> Vec<String> {
    let list = match field.and_then(|f| target.get(f)) {
        Some(serde_json::Value::Array(items)) => items.iter().map(util::value_str).collect(),
        Some(v) => vec![util::value_str(&v)],
        None => vec![],
    };
    list.into_iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()
}

/// The rules a target asks for with `rules_from`, without those of `rules`,
/// and the names that are no rule. Only a whole name counts: a part of one could
/// bring in another rule when the right one is gone.
fn target_rules(g: &Graph, case: &CaseDef, t: usize) -> (Vec<usize>, Vec<String>) {
    let shown: Vec<usize> = case.rules.iter().filter_map(|r| rule_node(g, case, r).ok()).collect();
    let (mut found, mut unknown) = (Vec::new(), Vec::new());
    for name in names_in(&g.nodes[t], case.rules_from.as_ref()) {
        let ty = std::slice::from_ref(&case.rule_type);
        match g.node(&case.rule_type, &name).map_or_else(|| resolve_exact(g, &name, ty), Ok) {
            Ok(i) if shown.contains(&i) || found.contains(&i) => {}
            Ok(i) => found.push(i),
            Err(_) => unknown.push(name),
        }
    }
    (found, unknown)
}

/// Whether what a room is prepared with, apart from the texts of its members, comes from one of
/// these files: its document, the rules around it, its lists.
pub fn reads_one_of(cfg: &Config, g: &Graph, t: usize, files: &std::collections::HashSet<&str>) -> bool {
    let has = |i: usize| g.nodes[i].docs.iter().any(|d| files.contains(d.path.as_str()));
    cfg.bundles.iter().filter(|b| b.target == g.nodes[t].ty).filter_map(|b| pick_case(b, &g.nodes[t]).ok()).any(|case| {
        g.nodes[t].doc(&case.target_doc).is_some_and(|d| files.contains(d.path.as_str()))
            || case.rules.iter().filter_map(|r| rule_node(g, case, r).ok()).chain(target_rules(g, case, t).0).any(has)
            || case.pick && case.pick_docs.iter().any(|p| files.contains(p.as_str()))
    })
}

/// What is wrong in the fields that `rules_from` and `lead_from` read: a name
/// that is no rule, or nobody of the room.
pub fn target_problems(cfg: &Config, g: &Graph) -> Vec<String> {
    let mut out = BTreeSet::new();
    for b in &cfg.bundles {
        for (t, n) in g.of_type(&b.target).filter(|(_, n)| !crate::persona::ended(cfg, n)) {
            let Ok(case) = pick_case(b, n) else { continue };
            if b.wrap.is_some() {
                for name in target_rules(g, case, t).1 {
                    out.insert(format!("{} {}: `{}` names the rule {name:?}, which is not there", n.ty, n.id, case.rules_from.as_deref().unwrap_or("")));
                }
            }
            let names = names_in(n, case.lead_from.as_ref());
            let Ok(all) = members(g, t, case) else { continue };
            for name in names.iter().filter(|name| crate::persona::member(g, &all, name).is_none()) {
                out.insert(format!("{} {}: `{}` names {name:?}, who is not in it", n.ty, n.id, case.lead_from.as_deref().unwrap_or("")));
            }
        }
    }
    out.into_iter().collect()
}

/// The rule nodes that the targets of a bundle ask for with `rules_from`, without the ended ones.
pub fn attached_rules(cfg: &Config, g: &Graph) -> std::collections::HashSet<usize> {
    let mut out = std::collections::HashSet::new();
    for b in cfg.bundles.iter().filter(|b| b.wrap.is_some()) {
        for (t, n) in g.of_type(&b.target).filter(|(_, n)| !crate::persona::ended(cfg, n)) {
            if let Ok(case) = pick_case(b, n) {
                out.extend(target_rules(g, case, t).0);
            }
        }
    }
    out
}

/// Every rule node that some bundle shows or names. Only a bundle with `wrap`
/// renders its rules ([`render_marked`]).
pub fn shown_rules(cfg: &Config, g: &Graph) -> std::collections::HashSet<usize> {
    let cases = cfg.bundles.iter().filter(|b| b.wrap.is_some()).flat_map(|b| &b.cases);
    let names = cases.flat_map(|c| c.rules.iter().chain(c.rules_on_demand.iter().map(|r| &r.name)).map(move |n| (c, n)));
    names.filter_map(|(c, n)| rule_node(g, c, n).ok()).collect()
}

fn rules_text(g: &Graph, case: &CaseDef, t: usize) -> Result<Rendered, String> {
    let find = |r: &str| rule_node(g, case, r);
    let mut out = Rendered::default();
    let mut full = case.rules.iter().map(|r| find(r)).collect::<Result<Vec<_>, _>>()?;
    let (attached, unknown) = target_rules(g, case, t);
    full.extend(&attached);
    for i in full {
        let n = &g.nodes[i];
        if let Some(d) = n.docs.first() {
            out.block(Part::Rules, &n.id, None, d.text().trim_end_matches('\n'));
        }
    }
    // a wrong name in one room must not keep the room from being prepared
    if !unknown.is_empty() {
        out.block(Part::Layout, "", None, &format!("Rules this room asks for that are not there: {}. Tell the user.", unknown.join(", ")));
    }
    let mut lines = String::new();
    for r in &case.rules_on_demand {
        let i = find(&r.name)?;
        if attached.contains(&i) {
            continue;
        }
        let n = &g.nodes[i];
        if let Some(d) = n.docs.first() {
            let title = Some(n.get_str("heading")).filter(|h| !h.is_empty()).unwrap_or_else(|| n.label.clone());
            lines.push_str(&on_demand_line(&title, r, n, &d.name, &d.text()));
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

/// What `have` calls the room's document, the rules and the lines about people:
/// `room:<code>`, where the code is a hash of them. seogo remembers nothing, so
/// this is how it sees that a conversation has an older text.
const HAVE_ROOM: &str = "room";

/// Largest file of `pick_docs` a text with a card shows without being asked (bytes).
pub const MAX_PICK_DOC: usize = 8_000;

/// The text of a case: the target's doc, then the rest.
struct CaseText {
    target: Rendered,
    rest: Rendered,
    /// The card, in a room with people ([`crate::persona::card`]).
    card: Option<String>,
    /// The conversation has the room as it is, so the rules stay out too.
    has_room: bool,
}

/// The members of a target and its document, when they are as the case wants them.
fn checked(g: &Graph, t: usize, case: &CaseDef) -> Result<(Vec<usize>, String), String> {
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
    let target_text = target.doc(&case.target_doc).map(|d| d.text().to_string()).unwrap_or_default();
    if let Some(p) = &case.count_pattern {
        let want = p.replace("{n}", &all.len().to_string());
        if !target_text.contains(&want) {
            return Err(format!("{}: member count line {want:?} not found", target.get_str("_path")));
        }
    }
    Ok((all, target_text))
}

/// `asked`: the bundle that was asked for (it may wrap the one of `case`).
/// `rules`: the text of the rules around it.
fn render_case(cfg: &Config, g: &Graph, t: usize, case: &CaseDef, req: &Request, asked: &BundleDef, rules: &str) -> Result<CaseText, String> {
    let target = &g.nodes[t];
    let (all, target_text) = checked(g, t, case)?;
    let card = crate::persona::has_card(cfg, g, asked, &all);
    if !card && !req.have.is_empty() {
        return Err("have needs a text with a Room card; this one has none, so ask for all of it".into());
    }
    let here = here(cfg, g, card, &all);
    let everyone = takes_everyone(case, card, here.len());
    let people = if card { crate::persona::people(cfg, g, case, t, &here)? } else { String::new() };
    let (room_text, omitted) = without_omitted(&target_text);
    let room_text = crate::guide::without_offer(cfg, g, room_text);
    let room = code_of(g, case, &room_text, rules, &people);
    let rooms: Vec<&String> = req.have.iter().filter(|h| is_room_code(h)).collect();
    let only = if card { only_people(cfg, g, req, t) } else { None };
    let people_only = only.is_some();
    let has_room = people_only || rooms.iter().any(|h| **h == room);
    let has = had(g, &all, req.have)?;
    let chosen: Vec<usize> = if req.people.is_empty() && !everyone {
        if !card {
            let mut head = Rendered::default();
            head.block(Part::Target, "", None, target_text.trim_end_matches('\n'));
            head.text.push_str("\n\n");
            let mut out = Rendered::default();
            for p in &case.pick_docs {
                out.block(Part::PickDocs, p, None, &pick_doc(g, p));
            }
            let more = format!(
                "<!-- {} members available. Call context_bundle again with the same name and id and ids=[...] to load the chosen ones (command line: --people). -->",
                all.len()
            );
            out.block(Part::Layout, "", None, &more);
            out.text.push('\n');
            return Ok(CaseText { target: head, rest: out, card: None, has_room: false });
        }
        Vec::new()
    } else if req.people.is_empty() {
        here.clone()
    } else {
        named(cfg, g, req.name, t, &all, req.people)?
    };
    // the speakers whose texts this conversation lacks
    let (known, sent): (Vec<usize>, Vec<usize>) = chosen.iter().copied().partition(|i| has.contains(i));
    let mut docs = case.docs.clone();
    for inc in req.include {
        // with a card, a file of `pick_docs` that was too long is there on request
        let files = if card { case.pick_docs.as_slice() } else { &[] };
        if files.contains(inc) {
            continue;
        }
        let named = || case.docs_on_demand.iter().map(|d| &d.name).chain(files);
        if !case.optional_docs.contains(inc) && !named().any(|d| d == inc) {
            let allowed: Vec<&str> = case.optional_docs.iter().chain(named()).map(String::as_str).collect();
            return Err(format!("include {inc} not allowed here (allowed: {})", allowed.join(", ")));
        }
        if !docs.contains(inc) {
            docs.push(inc.clone());
        }
    }
    let mut body = Rendered::default();
    if here.iter().any(|i| !chosen.contains(i)) && !has_room {
        let text = &people;
        if !text.is_empty() {
            body.block(Part::People, "", None, text);
        }
    }
    if !case.intro.is_empty() && !has_room {
        body.block(Part::Layout, "", None, &case.intro);
    }
    if !card || !sent.is_empty() {
        member_texts(cfg, g, case, req, &docs, &sent, &mut body)?;
    }
    if card && case.require_docs && req.people.is_empty() && !case.pick && chosen.len() < all.len() {
        // a missing first doc fails the room, also while its person is only a line
        member_texts(cfg, g, case, req, &case.docs, &all, &mut Rendered::default())?;
    }
    if !card || !body.text.is_empty() {
        body.end_line();
    }
    if !case.footer.is_empty() && !has_room {
        body.mark(Part::Layout, "", None);
        if !body.text.is_empty() {
            body.text.push('\n');
        }
        body.text.push_str(&case.footer);
        body.text.push('\n');
    }
    let mut head = Rendered::default();
    head.mark(Part::Target, "", None);
    if !card {
        head.text = target_text;
        head.text.push('\n');
        return Ok(CaseText { target: head, rest: body, card: None, has_room: false });
    }
    // the room is there already, or is not asked for
    let brief = people_only || (has_room && !req.people.is_empty() && req.choice.is_none());
    let mut notes: Vec<String> = Vec::new();
    if !brief {
        notes.extend(crate::persona::more(cfg, g, case, &chosen));
    }
    let mut left: Vec<String> = Vec::new();
    if let Some(line) = only {
        // the first thing that is read
        notes.push(line);
    } else if has_room {
        left.push("this room's document, the rules and the lines about the people".into());
    }
    if !known.is_empty() {
        left.push(format!("the texts of {}", crate::persona::names(g, &known)));
    }
    if !left.is_empty() {
        notes.push(format!("Not sent again, because of have: {}. If you do not see them in this conversation, call again without have: a card like this one does not prepare the room.", left.join("; ")));
    }
    if !rooms.is_empty() && !has_room {
        notes.push(format!("This room's document, rules and people changed since the text you have, or `have` did not say which text that is ({}). They are here again, and only these count.", room));
    }
    // who left can be read about, but does not speak
    let (speakers, left): (Vec<usize>, Vec<usize>) = chosen.iter().copied().partition(|i| here.contains(i));
    if !left.is_empty() {
        let who = |i: &usize| format!("{} ({}; status: {})", g.nodes[*i].label, g.nodes[*i].id, crate::persona::status(cfg, &g.nodes[*i]));
        let list: Vec<String> = left.iter().map(who).collect();
        notes.push(format!("Not active now: {}. Their texts are only for reading: do not answer as them.", list.join(", ")));
    }
    if chosen.is_empty() && docs.len() > case.docs.len() {
        notes.push(format!("Not included, because nobody is named in ids: {}.", docs[case.docs.len()..].join(", ")));
    }
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    if omitted > 0 && !has_room {
        let (id, ty, doc) = (quoted(&target.id), quoted(&target.ty), quoted(&case.target_doc));
        notes.push(format!("Left out of this room's document: {omitted} bytes it marks as not needed here. To read them: node_get(id={id}, type={ty}, docs=[{doc}]). To find a person in them: the message in for, a name in ids, or node_get with type and filter."));
    }
    if !has_room {
        head.text = room_text;
        head.text.push('\n');
    }
    // often a list of everyone: last, only to choose from, and only when it is short
    for p in &case.pick_docs {
        let asked = req.include.contains(p);
        if !asked && !(case.pick && req.people.is_empty() && !has_room) {
            if case.pick && req.choice.is_some() && !has_room {
                notes.push(format!("Left out because the speakers are chosen: {p}. To read it, add include=[{}].", quoted(p)));
            }
            continue;
        }
        let text = pick_doc(g, p);
        if text.len() > MAX_PICK_DOC && !asked {
            notes.push(format!("Left out because it is long: {p} ({} bytes). To read it, add include=[{}].", text.len(), quoted(p)));
            continue;
        }
        if !body.text.is_empty() {
            body.end_line();
            body.text.push('\n');
        }
        body.mark(Part::PickDocs, p, None);
        body.text.push_str(&text);
        body.text.push('\n');
    }
    if let Some(root) = req.faces.filter(|_| crate::faces::wanted(rules, &target_text)) {
        notes.extend(crate::faces::note(root, cfg, g, &speakers, brief, crate::faces::expressions_wanted(rules, &target_text)));
    }
    let who = crate::persona::Speakers {
        case,
        here: &here,
        chosen: &speakers,
        named: !req.people.is_empty(),
        room: &room,
        has_room,
        brief,
        for_people: if people_only { Some(&asked.name) } else { for_people(cfg, g, asked, &target.id) },
        choice: req.choice,
        everyone: crate::everyone::counts(case, &target_text, here.len()),
        had: !req.have.is_empty(),
        notes: &notes,
    };
    Ok(CaseText { target: head, rest: body, card: Some(crate::persona::card(cfg, g, req.name, target, &who)), has_room })
}

/// The lines around a stretch of a target's doc that a text with a card leaves
/// out, e.g. a list of everyone. Comments, so every version reads the file.
const OMIT: [&str; 2] = ["<!-- seogo:omit begin -->", "<!-- seogo:omit end -->"];

/// A text without its marked stretches and markers, and the bytes left out.
/// Markers that do not pair change nothing ([`omit_problem`] names them).
fn without_omitted(text: &str) -> (String, usize) {
    if omit_problem(text).is_some() {
        return (text.to_string(), 0);
    }
    let (mut out, mut inside, mut omitted) = (String::new(), false, 0);
    for line in text.split_inclusive('\n') {
        match line.trim() {
            l if l == OMIT[0] => inside = true,
            l if l == OMIT[1] => inside = false,
            _ if inside => omitted += line.len(),
            _ => out.push_str(line),
        }
    }
    (out, omitted)
}

/// What is wrong with the `seogo:omit` markers of a text.
pub fn omit_problem(text: &str) -> Option<String> {
    let mut open = None;
    for (n, line) in text.lines().enumerate() {
        match (line.trim(), open) {
            (l, None) if l == OMIT[0] => open = Some(n + 1),
            (l, Some(_)) if l == OMIT[1] => open = None,
            (l, _) if OMIT.contains(&l) => return Some(format!("line {}: `{l}` without its partner", n + 1)),
            _ => {}
        }
    }
    open.map(|n| format!("line {n}: `{}` without its partner", OMIT[0]))
}

/// A file of `pick_docs`, with its name as the heading.
fn pick_doc(g: &Graph, path: &str) -> String {
    format!("# {path}\n\n{}", g.files.get(path).map(|s| s.trim_end_matches('\n')).unwrap_or("(missing)"))
}

/// The members' docs and memories.
fn member_texts(cfg: &Config, g: &Graph, case: &CaseDef, req: &Request, docs: &[String], chosen: &[usize], body: &mut Rendered) -> Result<(), String> {
    if case.summary {
        let mut s = String::from("| member | id | lead/status |\n|---|---|---|");
        for &i in chosen {
            let n = &g.nodes[i];
            s.push_str(&format!("\n| {} | {} | {} |", n.label, n.id, n.get_str("status")));
        }
        body.block(Part::Layout, "", None, &s);
    }
    let mem_type = cfg.memory.as_ref().map(|m| (m.node_type.clone(), m.owner_relation.clone()));
    let private = crate::private::owners(cfg);
    for &i in chosen {
        let n = &g.nodes[i];
        body.block(Part::Layout, "", Some(i), &n.render_maps(&case.item_heading, &cfg.maps));
        // the first doc says who this is; without another one the room goes on
        let missing = |d: &str| case.require_docs && is_missing(n, d);
        let not_there = |d: &str| format!("({d} of this person is missing or empty)");
        for d in docs {
            if missing(d) {
                if case.docs.first() == Some(d) {
                    return Err(format!("{}: {d} missing or empty", n.label));
                }
                body.block(Part::Docs, d, Some(i), &not_there(d));
                continue;
            }
            let Some(doc) = n.doc(d) else { continue };
            let heading = util::render_template(&case.doc_heading, |k| if k == "doc" { Some(d.clone()) } else { n.get(k).map(|v| util::value_str(&v)) });
            body.block(Part::Docs, d, Some(i), &heading);
            body.block(Part::Docs, d, Some(i), &doc.text());
        }
        let mut lines = String::new();
        for d in case.docs_on_demand.iter().filter(|d| !docs.contains(&d.name)) {
            if missing(&d.name) {
                lines.push_str(&format!("\n- {}", not_there(&d.name)));
            } else if let Some(doc) = n.doc(&d.name) {
                lines.push_str(&on_demand_line(&d.name, d, n, &d.name, &doc.text()));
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
            // shown only to who asked for that owner
            if !mems.is_empty() && crate::private::is_owner(&private, &n.id) && n.id != req.target {
                body.block(
                    Part::Memories,
                    "",
                    Some(i),
                    &format!("## memories\nprivate, not shown here; memory_list with id={} reads them", serde_json::Value::from(n.id.as_str())),
                );
            } else if !mems.is_empty() {
                mems.sort_by_key(|m| (m.get_str("date"), m.get_str("created"), m.id.clone()));
                let mut s = String::from("## memories");
                s.push_str(&choose_memories(case, req, n, &mut mems));
                for m in mems {
                    let tags = m.get("tags").and_then(|v| v.as_array().cloned()).unwrap_or_default();
                    let tags: Vec<String> = tags.iter().map(util::value_str).collect();
                    s.push_str(&format!("\n- {} {} [{}] ({})", m.get_str("date"), m.doc("text").map(|d| d.text()).unwrap_or_default(), tags.join(","), m.id));
                }
                body.block(Part::Memories, "", Some(i), &s);
            }
        }
    }
    Ok(())
}

/// Keep the memories a case shows, and say in the heading what is left out.
/// `mems`: from the oldest.
fn choose_memories(case: &CaseDef, req: &Request, owner: &Node, mems: &mut Vec<&Node>) -> String {
    let total = mems.len();
    let tagged =
        |m: &Node, tags: &[String]| m.get("tags").and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().any(|t| tags.contains(&util::value_str(t)));
    let keep = case.memories_always.as_deref().unwrap_or_default();
    let always = |m: &Node| tagged(m, keep);
    mems.retain(|m| always(m) || !tagged(m, &case.memories_on_demand));
    let by_tag = total - mems.len();
    let mut older = 0;
    if let Some(n) = req.recent_memories.or(case.recent_memories) {
        older = mems.iter().filter(|m| !always(m)).count().saturating_sub(n);
        let mut skip = older;
        mems.retain(|m| {
            let drop = skip > 0 && !always(m);
            skip -= usize::from(drop);
            !drop
        });
    }
    if older + by_tag == 0 {
        return String::new();
    }
    if keep.is_empty() && by_tag == 0 {
        return format!(" (latest {} of {total}; memory_list for the rest)", mems.len());
    }
    let mut left = Vec::new();
    if older > 0 {
        left.push(format!("{older} older"));
    }
    if by_tag > 0 {
        left.push(format!("{by_tag} tagged {}", case.memories_on_demand.join(" or ")));
    }
    format!(
        " ({} of {total}; left out: {}; memory_search or memory_list with id={} finds them)",
        mems.len(),
        left.join(", "),
        serde_json::Value::from(owner.id.as_str())
    )
}
