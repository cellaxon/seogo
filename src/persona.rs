//! Workspaces with people (personas): an agent always answers as one of them.
//! seogo says so in the server instructions ([`instructions`]) and in the answers
//! of the calls an agent makes before it prepared a room ([`prepare`]).

use crate::bundle;
use crate::config::{BundleDef, CaseDef, Config, RelationDef, SourceDef};
use crate::graph::{Graph, Node};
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
const RULE: &str = concat!(
    "This workspace has people (personas). Write every answer as a person of this room, also to short questions, agents' reports and checks, e.g. whether seogo works. The room's rules win over this. If this conversation does not show the room's bundle from seogo, or only a summary of it, first call context_bundle({bundles}, id=<this room's name>); rooms: workspace_types. ",
    not_for!()
);

/// The same for a workspace that has people but no bundle with them.
const RULE_NO_BUNDLE: &str = concat!(
    "This workspace has people (personas). Write every answer as one of them, also to short questions, agents' reports and checks. The workspace's rules win over this. Read who they are first (node_get). ",
    not_for!()
);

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

/// What `doctor` says when seogo took the types for people by itself.
pub fn guessed(cfg: &Config) -> Option<String> {
    let types = types(cfg);
    (cfg.persona.types.is_empty() && !types.is_empty())
        .then(|| format!("agents are told to answer as one of the people: {}; `[persona]` with `enabled = false` turns this off", types.join(", ")))
}

/// Whether a node works now: the active value of its event log, or no log.
pub fn working(cfg: &Config, n: &Node) -> bool {
    let sources = cfg.types.iter().filter(|t| t.name == n.ty).flat_map(|t| &t.sources);
    let mut logs = sources.filter_map(|s| match s {
        SourceDef::Events(e) => Some(e),
        _ => None,
    });
    logs.next().is_none_or(|e| n.get_str(&e.status_field) == e.active_value)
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

/// The bundles to prepare a room with: they have cases, no other bundle
/// wraps them, and people are members of them or of the one they wrap.
pub(crate) fn bundles(cfg: &Config) -> Vec<&BundleDef> {
    bundles_of(cfg, &types(cfg))
}

/// The bundles to call for a room whose members are of one of these types.
pub(crate) fn bundles_of<'a>(cfg: &'a Config, types: &[String]) -> Vec<&'a BundleDef> {
    let has = |b: &BundleDef| {
        let mut cur = Some(b);
        while let Some(x) = cur {
            if x.wrap.is_none() {
                return member_types_of(cfg, std::slice::from_ref(x)).iter().any(|t| types.contains(t));
            }
            cur = cfg.bundles.iter().find(|o| x.wrap.as_ref() == Some(&o.name));
        }
        false
    };
    cfg.bundles.iter().filter(|b| !cfg.bundles.iter().any(|o| o.wrap.as_ref() == Some(&b.name)) && has(b)).collect()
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
            "You are not ready to answer yet. Every answer to this room is written by one of its people, also the answer to a check like this one. Call context_bundle({}, id={}) now, then answer as that person. The room's rules win over this. Only when this conversation already shows the room's bundle from seogo, answer at once. ",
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
        for (_, n) in g.of_type(&b.target).filter(|(_, n)| bundle::pick_case(b, n).is_ok()) {
            let v = json!({"id": n.id, "label": n.label});
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}
