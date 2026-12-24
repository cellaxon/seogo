//! How to set a workspace up in a conversation: `workspace_guide` and `seogo guide`.
//!
//! The steps are in `locales/guide.<language>.md` and so always fit this
//! version; a persona's own files only say to ask for them. seogo decides what
//! comes next ([`next`]), not the model. Nothing here changes anything.

use crate::config::{CaseDef, Config, RelationDef, ResourceKind, SourceDef, TypeDef};
use crate::graph::Graph;
use crate::store::Workspace;
use crate::{persona, resources, setup, tools, util};

/// (language, text): parts between `<!-- name -->` lines.
const TEXTS: &[(&str, &str)] = &[("en", include_str!("../locales/guide.en.md")), ("ko", include_str!("../locales/guide.ko.md"))];

/// What can be asked for.
pub const TOPICS: &[&str] = &[
    "about", "daily", "where", "check", "connect", "person", "room", "members", "rules", "memory", "personal", "photos", "keeper", "care", "nightly",
    "other-pc",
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
fn say(language: &str, part: &str, values: &[(&str, &str)]) -> String {
    let lines: Vec<&str> = text(language).lines().skip_while(|l| name(l) != Some(part)).skip(1).take_while(|l| name(l).is_none()).collect();
    util::render_template(lines.join("\n").trim(), |k| values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
}

/// The guide: with a topic how to do it, without one what is there and what to
/// do next. `asked`: a language, else that of `SEOGO_LANG`.
pub fn guide(ws: &Workspace, topic: Option<&str>, asked: Option<&str>) -> Result<String, String> {
    let set = std::env::var("SEOGO_LANG").ok();
    let l = crate::summary::text::language(asked.or(set.as_deref()));
    let start = say(l, "start", &[]);
    let Some(topic) = topic else {
        return Ok(format!("{start}\n\n{}\n\n{}\n", overview(ws, l)?, say(l, "topics", &[])));
    };
    if !TOPICS.contains(&topic) {
        return Err(format!("unknown topic {topic:?}; there are {}", TOPICS.join(", ")));
    }
    let body = match topic {
        "person" | "room" => {
            let renamed = say(l, &format!("change.{topic}"), &[]);
            let cfg = ws.config()?;
            format!("{}\n\n{}", create(&cfg, l, topic), change(&cfg, l, topic, &renamed))
        }
        "where" => places(ws, l)?,
        "members" => members(&*ws.config()?, l),
        "rules" => rules(ws, l)?,
        "memory" if !remembers(&*ws.config()?) => say(l, "memory.none", &[]),
        "personal" => personal(ws, l)?,
        "keeper" => keeper(ws, l)?,
        "photos" => photos(ws, l)?,
        "care" => say(l, "care", &[("version", env!("CARGO_PKG_VERSION"))]),
        t => say(l, t, &[]),
    };
    let room = if with_room(&*ws.config()?, topic) { format!("\n\n{}", say(l, "with-room", &[])) } else { String::new() };
    Ok(format!("{start}\n\n{body}{room}\n"))
}

/// Whether memories can be written here.
fn remembers(cfg: &Config) -> bool {
    cfg.memory.as_ref().is_some_and(|m| !m.read_only)
}

/// Whether the writes of this topic need the room and its token.
fn with_room(cfg: &Config, topic: &str) -> bool {
    let writes = match topic {
        "person" | "room" | "members" | "rules" | "keeper" | "photos" => cfg.write.enabled,
        "memory" => remembers(cfg),
        "personal" => cfg.write.enabled || remembers(cfg),
        _ => false,
    };
    writes && (cfg.permissions.require_room || !cfg.permissions.rooms.is_empty())
}

fn person_type(cfg: &Config) -> Option<&TypeDef> {
    let types = persona::people_types(cfg);
    cfg.types.iter().find(|t| types.contains(&t.name))
}

/// What the bundles that prepare a room are for.
fn room_type(cfg: &Config) -> Option<&TypeDef> {
    let targets: Vec<&str> = persona::bundles_of(cfg, &persona::people_types(cfg)).iter().map(|b| b.target.as_str()).collect();
    cfg.types.iter().find(|t| targets.contains(&t.name.as_str()))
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
    let nightly = cfg.commit.schedule.as_ref().is_some_and(|c| c.enabled)
        || set.as_ref().is_some_and(|s| s.schedule.is_some())
        || crate::connect::record(&ws.root).is_ok_and(|r| r.is_some_and(|r| r.connections.iter().any(|c| c.nightly.is_some())))
        || commits_daily(ws);
    Ok(format!("{now}\n\n{}", next_text(l, next(!errors.is_empty(), undone, people, rooms, nightly))))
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

/// The topic that comes next. One person is the one seogo came with; one room
/// is enough to begin with, and more are the user's wish.
pub fn next(errors: bool, undone: bool, people: Option<usize>, rooms: Option<usize>, nightly: bool) -> Option<&'static str> {
    if errors {
        Some("check")
    } else if undone {
        Some("connect")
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
fn room_cases(cfg: &Config) -> Vec<&CaseDef> {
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
        Some(t) => say(l, "personal.add", &[("where", &files_of(t))]),
        None => say(l, "personal.no-rules", &[]),
    };
    let kept = remembers(&s.cfg);
    let texts: Vec<String> =
        crate::starter::personal_rules(l, kept).iter().map(|(answer, text)| format!("`{answer}`:\n\n```markdown\n{}\n```", text.trim_end())).collect();
    let memories = say(l, if kept { "personal.kept" } else { "personal.not-kept" }, &[]);
    Ok(say(l, "personal", &[("now", &now), ("how", &how), ("memories", &memories), ("texts", &texts.join("\n\n"))]))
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
        Some(t) => say(l, "rules.new", &[("where", &files_of(t))]),
        None => say(l, "personal.no-rules", &[]),
    };
    Ok(say(l, "rules", &[("person", &person), ("common", &common), ("attached", &attached), ("new", &new)]))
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

/// The kinds of files that hold the pictures of people.
struct Pictures<'a> {
    portrait: Option<&'a ResourceKind>,
    reference: Option<&'a ResourceKind>,
    photo: Option<&'a ResourceKind>,
}

impl Pictures<'_> {
    fn new<'a>(cfg: &'a Config, person: &str) -> Pictures<'a> {
        let kinds = || {
            let all = cfg.resources.iter().flat_map(|r| &r.kinds);
            all.filter(|k| k.owner_types.is_empty() || k.owner_types.iter().any(|t| t == person))
        };
        Pictures {
            portrait: kinds().find(|k| k.single),
            reference: kinds().find(|k| k.name == "reference" && !k.single),
            photo: kinds().find(|k| k.name == "photo" && !k.single && k.mode == "link"),
        }
    }

    /// The entries of `kinds` that are not there.
    fn missing(&self) -> Vec<&'static str> {
        let entries = [
            (
                self.portrait,
                r#"{ name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["{type}"], single = true, local_only = false }"#,
            ),
            (self.reference, r#"{ name = "reference", mode = "copy", store = "{_path}/reference/{file}", owner_types = ["{type}"], local_only = false }"#),
            (self.photo, r#"{ name = "photo", mode = "link", owner_types = ["{type}"], fields = ["scene"] }"#),
        ];
        entries.into_iter().filter(|(k, _)| k.is_none()).map(|(_, text)| text).collect()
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
    let missing = kinds.missing();
    if !missing.is_empty() {
        let lines: Vec<String> = missing.iter().map(|m| format!("  {},", m.replace("{type}", &t.name))).collect();
        let there = quoted(cfg.resources.iter().flat_map(|r| r.kinds.iter().map(|k| k.name.clone()).chain(r.catalogs.iter().map(|c| c.name.clone()))));
        let there = if there.is_empty() { "-".into() } else { there };
        return Ok(say(l, "photos.settings", &[("kinds", &lines.join("\n")), ("there", &there)]));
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
    let gone: Vec<String> = files.iter().map(|n| n.get_str("path")).filter(|p| !ws.root.join(p).is_file()).collect();
    if !gone.is_empty() {
        now.push(("photos.gone", some(gone.iter().take(3).cloned().collect(), gone.len())));
    }
    let folder = resources::photo_folder(files.iter().filter(|n| n.get_str("kind") == photo.name).map(|n| n.get_str("path")));
    let waiting = resources::waiting(ws, &s, rc, &folder);
    for w in waiting.iter().take(NAMED) {
        let (n, size) = (w.count.to_string(), util::size_text(w.bytes));
        now.push(("photos.waiting", say(l, "photos.folder", &[("folder", &w.folder), ("n", &n), ("size", &size), ("names", &some(w.first.clone(), w.count))])));
    }
    let in_git = crate::git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    let (waits, wrong) = if in_git { crate::ingit::found(&s, &ws.root) } else { (None, Vec::new()) };
    now.extend(wrong.iter().map(|w| ("photos.git-wrong", w.clone())));
    // the user does it in a terminal, at any time: no step waits for it
    now.extend(waits.map(|(_, n)| ("photos.git-wrong", say(l, "photos.git-apply", &[("n", &n.to_string())]))));
    let now: Vec<String> = now.iter().map(|(part, v)| say(l, part, &[("value", v)])).collect();

    let first = |list: &[usize]| list.first().map(|i| persona::names(g, &[*i]).trim().to_string()).unwrap_or_default();
    let next = if !cfg.write.enabled {
        say(l, "photos.off", &[])
    } else if !wrong.is_empty() {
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
    let git = say(l, git, &[("folder", &folder), ("photo", &photo.name)]);
    let mut lists = quoted(rc.catalogs.iter().map(|c| c.name.clone()));
    if !lists.is_empty() {
        lists = format!("\n{}", say(l, "photos.import", &[("lists", &lists), ("photo", &photo.name)]));
    }
    let values = [
        ("now", now.join("\n")),
        ("next", next),
        ("folder", folder),
        ("portrait", portrait.name.clone()),
        ("reference", reference.name.clone()),
        ("photo", photo.name.clone()),
        ("portrait_file", argument(portrait)),
        ("reference_file", argument(reference)),
        ("git", git),
        ("lists", lists),
    ];
    Ok(say(l, "photos", &values.each_ref().map(|(k, v)| (*k, v.as_str()))))
}

/// How to add a node, with the fields and documents this workspace asks for.
fn create(cfg: &Config, l: &str, topic: &str) -> String {
    let Some(t) = (if topic == "person" { person_type(cfg) } else { room_type(cfg) }) else {
        return say(l, "no-type", &[]);
    };
    let write = t.sources.iter().find_map(|s| match s {
        SourceDef::Events(e) => e.write.as_ref(),
        _ => None,
    });
    let docs = cfg.write.docs.get(&t.name).map(Vec::as_slice).unwrap_or_default();
    let Some(w) = write.filter(|_| cfg.write.enabled) else {
        // the questions are the same; what to call is not
        let by_hand = say(l, "by-hand", &[("type", &t.name), ("where", &files_of(t))]);
        let there = say(l, "as-there", &[]);
        return format!("{by_hand}\n\n{}", say(l, topic, &[("type", &t.name), ("fields", &there), ("docs", &there)]));
    };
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
    say(l, topic, &[("type", &t.name), ("fields", &fields.join(", ")), ("docs", &docs)])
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
            let words: Vec<String> = [("change.log-update", &e.update), ("change.log-suspend", &e.suspend), ("change.log-end", &e.end)]
                .into_iter()
                .filter(|(_, list)| !list.is_empty())
                .map(|(part, list)| say(l, part, &[("op", &ops(list))]))
                .collect();
            say(l, "change.log", &[("file", &e.path), ("field", &e.op), ("ops", &words.join(", "))])
        }
        None => say(l, "change.files", &[]),
    };
    say(l, "change.by-hand", &[("where", &files_of(t)), ("how", &how), ("renamed", renamed)])
}
