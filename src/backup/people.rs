//! People out of a backup into a folder that is in use: `seogo restore <backup> --people <names>`,
//! and private memories out of their own file.
//!
//! What is here stays: a text that says something else here is shown and only replaced when the user
//! names it (`--take`), and nobody is ever written over by somebody who has the same number. What is
//! missing here comes in: the lines of the log, texts, pictures and memories. Of a memory that both
//! have, the version that was changed last stays. All of it is one write, as with a pack
//! ([`crate::pack::import`]): shown first, done with a code, and taken back with one undo.

use super::{Backup, Made, What, made_here, shown};
use crate::config::{Config, EventWrite, EventsDef, TypeDef};
use crate::graph::{Graph, Node};
use crate::memory::MemoryItem;
use crate::pack::{import, place};
use crate::parts::Incoming;
use crate::perms::Caller;
use crate::rename::{self, After, Rest, Swap};
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Plan};
use crate::util::{self, value_str};
use crate::write::{self, Opts};
use crate::{accept, bundle, memory, parts, persona, private, server, tools};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The name of this write in the logs, and what `POST /call` takes from the command.
pub const TOOL: &str = "backup_restore_people";
pub(crate) const ACTOR: &str = "seogo restore";

/// Texts that differ, in an answer.
const MOST_SHOWN: usize = 20;
/// The texts of a backup that are unpacked to find people in it.
const MOST_TEXTS: u64 = 256 << 20;
/// Lines of such a text.
const MOST_LINES: usize = 40;

/// One call of the command.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Req {
    /// The whole path of the backup.
    pub from: PathBuf,
    pub people: Vec<String>,
    /// Whoever left this folder since: whether they come back to work.
    pub back: Option<bool>,
    /// Texts that become those of the backup, by their path in this folder.
    pub take: Vec<String>,
    pub confirm: Option<String>,
}

/// Show what would come back, or with the right code bring it back.
pub fn restore(ws: &Workspace, r: &Req) -> Result<Value, String> {
    write::writable(&*ws.config()?)?;
    let b = Backup::open(&r.from)?;
    let made = made_here(&b);
    let about = b.json(made.as_ref());
    let only_private = b.list.what == What::Private;
    if only_private != r.people.is_empty() {
        return Err(match only_private {
            true => "this file has only private memories, and of people there is nothing in it: run it without --people".into(),
            false => "say what comes back: --people <names> brings people into this folder; --into <new folder> makes the whole folder again, beside this one"
                .to_string(),
        });
    }
    // what an earlier one still has to write belongs to what is here
    rename::go_on(ws)?;
    rename::save_first(ws)?;
    let from = RefCell::new(From::of(ws, b, made)?);
    let caller = Caller { role: String::new(), room: String::new(), actor: ACTOR.into() };
    let o = Opts { caller: &caller, tool: TOOL, dry_run: false, confirm: r.confirm.as_deref(), date: None };
    let own = crate::requests::Own::new();
    let last = RefCell::new(None);
    let mut v = accept::op_on_all(ws, || {
        let (back, answer) = once(ws, &mut from.borrow_mut(), r, &o)?;
        *last.borrow_mut() = Some(back);
        Ok(answer)
    })?;
    let back = last.into_inner().ok_or("nothing was planned")?;
    if v["ok"] != true {
        return Ok(back.answer(about, v, r));
    }
    txn::fault::run("restore_people_files");
    let after = rename::go_on(ws);
    let mut out = json!({
        "ok": true, "people": back.people, "pictures": back.pictures, "memories": back.facts.len() + back.swaps.len(), "changed": v["changed"].take(),
        "undo": format!(
            "workspace_undo with id {:?} takes all of it back at once, for 7 days, while nobody has changed it since. Nobody is deleted then: whoever came back is somebody who left, their files stay, and the memories are archived",
            own.0
        ),
        "next": "tell the user who and what came back and how to undo it, and prepare the room again before anybody answers",
        "request_id": own.0,
    });
    rename::shorten(&mut out);
    back.more(&mut out);
    if v["undo_note"].is_string() {
        out["undo"] = v["undo_note"].take();
    }
    match after {
        Ok(d) if d.other.is_empty() => {}
        Ok(d) => out["memories_changed_meanwhile"] = json!(d.other.len()),
        Err(e) => out["notice"] = json!(format!("the people are back; their memories follow by themselves as soon as it is possible ({e})")),
    }
    if let Some(o) = out.as_object_mut() {
        o.retain(|_, v| !v.is_null());
    }
    Ok(out)
}

/// A backup that is being read, as a folder.
struct From {
    b: Backup,
    /// Its settings without the memories and the wiki: nothing outside of it is opened.
    cfg: Config,
    graph: Graph,
    memories: Vec<MemoryItem>,
    /// Private memories that were deleted for good, here or in the folder it was made of.
    gone: HashSet<String>,
    /// The files that a write puts in their place, by their path here.
    staged: HashMap<String, Incoming>,
    texts: HashMap<String, Vec<u8>>,
}

/// A folder that is gone in the end.
struct Aside(PathBuf);

impl Drop for Aside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl From {
    fn of(ws: &Workspace, mut b: Backup, made: Option<Made>) -> Result<From, String> {
        let config =
            String::from_utf8(if b.has("seogo.toml") { b.text("seogo.toml")? } else { Vec::new() }).map_err(|_| "seogo.toml of the backup is no text")?;
        let memories = b.memories()?;
        let mut gone = private::gone_here()?;
        gone.extend(b.list.purged.iter().cloned());
        let mut add = |root: &Path, cfg: &Config| -> Result<(), String> {
            if let Some(m) = &cfg.memory {
                gone.extend(private::gone_in(&m.backend, &root.join(&m.path))?);
            }
            Ok(())
        };
        add(&ws.root, &*ws.config()?)?;
        if let Some(old) = made.and_then(|m| Workspace::open(Path::new(&m.root), None).ok()).filter(|o| o.root != ws.root)
            && let Ok(cfg) = old.config()
        {
            add(&old.root, &cfg)?;
        }
        let mut f = From { b, cfg: ws.config()?.as_ref().clone(), graph: Graph::default(), memories, gone, staged: HashMap::new(), texts: HashMap::new() };
        if f.b.list.what == What::Private {
            return Ok(f);
        }
        f.cfg = server::read_config(config.trim_start_matches('\u{feff}')).map_err(|e| format!("seogo.toml of the backup: {e}"))?;
        (f.cfg.memory, f.cfg.wiki) = (None, None);
        only_inside(&mut f.cfg);
        let texts: Vec<String> = f.b.files().map(|(rel, _)| rel.to_string()).filter(|rel| super::restore::is_a_text(&f.b, rel)).collect();
        let bytes = texts.iter().map(|rel| f.b.bytes(rel)).sum::<u64>();
        if bytes > MOST_TEXTS {
            return Err(format!(
                "the backup has {} of texts, and at most {} are unpacked to look for people: --into <new folder> takes it as it is",
                util::size_text(bytes),
                util::size_text(MOST_TEXTS)
            ));
        }
        super::room_for(Some(&ws.root), bytes)?;
        // the graph is made from files, so its texts are files for a moment
        let dir = txn::local_folder(&ws.root, &["restore"], true)?;
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let old = e.metadata().is_ok_and(|m| m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > std::time::Duration::from_secs(3600))));
            if old && e.file_name().to_str().is_some_and(txn::is_incoming_name) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let aside = Aside(dir.join(util::random_hex()));
        std::fs::create_dir(&aside.0).map_err(|e| format!("{}: {e}", util::display_path(&aside.0)))?;
        for rel in texts {
            let path = txn::safe_path(&aside.0, &rel)?;
            path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
            std::fs::write(&path, f.b.text(&rel)?).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
        }
        f.graph = Graph::build(&f.cfg, &aside.0, &[]).map_err(|e| format!("the backup cannot be read as a folder: {e}"))?;
        Ok(f)
    }

    /// A text of the backup, read once.
    fn text(&mut self, rel: &str) -> Result<Vec<u8>, String> {
        if let Some(t) = self.texts.get(rel) {
            return Ok(t.clone());
        }
        let t = self.b.text(rel)?;
        self.texts.insert(rel.into(), t.clone());
        Ok(t)
    }

    fn hash(&self, rel: &str) -> &str {
        self.b.list.files.get(&format!("{}{rel}", super::WORKSPACE)).map(String::as_str).unwrap_or_default()
    }

    /// Lay a file beside its place, for the write that puts it there.
    fn stage(&mut self, ws: &Workspace, rel: &str, to: &str) -> Result<String, String> {
        if let Some(i) = self.staged.get(to).filter(|i| i.is_here()) {
            return Ok(i.rel.clone());
        }
        let i = Incoming::new(ws)?;
        let e = |e: std::io::Error| format!("{}: {e}", util::display_path(&i.abs));
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&i.abs).map_err(e)?;
        self.b.file(rel, &mut f)?;
        f.sync_all().map_err(e)?;
        let name = i.rel.clone();
        self.staged.insert(to.into(), i);
        Ok(name)
    }
}

/// Settings may name places outside of a folder, and those of a backup may be of somebody else.
/// Nothing there belongs to the backup, so nothing there is opened.
fn only_inside(cfg: &mut Config) {
    use crate::config::SourceDef as S;
    for t in &mut cfg.types {
        t.sources.retain(|s| match s {
            S::Files { pattern, .. } | S::Dirs { pattern, .. } => pattern.list().iter().all(|p| util::stays_inside(p)),
            S::Records { path, .. } | S::Sections { path, .. } => util::stays_inside(path),
            S::Events(e) => util::stays_inside(&e.path),
            S::Inline { .. } => true,
        });
    }
    if cfg.resources.as_ref().is_some_and(|r| !util::stays_inside(&r.registry)) {
        cfg.resources = None;
    }
}

/// The type of people, with its log.
struct Log<'a> {
    t: &'a TypeDef,
    ev: &'a EventsDef,
    w: &'a EventWrite,
}

impl<'a> Log<'a> {
    fn of(cfg: &'a Config, ty: &str) -> Option<Log<'a>> {
        let t = cfg.types.iter().find(|t| t.name == ty)?;
        let ev = write::events_of(t)?;
        Some(Log { t, ev, w: ev.write.as_ref()? })
    }
}

/// The lines of a log: (id, what the line says, the line).
fn lines_of<'t>(text: &'t str, key: &str) -> Vec<(String, Map<String, Value>, &'t str)> {
    let one = |l: &'t str| match serde_json::from_str::<Value>(l) {
        Ok(Value::Object(o)) => Some((o.get(key).map(value_str).filter(|s| !s.is_empty())?, o, l)),
        _ => None,
    };
    text.lines().filter_map(one).collect()
}

/// What one look at the folder gave.
#[derive(Default)]
struct Back {
    people: Vec<Value>,
    pictures: usize,
    facts: Vec<MemoryItem>,
    swaps: Vec<Swap>,
    needs: Vec<Value>,
    /// Texts that say something else here.
    differ: Vec<Value>,
    more_differ: usize,
    notes: Vec<String>,
    /// Those that were deleted for good and stay so.
    gone: usize,
    wrong: Vec<String>,
    empty: bool,
}

impl Back {
    fn more(&self, v: &mut Value) {
        if !self.differ.is_empty() {
            v["texts_that_differ"] = json!(self.differ);
        }
        if self.more_differ > 0 {
            v["more_texts_that_differ"] = json!(self.more_differ);
        }
        if self.gone > 0 {
            v["deleted_for_good"] = json!(format!("{} private memories of the backup were deleted for good and stay so", self.gone));
        }
        if !self.notes.is_empty() {
            v["notes"] = json!(self.notes);
        }
        if !self.wrong.is_empty() {
            v["check"] = json!({"new_errors": self.wrong, "note": "`seogo check` would say this after it"});
        }
    }

    /// The answer of a call that wrote nothing.
    fn answer(&self, about: Value, v: Value, r: &Req) -> Value {
        let mut out = json!({
            "dry_run": true, "backup": about,
            "would_bring": {"people": self.people, "pictures": self.pictures, "memories": self.facts.len(), "newer_memories": self.swaps.len()},
        });
        self.more(&mut out);
        if !self.needs.is_empty() {
            out["needs"] = json!(self.needs);
            out["next"] = json!(import::NEEDS);
        } else if self.empty {
            out["next"] = json!("nothing was changed: all that the backup has of them is here already");
        } else {
            for k in ["confirm", "confirmation_required"] {
                out[k] = v[k].clone();
            }
            if r.confirm.is_some() {
                out["next"] = json!("the backup, the choices or the folder changed since that code, or it is another one: show this again and ask again");
            }
        }
        out
    }
}

/// Plan it on the folder as it is now, and write it when the code is that of this plan.
fn once(ws: &Workspace, f: &mut From, r: &Req, o: &Opts) -> Result<(Back, Value), String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let mut plan = write::records_plan();
    let mut back = Back::default();
    let mut targets = Vec::new();
    // owner in the backup -> owner here
    let mut owners: BTreeMap<String, String> = BTreeMap::new();
    let mut types = HashSet::new();
    let mut taken: HashSet<String> = r.take.iter().map(|t| t.replace('\\', "/")).collect();
    let all_texts = taken.remove("all");
    if f.b.list.what == What::Private {
        let here = private::owners(cfg);
        if let Some(m) = f.memories.iter().find(|m| !private::is_owner(&here, &m.owner)) {
            return Err(format!(
                "these memories are private, and this folder has no private memory of {:?} (`memory = \"private\"` in seogo.toml), so they would be read by everybody; nothing was changed",
                shown(&m.owner)
            ));
        }
        owners = f.memories.iter().map(|m| (m.owner.clone(), m.owner.clone())).collect();
        targets = owners.keys().cloned().collect();
    } else {
        let mut registry = Vec::new();
        let all = chosen(f, &r.people)?;
        // a new number is none that another of them has in the backup
        let numbers = all.iter().filter_map(|i| f.graph.nodes[*i].id.parse::<u64>().ok());
        let mut last = place::types(cfg).0.map(|ty| numbers.chain([write::highest(ws, &s, &ty)]).max().unwrap_or(0));
        for id in all {
            let one = person(
                ws,
                &s,
                f,
                r,
                (&id, all_texts),
                &mut Into { plan: &mut plan, back: &mut back, registry: &mut registry, last: &mut last, taken: &mut taken },
            )?;
            owners.insert(f.graph.nodes[id].id.clone(), one.1.clone());
            targets.push(format!("{}:{}", one.0, one.1));
            types.insert(one.0);
        }
        if let Some(t) = taken.iter().next() {
            return Err(format!("--take {t}: no text of them with this path differs from the backup"));
        }
        if let Some(rc) = cfg.resources.as_ref().filter(|_| !registry.is_empty()) {
            write::add_timed_events(ws, &mut plan, &rc.registry, &registry, &registry.join("\n"))?;
        }
    }
    if !back.needs.is_empty() {
        return Ok((back, json!({"dry_run": true})));
    }
    memories(ws, f, &owners, &mut back, &mut plan)?;
    if plan.is_empty() && back.facts.is_empty() && back.swaps.is_empty() {
        back.empty = true;
        return Ok((back, json!({"dry_run": true})));
    }
    let mut rights: Vec<(String, Option<String>)> = types.into_iter().map(|t| ("persona".into(), Some(t))).collect();
    rights.extend((back.pictures > 0).then(|| ("resource".into(), None)));
    rights.extend((!back.facts.is_empty() || !back.swaps.is_empty()).then(|| ("memory".into(), None)));
    let rest = Rest {
        after: After::Backup,
        facts: back.facts.clone(),
        swaps: back.swaps.clone(),
        needs: rights,
        actor: o.caller.actor.clone(),
        tool: TOOL.into(),
        ..Default::default()
    };
    plan.moving.aside = Some(serde_json::to_string(&rest).map_err(|e| e.to_string())?);
    // (of the memories only which they are and in which version)
    let version = |m: &MemoryItem| json!([m.id, m.owner, m.updated, m.digest()]);
    let swaps: Vec<Value> = back.swaps.iter().map(|x| json!([version(&x.before), version(&x.after)])).collect();
    let facts: Vec<Value> = back.facts.iter().map(|m| json!([m.owner, m.updated, m.digest()])).collect();
    plan.also = json!({"backup": f.b.id, "people": r.people, "back": r.back, "take": r.take, "facts": facts, "swaps": swaps, "terminal": import::only_in_a_terminal(ws)}).to_string();
    let changed: Vec<Value> =
        plan.changed().iter().map(|c| json!({"path": c.rel, "action": if c.before.is_none() { "create" } else { "modify" }, "diff": ""})).collect();
    plan.shown = Some(json!({"files": changed}));
    if r.confirm.as_deref() != Some(plan.confirm_token().as_str())
        && let Some(base) = accept::base()
    {
        let known = tools::errors(&base);
        back.wrong = tools::errors(&*write::check_plan(ws, &base, &plan)?).into_iter().filter(|e| !known.contains(e)).collect();
    }
    let answer = write::finish(ws, cfg, plan, o, TOOL, targets, None)?;
    Ok((back, answer))
}

/// The people that were asked for, in the backup.
fn chosen(f: &From, asked: &[String]) -> Result<Vec<usize>, String> {
    let types = persona::people_types(&f.cfg);
    let mut out = Vec::new();
    for name in asked.iter().flat_map(|t| t.split(',')).map(str::trim).filter(|t| !t.is_empty()) {
        let i = bundle::resolve(&f.graph, name, &types).map_err(|e| {
            let all: Vec<String> = f.b.list.people.iter().take(30).map(|w| format!("{} {}", shown(&w.id), shown(&w.name))).collect();
            format!("--people {name}: {}. In the backup are: {}", shown(&e), all.join(", "))
        })?;
        if !out.contains(&i) {
            out.push(i);
        }
    }
    Ok(out)
}

/// What the people add to.
struct Into<'a> {
    plan: &'a mut Plan,
    back: &'a mut Back,
    /// New lines of the registry.
    registry: &'a mut Vec<String>,
    /// The highest number so far.
    last: &'a mut Option<u64>,
    /// `--take` that nobody used yet.
    taken: &'a mut HashSet<String>,
}

/// Bring one of them back, on paper. The type and the number here.
fn person(ws: &Workspace, s: &Snapshot, f: &mut From, r: &Req, (i, all_texts): (&usize, bool), to: &mut Into) -> Result<(String, String), String> {
    let cfg = &*s.cfg;
    let n = f.graph.nodes[*i].clone();
    let name = crate::graph::name_field(f.cfg.types.iter().find(|t| t.name == n.ty).ok_or("no type")?).map(|k| n.get_str(k)).unwrap_or_default();
    let whole = "a folder of its own takes it as it is: --into <new folder>";
    let was = f.cfg.clone();
    let (Some(old), Some(new)) = (Log::of(&was, &n.ty), place::types(cfg).0.and_then(|t| Log::of(cfg, &t))) else {
        return Err(format!("{} cannot come back into this folder: one of the two has no log of people that seogo writes; {whole}", shown(&name)));
    };
    let words = |l: &Log| [&l.ev.key, &l.ev.op, &l.w.create, &l.w.update, &l.w.end, &l.w.reopen].map(String::clone);
    if words(&old) != words(&new) || old.w.folder_field != new.w.folder_field || old.ev.event_id != new.ev.event_id {
        return Err(format!("the log of people is written in another way in this folder than in the backup; {whole}"));
    }
    let (ty, path) = (new.t.name.clone(), old.ev.path.clone());
    let log = String::from_utf8_lossy(&f.text(&path)?).into_owned();
    let theirs: Vec<_> = lines_of(&log, &old.ev.key).into_iter().filter(|(id, ..)| *id == n.id).collect();
    let here = String::from_utf8_lossy(&accept::read(ws, &new.ev.path)?.unwrap_or_default()).into_owned();
    // the same person has the same lines, whatever number they have by now
    let mark = |o: &Map<String, Value>, l: &str| {
        new.ev.event_id.as_ref().and_then(|e| o.get(e)).map(value_str).filter(|v| !v.is_empty()).unwrap_or_else(|| l.trim().to_string())
    };
    let marks: HashSet<String> = theirs.iter().map(|(_, o, l)| mark(o, l)).collect();
    let same = lines_of(&here, &new.ev.key).into_iter().find(|(_, o, l)| marks.contains(&mark(o, l))).map(|(id, ..)| id);
    let folder_old = n.get_str("_path");
    let mut said = json!({"name": name, "id": n.id});
    let node: Option<&Node> = match &same {
        Some(id) => Some(&s.graph.nodes[s.graph.node(&ty, id).ok_or_else(|| format!("{ty} {id} cannot be read here: `seogo check` says why"))?]),
        None => None,
    };
    let (id, folder) = match node {
        Some(h) => {
            said["id"] = json!(h.id);
            if h.id != n.id {
                said["id_in_backup"] = json!(n.id);
            }
            said["how"] = json!("is here: only what is missing comes back");
            if persona::ended(cfg, h) {
                match r.back {
                    None => to.back.needs.push(json!({
                        "about": h.id, "name": name, "values": ["yes", "no"],
                        "ask": format!("{name} left this folder since. Shall they come back to work here? --back yes; --back no brings only what is missing of them and they stay away"),
                    })),
                    Some(false) => said["how"] = json!("left, and stays away: only what is missing comes back"),
                    Some(true) => {
                        let date = write::today(cfg).max(last_date(&here, &new, &h.id));
                        let line = write::event_line(&write::event(to.plan, new.ev, &date, &new.w.reopen, &h.id, Map::new()));
                        write::add_event(ws, to.plan, &new.ev.path, &line)?;
                        said["how"] = json!("comes back to work");
                    }
                }
            }
            (h.id.clone(), h.get_str("_path"))
        }
        None => {
            let free = s.graph.node(&ty, &n.id).is_none();
            let id = if free {
                n.id.clone()
            } else {
                let width = new.w.id_width.ok_or_else(|| format!("{} is somebody else here; {whole}", n.id))?;
                let last = to.last.get_or_insert_with(|| write::highest(ws, s, &ty));
                *last = last.checked_add(1).ok_or_else(|| format!("no number is left; {whole}"))?;
                format!("{:0width$}", *last)
            };
            if let Ok(number) = id.parse::<u64>() {
                let last = to.last.get_or_insert_with(|| write::highest(ws, s, &ty));
                *last = number.max(*last);
            }
            let folder = if free { folder_old.clone() } else { moved_folder(&folder_old, &n.id, &id) };
            said["how"] = json!(if free { "is not here: comes back" } else { "somebody else has the number here: comes back with a new one" });
            if !free {
                (said["id"], said["id_in_backup"]) = (json!(id), json!(n.id));
            }
            if s.graph
                .of_type(&ty)
                .any(|(_, x)| crate::graph::name_field(new.t).is_some_and(|k| crate::pack::same_name(&x.get_str(k)) == crate::pack::same_name(&name)))
            {
                to.back.notes.push(format!("somebody here is called {name} too: a message with that name asks who is meant"));
            }
            let rooms = room_field(cfg, &ty);
            let mut lost = HashSet::new();
            for (_, mut o, line) in theirs {
                let was = o.clone();
                o.insert(new.ev.key.clone(), json!(id));
                if let Some(v) = new.w.folder_field.as_ref().and_then(|k| o.get_mut(k)).filter(|_| !free) {
                    *v = json!(moved_folder(&value_str(v), &n.id, &id));
                }
                if let Some((field, room)) = &rooms
                    && let Some(Value::Array(list)) = o.get_mut(field)
                {
                    list.retain(|v| {
                        let there = s.graph.node(room, &value_str(v)).is_some();
                        if !there {
                            lost.insert(value_str(v));
                        }
                        there
                    });
                }
                let line = if o == was { line.trim().to_string() } else { write::event_line(&o) };
                write::add_event(ws, to.plan, &new.ev.path, &line)?;
            }
            if !lost.is_empty() {
                let mut lost: Vec<String> = lost.iter().map(|l| shown(l)).collect();
                lost.sort();
                to.back.notes.push(format!("{name} was in room(s) that are not here: {}", lost.join(", ")));
            }
            (id, folder)
        }
    };

    // the files: those of their folder, and the registered ones
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    if !folder_old.is_empty() && !folder.is_empty() {
        let below = format!("{folder_old}/");
        files.extend(f.b.files().filter_map(|(rel, _)| Some((rel.to_string(), format!("{folder}/{}", rel.strip_prefix(&below)?)))));
    }
    pictures(ws, s, f, (&n, &ty, &id), (&folder_old, &folder), &mut files, to)?;
    let (mut new_texts, mut new_files) = (Vec::new(), 0);
    files.retain(|rel, _| f.b.has(rel));
    let all = files.len();
    files.retain(|rel, _| !crate::pack::files::is_a_program(rel));
    if files.len() < all {
        let n = all - files.len();
        to.back.notes.push(format!("{n} program(s) or script(s) of the backup stay out: `seogo backup` puts none in, so somebody else did"));
    }
    for (rel, place) in files {
        let text = super::restore::is_a_text(&f.b, &rel);
        let path = txn::safe_path(&ws.root, &place)?;
        if !text {
            if std::fs::symlink_metadata(&path).is_ok() {
                let same = txn::sha256_file(&path, u64::MAX).is_ok_and(|(h, _)| h == f.hash(&rel));
                if !same {
                    to.back.notes.push(format!("{place} is another file here, and stays"));
                }
                continue;
            }
            let from = if r.confirm.is_some() { f.stage(ws, &rel, &place)? } else { txn::incoming_name() };
            to.plan.place(&from, &place, f.hash(&rel));
            new_files += 1;
            continue;
        }
        let theirs = f.text(&rel)?;
        match accept::read(ws, &place)? {
            None => {
                to.plan.put(ws, &place, Some(theirs))?;
                new_texts.push(place);
            }
            Some(ours) if txn::same_text(Some(&ours), Some(&theirs)) => {}
            Some(ours) => {
                let take = to.taken.remove(&place) || all_texts;
                if take {
                    let text = std::str::from_utf8(&theirs).map_err(|_| format!("{place}: it is no text in the backup"))?;
                    to.plan.put_text(ws, &place, text)?;
                }
                if to.back.differ.len() < MOST_SHOWN {
                    to.back.differ.push(json!({
                        "file": place, "becomes": if take { "as in the backup" } else { "stays as it is here" },
                        "from_here_to_the_backup": difference(&ours, &theirs),
                    }));
                } else {
                    to.back.more_differ += 1;
                }
            }
        }
    }
    if !new_texts.is_empty() {
        said["texts"] = json!(new_texts);
    }
    if new_files > 0 {
        said["files"] = json!(new_files);
    }
    to.back.people.push(said);
    Ok((ty, id))
}

/// The registered files of somebody: which of them come back and where they lie here.
fn pictures(
    ws: &Workspace,
    s: &Snapshot,
    f: &mut From,
    (n, ty, id): (&Node, &str, &str),
    (folder_old, folder): (&str, &str),
    files: &mut BTreeMap<String, String>,
    to: &mut Into,
) -> Result<(), String> {
    let (Some(old), Some(rc)) = (f.cfg.resources.clone(), s.cfg.resources.as_ref()) else { return Ok(()) };
    let theirs: Vec<Node> = f
        .graph
        .of_type(&old.node_type)
        .map(|(_, x)| x)
        .filter(|x| x.get_str("owner") == n.id && [n.ty.as_str(), ""].contains(&x.get_str("owner_type").as_str()))
        .cloned()
        .collect();
    if theirs.is_empty() {
        return Ok(());
    }
    let moved = |p: &str| match p.strip_prefix(folder_old).filter(|r| !folder_old.is_empty() && r.starts_with('/')) {
        Some(rest) => format!("{folder}{rest}"),
        None => p.to_string(),
    };
    let active = |x: &Node| x.get_str("status") == "active";
    let here = |x: &&Node| active(x) && x.get_str("owner") == id && x.get_str("owner_type") == ty;
    let (mut come, mut purged) = (HashSet::new(), HashSet::new());
    let (mut lost, mut no_kind, mut other) = (0, 0, 0);
    for x in &theirs {
        let paths: Vec<String> = parts::paths_of(x).into_iter().filter(|p| !p.is_empty()).collect();
        if let Some(h) = s.graph.node(&rc.node_type, &x.id).map(|i| &s.graph.nodes[i]) {
            // what was deleted for good stays so
            if h.get_str("status") == "purged" {
                purged.extend(paths);
                continue;
            }
            // it is registered: only a file that is not on this PC comes back
            for (a, b) in paths.iter().zip(parts::paths_of(h)) {
                files.insert(a.clone(), b);
            }
            continue;
        }
        let Some(kind) = rc.kinds.iter().find(|k| k.name == x.get_str("kind")) else {
            no_kind += 1;
            continue;
        };
        let first = paths.first().cloned().unwrap_or_default();
        let there = |p: &str| f.b.has(p) || ws.root.join(moved(p)).is_file();
        if !there(&first) {
            lost += usize::from(active(x));
            continue;
        }
        let place = moved(&first);
        let taken = s.graph.of_type(&rc.node_type).any(|(_, h)| active(h) && h.get_str("path") == place);
        let which = kind.place(&x.fields).filter(|_| active(x));
        let single =
            which.is_some() && s.graph.of_type(&rc.node_type).any(|(_, h)| here(&h) && h.get_str("kind") == kind.name && kind.place(&h.fields) == which);
        let differs = !f.hash(&first).is_empty()
            && std::fs::symlink_metadata(ws.root.join(&place)).is_ok()
            && txn::sha256_file(&txn::safe_path(&ws.root, &place)?, u64::MAX).is_ok_and(|(h, _)| h != f.hash(&first));
        if taken || single || differs {
            other += 1;
            continue;
        }
        for p in &paths {
            files.insert(p.clone(), moved(p));
        }
        come.insert(x.id.clone());
    }
    // what the folder has under a name of its own comes with its registration or not at all
    let stays: HashSet<String> =
        theirs.iter().filter(|x| !come.contains(&x.id) && s.graph.node(&rc.node_type, &x.id).is_none()).flat_map(parts::paths_of).collect();
    let used: HashSet<String> = theirs.iter().filter(|x| come.contains(&x.id)).flat_map(parts::paths_of).collect();
    files.retain(|rel, _| used.contains(rel) || !(stays.contains(rel) || purged.contains(rel)));
    for (count, why) in [
        (lost, "are not in the backup, so they do not come back"),
        (no_kind, "are of a kind that this folder does not have"),
        (other, "stay out: another one is in their place here"),
    ] {
        if count > 0 {
            to.back.notes.push(format!("{count} registered file(s) of {} {why}", n.id));
        }
    }
    if come.is_empty() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&f.text(&old.registry)?).into_owned();
    for (_, o, line) in lines_of(&text, "id").into_iter().filter(|(x, ..)| come.contains(x)) {
        let mut new = Value::Object(o.clone());
        in_strings(&mut new, &moved);
        if new.get("owner").is_some() {
            (new["owner"], new["owner_type"]) = (json!(id), json!(ty));
        }
        let same = new.as_object() == Some(&o);
        to.registry.push(if same { line.trim().to_string() } else { write::event_line(new.as_object().unwrap()) });
    }
    to.back.pictures += come.len();
    Ok(())
}

/// Every text in a value.
fn in_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    match v {
        Value::String(t) => *t = f(t),
        Value::Array(a) => a.iter_mut().for_each(|v| in_strings(v, f)),
        Value::Object(o) => o.values_mut().for_each(|v| in_strings(v, f)),
        _ => {}
    }
}

/// The memories of these owners that are missing here, and those that the backup has in a later
/// version.
fn memories(ws: &Workspace, f: &From, owners: &BTreeMap<String, String>, back: &mut Back, plan: &mut Plan) -> Result<(), String> {
    let theirs: Vec<&MemoryItem> = f.memories.iter().filter(|m| owners.contains_key(&m.owner)).collect();
    if theirs.is_empty() {
        return Ok(());
    }
    let Some(svc) = ws.memory()?.filter(|m| !m.read_only) else {
        back.notes.push(format!("{} memories stay out: this folder has no memory that seogo can write to", theirs.len()));
        return Ok(());
    };
    let (all, bad) = svc.backend.accepted()?;
    if !bad.is_empty() || !svc.backend.problems().is_empty() {
        return Err("some memories of this folder cannot be read, so nobody can tell which are missing: `seogo check` names them; nothing was changed".into());
    }
    let here: HashMap<&str, &MemoryItem> = all.iter().map(|m| (m.id.as_str(), m)).collect();
    let private = private::owners(&*ws.config()?);
    let mut archived = 0;
    for m in theirs {
        let owner = owners[&m.owner].clone();
        // (the backup of private memories is a file of its own, whatever a list says)
        if private::is_owner(&private, &owner) != (f.b.list.what == What::Private) {
            return Err("this backup has private memories where none belong; nothing was changed".into());
        }
        if f.gone.contains(&m.id) {
            back.gone += 1;
            continue;
        }
        let new = MemoryItem { owner, ..m.clone() };
        match here.get(m.id.as_str()) {
            None => back.facts.push(new),
            Some(h) if h.owner != new.owner => {
                let twin = |x: &MemoryItem| x.owner == new.owner && x.text == new.text && x.created == new.created;
                if !all.iter().any(twin) {
                    let id = util::ulid();
                    plan.volatile(id.clone());
                    back.facts.push(MemoryItem { id, ..new });
                }
            }
            Some(h) if new.updated > h.updated && (new.text != h.text || new.status != h.status || new.tags != h.tags || new.date != h.date) => {
                back.swaps.push(Swap { before: (*h).clone(), after: new });
            }
            // (an undo of this command put it away, and this is the command again; the time is that of the write)
            Some(h) if h.status != new.status && h.text == new.text && h.reason == After::Backup.undone() => {
                back.swaps.push(Swap { before: (*h).clone(), after: MemoryItem { updated: String::new(), ..new } });
            }
            Some(h) => archived += usize::from(h.status != memory::ACTIVE && new.status == memory::ACTIVE),
        }
    }
    if archived > 0 {
        back.notes.push(format!("{archived} memories of the backup were archived here since, and stay so"));
    }
    Ok(())
}

/// The folder of somebody who gets another number.
fn moved_folder(path: &str, old: &str, new: &str) -> String {
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let name = if name.contains(old) { name.replacen(old, new, 1) } else { format!("{new}-{name}") };
    if dir.is_empty() { name } else { format!("{dir}/{name}") }
}

/// The date of the last line about somebody: one that follows is not before it.
fn last_date(log: &str, l: &Log, id: &str) -> String {
    let Some(order) = &l.ev.order else { return String::new() };
    lines_of(log, &l.ev.key).into_iter().filter(|(k, ..)| k == id).filter_map(|(_, o, _)| o.get(order).map(value_str)).max().unwrap_or_default()
}

/// The field that says in which rooms somebody is, and the type of these.
fn room_field(cfg: &Config, ty: &str) -> Option<(String, String)> {
    let rooms = place::types(cfg).1?;
    cfg.relations.iter().find_map(|r| match r {
        crate::config::RelationDef::Field { from, to, field, target_field, .. } if from == ty && *to == rooms && target_field == "id" => {
            Some((field.clone(), rooms.clone()))
        }
        _ => None,
    })
}

/// What is different, a few lines of it.
fn difference(ours: &[u8], theirs: &[u8]) -> Value {
    let d = txn::line_diff(Some(ours), Some(theirs));
    let lines: Vec<String> = d.text.lines().take(MOST_LINES).map(shown).collect();
    json!({"added": d.added, "removed": d.removed, "lines": lines})
}
