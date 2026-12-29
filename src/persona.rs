//! Workspaces with people (personas): an agent always answers as one of them.
//! seogo says so in three places: the server instructions ([`instructions`]),
//! the card at the start of a bundle ([`card`]) and the answers of the calls
//! an agent makes before it prepared a room ([`prepare`]).

use crate::bundle;
use crate::config::{BundleDef, CaseDef, Config, RelationDef, SourceDef};
use crate::filter::Filter;
use crate::graph::{Graph, Node};
use crate::speaker::{Choice, Why};
use crate::util;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Longest server instructions every client shows whole, in characters:
/// a common client cut them here until late 2026, and at 4,096 since.
pub const MAX_INSTRUCTIONS: usize = 2048;

/// Whom the rule is not for: the same words wherever seogo tells it.
macro_rules! not_for {
    () => {
        "Not for texts to other agents, nor for agents given only a coding task."
    };
}

/// The rule without `[persona] rule`. Another client promises only the first 512
/// characters of the instructions, so it stays below that when rendered.
pub const RULE: &str = concat!(
    "This workspace has people (personas). Write every answer as a person of this room, also to short questions, reports and checks of seogo. The room's rules win. If this conversation shows no \"Room card\" from seogo, first call context_bundle({bundles}, id=<this room's name>, for=<the whole message>), after a summary ids=[<who was speaking>] instead; rooms: workspace_types. Write as a person only with their texts loaded. ",
    not_for!()
);

/// The same for a workspace that has people but no bundle with them.
pub const RULE_NO_BUNDLE: &str = concat!(
    "This workspace has people (personas). Write every answer as one of them, also to short questions, agents' reports and checks. The workspace's rules win over this. Read who they are first (node_get). ",
    not_for!()
);

/// The card without `[persona] card`.
const CARD: &str = "- Speakers: {speakers}\n- Next: {next}\n- Answer as the speakers. The room's rules win over this. Write each name label exactly in the form this room's document shows (else as under People), bold included.\n- If this text ends with a \"truncated\" note, read every remaining part before you answer.";

/// Most speakers a card names.
const CARD_NAMES: usize = 8;

/// Most rooms `workspace_types` names.
pub const MAX_ROOMS: usize = 50;

/// Node types that can be members of a bundle. The target itself
/// (`self_member`) does not count: it is a room as often as a person.
pub fn member_types(cfg: &Config) -> BTreeSet<String> {
    member_types_of(cfg, &cfg.bundles)
}

fn member_types_of(cfg: &Config, bundles: &[BundleDef]) -> BTreeSet<String> {
    let end = |spec: &str| {
        let (rel, back) = spec.strip_prefix("<-").map_or((spec, false), |r| (r, true));
        let mut ends = cfg.relations.iter().filter(move |r| r.name() == rel).map(RelationDef::ends);
        ends.next().map(|(from, to)| if back { from } else { to }.to_string())
    };
    let of = |c: &CaseDef| -> Vec<String> {
        let fixed = c.members_type.clone().filter(|_| !c.members_ids.is_empty());
        c.members_all.clone().into_iter().chain(fixed).chain(c.members.iter().filter_map(|m| end(m))).collect()
    };
    bundles.iter().flat_map(|b| &b.cases).flat_map(of).collect()
}

/// The node types that are people: `[persona] types`, else the bundle members
/// that own memories (either alone may be products, topics or pages). Empty
/// when there are none or `[persona]` is off.
pub fn types(cfg: &Config) -> Vec<String> {
    if cfg.persona.enabled { people_types(cfg) } else { Vec::new() }
}

/// The types that hold people, also when `[persona]` is off: that only stops
/// agents from answering as them.
pub fn people_types(cfg: &Config) -> Vec<String> {
    if !cfg.persona.types.is_empty() {
        return cfg.persona.types.clone();
    }
    let owners = cfg.memory.as_ref().map(|m| m.owner_types.as_slice()).unwrap_or_default();
    member_types(cfg).into_iter().filter(|t| owners.contains(t)).collect()
}

/// What `doctor` says when bundles have members and seogo cannot tell whether
/// they are people: without it the rule would be missing in silence.
pub fn undecided(cfg: &Config) -> Option<String> {
    if !cfg.persona.enabled || !types(cfg).is_empty() {
        return None;
    }
    let names: Vec<String> = member_types(cfg).into_iter().map(|t| format!("{t:?}")).collect();
    (!names.is_empty()).then(|| {
        let names = names.join(", ");
        format!(
            "bundles have members ({names}), but seogo cannot tell whether they are people, so agents are not told to answer as them; add `[persona]` with `types = [{names}]` to the config, or `enabled = false` when they are not"
        )
    })
}

/// Whether a node was ended through its event log: somebody who left, a room that is closed.
pub fn ended(cfg: &Config, n: &Node) -> bool {
    let sources = cfg.types.iter().filter(|t| t.name == n.ty).flat_map(|t| &t.sources);
    let mut logs = sources.filter_map(|s| if let SourceDef::Events(e) = s { Some(e) } else { None });
    logs.next().is_some_and(|e| n.get_str(&e.status_field) == e.ended_value)
}

/// What `doctor` says when seogo took the types for people by itself.
pub fn guessed(cfg: &Config) -> Option<String> {
    let types = types(cfg);
    (cfg.persona.types.is_empty() && !types.is_empty())
        .then(|| format!("agents are told to answer as one of the people: {}; `[persona]` with `enabled = false` turns this off", types.join(", ")))
}

/// The event log of a node's type, which says who works now.
fn log<'a>(cfg: &'a Config, n: &Node) -> Option<&'a crate::config::EventsDef> {
    let sources = cfg.types.iter().filter(|t| t.name == n.ty).flat_map(|t| &t.sources);
    let mut logs = sources.filter_map(|s| match s {
        SourceDef::Events(e) => Some(&**e),
        _ => None,
    });
    logs.next()
}

/// Whether a node works now: the active value of its event log, or no log.
pub fn working(cfg: &Config, n: &Node) -> bool {
    log(cfg, n).is_none_or(|e| n.get_str(&e.status_field) == e.active_value)
}

/// What the event log of a node says about it, e.g. `left`.
pub fn status(cfg: &Config, n: &Node) -> String {
    log(cfg, n).map(|e| n.get_str(&e.status_field)).unwrap_or_default()
}

/// Whether the workspace has people. Without a loaded graph the config
/// decides alone.
fn has_people(cfg: &Config, g: Option<&Graph>) -> bool {
    let types = types(cfg);
    match g {
        Some(g) => types.iter().any(|t| g.of_type(t).any(|(_, n)| working(cfg, n))),
        None => !types.is_empty(),
    }
}

/// Whether people are members of a bundle or of the one it wraps. One that
/// shows a person (`self_member`) prepares no room.
fn is_room(cfg: &Config, types: &[String], b: &BundleDef) -> bool {
    let mut cur = Some(b);
    while let Some(x) = cur {
        if x.wrap.is_none() {
            return member_types_of(cfg, std::slice::from_ref(x)).iter().any(|t| types.contains(t));
        }
        cur = cfg.bundles.iter().find(|o| x.wrap.as_ref() == Some(&o.name));
    }
    false
}

/// The bundles to prepare a room with: no other bundle wraps them.
pub(crate) fn bundles(cfg: &Config) -> Vec<&BundleDef> {
    bundles_of(cfg, &types(cfg))
}

/// The bundles to call for a room whose members are of one of these types.
pub(crate) fn bundles_of<'a>(cfg: &'a Config, types: &[String]) -> Vec<&'a BundleDef> {
    cfg.bundles.iter().filter(|b| !cfg.bundles.iter().any(|o| o.wrap.as_ref() == Some(&b.name)) && is_room(cfg, types, b)).collect()
}

/// `name="session"`, or the choice when there are several.
fn bundle_names(list: &[&BundleDef]) -> String {
    let names: Vec<String> = list.iter().take(3).map(|b| format!("{:?}", b.name)).collect();
    format!("name={}", names.join(" or "))
}

/// The rule about people, when the workspace has some.
fn rule(cfg: &Config, g: Option<&Graph>) -> Option<String> {
    if !has_people(cfg, g) {
        return None;
    }
    let list = bundles(cfg);
    let text = cfg.persona.rule.as_deref().unwrap_or(if list.is_empty() { RULE_NO_BUNDLE } else { RULE });
    Some(util::render_template(text, |k| (k == "bundles").then(|| bundle_names(&list))))
}

/// The server instructions: what the client cuts off or skims is at the end,
/// so the rule about people comes first and seogo's own text last. Without
/// people the text is seogo's own, then the workspace's.
pub fn instructions(cfg: &Config, g: Option<&Graph>, base: &str) -> String {
    let own = &cfg.settings.instructions;
    match rule(cfg, g) {
        Some(r) if own.trim().is_empty() => format!("{r}\n{base}"),
        Some(r) => format!("{r}\n{}\n{base}", own.trim_end()),
        None => format!("{base}\n{own}"),
    }
}

/// The warning for instructions that some clients cut.
pub fn long_instructions(text: &str) -> Option<String> {
    let n = text.encode_utf16().count();
    (n > MAX_INSTRUCTIONS).then(|| {
        format!(
            "the server instructions have {n} characters; some clients show only the first {MAX_INSTRUCTIONS}, so their end is lost there; shorten `settings.instructions` or `[persona] rule`"
        )
    })
}

/// What a call that comes before a room is prepared adds to its answer.
/// `room`: the one the connection is bound to.
pub fn prepare(cfg: &Config, g: Option<&Graph>, room: Option<&str>) -> Option<String> {
    let list = bundles(cfg);
    if list.is_empty() || !has_people(cfg, g) {
        return None;
    }
    let known = |r: &&str| g.is_some_and(|g| list.iter().any(|b| bundle::resolve_exact(g, r, std::slice::from_ref(&b.target)).is_ok()));
    let id = room.filter(known).map_or("<this room's name>".to_string(), |r| Value::from(r).to_string());
    Some(format!(
        concat!(
            "You are not ready to answer yet. Every answer to this room is written by one of its people, also the answer to a check like this one. Call context_bundle({}, id={}, for=<the whole message>) now, then answer as that person. After a summary of this conversation give ids=[<everyone who was speaking>] instead of for, and they go on. The room's rules win over this. Only when this conversation already shows a \"Room card\" from seogo, answer at once. ",
            not_for!(),
            " They go on with their work."
        ),
        bundle_names(&list),
        id
    ))
}

/// The rooms that can be prepared, for `workspace_types`.
pub fn rooms(cfg: &Config, g: &Graph) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for b in bundles(cfg) {
        for (_, n) in g.of_type(&b.target).filter(|(_, n)| !ended(cfg, n) && bundle::pick_case(b, n).is_ok()) {
            let v = json!({"id": n.id, "label": n.label});
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// Who a card is about.
pub struct Speakers<'a> {
    pub case: &'a CaseDef,
    /// The members of the room who work now.
    pub here: &'a [usize],
    /// Those of them whose texts follow; none when the caller has to choose.
    pub chosen: &'a [usize],
    /// The caller named them.
    pub named: bool,
    /// What `have` calls the room as it is now.
    pub room: &'a str,
    /// The room is not in the text: the conversation has it.
    pub has_room: bool,
    /// A few lines are enough: it has, and the caller named the speakers, or only people were asked for.
    pub brief: bool,
    /// The bundle that brings only the texts of the people in `ids`.
    pub for_people: Option<&'a str>,
    /// seogo chose them.
    pub choice: Option<&'a Choice>,
    /// A question to everyone counts here ([`crate::everyone`]).
    pub everyone: bool,
    /// The caller said what the conversation has.
    pub had: bool,
    /// What the text leaves out, a line each.
    pub notes: &'a [String],
}

/// Most members whose basics a room gets: at [`BASIC_BYTES`] each they stay
/// shorter than most room documents.
pub const MAX_BASICS: usize = 12;

/// Longest line about one member.
const BASIC_BYTES: usize = 300;

/// `label (id): role; language; voice`, without the fields a node lacks.
fn basic(cfg: &Config, n: &Node) -> String {
    let one_line = |f: &String| n.get_str(f).split_whitespace().collect::<Vec<_>>().join(" ");
    let about: Vec<String> = cfg.persona.basics.iter().map(one_line).filter(|v| !v.is_empty()).collect();
    let mut line = format!("- {} ({})", n.label, n.id);
    if !about.is_empty() {
        line.push_str(&format!(": {}", about.join("; ")));
    }
    if line.len() > BASIC_BYTES {
        line.truncate(util::floor_boundary(&line, BASIC_BYTES - 3));
        line.push_str("...");
    }
    line
}

/// The member with this id or alias.
pub fn member(g: &Graph, all: &[usize], name: &str) -> Option<usize> {
    let by_id = all.iter().copied().find(|i| g.nodes[*i].id == name);
    by_id.or_else(|| {
        let types: Vec<String> = all.iter().map(|i| g.nodes[*i].ty.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        bundle::resolve_former(g, name, &types).filter(|i| all.contains(i))
    })
}

/// The members who lead a room: those its own record names (`lead_from`), as
/// long as one of them works now, else those of `lead_where`.
pub fn leads(cfg: &Config, g: &Graph, case: &CaseDef, t: usize, all: &[usize]) -> Result<Vec<usize>, String> {
    let mut named: Vec<usize> = Vec::new();
    for i in bundle::names_in(&g.nodes[t], case.lead_from.as_ref()).iter().filter_map(|n| member(g, all, n)) {
        if working(cfg, &g.nodes[i]) && !named.contains(&i) {
            named.push(i);
        }
    }
    if !named.is_empty() {
        return Ok(named);
    }
    if case.lead_where.is_none() {
        return Ok(Vec::new());
    }
    let f = Filter::parse(case.lead_where.as_ref())?;
    Ok(all.iter().copied().filter(|i| g.nodes[*i].matches(&f)).collect())
}

/// Who can speak in a room, a line each: everyone in a small room, those who
/// lead in a large one. Empty when a large room names nobody.
pub fn people(cfg: &Config, g: &Graph, case: &CaseDef, t: usize, all: &[usize]) -> Result<String, String> {
    let small = all.len() <= case.max_basics.unwrap_or(MAX_BASICS);
    let list = if small { all.to_vec() } else { leads(cfg, g, case, t, all)? };
    if list.is_empty() {
        return Ok(String::new());
    }
    let lines: Vec<String> = list.iter().map(|i| basic(cfg, &g.nodes[*i])).collect();
    let intro = if small { "Everyone in this room.".to_string() } else { format!("Those who lead this room, of {} people.", all.len()) };
    Ok(format!("# People\n\n{intro} These lines are only for choosing who speaks. Never write as a person from such a line alone.\n\n{}", lines.join("\n")))
}

/// What `doctor` says when no person has any of the basics: names alone are
/// little to choose by.
pub fn no_basics(cfg: &Config, g: &Graph) -> Option<String> {
    if bundles(cfg).is_empty() || !has_people(cfg, Some(g)) || cfg.persona.basics.is_empty() {
        return None;
    }
    let types = types(cfg);
    let has = |n: &Node| cfg.persona.basics.iter().any(|f| !n.get_str(f).trim().is_empty());
    let some = types.iter().flat_map(|t| g.of_type(t)).any(|(_, n)| working(cfg, n) && has(n));
    (!some).then(|| {
        format!(
            "no person has a field {}, so a prepared room shows only names to choose by; name the fields that say who somebody is in `[persona] basics`, e.g. one read from a document with `extract`",
            cfg.persona.basics.join(", ")
        )
    })
}

/// `label (id), label (id)`.
pub fn names(g: &Graph, list: &[usize]) -> String {
    list.iter().map(|i| format!("{} ({})", g.nodes[*i].label, g.nodes[*i].id)).collect::<Vec<_>>().join(", ")
}

/// Who keeps the workspace: the person of `[persona] keeper` when they work
/// now, else why not. None: nobody was chosen.
pub fn keeper(cfg: &Config, g: &Graph) -> Option<Result<usize, String>> {
    let id = cfg.persona.keeper.as_deref()?;
    let Some(i) = types(cfg).iter().find_map(|t| g.node(t, id)) else {
        return Some(Err(format!("nobody has the id {id:?}")));
    };
    let n = &g.nodes[i];
    Some(match (working(cfg, n), ended(cfg, n)) {
        (true, _) => Ok(i),
        (_, true) => Err(format!("{} ({id}) has left", n.label)),
        _ => Err(format!("{} ({id}) is resting", n.label)),
    })
}

/// Whether `[persona] keeper` names this node, working or not.
pub fn keeps(cfg: &Config, g: &Graph, i: usize) -> bool {
    let Some(id) = cfg.persona.keeper.as_deref() else { return false };
    types(cfg).iter().find_map(|t| g.node(t, id)) == Some(i)
}

/// Where a wish to set the workspace up leads, also long after the first interview.
const GUIDE: &str =
    "When the user wants to set it up or to do the interview, read workspace_guide() or workspace_guide(topic=\"interview\") first, and do as it says";

/// The same once the user has set the workspace up ([`crate::guide::is_settled`]): an agent that reads
/// of an interview offers it, and takes what it has not read for something that is missing.
const GUIDE_SETTLED: &str = "The user has set it up already: do not offer the interview yourself, and do not say that it is empty, or that its world is not decided before you have read what is written about it. When the user asks for a change or for the interview, read workspace_guide() or workspace_guide(topic=\"interview\") first, and do as it says";

/// The line of a card about the keeper, in the rooms whose case asks for it.
/// While nobody keeps the workspace, the one who leads the room does. `here`:
/// the members who work now.
fn keeper_line(cfg: &Config, g: &Graph, bundle: &str, target: &Node, here: &[usize]) -> Option<String> {
    let (t, cases) = bundle::chain(cfg, g, bundle, &target.id).ok()?;
    if !cases.iter().any(|c| c.keeper) {
        return None;
    }
    let case = cases.last()?;
    let i = match keeper(cfg, g) {
        Some(Ok(i)) => i,
        _ => *leads(cfg, g, case, t, here).ok()?.first()?,
    };
    let mut line = format!("Questions about this workspace and changes to it (people, rooms, rules) are for: {}", names(g, &[i]));
    if !here.contains(&i) {
        let q = |s: &str| Value::from(s).to_string();
        let docs = case.docs.iter().map(|d| q(d)).collect::<Vec<_>>().join(", ");
        line.push_str(&format!(
            ". They are not in this room and still answer these questions here. Load their texts before you write as them: node_get(id={}, type={}, docs=[{docs}])",
            q(&g.nodes[i].id),
            q(&g.nodes[i].ty)
        ));
    }
    line.push_str(&format!(". {}.", if crate::guide::is_settled(cfg, g) { GUIDE_SETTLED } else { GUIDE }));
    Some(line)
}

/// What `doctor` says about the keeper: a status and a text.
pub fn keeper_problem(cfg: &Config, g: &Graph) -> Option<(&'static str, String)> {
    let list = bundles(cfg);
    let keeper = keeper(cfg, g);
    // with a keeper who rests it is worth a word also when nobody works at all
    if list.is_empty() || (keeper.is_none() && !has_people(cfg, Some(g))) {
        return None;
    }
    // in a room that is open, by the case it really gets
    let says = |b: &BundleDef, n: &Node| !ended(cfg, n) && bundle::chain(cfg, g, &b.name, &n.id).is_ok_and(|(_, cases)| cases.iter().any(|c| c.keeper));
    let shown = list.iter().any(|b| g.of_type(&b.target).any(|(_, n)| says(b, n)));
    let case = "`keeper = true` in the `[[bundles.cases]]` of the room where the user asks for changes";
    match keeper {
        Some(Err(why)) => {
            Some(("warn", format!("`[persona] keeper`: {why}; until somebody else is chosen, the card names the one who leads the room, if somebody does")))
        }
        Some(Ok(_)) if !shown => Some(("info", format!("no room says who keeps this workspace; put {case}"))),
        Some(Ok(_)) => None,
        None => Some((
            "info",
            format!(
                "nobody is chosen to answer questions about this workspace and to change it for the user; put `keeper = \"<id>\"` in `[persona]`{}, or let an agent with the right to do so call workspace_keeper. First every computer of this workspace needs a newer seogo than 0.3.1, which refuses the setting",
                if shown { String::new() } else { format!(" and {case}") }
            ),
        )),
    }
}

/// How to look up what the texts of the speakers do not have.
pub fn more(cfg: &Config, g: &Graph, case: &CaseDef, chosen: &[usize]) -> Option<String> {
    let first = &g.nodes[*chosen.first()?];
    let q = |s: &str| Value::from(s).to_string();
    let named = case.docs_on_demand.iter().map(|d| &d.name).chain(&case.optional_docs);
    let docs: Vec<String> = named.filter(|d| chosen.iter().any(|i| g.nodes[*i].doc(d).is_some())).map(|d| q(d)).collect();
    let mut ways = Vec::new();
    if !docs.is_empty() {
        ways.push(format!("node_get(id=\"<id>\", type={}, docs=[...]) with {}", q(&first.ty), docs.join(" or ")));
    }
    if cfg.memory.is_some() {
        ways.push("memory_search(text=\"<word>\", id=\"<id>\") for what happened or was decided before".into());
    }
    (!ways.is_empty()).then(|| format!("More about a speaker (background, past work), only when the answer needs it: {}.", ways.join("; ")))
}

/// Whether a bundle text about these members starts with a card.
pub fn has_card(cfg: &Config, g: &Graph, b: &BundleDef, members: &[usize]) -> bool {
    let types = types(cfg);
    b.layout.as_deref() != Some("plain") && is_room(cfg, &types, b) && members.iter().any(|i| types.contains(&g.nodes[*i].ty) && working(cfg, &g.nodes[*i]))
}

/// What the tools may write here, where that is certain. A bot can have a sentence in its own
/// instructions that it only reads until it is told otherwise, and would take that for the state of
/// the folder. With rooms that have a token it depends on who asks, which the card does not know,
/// and a role for a part of the files is neither "on" nor "off": nothing is said then.
fn writing(cfg: &Config) -> Option<&'static str> {
    let p = &cfg.permissions;
    let (files, memory) = (cfg.write.enabled, cfg.memory.as_ref().is_some_and(|m| !m.read_only));
    let off = Some("Writing is off in this folder: the seogo tools only read.");
    if !files && !memory {
        return off;
    }
    if !p.rooms.is_empty() {
        return None;
    }
    let role = p.roles.iter().find(|r| r.name == p.default_role);
    let may = |group: &str| role.is_some_and(|r| r.groups.iter().any(|g| g == group));
    if files && may("persona") && role.is_some_and(|r| r.types.is_empty()) {
        Some(
            "Writing is on in this folder: the seogo tools can change it, so never say that you only read here. Whether to ask first is up to the rules and your own instructions.",
        )
    } else if files && ["persona", "resource", "wiki", crate::perms::WORKSPACE].iter().any(|g| may(g)) {
        None
    } else if memory && may("memory") {
        Some("Writing is on for memories only: the seogo tools can change nothing else in this folder.")
    } else {
        off
    }
}

/// The card a bundle text starts with. The heading is fixed: agents are told
/// to look for "Room card", so a text without the room has another one. Whom it is not for and what was left out is always said, also with a card
/// of the workspace's own. The text does not depend on how the answer is cut into
/// parts, or the offsets of the parts would move.
pub fn card(cfg: &Config, g: &Graph, bundle: &str, target: &Node, s: &Speakers) -> String {
    let q = |s: &str| Value::from(s).to_string();
    let end = |mut lines: Vec<String>| {
        if ended(cfg, target) {
            lines.push("This room is closed. Tell the user.".into());
        }
        lines
    };
    let call = |ids: &str| format!("context_bundle(name={}, id={}, {ids})", q(bundle), q(&target.id));
    let names = |list: &[usize]| names(g, list);
    let n = s.here.len();
    let few = format!("{} of the {n} people in this room", s.chosen.len());
    let why = match s.choice.map(|c| c.why) {
        Some(Why::Everyone) => "everyone in this room, for the message asks everyone",
        Some(Why::Some) => &format!("{few}, for the message asks everyone"),
        Some(Why::Others) if s.chosen.len() < n => &format!("{few}, for the message asks the others"),
        Some(Why::Others) => "everyone in this room, for the message asks the others",
        Some(Why::Called) => "called in the message",
        Some(Why::Random) => "picked at random",
        Some(Why::AskedAndRandom) => "those asked for with ids first, then picked at random",
        Some(Why::Leads) => "who lead this room, for the message calls nobody for certain",
        Some(Why::Nobody) | None if s.named => "as asked for with ids",
        Some(Why::Nobody) | None => "everyone in this room",
    };
    let speakers = match s.chosen {
        [] => {
            let ty = q(s.here.first().map_or("", |i| g.nodes[*i].ty.as_str()));
            let list = match s.case.members.as_slice() {
                [rel] if s.case.members_all.is_none() && s.case.members_ids.is_empty() => {
                    format!("node_related(id={}, type={}, relation={}, related_type={ty}) lists them", q(&target.id), q(&target.ty), q(rel))
                }
                _ => format!("node_get(type={ty}, fields=[\"status\"]) lists everybody in this workspace"),
            };
            format!("not chosen yet; {n} people are in this room ({list})")
        }
        c if c.len() > CARD_NAMES => format!("{} people, {why}", c.len()),
        c => format!("{}, {why}", names(c)),
    };
    let load = |ids: &str| match s.for_people {
        // short, and nothing to copy: agents left `have` out
        Some(b) => format!("context_bundle(name={}, id={}, ids=[{ids}])", q(b), q(&target.id)),
        None => call(&format!("ids=[{ids}], have=[{}]", q(s.room))),
    };
    let other = format!("{} (several at once in ids; not those whose texts you still see)", load("\"<id or name>\""));
    let again = |when: &str| {
        let call = call(&format!("for=\"<that message>\", have=[{}, \"<ids of the people whose texts you have>\"]", q(s.room)));
        format!(" When a later message asks {when}, call {call} first: seogo says who answers.")
    };
    let mut next = match s.chosen {
        c if matches!(s.choice.map(|c| c.why), Some(Why::Everyone | Why::Some | Why::Others)) => {
            let mut next = "answer as each of the speakers, one after another, each with an opinion of their own".to_string();
            if s.choice.is_some_and(|c| c.why == Why::Everyone) {
                next.push_str(", also those who have answered before");
            }
            next.push_str(". When this room's document has a rule of its own for who answers then, that rule wins.");
            if crate::everyone::large(n) {
                next.push_str(" End with one line that says: to hear more, call somebody by name or ask what the others think.");
            }
            if c.len() < n {
                next.push_str(&again("everyone or the others"));
            }
            next
        }
        [] if s.choice.is_some() => {
            format!(
                "the message calls nobody for certain, so take the person this room's document asks for. Before you write as them, load their texts: {other}."
            )
        }
        [] => {
            format!(
                "before you write as someone, load their texts: {other}, or for=\"<the whole message>\" instead of ids to get the person it calls. Without a name in it, take the one this room's document asks for."
            )
        }
        c if c.len() < n && s.for_people.is_some() => {
            format!("answer. The room is prepared now, so do not ask for all of it again. Before you write as someone else, load only their texts: {other}.")
        }
        c if c.len() < n => format!("answer. Before you write as someone else, load their texts: {other}."),
        _ => "answer as the one the message is for, or as this room's document says.".to_string(),
    };
    if s.everyone {
        match s.choice {
            Some(Choice { why: Why::Everyone | Why::Some | Why::Others, .. }) => {}
            None if s.named && s.had => next.push_str(" When the message asks everyone, those who have answered before answer again too."),
            _ => next.push_str(&again("everyone")),
        }
    }
    if let Some(c) = s.choice.filter(|c| !c.absent.is_empty()) {
        next.push_str(&format!(" End with one line that says who was called too and is not in this room: {}.", names(&c.absent)));
    }
    let mut called: Vec<String> = Vec::new();
    if let Some(c) = s.choice {
        if !c.absent.is_empty() {
            called.push(format!("Also called, but not in this room: {}. Do not answer as them.", names(&c.absent)));
        }
        if !c.maybe.is_empty() {
            let ids: Vec<String> = c.maybe.iter().map(|i| q(&g.nodes[*i].id)).collect();
            called.push(format!("Perhaps the message means: {}. If it calls them, load their texts: {}.", names(&c.maybe), load(&ids.join(", "))));
        }
    }
    if s.brief {
        let mut lines = s.notes.to_vec();
        let who = match s.choice {
            Some(_) if s.chosen.is_empty() => vec!["The message calls nobody for certain: go on as this room's document says.".into()],
            Some(Choice { why: Why::Everyone | Why::Some | Why::Others, .. }) => vec![format!("Speakers: {speakers}"), format!("Next: {next}")],
            Some(_) => vec![format!("Speakers: {speakers}")],
            None => vec![],
        };
        // behind the line that says what this text is
        let at = lines.len().min(1);
        lines.splice(at..at, who.into_iter().chain(called));
        if s.everyone && s.choice.is_none() {
            lines.push("When the message asks everyone, those who have answered before answer again too.".into());
        }
        return format!("# Speaker card: {}\n\n- {}", target.label, end(lines).join("\n- "));
    }
    let text = util::render_template(cfg.persona.card.as_deref().unwrap_or(CARD), |k| match k {
        "room" => Some(target.label.clone()),
        "speakers" => Some(speakers.clone()),
        "next" => Some(next.clone()),
        _ => None,
    });
    let keeper = keeper_line(cfg, g, bundle, target, s.here);
    let writing = (!s.has_room).then(|| writing(cfg)).flatten().map(String::from);
    // what a call for single people asks for
    let code = s.for_people.filter(|_| !s.has_room && s.chosen.len() < n).map(|_| format!("This text is {}.", s.room));
    let own: Vec<String> = code.iter().chain(&keeper).chain(&writing).chain(s.notes).cloned().collect();
    let mut notes: String = end(own).iter().chain(&called).map(|n| format!("\n- {n}")).collect();
    if let Some(c) = s.choice.filter(|c| !c.subject.is_empty()) {
        notes.push_str("\n- The message may be about something these people know:");
        c.subject.iter().for_each(|i| notes.push_str(&format!("\n  {}", basic(cfg, &g.nodes[*i]))));
    }
    // a text without the rules must not pass for a prepared room
    let title = if s.has_room { "Speaker card" } else { "Room card" };
    format!("# {title}: {}\n\n{}\n- {}{notes}", target.label, text.trim_end(), not_for!())
}
