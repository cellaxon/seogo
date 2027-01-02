//! How to set a workspace up in a conversation: `workspace_guide` and `seogo guide`.
//!
//! The steps are in `locales/guide.<language>.md` and so always fit this
//! version; a persona's own files only say to ask for them. seogo decides what
//! comes next ([`next`]), not the model. Nothing here changes anything.

use crate::config::{CaseDef, Config, RelationDef, ResourceKind, SourceDef, TypeDef};
use crate::graph::Graph;
use crate::places::{self, Place};
use crate::store::Workspace;
use crate::{connect, persona, resources, setup, tools, util};
use regex::Regex;
use std::sync::LazyLock;

/// (language, text): parts between `<!-- name -->` lines.
const TEXTS: &[(&str, &str)] = &[("en", include_str!("../locales/guide.en.md")), ("ko", include_str!("../locales/guide.ko.md"))];

/// What can be asked for.
pub const TOPICS: &[&str] = &[
    "about",
    "daily",
    "where",
    "check",
    "connect",
    "panel",
    "interview",
    "world",
    "person",
    "newface",
    "room",
    "members",
    "rules",
    "memory",
    "private",
    "personal",
    "photos",
    "faces",
    "keeper",
    "care",
    "nightly",
    "pack",
    "other-pc",
];

/// Steps of `other-pc`, which names them when they are needed. They are no topics of their own in any list.
pub const STEPS: &[&str] = &[
    "other-pc-look",
    "other-pc-connect",
    "other-pc-work",
    "other-pc-see",
    "other-pc-helper",
    "other-pc-person",
    "other-pc-back",
    "other-pc-role",
    "other-pc-copy",
];

/// Longest text of the workspace (an error) shown, in characters.
const MAX_CHARS: usize = 300;

/// The languages of the text; the first one is used when nothing fits.
pub fn languages() -> impl Iterator<Item = &'static str> {
    TEXTS.iter().map(|(l, _)| *l)
}

/// The names of the parts of a text, in order.
pub fn parts(language: &str) -> Vec<&'static str> {
    text(language).lines().filter_map(name).collect()
}

fn text(language: &str) -> &'static str {
    TEXTS.iter().find(|(l, _)| *l == language).unwrap_or(&TEXTS[0]).1
}

fn name(line: &str) -> Option<&str> {
    line.trim_end().strip_prefix("<!-- ")?.strip_suffix(" -->")
}

/// One part with its values filled in.
pub(crate) fn say(language: &str, part: &str, values: &[(&str, &str)]) -> String {
    fill(text(language), part, values)
}

/// The same from any text with parts.
pub(crate) fn fill(text: &str, part: &str, values: &[(&str, &str)]) -> String {
    let lines: Vec<&str> = text.lines().skip_while(|l| name(l) != Some(part)).skip(1).take_while(|l| name(l).is_none()).collect();
    util::render_template(lines.join("\n").trim(), |k| values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
}

/// The guide: with a topic how to do it, without one what is there and what to
/// do next. `asked`: a language, else that of `SEOGO_LANG`.
pub fn guide(ws: &Workspace, topic: Option<&str>, asked: Option<&str>) -> Result<String, String> {
    let set = std::env::var("SEOGO_LANG").ok();
    let l = crate::summary::text::language(asked.or(set.as_deref()));
    let start = say(l, "start", &[("program", &program(l, std::env::current_exe().ok().as_deref()))]);
    if topic == Some("newface") {
        // (read again and again, and with the next step in it: without the text that the others begin with)
        let exe = std::env::current_exe().ok();
        return Ok(crate::newface::topic(ws, l, &program(l, exe.as_deref()))? + "\n");
    }
    let Some(topic) = topic else {
        return Ok(format!("{start}\n\n{}\n\n{}\n", overview(ws, l)?, say(l, "topics", &[])));
    };
    if !TOPICS.contains(&topic) && !STEPS.contains(&topic) {
        return Err(format!("unknown topic {topic:?}; there are {}", TOPICS.join(", ")));
    }
    let body = match topic {
        "person" | "room" => {
            let cfg = ws.config()?;
            // the rights and the tokens of rooms go by the name
            let rights = if topic == "room" && !cfg.permissions.rooms.is_empty() { format!(" {}", say(l, "change.room-rights", &[])) } else { String::new() };
            let renamed = say(l, &format!("change.{topic}"), &[("rights", &rights)]);
            let friends = if topic == "person" && cfg.write.enabled && !friends_here(ws)? {
                format!("\n\n{}", say(l, "person.friends", &[("pack", &format!("{}{l}", crate::starter::FRIENDS_PACK))]))
            } else {
                String::new()
            };
            format!("{}{friends}\n\n{}", create(&cfg, l, topic), change(&cfg, l, topic, &renamed))
        }
        "where" => places(ws, l)?,
        "members" => members(&*ws.config()?, l),
        "rules" => rules(ws, l)?,
        "memory" if !remembers(&*ws.config()?) => say(l, "memory.none", &[]),
        "private" => private(ws, l)?,
        "personal" => personal(ws, l)?,
        "interview" => interview(ws, l)?,
        "world" => world(ws, l)?,
        "keeper" => keeper(ws, l)?,
        "photos" => photos(ws, l)?,
        "faces" => faces(ws, l)?,
        "other-pc" => other_pc(ws, l),
        "other-pc-look" | "other-pc-connect" | "other-pc-work" | "other-pc-see" | "other-pc-helper" | "other-pc-person" | "other-pc-back" | "other-pc-role" => {
            let all = reaching();
            let a = connected(ws, &all).or(all.first()).ok_or("no program reaches other computers")?;
            let text = on_computers(a, l, topic.trim_start_matches("other-pc-"));
            // the agent sends this one on word for word: what stands around it would go along
            if topic == "other-pc-role" {
                return Ok(format!("{text}\n"));
            }
            text
        }
        "care" => say(l, "care", &[("version", crate::util::version())]),
        t => say(l, t, &[]),
    };
    let room = if with_room(&*ws.config()?, topic) { format!("\n\n{}", say(l, "with-room", &[])) } else { String::new() };
    Ok(format!("{start}\n\n{body}{room}\n"))
}

/// The programs that reach other computers.
pub(crate) fn reaching() -> Vec<connect::Adapter> {
    connect::adapters().into_iter().filter(|a| !a.computers("en").0.is_empty()).collect()
}

/// The one of them on this computer that a bot of this folder runs in, as `seogo setup` wrote it down.
pub(crate) fn connected<'a>(ws: &Workspace, all: &'a [connect::Adapter]) -> Option<&'a connect::Adapter> {
    let connections = connect::record(&ws.root).ok()??.connections;
    all.iter().find(|a| connections.iter().any(|c| c.client == a.client))
}

/// A part of what that program says about work on other computers.
fn on_computers(a: &connect::Adapter, l: &str, part: &str) -> String {
    let (text, command) = a.computers(l);
    let rules = fill(text, "rules", &[]);
    fill(text, part, &[("command", command), ("rules", &rules)])
}

/// Another computer. Which ones are connected only the agent can look up: the server starts no
/// programs, and the answer has addresses. So seogo gives the way to look, and each step on its own.
fn other_pc(ws: &Workspace, l: &str) -> String {
    let all = reaching();
    let (work, copy) = match connected(ws, &all) {
        Some(a) => (on_computers(a, l, "look"), say(l, "other-pc.copy", &[])),
        None => {
            let clients = all.iter().map(|a| a.title.as_str()).collect::<Vec<_>>().join(", ");
            (say(l, "other-pc.none", &[("clients", &clients)]), say(l, "other-pc-copy", &[]))
        }
    };
    say(l, "other-pc", &[("work", &work), ("copy", &copy)])
}

/// What a shell takes for `seogo` while it does not find that name: the PATH of an installation is
/// seen only by programs that start after it. With a space before it, or nothing when `exe` is not
/// a seogo, or has a path that a shell would read otherwise. Only for texts of this PC.
pub fn program(l: &str, exe: Option<&std::path::Path>) -> String {
    let Some(exe) = exe.filter(|e| e.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("seogo"))) else { return String::new() };
    let mut path = if cfg!(windows) { util::slash_path(exe) } else { util::display_path(exe) };
    // (shells differ in how they write the drive)
    if cfg!(windows) && path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_uppercase();
    }
    if crate::connect::plain_value("path", &path, 400).is_err() || path.contains('\\') {
        return String::new();
    }
    // one word without quotation marks is the same command in every shell
    let part = match path.chars().all(|c| c.is_alphanumeric() || "/:._-".contains(c)) {
        true => "program.plain",
        false if cfg!(windows) => "program.quoted-windows",
        false => "program.quoted",
    };
    format!(" {}", say(l, part, &[("path", &path)]))
}

/// Whether both who come with a new folder are or were here: their names are taken then, in any
/// language of a folder.
fn friends_here(ws: &Workspace) -> Result<bool, String> {
    let s = ws.snapshot()?;
    let Some(t) = person_type(&s.cfg) else { return Ok(false) };
    let Some(field) = crate::graph::name_field(t) else { return Ok(false) };
    let here: std::collections::HashSet<String> = s.graph.of_type(&t.name).map(|(_, n)| crate::pack::same_name(&n.get_str(field))).collect();
    let mut missing: std::collections::BTreeMap<String, bool> = Default::default();
    for l in languages() {
        let files = crate::starter::friends_pack(&format!("{}{l}", crate::starter::FRIENDS_PACK)).unwrap_or_default();
        let list = files.iter().find(|(path, _)| path == crate::pack::manifest::FILE).and_then(|(_, data)| std::str::from_utf8(data).ok());
        for p in list.and_then(|t| crate::pack::manifest::read(t).manifest).into_iter().flat_map(|m| m.people) {
            *missing.entry(p.key).or_insert(true) &= !here.contains(&crate::pack::same_name(&p.name));
        }
    }
    Ok(!missing.values().any(|m| *m))
}

/// Whether memories can be written here.
fn remembers(cfg: &Config) -> bool {
    cfg.memory.as_ref().is_some_and(|m| !m.read_only)
}

/// Whether the writes of this topic need the room and its token.
pub(crate) fn with_room(cfg: &Config, topic: &str) -> bool {
    let writes = match topic {
        "person" | "room" | "members" | "rules" | "keeper" | "photos" | "faces" => cfg.write.enabled,
        "memory" => remembers(cfg),
        "private" | "personal" | "interview" | "world" => cfg.write.enabled || remembers(cfg),
        _ => false,
    };
    writes && (cfg.permissions.require_room || !cfg.permissions.rooms.is_empty())
}

pub(crate) fn person_type(cfg: &Config) -> Option<&TypeDef> {
    let types = persona::people_types(cfg);
    cfg.types.iter().find(|t| types.contains(&t.name))
}

/// What the bundles that prepare a room are for.
fn room_type(cfg: &Config) -> Option<&TypeDef> {
    let targets: Vec<&str> = persona::bundles_of(cfg, &persona::people_types(cfg)).iter().map(|b| b.target.as_str()).collect();
    cfg.types.iter().find(|t| targets.contains(&t.name.as_str()))
}

/// How a person says in which rooms they are.
pub(crate) struct RoomsOf {
    pub field: String,
    /// It takes several.
    pub list: bool,
    /// The id and the name of each room that is in use.
    pub rooms: Vec<(String, String)>,
}

/// None: it is written in another way here.
pub(crate) fn rooms_of_a_person(ws: &Workspace) -> Option<RoomsOf> {
    let s = ws.snapshot().ok()?;
    let (p, r) = (person_type(&s.cfg)?, room_type(&s.cfg)?);
    let field = s.cfg.relations.iter().find_map(|rel| match rel {
        RelationDef::Field { from, to, field, .. } if *from == p.name && *to == r.name => Some(field.clone()),
        _ => None,
    })?;
    let log = p.sources.iter().rev().find_map(|s| if let SourceDef::Events(e) = s { e.write.as_ref() } else { None })?;
    let list = log.fields.get(&field)?.list;
    let rooms = s.graph.of_type(&r.name).filter(|(_, n)| !["archived", "inactive", "closed"].contains(&n.get_str("status").as_str()));
    let rooms = rooms.map(|(_, n)| (n.id.clone(), n.label.clone())).collect();
    Some(RoomsOf { field, list, rooms })
}

/// What there is, and the one thing to do next.
fn overview(ws: &Workspace, l: &str) -> Result<String, String> {
    let read = || -> Result<_, String> {
        let (check, s, set) = (tools::check(ws)?, ws.snapshot()?, setup::load(&ws.root)?);
        // `seogo init` writes the file; a workspace without it does not want it
        let undone = set.as_ref().map_or(Ok(false), |set| setup::undone(ws, &s.cfg, set))?;
        Ok((check, s, set, undone))
    };
    let (check, s, set, undone) = match read() {
        Ok(all) => all,
        // a file that cannot be read: this is when the steps to correct it are needed
        Err(e) => {
            let unknown = say(l, "unknown", &[]);
            let now = say(l, "now", &[("check", &errors_text(l, 1, &e)), ("people", &unknown), ("rooms", &unknown), ("pc", &unknown), ("keeper", &unknown)]);
            return Ok(format!("{now}\n\n{}", next_text(l, Some("check"))));
        }
    };
    let (cfg, g) = (&s.cfg, &s.graph);
    let count = |t: Option<&TypeDef>| t.map(|t| working(cfg, g, t));
    let (people, rooms) = (count(person_type(cfg)), count(room_type(cfg)));
    let errors = check["errors"].as_array().map(Vec::as_slice).unwrap_or_default();
    let checked = match errors.first() {
        None => say(l, "check.ok", &[]),
        Some(e) => errors_text(l, errors.len(), &util::value_str(e)),
    };
    let number = |n: Option<usize>| n.map_or_else(|| say(l, "none", &[]), |n| n.to_string());
    let kept = keeper_name(cfg, g).unwrap_or_else(|| say(l, if people.is_some() { "nobody" } else { "none" }, &[]));
    let pc = say(
        l,
        if set.is_none() {
            "pc.file"
        } else if undone {
            "pc.todo"
        } else {
            "pc.done"
        },
        &[],
    );
    let now = say(l, "now", &[("check", &checked), ("people", &number(people)), ("rooms", &number(rooms)), ("pc", &pc), ("keeper", &kept)]);
    let pcs = crate::pcs::all(&ws.root).len();
    let now = if pcs > 1 { format!("{now}\n{}", say(l, "now.pcs", &[("n", &pcs.to_string())])) } else { now };
    let nightly = cfg.commit.schedule.as_ref().is_some_and(|c| c.enabled)
        || set.as_ref().is_some_and(|s| s.schedule.is_some())
        || crate::connect::record(&ws.root).is_ok_and(|r| r.is_some_and(|r| r.connections.iter().any(|c| c.nightly.is_some())))
        || commits_daily(ws);
    Ok(format!("{now}\n\n{}", next_text(l, next(!errors.is_empty(), undone, offers_interview(cfg, g), people, rooms, nightly))))
}

fn errors_text(l: &str, n: usize, first: &str) -> String {
    let first: String = first.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_CHARS).collect();
    say(l, "check.errors", &[("n", &n.to_string()), ("first", &first)])
}

fn next_text(l: &str, topic: Option<&str>) -> String {
    match topic {
        None => say(l, "next.done", &[]),
        Some(t) => {
            let how = format!("`workspace_guide(topic=\"{t}\")`, `seogo guide {t}`");
            say(l, "next", &[("next", &say(l, &format!("next.{t}"), &[])), ("topic", t), ("how", &how)])
        }
    }
}

/// Whether another job commits: `seogo commit` ran on two days of the last
/// week. seogo does not see a job of the system or of the agent's program.
fn commits_daily(ws: &Workspace) -> bool {
    let from = util::rfc3339_days_ago(7);
    let runs = crate::runs::read(&ws.root).unwrap_or_default();
    let days: std::collections::BTreeSet<&str> =
        runs.iter().filter(|r| r["cmd"] == "commit").filter_map(|r| r["time"].as_str()).filter(|t| *t >= from.as_str()).filter_map(|t| t.get(..10)).collect();
    days.len() >= 2
}

/// What the line that offers the first interview names.
const INTERVIEW: &str = "workspace_guide(topic=\"interview\"";

/// Whether the user has set this folder up already, by the interview or on another way: something is
/// written about its world, or it has more rooms than the first one.
pub(crate) fn is_settled(cfg: &Config, g: &Graph) -> bool {
    room_type(cfg).is_some_and(|t| working(cfg, g, t) > 1) || !facts(cfg, g, &[&World::of(cfg, g).owner]).is_empty()
}

/// The document of a room without the line that `seogo init` wrote to offer the first interview, once
/// the folder [`is_settled`]. The file keeps it: it is the user's.
pub(crate) fn without_offer(cfg: &Config, g: &Graph, text: String) -> String {
    let offer = |l: &str| l.starts_with("- ") && l.contains(INTERVIEW) && l.contains("node_update(type=\"room\"");
    if !text.lines().any(offer) || !is_settled(cfg, g) {
        return text;
    }
    text.split_inclusive('\n').filter(|l| !offer(l)).collect()
}

/// Whether a room still offers the first interview: its document names the
/// topic. Whoever did it or did not want it removed that line.
fn offers_interview(cfg: &Config, g: &Graph) -> bool {
    cfg.write.enabled
        && !is_settled(cfg, g)
        && room_type(cfg).is_some_and(|t| g.of_type(&t.name).any(|(_, n)| persona::working(cfg, n) && n.docs.iter().any(|d| d.text().contains(INTERVIEW))))
}

/// The topic that comes next. One person is the one seogo came with; one room
/// is enough to begin with, and more are the user's wish.
pub fn next(errors: bool, undone: bool, interview: bool, people: Option<usize>, rooms: Option<usize>, nightly: bool) -> Option<&'static str> {
    if errors {
        Some("check")
    } else if undone {
        Some("connect")
    } else if interview {
        Some("interview")
    } else if people.is_some_and(|n| n <= 1) {
        Some("person")
    } else if rooms == Some(0) {
        Some("room")
    } else if !nightly {
        Some("nightly")
    } else {
        None
    }
}

fn working(cfg: &Config, g: &Graph, t: &TypeDef) -> usize {
    g.of_type(&t.name).filter(|(_, n)| persona::working(cfg, n)).count()
}

/// The files a type is read from.
fn files_of(t: &TypeDef) -> String {
    let mut at: Vec<String> = Vec::new();
    for s in &t.sources {
        match s {
            SourceDef::Files { pattern, .. } | SourceDef::Dirs { pattern, .. } => at.extend(pattern.list()),
            SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => at.push(path.clone()),
            SourceDef::Events(e) => at.push(e.path.clone()),
            SourceDef::Inline { .. } => at.push("seogo.toml".into()),
        }
    }
    quoted(at)
}

fn quoted(list: impl IntoIterator<Item = String>) -> String {
    list.into_iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ")
}

/// Where everything is, with the paths of this workspace.
fn places(ws: &Workspace, l: &str) -> Result<String, String> {
    let cfg = ws.config()?;
    let mut lines: Vec<String> = cfg.types.iter().map(|t| say(l, "where.type", &[("type", &t.name), ("where", &files_of(t))])).collect();
    let mut add = |part: &str, at: Vec<String>| lines.push(say(l, part, &[("where", &quoted(at))]));
    if let Some(m) = &cfg.memory {
        add("where.memory", vec![m.path.clone()]);
    }
    if let Some(w) = &cfg.wiki {
        add("where.wiki", w.pages.list());
    }
    if let Some(r) = &cfg.resources {
        add("where.resources", vec![r.registry.clone()]);
    }
    let config = ws.config_path.strip_prefix(&ws.root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| util::display_path(&ws.config_path));
    add("where.config", vec![config]);
    Ok(say(l, "where", &[("root", &util::display_path(&ws.root)), ("places", &lines.join("\n"))]))
}

/// The cases of the bundles that prepare a room, and of those they wrap.
pub(crate) fn room_cases(cfg: &Config) -> Vec<&CaseDef> {
    let mut out = Vec::new();
    for b in persona::bundles_of(cfg, &persona::people_types(cfg)) {
        let mut cur = Some(b);
        // no longer than there are bundles, should they wrap each other
        for _ in 0..cfg.bundles.len() {
            let Some(b) = cur else { break };
            out.extend(&b.cases);
            cur = cfg.bundles.iter().find(|o| b.wrap.as_ref() == Some(&o.name));
        }
    }
    out
}

/// How to put somebody into a room, when a field of the person says where they are.
fn members(cfg: &Config, l: &str) -> String {
    let (Some(p), Some(r)) = (person_type(cfg), room_type(cfg)) else { return say(l, "no-type", &[]) };
    let write = |t: &TypeDef| {
        let log = t.sources.iter().rev().find_map(|s| if let SourceDef::Events(e) = s { e.write.clone() } else { None });
        log.filter(|_| cfg.write.enabled)
    };
    let named = cfg.relations.iter().find_map(|rel| match rel {
        RelationDef::Field { from, to, field, .. } if *from == p.name && *to == r.name => Some(field),
        _ => None,
    });
    let (Some(field), Some(w)) = (named, write(p)) else {
        return say(l, "members.by-hand", &[("where", &format!("{}, {}", files_of(p), files_of(r)))]);
    };
    let how = say(l, if w.fields.get(field).is_some_and(|f| f.list) { "members.list" } else { "members.one" }, &[]);
    let first = match room_cases(cfg).iter().find_map(|c| c.lead_from.as_deref()).filter(|_| write(r).is_some()) {
        Some(f) => say(l, "members.first", &[("first", f)]),
        None => say(l, "members.first-none", &[]),
    };
    say(l, "members", &[("type", &p.name), ("field", field), ("how", &how), ("first", &first)])
}

/// The type that holds the rules of the rooms, and how to change the text of one.
fn rule_type<'a>(cfg: &'a Config, cases: &[&CaseDef], l: &str) -> (Option<&'a TypeDef>, String) {
    let of = |c: &&CaseDef| !c.rules.is_empty() || c.rules_from.is_some();
    let ty = cases.iter().copied().find(of).and_then(|c| cfg.types.iter().find(|t| t.name == c.rule_type));
    let docs = ty.and_then(|t| cfg.write.docs.get(&t.name)).filter(|d| cfg.write.enabled && !d.is_empty());
    let how = match (ty, docs) {
        (Some(t), Some(d)) => say(l, "rules.tool", &[("type", &t.name), ("docs", &quoted(d.clone()))]),
        (Some(t), None) => say(l, "rules.file", &[("where", &files_of(t))]),
        _ => String::new(),
    };
    (ty, how)
}

/// Where rules are the sections of a file, a heading needs an id of its own to
/// be found by the name that `rules` has for it.
fn anchor(l: &str, t: &TypeDef, name: &str) -> String {
    let sections = t.sources.iter().any(|s| matches!(s, SourceDef::Sections { .. }));
    if sections { format!(" {}", say(l, "rules.anchor", &[("id", &format!("{{#{name}}}"))])) } else { String::new() }
}

/// What people do when they are asked something about themselves that is not
/// written down: the rule of this folder, and the texts `seogo init` has for it.
fn personal(ws: &Workspace, l: &str) -> Result<String, String> {
    const NAME: &str = "personal";
    let s = ws.snapshot()?;
    let (ty, how) = rule_type(&s.cfg, &room_cases(&s.cfg), l);
    let there = ty.is_some_and(|t| s.graph.node(&t.name, NAME).is_some());
    let now = say(l, if there { "personal.there" } else { "personal.missing" }, &[("name", NAME)]);
    let how = match ty {
        Some(_) if there => say(l, "personal.change", &[("name", NAME), ("how", &how)]),
        Some(t) => say(l, "personal.add", &[("where", &files_of(t)), ("anchor", &anchor(l, t, NAME))]),
        None => say(l, "personal.no-rules", &[]),
    };
    let kept = remembers(&s.cfg);
    let texts: Vec<String> = crate::starter::personal_rules(l, kept)
        .iter()
        .map(|(answer, text)| format!("`{answer}`:\n\n```markdown\n{}\n{}\n```", text.trim_end(), crate::starter::CHOSEN))
        .collect();
    let memories = say(l, if kept { "personal.kept" } else { "personal.not-kept" }, &[]);
    Ok(say(l, "personal", &[("now", &now), ("how", &how), ("memories", &memories), ("texts", &texts.join("\n\n"))]))
}

/// The private owner people write to, and whether the rule `world` says so already.
fn private_owner(cfg: &Config, g: &Graph) -> Option<(String, bool)> {
    let owner = crate::private::owners(cfg).into_iter().find(|o| cfg.memory.iter().flat_map(|m| &m.owner_types).any(|t| g.node(t, o).is_some()))?;
    let told = rule_type(cfg, &room_cases(cfg), "").0.is_some_and(|t| g.of_type(&t.name).any(|(_, n)| n.docs.iter().any(|d| d.text().contains(&owner))));
    Some((owner, told))
}

/// What stays on this PC: where it is written, and the rule for it.
fn private(ws: &Workspace, l: &str) -> Result<String, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let rule = World::of(cfg, g).rule;
    if !remembers(cfg) {
        return Ok(say(l, "memory.none", &[]));
    }
    let there = private_owner(cfg, g);
    let owner = there.as_ref().map_or(crate::starter::PRIVATE, |(o, _)| o);
    let now = say(l, if there.is_some() { "private.there" } else { "private.missing" }, &[("owner", owner), ("record", &crate::starter::private_record(l)?)]);
    let (ty, how) = rule_type(cfg, &room_cases(cfg), l);
    let how = match ty {
        _ if there.as_ref().is_some_and(|(_, told)| *told) => say(l, "private.told", &[]),
        Some(t) if g.node(&t.name, &rule).is_some() => say(l, "private.rule", &[("name", &rule), ("how", &how)]),
        _ => say(l, "private.no-rule", &[]),
    };
    let text = format!("```markdown\n{}\n```", crate::starter::private_rule(l, owner).trim_end());
    Ok(say(l, "private", &[("now", &now), ("how", &how), ("text", &text)]))
}

/// The worlds of the list, for a conversation that suggests one.
fn samples(l: &str) -> Result<String, String> {
    let line = |(i, w): (usize, crate::starter::Sample)| {
        let people: Vec<String> = w.people.iter().map(|p| format!("{} [{}] {} ({})", p.emoji, p.role, p.name, p.voice)).collect();
        let (n, facts, people) = ((i + 1).to_string(), w.facts.join(crate::starter::FACTS), people.join("; "));
        let values = [("n", n.as_str()), ("for", &w.suits), ("kind", &w.kind), ("name", &w.name), ("line", &w.line), ("facts", &facts), ("user", &w.user)];
        let more = [("call", w.call.as_str()), ("people", &people), ("room", &w.room.name), ("purpose", &w.room.purpose)];
        say(l, "world.sample", &[&values[..], &more[..]].concat())
    };
    Ok(crate::starter::worlds(l)?.into_iter().enumerate().map(line).collect::<Vec<_>>().join("\n"))
}

/// Who has the memories about the world and the user in this folder. `seogo init` calls them
/// `world` and `user`, and a person who sets it up may give other names.
struct World {
    /// Whether the world can have memories here.
    there: bool,
    owner: String,
    user: String,
    /// The rule about it, and the word in its text that the name of the world follows.
    rule: String,
    mark: String,
}

impl World {
    /// With other names than the usual ones it is told by the rule: that is the one that has
    /// agents read the memories of the world and the user.
    fn of(cfg: &Config, g: &Graph) -> World {
        const NAME: &str = "world";
        static OWNERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""owner":\s*\[([^\]]*)\]"#).unwrap());
        let types = || cfg.memory.iter().filter(|m| !m.read_only).flat_map(|m| &m.owner_types);
        let has = |id: &str| types().any(|t| g.node(t, id).is_some());
        let usual = |there: bool| World { there, owner: NAME.into(), user: "user".into(), rule: NAME.into(), mark: NAME.into() };
        if types().any(|t| t == NAME) && g.node(NAME, NAME).is_some() {
            return usual(true);
        }
        let hidden = crate::private::owners(cfg);
        let told = |n: &crate::graph::Node| {
            let text: String = n.docs.iter().map(|d| d.text().to_string() + "\n").collect();
            let ids: Vec<String> = OWNERS.captures(&text)?[1].split(',').map(|x| x.trim().trim_matches('"').to_string()).collect();
            let [owner, user] = <[String; 2]>::try_from(ids).ok().filter(|ids| ids.iter().all(|id| has(id) && !hidden.contains(id)))?;
            let mark = if text.contains(&format!("{owner}: ")) { owner.clone() } else { NAME.into() };
            Some(World { there: true, owner, user, rule: n.id.clone(), mark })
        };
        let rules = rule_type(cfg, &room_cases(cfg), "").0;
        rules.and_then(|t| g.of_type(&t.name).find_map(|(_, n)| told(n))).unwrap_or_else(|| usual(false))
    }

    /// Reads all that is known about the world and the user. (A value, because
    /// braces in a text of the guide are places to fill in.)
    fn look(&self) -> String {
        format!(r#"node_get(type="memory", filter={{"owner": ["{}", "{}"], "status": "active"}}, docs=["text"])"#, self.owner, self.user)
    }
}

/// How the world is written down here: the rule with its name and the memories.
fn world_steps(ws: &Workspace, l: &str) -> Result<String, String> {
    let s = ws.snapshot()?;
    let (cfg, w) = (&s.cfg, World::of(&s.cfg, &s.graph));
    if !w.there {
        return Ok(say(l, "world.missing", &[]));
    }
    let (ty, how) = rule_type(cfg, &room_cases(cfg), l);
    let named = [("name", w.rule.as_str()), ("mark", &w.mark)];
    let rule = match ty.filter(|t| s.graph.node(&t.name, &w.rule).is_some()) {
        Some(_) if cfg.write.enabled => format!("{} ", say(l, "world.rule", &[&named[..], &[("how", &how)]].concat())),
        Some(t) => format!("{} ", say(l, "world.rule-file", &[&named[..], &[("where", &files_of(t))]].concat())),
        None => String::new(),
    };
    Ok(say(l, "world.write", &[("rule", &rule), ("owner", &w.owner), ("user", &w.user)]).trim_end().to_string())
}

fn world(ws: &Workspace, l: &str) -> Result<String, String> {
    Ok(say(l, "world", &[("how", &world_steps(ws, l)?), ("samples", &samples(l)?)]))
}

/// The names of the people or rooms that are there, the first ones when there are many.
fn here(cfg: &Config, g: &Graph, kind: &str) -> String {
    const MOST: usize = 20;
    let names: Vec<&str> = g.of_type(kind).filter(|(_, n)| persona::working(cfg, n)).map(|(_, n)| n.label.as_str()).collect();
    let more = if names.len() > MOST { ", ..." } else { "" };
    let first: Vec<&str> = names.into_iter().take(MOST).collect();
    if first.is_empty() { String::new() } else { format!("{kind} {}{more}", first.join(", ")) }
}

/// What the memories of these owners say. About the world and the user: the same ones as [`World::look`].
fn facts(cfg: &Config, g: &Graph, owners: &[&str]) -> String {
    const MOST: usize = 30;
    let Some(kind) = cfg.memory.as_ref().map(|m| m.node_type.as_str()) else { return String::new() };
    let about = |n: &crate::graph::Node| owners.contains(&n.get_str("owner").as_str()) && n.get_str("status") == "active";
    let line = |n: &crate::graph::Node| {
        let text = n.docs.iter().find(|d| d.name == "text").map(|d| d.text()).unwrap_or_default();
        format!("\"{}\"", text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect::<String>())
    };
    let all: Vec<String> = g.of_type(kind).filter(|(_, n)| about(n)).map(|(_, n)| line(n)).collect();
    let more = if all.len() > MOST { ", ..." } else { "" };
    format!("{}{more}", all.into_iter().take(MOST).collect::<Vec<_>>().join(", "))
}

/// The questions of the first conversation, and in which order the answers are
/// written down. Where the tools may not write everything it says what is left.
fn interview(ws: &Workspace, l: &str) -> Result<String, String> {
    let cfg = ws.config()?;
    if !remembers(&cfg) {
        return Ok(say(l, "interview.closed", &[]));
    }
    let world = world_steps(ws, l)?;
    // where only memories can be written, only what becomes one is asked
    let (limit, replace, kind) = if cfg.write.enabled {
        (String::new(), format!("{}\n", say(l, "interview.replace", &[])), "")
    } else {
        (format!("{}\n\n", say(l, "interview.memory", &[])), String::new(), "-memory")
    };
    let s = ws.snapshot()?;
    let w = World::of(&s.cfg, &s.graph);
    let steps = say(l, &format!("interview.steps{kind}"), &[("world", &world), ("user", &w.user)]);
    // a list with the question in it gets it asked, whatever stands above the list
    let settled = !facts(&cfg, &s.graph, &[&w.owner]).is_empty();
    let question = say(l, &if settled { "interview.world-settled".to_string() } else { format!("interview.world{kind}") }, &[]);
    let private = match private_owner(&cfg, &s.graph) {
        Some((_, false)) => format!("\n{}", say(l, "interview.private", &[])),
        Some((_, true)) => format!("\n{}", say(l, "interview.private-settled", &[])),
        None => String::new(),
    };
    let personal = say(l, if personal_is_chosen(&cfg, &s.graph) { "interview.personal-settled" } else { "interview.personal" }, &[]);
    let questions = say(l, &format!("interview.questions{kind}"), &[("world", &question), ("personal", &personal), ("private", &private)]);
    // an offer at the end for those who have pictures, not one more question
    let pictures = if cfg.write.enabled && person_type(&cfg).is_some() {
        let any = std::fs::read_dir(ws.root.join("photos")).is_ok_and(|mut d| d.next().is_some());
        format!(" {}", say(l, if any { "interview.pictures-there" } else { "interview.pictures" }, &[]))
    } else {
        String::new()
    };
    let computers = connected(ws, &reaching()).map(|a| format!(" {}", on_computers(a, l, "offer"))).unwrap_or_default();
    let types = persona::people_types(&cfg).into_iter().chain(room_type(&cfg).map(|t| t.name.clone()));
    let here = types.map(|t| here(&cfg, &s.graph, &t)).filter(|x| !x.is_empty()).collect::<Vec<_>>().join("; ");
    let here = if here.is_empty() { "-".to_string() } else { here };
    let facts = match facts(&cfg, &s.graph, &[&w.owner, &w.user]) {
        f if f.is_empty() => say(l, "interview.no-facts", &[]),
        f => say(l, "interview.facts", &[("facts", &f)]),
    };
    // in the text, because a date alone would be the same for a second interview that day
    let stamp: String = util::now_rfc3339().chars().filter(char::is_ascii_digit).take(14).collect();
    let values = [
        ("limit", limit.as_str()),
        ("here", &here),
        ("facts", &facts),
        ("stamp", &stamp),
        ("look", &w.look()),
        ("rule", &w.rule),
        ("questions", &questions),
        ("replace", &replace),
        ("steps", &steps),
        ("samples", &samples(l)?),
        ("pictures", &pictures),
        ("computers", &computers),
    ];
    Ok(say(l, "interview", &values))
}

/// Whether the user chose already what people say about personal details that nobody wrote down: the
/// rule says so, or it is another one than `seogo init` writes when nobody was asked.
fn personal_is_chosen(cfg: &Config, g: &crate::graph::Graph) -> bool {
    let (ty, _) = rule_type(cfg, &room_cases(cfg), "en");
    let Some(i) = ty.and_then(|t| g.node(&t.name, "personal")) else { return false };
    let text: String = g.nodes[i].docs.iter().map(|d| d.text().to_string()).collect();
    let same = |a: &str, b: &str| a.split_whitespace().eq(b.split_whitespace());
    // (writing may have been turned on since)
    let usual = |l: &str| {
        let all = [true, false].into_iter().flat_map(|remembers| crate::starter::personal_rules(l, remembers));
        all.into_iter().any(|(answer, t)| answer == "unknown" && same(t, &text))
    };
    text.contains(crate::starter::CHOSEN) || !(text.trim().is_empty() || crate::starter::languages().any(usual))
}

/// How to change what one person, one room or every room goes by.
fn rules(ws: &Workspace, l: &str) -> Result<String, String> {
    let cfg = ws.config()?;
    let cases = room_cases(&cfg);
    let (ty, how) = rule_type(&cfg, &cases, l);
    let every: std::collections::BTreeSet<String> = cases.iter().flat_map(|c| c.rules.iter().cloned()).collect();
    let common = if every.is_empty() { say(l, "rules.common-none", &[]) } else { say(l, "rules.common", &[("names", &quoted(every.clone())), ("how", &how)]) };
    let attached = match (cases.iter().find_map(|c| c.rules_from.as_deref()), ty) {
        (Some(field), Some(t)) => {
            let s = ws.snapshot()?;
            let names = quoted(s.graph.of_type(&t.name).map(|(_, n)| n.id.clone()).filter(|id| !every.contains(id)));
            let room = room_type(&cfg);
            let tool = cfg.write.enabled && room.and_then(log_of).is_some_and(|e| e.write.is_some());
            let at = room.map(files_of).unwrap_or_default();
            say(l, if tool { "rules.attached" } else { "rules.attached-file" }, &[("field", field), ("names", &names), ("where", &at)])
        }
        _ => say(l, "rules.attached-none", &[]),
    };
    let person = person_type(&cfg);
    let tool = person.is_some_and(|t| cfg.write.enabled && cfg.write.docs.get(&t.name).is_some_and(|d| !d.is_empty()));
    let person = say(l, if tool { "rules.person" } else { "rules.person-file" }, &[("where", &person.map(files_of).unwrap_or_default())]);
    let new = match ty {
        Some(t) => say(l, "rules.new", &[("where", &files_of(t)), ("anchor", &anchor(l, t, "<id>"))]),
        None => say(l, "personal.no-rules", &[]),
    };
    Ok(say(l, "rules", &[("person", &person), ("common", &common), ("attached", &attached), ("new", &new)]))
}

/// The faces above the answers: how it is now, and how to turn them off and on.
fn faces(ws: &Workspace, l: &str) -> Result<String, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let (Some(t), Some(room)) = (person_type(cfg), room_type(cfg)) else { return Ok(say(l, "no-type", &[])) };
    let cases = room_cases(cfg);
    let (ty, how) = rule_type(cfg, &cases, l);
    let every: std::collections::BTreeSet<&String> = cases.iter().flat_map(|c| &c.rules).collect();
    let texts =
        |id: &str| ty.and_then(|t| g.node(&t.name, id)).map(|i| g.nodes[i].docs.iter().map(|d| d.text().to_string()).collect::<String>()).unwrap_or_default();
    // (the order of the list: `common` comes before the others in a new folder)
    let with_mark = |mark: &str| every.iter().find(|id| texts(id).contains(mark));
    // all of them are in the card, and there one that says no counts
    let on = crate::faces::wanted(&every.iter().map(|id| texts(id)).collect::<String>(), "");
    let marked = with_mark(crate::faces::OFF).or_else(|| with_mark(crate::faces::MARK));
    let rule = marked.or_else(|| every.iter().find(|id| ***id == "common")).or(every.first()).map(|id| id.to_string());
    // (the card reads the one document of the room that its bundle names)
    let mut bundle = persona::bundles_of(cfg, &persona::people_types(cfg)).into_iter().find(|b| b.target == room.name);
    for _ in 0..cfg.bundles.len() {
        // (one that wraps another has the rules, and the inner one the room)
        let inner = bundle.and_then(|b| cfg.bundles.iter().find(|o| b.wrap.as_ref() == Some(&o.name)));
        bundle = inner.or(bundle);
    }
    let said = |n: &crate::graph::Node| {
        let case = crate::bundle::pick_case(bundle?, n).ok()?;
        Some(n.doc(&case.target_doc)?.text().to_string())
    };
    let differ: Vec<String> = g
        .of_type(&room.name)
        .filter(|(_, n)| persona::working(cfg, n))
        .filter_map(|(i, n)| Some((i, said(n)?)))
        .filter_map(|(i, text)| {
            let about = |marks: [&str; 2], on: bool, what: &str| {
                marks.iter().any(|m| text.contains(m)).then(|| say(l, &format!("faces.{what}{}", if on { "on" } else { "off" }), &[]))
            };
            let faces = about([crate::faces::MARK, crate::faces::OFF], crate::faces::wanted("", &text), "");
            // (without faces there are none, whatever is said of them)
            let none = text.contains(crate::faces::OFF);
            let expressions = about([crate::faces::EXPRESSIONS, crate::faces::NO_EXPRESSIONS], crate::faces::expressions_wanted("", &text), "expressions-");
            let says: Vec<String> = faces.into_iter().chain(expressions.filter(|_| !none)).collect();
            (!says.is_empty()).then(|| format!("{}: {}", persona::names(g, &[i]), says.join(", ")))
        })
        .collect();
    let pictures = crate::faces::Pictures::new(&ws.root, cfg, g);
    let has = |n: &crate::graph::Node| pictures.of(n).is_some_and(|rel| crate::faces::file(&ws.root, &rel).is_some());
    let with = g.of_type(&t.name).filter(|(_, n)| persona::working(cfg, n) && has(n)).count();
    let of_all = crate::faces::expressions(cfg, g);
    let some = g.of_type(&t.name).filter(|(_, n)| persona::working(cfg, n) && has(n) && of_all.contains_key(&(n.ty.clone(), n.id.clone()))).count();
    let expressions = match with_mark(crate::faces::NO_EXPRESSIONS) {
        Some(id) => say(l, "faces.expressions-rule", &[("name", id)]),
        None if on => say(l, "faces.expressions-on", &[]),
        None => say(l, "faces.expressions-where", &[]),
    };
    let tool = cfg.write.enabled && cfg.write.docs.get(&room.name).is_some_and(|d| !d.is_empty());
    let of_room = if tool {
        say(l, "rules.tool", &[("type", &room.name), ("docs", &quoted(cfg.write.docs[&room.name].clone()))])
    } else {
        say(l, "rules.file", &[("where", &files_of(room))])
    };
    let every_room = match &rule {
        Some(id) => say(l, "faces.rule", &[("name", id), ("how", &how)]),
        None => say(l, "faces.no-rule", &[]),
    };
    let differ = if differ.is_empty() { "-".to_string() } else { differ.join("; ") };
    Ok(say(
        l,
        "faces",
        &[
            ("now", &say(l, if on { "faces.on" } else { "faces.off" }, &[])),
            ("differ", &differ),
            ("n", &with.to_string()),
            ("every", &every_room),
            ("room", &of_room),
            ("mark", crate::faces::MARK),
            ("nomark", crate::faces::OFF),
            ("expressions", &expressions),
            ("some", &some.to_string()),
            ("expr", crate::faces::EXPRESSIONS),
            ("noexpr", crate::faces::NO_EXPRESSIONS),
        ],
    ))
}

/// The keeper's label, when somebody is chosen and works now.
fn keeper_name(cfg: &Config, g: &Graph) -> Option<String> {
    persona::keeper(cfg, g)?.ok().map(|i| persona::names(g, &[i]))
}

fn keeper(ws: &Workspace, l: &str) -> Result<String, String> {
    let s = ws.snapshot()?;
    let now = match keeper_name(&s.cfg, &s.graph) {
        Some(name) => say(l, "keeper.is", &[("name", &name)]),
        None => say(l, "keeper.nobody", &[]),
    };
    let tool = s.cfg.write.enabled && s.cfg.permissions.roles.iter().any(|r| r.groups.iter().any(|g| g == crate::perms::WORKSPACE));
    let how = say(l, if tool { "keeper.tool" } else { "keeper.file" }, &[]);
    Ok(say(l, "keeper", &[("now", &now), ("how", &how)]))
}

/// How many people or files a list names.
const NAMED: usize = 5;

/// The kind of file that is the picture of one of these people.
pub(crate) fn portrait<'a>(cfg: &'a Config, person: &str) -> Option<&'a ResourceKind> {
    Pictures::new(cfg, person).portrait
}

/// The kind of file that is an expression of one of these people.
pub(crate) fn expression<'a>(cfg: &'a Config, person: &str) -> Option<&'a ResourceKind> {
    Pictures::new(cfg, person).expression
}

/// The entry of `kinds` for expressions. A folder works without it, so where only this one is not there it is an offer.
const EXPRESSIONS: &str =
    r#"{ name = "expression", mode = "copy", store = "{_path}/expression/{file}", owner_types = ["{type}"], fields = ["expression"], local_only = false }"#;

/// The kinds of files that hold the pictures of people.
pub(crate) struct Pictures<'a> {
    pub portrait: Option<&'a ResourceKind>,
    pub reference: Option<&'a ResourceKind>,
    pub photo: Option<&'a ResourceKind>,
    pub expression: Option<&'a ResourceKind>,
}

impl Pictures<'_> {
    pub fn new<'a>(cfg: &'a Config, person: &str) -> Pictures<'a> {
        let kinds = || {
            let all = cfg.resources.iter().flat_map(|r| &r.kinds);
            all.filter(|k| k.owner_types.is_empty() || k.owner_types.iter().any(|t| t == person))
        };
        // one that says it comes before one that is only called so
        let find = |what: &str| kinds().filter(|k| k.is_for(what)).max_by_key(|k| k.used_for.is_some());
        Pictures {
            portrait: find("portrait").or_else(|| kinds().find(|k| k.single && k.used_for.is_none())),
            reference: find("reference"),
            photo: find("photo"),
            expression: find(ResourceKind::EXPRESSION),
        }
    }

    /// The entries of `kinds` that are not there. `taken`: the name for expressions is.
    fn missing(&self, taken: bool) -> Vec<&'static str> {
        let entries = [
            (
                self.portrait,
                r#"{ name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["{type}"], single = true, local_only = false }"#,
            ),
            (self.reference, r#"{ name = "reference", mode = "copy", store = "{_path}/reference/{file}", owner_types = ["{type}"], local_only = false }"#),
            (self.photo, r#"{ name = "photo", mode = "link", store = "photos/{_name}/{file}", owner_types = ["{type}"], fields = ["scene"] }"#),
        ];
        let mut all: Vec<&str> = entries.into_iter().filter(|(k, _)| k.is_none()).map(|(_, text)| text).collect();
        // (with the others, and alone only an offer)
        if !all.is_empty() && self.expression.is_none() && !taken {
            all.insert(all.len() - usize::from(self.photo.is_none()), EXPRESSIONS);
        }
        all
    }
}

/// The argument of `resource_register` that takes a file of this kind.
fn argument(k: &ResourceKind) -> String {
    if k.mode == "copy" { "source" } else { "path" }.into()
}

/// The pictures of people: what is there, by the registry and the folder, the
/// one thing to do next, and how. What was skipped is not written down.
fn photos(ws: &Workspace, l: &str) -> Result<String, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let Some(t) = person_type(cfg) else { return Ok(say(l, "no-type", &[])) };
    let kinds = Pictures::new(cfg, &t.name);
    let taken = cfg.resources.iter().flat_map(|r| &r.kinds).any(|k| k.name == ResourceKind::EXPRESSION);
    let missing = kinds.missing(taken);
    if !missing.is_empty() {
        let lines: Vec<String> = missing.iter().map(|m| format!("  {},", m.replace("{type}", &t.name))).collect();
        let there = quoted(cfg.resources.iter().flat_map(|r| r.kinds.iter().map(|k| k.name.clone()).chain(r.catalogs.iter().map(|c| c.name.clone()))));
        let there = if there.is_empty() { "-".into() } else { there };
        let off = if cfg.write.enabled { String::new() } else { format!("\n\n{}", say(l, "photos.off-too", &[])) };
        return Ok(say(l, "photos.settings", &[("kinds", &lines.join("\n")), ("there", &there), ("off", &off)]));
    }
    let (Some(rc), Some(portrait), Some(reference), Some(photo)) = (&cfg.resources, kinds.portrait, kinds.reference, kinds.photo) else {
        return Ok(say(l, "no-type", &[]));
    };

    let files: Vec<_> = g.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") == "active" && n.get_str("owner_type") == t.name).collect();
    let owners =
        |k: &ResourceKind| -> std::collections::HashSet<String> { files.iter().filter(|n| n.get_str("kind") == k.name).map(|n| n.get_str("owner")).collect() };
    let people: Vec<usize> = g.of_type(&t.name).filter(|(_, n)| persona::working(cfg, n)).map(|(i, _)| i).collect();
    let without = |k: &ResourceKind| -> Vec<usize> {
        let have = owners(k);
        people.iter().copied().filter(|i| !have.contains(&g.nodes[*i].id)).collect()
    };
    let (no_portrait, no_reference) = (without(portrait), without(reference));
    let some = |list: Vec<String>, n: usize| {
        let names = list.join(", ");
        if n > list.len() { say(l, "photos.more", &[("names", &names), ("n", &(n - list.len()).to_string())]) } else { names }
    };
    let names = |list: &[usize]| some(list.iter().take(NAMED).map(|i| persona::names(g, &[*i]).trim().to_string()).collect(), list.len());
    let have = |list: &[usize]| match list {
        [] => say(l, "photos.all", &[]),
        _ => say(l, "photos.without", &[("n", &(people.len() - list.len()).to_string()), ("of", &people.len().to_string()), ("names", &names(list))]),
    };
    let mut now = vec![("photos.portraits", have(&no_portrait)), ("photos.references", have(&no_reference))];
    let extra = files.iter().filter(|n| n.get_str("kind") == photo.name).count();
    now.push(("photos.extra", say(l, "photos.count", &[("n", &extra.to_string()), ("people", &owners(photo).len().to_string())])));
    if let Some(k) = kinds.expression {
        let n = files.iter().filter(|n| n.get_str("kind") == k.name).count();
        now.push(("photos.expressions", say(l, "photos.count", &[("n", &n.to_string()), ("people", &owners(k).len().to_string())])));
    }
    let gone: Vec<String> = files.iter().map(|n| n.get_str("path")).filter(|p| !ws.is_file(p)).collect();
    if !gone.is_empty() {
        now.push(("photos.gone", some(gone.iter().take(3).cloned().collect(), gone.len())));
    }
    let registered: Vec<String> = files.iter().filter(|n| n.get_str("kind") == photo.name).map(|n| n.get_str("path")).collect();
    let places = places::of(&s, ws, &registered.iter().map(String::as_str).collect::<Vec<_>>());
    let place = match &places.put {
        Place::Shared(above) if above.is_empty() => say(l, "photos.place", &[]),
        Place::Shared(above) => format!("{above}/{}", say(l, "photos.place", &[])),
        Place::Own(above, name) => format!("{above}/{}/{name}", say(l, "photos.place-own", &[])).trim_start_matches('/').to_string(),
    };
    let waiting = resources::waiting(ws, &s, rc, photo, &places.folders);
    for w in waiting.iter().take(NAMED) {
        let (n, size) = (w.count.to_string(), util::size_text(w.bytes));
        now.push(("photos.waiting", say(l, "photos.folder", &[("folder", &w.folder), ("n", &n), ("size", &size), ("names", &some(w.first.clone(), w.count))])));
    }
    if waiting.len() > NAMED {
        let rest = &waiting[NAMED..];
        let n = rest.iter().map(|w| w.count).sum::<usize>().to_string();
        now.push(("photos.waiting", say(l, "photos.folders", &[("folders", &rest.len().to_string()), ("n", &n)])));
    }
    let in_git = crate::git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    let found = if in_git { crate::ingit::found(&s, ws) } else { Default::default() };
    now.extend(found.wrong.iter().chain(&found.told).map(|w| ("photos.git-wrong", w.clone())));
    // the user does it in a terminal, at any time: no step waits for it
    now.extend(found.waits.map(|(_, n)| ("photos.git-wrong", say(l, "photos.git-apply", &[("n", &n.to_string())]))));
    let now: Vec<String> = now.iter().map(|(part, v)| say(l, part, &[("value", v)])).collect();

    let first = |list: &[usize]| list.first().map(|i| persona::names(g, &[*i]).trim().to_string()).unwrap_or_default();
    let next = if !cfg.write.enabled {
        say(l, "photos.off", &[])
    } else if !found.wrong.is_empty() {
        say(l, "photos.next-git", &[])
    } else if !no_portrait.is_empty() {
        say(l, "photos.next-portrait", &[("name", &first(&no_portrait))])
    } else if !waiting.is_empty() && extra == 0 {
        say(l, "photos.next-extra", &[])
    } else if !no_reference.is_empty() {
        say(l, "photos.next-reference", &[("name", &first(&no_reference))])
    } else if !waiting.is_empty() {
        say(l, "photos.next-extra", &[])
    } else {
        say(l, "photos.next-done", &[])
    };
    let git = match photo.local_only {
        _ if !in_git => "photos.no-git",
        None => "photos.git-ask",
        Some(true) => "photos.git-out",
        Some(false) => "photos.git-in",
    };
    let mut rules: Vec<String> = places.rules.iter().map(|p| format!("`path = \"{p}\"`")).collect();
    let by_kind = rules.is_empty();
    if by_kind {
        rules.push(format!("`kind = \"{}\"`", photo.name));
    }
    let again = if by_kind { say(l, "photos.git-kind", &[]) } else { String::new() };
    let dir = places.folders.first().cloned().unwrap_or_else(|| ".".into());
    let git = say(l, git, &[("rules", &rules.join(", ")), ("again", &again), ("photo", &photo.name), ("dir", &dir)]);
    let face = if in_git && portrait.local_only != Some(true) { format!(" {}", say(l, "photos.portrait-git", &[])) } else { String::new() };
    let mut lists = quoted(rc.catalogs.iter().map(|c| c.name.clone()));
    if !lists.is_empty() {
        lists = format!("\n{}", say(l, "photos.import", &[("lists", &lists), ("photo", &photo.name)]));
    }
    let keep = if crate::keep::takes(photo) {
        say(l, "photos.keep", &[("photo", &photo.name)])
    } else {
        // the folders of the others, or the number where nobody has a folder
        let who = if people.iter().all(|i| g.nodes[*i].fields.contains_key("_name")) { "{_name}" } else { "{id}" };
        let store = match &places.put {
            Place::Shared(above) if above.is_empty() => format!("photos/{who}/{{file}}"),
            Place::Shared(above) => format!("{above}/{who}/{{file}}"),
            Place::Own(_, name) => format!("{{_path}}/{name}/{{file}}"),
        };
        say(l, "photos.keep-off", &[("photo", &photo.name), ("store", &store)])
    };
    // (where an SVG would stay one, nobody is told to draw)
    let can_draw = crate::keep::draws(cfg, portrait) || crate::keep::takes(portrait);
    let draw = if can_draw { format!("{}\n", say(l, "photos.draw", &[])) } else { String::new() };
    let expression = match kinds.expression {
        Some(k) => {
            let drawn = if can_draw { format!(" {}", say(l, "photos.expression-drawn", &[])) } else { String::new() };
            say(l, "photos.expression", &[("expression", &k.name), ("drawn", &drawn)])
        }
        // (by something else: then there is nothing to offer)
        None if taken => String::new(),
        None => say(l, "photos.expression-none", &[("kind", &EXPRESSIONS.replace("{type}", &t.name))]),
    };
    let expression = if expression.is_empty() { expression } else { format!("\n\n{expression}") };
    let values = [
        ("now", now.join("\n")),
        ("next", next),
        ("keep", keep),
        ("draw", draw),
        ("expressions", expression),
        ("place", place),
        ("face", face),
        ("portrait", portrait.name.clone()),
        ("reference", reference.name.clone()),
        ("photo", photo.name.clone()),
        ("portraitarg", argument(portrait)),
        ("referencearg", argument(reference)),
        ("git", git),
        ("lists", lists),
        ("thumbs", "{dir}/thumbs/{stem}.webp".into()),
    ];
    Ok(say(l, "photos", &values.each_ref().map(|(k, v)| (*k, v.as_str()))))
}

/// How to add a node, with the fields and documents this workspace asks for.
fn create(cfg: &Config, l: &str, topic: &str) -> String {
    let Some(t) = (if topic == "person" { person_type(cfg) } else { room_type(cfg) }) else {
        return say(l, "no-type", &[]);
    };
    let Some((fields, docs)) = asked_for(cfg, t) else {
        // the questions are the same; what to call is not
        let by_hand = say(l, "by-hand", &[("type", &t.name), ("where", &files_of(t))]);
        let there = say(l, "as-there", &[]);
        return format!("{by_hand}\n\n{}", say(l, topic, &[("type", &t.name), ("fields", &there), ("docs", &there)]));
    };
    say(l, topic, &[("type", &t.name), ("fields", &fields), ("docs", &docs)])
}

/// The fields and the documents that `node_create` takes for this type. None: no tool makes one here.
pub(crate) fn asked_for(cfg: &Config, t: &TypeDef) -> Option<(String, String)> {
    let w = log_of(t).and_then(|e| e.write.as_ref()).filter(|_| cfg.write.enabled)?;
    let docs = cfg.write.docs.get(&t.name).map(Vec::as_slice).unwrap_or_default();
    // the required ones first, then the rest that may be given; seogo makes the
    // folder's name itself
    let made = |k: &String| w.required.contains(k) || w.folder_field.as_ref() == Some(k);
    let more = w.fields.keys().filter(|k| !made(k));
    let fields: Vec<String> = w
        .required
        .iter()
        .map(|k| (k, ""))
        .chain(more.map(|k| (k, "?")))
        .map(|(k, optional)| {
            let values = w.fields.get(k).map(|f| f.values.join(" | ")).filter(|v| !v.is_empty());
            values.map_or(format!("`{k}`{optional}"), |v| format!("`{k}`{optional} ({v})"))
        })
        .collect();
    let docs: Vec<String> = docs.iter().map(|d| format!("`{d}`")).collect();
    let docs = if docs.is_empty() { "-".to_string() } else { docs.join(", ") };
    Some((fields.join(", "), docs))
}

/// The event log of a type that the write tools add to.
fn log_of(t: &TypeDef) -> Option<&crate::config::EventsDef> {
    t.sources.iter().find_map(|s| match s {
        SourceDef::Events(e) => Some(&**e),
        _ => None,
    })
}

/// How to change, rest or end a node, by the tools or by hand.
fn change(cfg: &Config, l: &str, topic: &str, renamed: &str) -> String {
    let Some(t) = (if topic == "person" { person_type(cfg) } else { room_type(cfg) }) else { return String::new() };
    let log = log_of(t);
    if cfg.write.enabled && log.is_some_and(|e| e.write.is_some()) {
        return say(l, "change", &[("renamed", renamed)]);
    }
    let how = match log {
        Some(e) => {
            let ops = |list: &[String]| quoted(list.iter().take(1).cloned());
            let words: Vec<String> = [
                ("change.log-update", &e.update),
                ("change.log-suspend", &e.suspend),
                ("change.log-resume", &e.resume),
                ("change.log-end", &e.end),
                ("change.log-reopen", &e.reopen),
            ]
            .into_iter()
            .filter(|(_, list)| !list.is_empty())
            .map(|(part, list)| say(l, part, &[("op", &ops(list))]))
            .collect();
            let now = e.recorded.as_ref().map(|f| format!(" {}", say(l, "change.log-recorded", &[("field", f)]))).unwrap_or_default();
            say(l, "change.log", &[("file", &e.path), ("field", &e.op), ("ops", &words.join(", ")), ("recorded", &now)])
        }
        None => say(l, "change.files", &[]),
    };
    say(l, "change.by-hand", &[("where", &files_of(t)), ("how", &how), ("renamed", renamed)])
}
