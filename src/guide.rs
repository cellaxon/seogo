//! How to set a workspace up in a conversation: `workspace_guide` and `seogo guide`.
//!
//! The steps are in `locales/guide.<language>.md` and so always fit this
//! version; a persona's own files only say to ask for them. seogo decides what
//! comes next ([`next`]), not the model. Nothing here changes anything.

use crate::config::{Config, SourceDef, TypeDef};
use crate::graph::Graph;
use crate::store::Workspace;
use crate::{persona, setup, tools, util};

/// (language, text): parts between `<!-- name -->` lines.
const TEXTS: &[(&str, &str)] = &[("en", include_str!("../locales/guide.en.md")), ("ko", include_str!("../locales/guide.ko.md"))];

/// What can be asked for.
pub const TOPICS: &[&str] = &["check", "connect", "person", "room", "nightly", "other-pc"];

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
    let rules = say(l, "rules", &[]);
    let Some(topic) = topic else {
        return Ok(format!("{rules}\n\n{}\n\n{}\n", overview(ws, l)?, say(l, "topics", &[])));
    };
    if !TOPICS.contains(&topic) {
        return Err(format!("unknown topic {topic:?}; there are {}", TOPICS.join(", ")));
    }
    let body = match topic {
        "person" | "room" => {
            let cfg = ws.config()?;
            create(&cfg, l, topic)
        }
        t => say(l, t, &[]),
    };
    Ok(format!("{rules}\n\n{body}\n"))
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
            let now = say(l, "now", &[("check", &errors_text(l, 1, &e)), ("people", &unknown), ("rooms", &unknown), ("pc", &unknown)]);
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
    let now = say(l, "now", &[("check", &checked), ("people", &number(people)), ("rooms", &number(rooms)), ("pc", &pc)]);
    let nightly = cfg.commit.schedule.as_ref().is_some_and(|c| c.enabled) || set.as_ref().is_some_and(|s| s.schedule.is_some()) || commits_daily(ws);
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
        let mut at = Vec::new();
        for s in &t.sources {
            match s {
                SourceDef::Files { pattern, .. } | SourceDef::Dirs { pattern, .. } => at.extend(pattern.list().into_iter().map(|p| format!("`{p}`"))),
                SourceDef::Events(e) => at.push(format!("`{}`", e.path)),
                _ => {}
            }
        }
        // the questions are the same; what to call is not
        let by_hand = say(l, "by-hand", &[("type", &t.name), ("where", &at.join(", "))]);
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
    let how = say(l, topic, &[("type", &t.name), ("fields", &fields.join(", ")), ("docs", &docs)]);
    if cfg.permissions.require_room || !cfg.permissions.rooms.is_empty() { format!("{how}\n\n{}", say(l, "with-room", &[])) } else { how }
}
