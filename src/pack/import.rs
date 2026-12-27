//! A pack for a folder that is in use: `seogo pack import <pack>`.
//!
//! The first call only checks and shows, and gives a code. The second one brings the code back: the
//! pack is opened and checked again, and the code is that of the same pack, the same choices and the
//! same folder, or everything begins again. What is written are the very bytes that this call checked
//! ([`super::Opened`]): the pack is not read once more.
//!
//! People, rooms, texts, pictures and the registry are one transaction; the facts of the world are
//! memories and follow it, as the memories of a change of a name do ([`crate::rename::go_on`]). One
//! undo takes all of it back.
//!
//! This is no tool: an agent runs the command, and the command hands it to the server that runs for
//! the folder, or does it itself when there is none.

use super::check::Use;
use super::place::{self, Choice, Folder, Known, Placed, There};
use super::{Opened, Pack, same_name};
use crate::memory::ListFilter;
use crate::perms::Caller;
use crate::rename::{self, After, Rest};
use crate::store::{Snapshot, Workspace};
use crate::txn::{self, Plan};
use crate::util::{self, value_str};
use crate::write::{self, Go, Opts};
use crate::{accept, approval, persona, starter, tools};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The name of this write in the logs, and what `POST /call` takes from the command.
pub const TOOL: &str = "pack_import";

/// The ids of the world and of the user in the folders that `seogo init` makes.
const WORLD: &str = "world";
const USER: &str = "user";

/// The whole text of a pack stays so long for whoever wants to read it.
const KEEP_TEXT: std::time::Duration = std::time::Duration::from_secs(86_400);

pub(crate) const NEEDS: &str = "nothing was changed. Ask the user what `needs` says, one thing at a time, and run the same command again with the answers. The code comes with that answer";
pub(super) const CHANGED: &str = "the pack, the choices or the folder changed since that code, or it is another one: show this again and ask again";
pub(super) const WORLD_IS: &str = "--world is add or skip";

/// One call of the command.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Req {
    /// The whole path of the pack.
    pub from: PathBuf,
    pub choice: Choice,
    pub confirm: Option<String>,
}

/// Show what would come in, or with the right code take it in.
pub fn import(ws: &Workspace, r: &Req) -> Result<Value, String> {
    write::writable(&*ws.config()?)?;
    let opened = super::open(&r.from, Use::Import, &ws.config()?.settings)?;
    let Some(p) = &opened.pack else { return Ok(opened.json()) };
    // what an earlier one still has to write belongs to what is here
    rename::go_on(ws)?;
    rename::save_first(ws)?;
    let whole = whole_text(&ws.root, p)?;
    let caller = Caller { role: String::new(), room: String::new(), actor: "seogo pack import".into() };
    let o = Opts { caller: &caller, tool: TOOL, dry_run: false, confirm: r.confirm.as_deref(), date: None };
    let own = crate::requests::Own::new();
    let last = std::cell::RefCell::new(None);
    let mut v = accept::op_on_all(ws, || {
        let (made, answer) = once(ws, p, r, &o, &whole)?;
        *last.borrow_mut() = Some(made);
        Ok(answer)
    })?;
    let made = last.into_inner().ok_or("nothing was planned")?;
    if v["ok"] != true {
        return Ok(shown(&opened, &made, v, &whole, &r.confirm));
    }
    txn::fault::run("pack_files");
    let after = rename::go_on(ws);
    let mut out = json!({
        "ok": true, "people": made.people(), "rooms": made.rooms(), "pictures": made.placed.pictures.len(), "memories": made.facts.len(),
        "changed": v["changed"].take(),
        "undo": format!(
            "workspace_undo with id {:?} takes all of it back at once, for 7 days, while nobody has changed it since. Whoever came in is not deleted then: they are people who left, their files stay, and the facts about the world are archived",
            own.0
        ),
        "next": "tell the user who came in and how to undo it, and prepare the room again before anybody answers",
        "request_id": own.0,
    });
    rename::shorten(&mut out);
    if let Some(o) = out.as_object_mut() {
        o.retain(|_, v| !v.is_null());
    }
    made.more(&mut out);
    if v["undo_note"].is_string() {
        out["undo"] = v["undo_note"].take();
    }
    match after {
        Ok(_) => {}
        Err(e) => out["notice"] = json!(format!("the people and rooms are in; the facts about the world follow by themselves as soon as it is possible ({e})")),
    }
    Ok(out)
}

/// What one look at the folder gave.
struct Made {
    placed: Placed,
    /// (owner, text)
    facts: Vec<(String, String)>,
    world: Value,
    needs: Vec<Value>,
    /// Lines with a name that is another one here.
    names: Vec<Value>,
    /// What `seogo check` would say that it does not say now.
    wrong: Vec<String>,
}

impl Made {
    fn people(&self) -> Vec<Value> {
        all(&self.placed.people)
    }

    fn rooms(&self) -> Vec<Value> {
        all(&self.placed.rooms)
    }

    fn is_empty(&self) -> bool {
        self.placed.people.is_empty() && self.placed.rooms.is_empty() && self.facts.is_empty()
    }

    fn more(&self, v: &mut Value) {
        more(&self.placed, &self.names, &self.world, v);
        if !self.wrong.is_empty() {
            v["check"] = json!({"new_errors": self.wrong, "note": "`seogo check` would say this after it"});
        }
    }
}

/// What an answer says beside who comes in.
pub(super) fn more(placed: &Placed, names: &[Value], world: &Value, v: &mut Value) {
    for (k, list) in [("stays_out", placed.out.as_slice()), ("old_names", names)] {
        if !list.is_empty() {
            v[k] = json!(list);
        }
    }
    if !world.is_null() {
        v["world"] = world.clone();
    }
    if !placed.notes.is_empty() {
        v["notes"] = json!(placed.notes);
    }
}

pub(super) fn all(list: &[place::One]) -> Vec<Value> {
    list.iter().map(one).collect()
}

fn one(o: &place::One) -> Value {
    let mut v = json!({"id": o.id, "key": o.key, "name": o.name});
    if let Some(w) = &o.was {
        v["name_in_pack"] = json!(w);
    }
    v
}

/// Plan it on the folder as it is now, and write it when the code is that of this plan.
fn once(ws: &Workspace, p: &Pack, r: &Req, o: &Opts, whole: &Path) -> Result<(Made, Value), String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let mut plan = write::records_plan();
    let there = there(ws, &s);
    let mut placed = place::place(&Folder { cfg, there, read: &|t| ws.read_text(t) }, p, &r.choice, &mut plan)?;
    let w = world(ws, &s, p, &r.choice)?;
    let mut needs = std::mem::take(&mut placed.needs);
    needs.extend(w.needs);
    let words: Vec<&str> = placed.people.iter().filter_map(|o| o.was.as_deref()).chain(w.other).collect();
    let names = place::lines_with(p, &placed, &words);
    let mut made = Made { facts: Vec::new(), world: w.told, needs, names, wrong: Vec::new(), placed };
    if !made.needs.is_empty() {
        return Ok((made, json!({"dry_run": true})));
    }
    made.facts = w.facts;
    if made.is_empty() {
        return Ok((made, json!({"dry_run": true})));
    }
    for (rel, line) in &made.placed.lines {
        write::add_event(ws, &mut plan, rel, line)?;
    }
    if let Some(rc) = cfg.resources.as_ref().filter(|_| !made.placed.pictures.is_empty()) {
        let (lines, same): (Vec<String>, Vec<String>) = made.placed.pictures.iter().cloned().unzip();
        write::add_timed_events(ws, &mut plan, &rc.registry, &lines, &same.join("\n"))?;
    }
    for (rel, data) in &made.placed.files {
        if ws.exists(rel) {
            return Err(accept::unless_newer(ws, format!("{rel} is there already; nothing was written")));
        }
        // (two names that differ only in capitals are one file on many PCs)
        if plan.files.iter().any(|f| f.rel.to_lowercase() == rel.to_lowercase()) {
            return Err(format!("{rel} would be there for two of the pack: `folder` in seogo.toml needs {{id}}; nothing was written"));
        }
        plan.put(ws, rel, Some(data.clone()))?;
    }
    let mut items = Vec::new();
    if !made.facts.is_empty() {
        let svc = ws.memory()?.ok_or("no [memory] store configured")?;
        let source = format!("pack:{}", p.manifest.id);
        for (owner, text) in &made.facts {
            // (the folder may say how long a memory can be)
            let item = svc.plan_add(owner, text, &[], None, None, &source);
            items.push(item.map_err(|e| format!("a fact about the world of the pack does not fit into this folder: {e}; --world skip leaves the facts out"))?);
        }
    }
    let ids = |list: &[place::One]| list.iter().map(|o| format!("{}:{}", o.ty, o.id)).collect::<Vec<_>>();
    let targets: Vec<String> = [ids(&made.placed.people), ids(&made.placed.rooms)].concat();
    let types: std::collections::BTreeSet<&str> = made.placed.people.iter().chain(&made.placed.rooms).map(|o| o.ty.as_str()).collect();
    let mut rights: Vec<(String, Option<String>)> = types.into_iter().map(|t| ("persona".into(), Some(t.to_string()))).collect();
    rights.extend((!made.placed.pictures.is_empty()).then(|| ("resource".into(), None)));
    rights.extend((!items.is_empty()).then(|| ("memory".into(), None)));
    let c = o.caller;
    let rest = Rest {
        after: After::Pack,
        facts: items,
        needs: rights,
        role: c.role.clone(),
        room: c.room.clone(),
        actor: c.actor.clone(),
        tool: TOOL.into(),
        ..Default::default()
    };
    plan.moving.aside = Some(serde_json::to_string(&rest).map_err(|e| e.to_string())?);
    plan.also = json!({"fingerprint": p.fingerprint, "choice": r.choice, "facts": made.facts, "terminal": only_in_a_terminal(ws)}).to_string();
    plan.shown = Some(json!({"files": listed(&plan, whole)}));
    if r.confirm.as_deref() != Some(plan.confirm_token().as_str())
        && let Some(base) = accept::base()
    {
        let known = tools::errors(&base);
        made.wrong = tools::errors(&*write::check_plan(ws, &base, &plan).map_err(does_not_fit)?).into_iter().filter(|e| !known.contains(e)).collect();
    }
    let answer = write::finish(ws, cfg, plan, o, TOOL, targets, None)?;
    Ok((made, answer))
}

fn does_not_fit(e: String) -> String {
    format!("the pack does not fit into this folder: {e}. Another value for one of the pack: --set <key>.<field>=<value>")
}

/// What `seogo approve` shows of it.
fn listed(plan: &Plan, whole: &Path) -> Vec<Value> {
    let mut out = vec![json!({"path": util::display_path(whole), "action": "the whole text of the pack: read it before you approve", "diff": ""})];
    out.extend(plan.changed().iter().map(|f| json!({"path": f.rel, "action": if f.before.is_none() { "create" } else { "modify" }, "diff": ""})));
    out
}

/// Whether the settings of this folder say themselves that only a terminal approves. (Where they say
/// nothing, that is so for other writes, and a chat is enough for this one.)
pub(crate) fn only_in_a_terminal(ws: &Workspace) -> bool {
    let text = std::fs::read_to_string(&ws.config_path).unwrap_or_default();
    let v: toml::Table = toml::from_str(&text).unwrap_or_default();
    v.get("permissions").and_then(|p| p.get("approval")).and_then(|a| a.as_str()) == Some("terminal")
}

/// The code of this write, or of one that puts people back from a backup: always needed, used once, for half an hour. [`write::confirmed`] asks here.
pub(crate) fn confirmed(ws: &Workspace, gate: &str, mut preview: Value, targets: &[String], o: &Opts) -> Result<Go, String> {
    let code = value_str(&preview["confirm"]);
    if o.confirm == Some(code.as_str()) {
        approval::given(&ws.root, &code, gate)?;
        return Ok(Go::Write { approval: Some(code) });
    }
    let terminal = only_in_a_terminal(ws);
    ask(&ws.root, (gate, &code), targets, preview["files"].take(), o.caller, terminal)?;
    preview["confirmation_required"] = json!(match terminal {
        true => format!(
            "this folder wants the yes in a terminal (`approval = \"terminal\"`): show the user all of this; they run `seogo approve {code}` in a terminal; then run the same command again with --confirm {code}"
        ),
        false if gate == crate::backup::people::TOOL => format!(
            "nothing was changed. Show the user all of this: which backup it is and from when, who and what comes back, the texts that differ and what becomes of them, and the notes. Ask. Only after a clear yes run the same command again with --confirm {code} (it works once, for 30 minutes)"
        ),
        false => say_yes(&code, "--confirm"),
    });
    Ok(Go::Answer(preview))
}

/// What has to happen before the second call.
pub(super) fn say_yes(code: &str, flag: &str) -> String {
    format!(
        "nothing was changed. Show the user all of this: who and what comes in, the stated author, every line under `look_at` and `ask`, the file with the whole text, and the note. Ask. Only after a clear yes run the same command again with {flag} {code} (it works once, for 30 minutes)"
    )
}

/// Remember that this code was given out.
pub(crate) fn ask(root: &Path, (gate, code): (&str, &str), targets: &[String], preview: Value, who: &Caller, terminal: bool) -> Result<(), String> {
    let now = util::now_rfc3339();
    let p = approval::Pending {
        confirm: code.into(),
        gate: gate.into(),
        targets: targets.to_vec(),
        room: who.room.clone(),
        actor: who.actor.clone(),
        created: now.clone(),
        expires_at: util::now_secs() + approval::TTL_SECS,
        preview,
        approved_at: (!terminal).then_some(now),
    };
    if terminal { approval::record(root, p) } else { approval::renew(root, &p) }
}

/// The answer of a call that wrote nothing.
fn shown(opened: &Opened, made: &Made, v: Value, whole: &Path, given: &Option<String>) -> Value {
    let mut out = opened.json();
    head(&mut out, whole);
    out["would_add"] =
        json!({"people": made.people(), "rooms": made.rooms(), "pictures": made.placed.pictures.len(), "facts_about_the_world": made.facts.len()});
    made.more(&mut out);
    if !made.needs.is_empty() {
        out["needs"] = json!(made.needs);
        out["next"] = json!(NEEDS);
    } else if made.is_empty() {
        out["next"] = json!("nothing was changed: there is nothing in this pack that would come in");
    } else {
        for k in ["confirm", "confirmation_required"] {
            out[k] = v[k].clone();
        }
        if given.is_some() {
            out["next"] = json!(CHANGED);
        }
    }
    out
}

/// The parts of an answer before anything is written that do not hang on the folder.
pub(super) fn head(out: &mut Value, whole: &Path) {
    if let Some(o) = out.as_object_mut() {
        o.shift_remove("ok");
    }
    out["dry_run"] = json!(true);
    out["whole_text"] = json!(util::display_path(whole));
}

/// Write the whole text of the pack next to the other state of this PC, for a person to read.
pub(super) fn whole_text(root: &Path, p: &Pack) -> Result<PathBuf, String> {
    keep_text(root, p, &p.readable())
}

pub(super) fn keep_text(root: &Path, p: &Pack, text: &str) -> Result<PathBuf, String> {
    let dir = txn::local_folder(root, &["pack"], true)?;
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let ours = e.file_name().to_str().is_some_and(|n| n.starts_with("pack-") && n.ends_with(".txt"));
        let old = e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|t| t > KEEP_TEXT);
        if ours && old {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let hash = p.fingerprint.rsplit(':').next().unwrap_or_default();
    let path = dir.join(format!("pack-{}.txt", hash.get(..16).unwrap_or(hash)));
    util::replace_file(&path, text.as_bytes())?;
    Ok(path)
}

/// Who and which rooms are here, by every word they are found by.
fn there(ws: &Workspace, s: &Snapshot) -> There {
    let (people, rooms) = place::types(&s.cfg);
    let all = |ty: &Option<String>| -> Vec<Known> {
        let Some(t) = ty.as_ref().and_then(|ty| s.cfg.types.iter().find(|t| t.name == *ty)) else { return Vec::new() };
        let name = crate::graph::name_field(t).unwrap_or("id");
        let known = |i: usize, n: &crate::graph::Node| {
            let mut names = vec![n.get_str(name)];
            names.extend(s.graph.former_names(i).iter().cloned());
            for v in t.aliases.iter().filter_map(|a| n.get(a)) {
                let texts = rename::texts_of(&v);
                names.extend(texts.iter().flat_map(|x| rename::parts(t, x)));
                names.extend(texts);
            }
            names.retain(|n| !n.trim().is_empty());
            Known {
                id: n.id.clone(),
                name: n.get_str(name),
                names,
                from: n.fields.get(place::FROM).cloned().unwrap_or_default(),
                left: persona::ended(&s.cfg, n),
            }
        };
        s.graph.of_type(&t.name).map(|(i, n)| known(i, n)).collect()
    };
    let last = |ty: &Option<String>| ty.as_ref().map_or(0, |t| write::highest(ws, s, t));
    There { last_person: last(&people), last_room: last(&rooms), people: all(&people), rooms: all(&rooms) }
}

/// The world of a pack, as `seogo init` has it.
pub(super) fn world_of(p: &Pack) -> Option<starter::World> {
    let w = p.manifest.world.clone()?;
    Some(starter::World { kind: w.kind, name: w.name, line: w.line, facts: w.facts, user: w.user, call: w.call })
}

/// What becomes of the world of a pack.
#[derive(Default)]
struct World<'a> {
    facts: Vec<(String, String)>,
    told: Value,
    needs: Vec<Value>,
    /// Its name, when that world is not in this folder.
    other: Option<&'a str>,
}

/// Two worlds are never mixed: the one of the pack comes only into a folder that has none, or adds to
/// itself.
fn world<'a>(ws: &Workspace, s: &Snapshot, p: &'a Pack, c: &Choice) -> Result<World<'a>, String> {
    let choice = c.world.as_deref();
    if !matches!(choice, None | Some("add" | "skip")) {
        return Err(WORLD_IS.into());
    }
    let Some(w) = &p.manifest.world else { return Ok(World::default()) };
    let name = if w.name.is_empty() { w.kind.as_str() } else { w.name.as_str() };
    let stays = |why: String| World { told: json!({"in_pack": name, "comes_in": false, "why": why}), other: Some(name), ..Default::default() };
    if choice == Some("skip") {
        return Ok(stays("you left it out".into()));
    }
    let owners = s.cfg.memory.as_ref().filter(|m| !m.read_only).map(|m| m.owner_types.as_slice()).unwrap_or_default();
    let has = |id: &str| owners.iter().any(|t| s.graph.node(t, id).is_some());
    let Some(svc) = ws.memory()?.filter(|_| has(WORLD)) else {
        return Ok(stays("this folder has no place for facts about a world that seogo can write to".into()));
    };
    let mut start = starter::Starter::new(starter::language(&p.manifest.language).unwrap_or("en"))?;
    start.world = world_of(p).unwrap_or_default();
    let all: Vec<(String, String)> = start.memories().into_iter().map(|(o, t)| (o.to_string(), t)).collect();
    let active = ListFilter { status: Some("active".into()), ..Default::default() };
    let texts = |owner: &str| -> Result<Vec<String>, String> { Ok(svc.list(Some(owner), &active)?.into_iter().map(|i| i.text).collect()) };
    let (here, about_user) = (texts(WORLD)?, if has(USER) { texts(USER)? } else { Vec::new() });
    let new: Vec<&(String, String)> = all.iter().filter(|(o, t)| o == WORLD && !here.iter().any(|h| same_name(h) == same_name(t))).collect();
    let same = !here.is_empty() && here.iter().any(|h| same_name(h).contains(&same_name(name)));
    if !here.is_empty() && new.is_empty() {
        return Ok(World { told: json!({"in_pack": name, "comes_in": false, "why": "all of it is here already"}), ..Default::default() });
    }
    if !here.is_empty() && !same {
        if choice == Some("add") {
            return Err("this folder has another world, and two worlds are not mixed. Put the pack into a new folder (--into <new folder>), or leave out its world (--world skip)".into());
        }
        return Ok(stays(
            "this folder has another world already, and two worlds are not mixed. With --into <new folder> the pack gets a folder of its own, with its world"
                .into(),
        ));
    }
    if same && choice.is_none() {
        let told = json!({"in_pack": name, "comes_in": "ask", "new_facts": new.len()});
        let ask = format!(
            "something written about the world here has the name {name:?} in it. Is it the same world? --world add writes the {} new fact(s) beside those that are here; --world skip leaves them out",
            new.len()
        );
        return Ok(World { told, needs: vec![json!({"about": "world", "new_facts": new.len(), "ask": ask})], ..Default::default() });
    }
    // who the user is and what to call them is theirs: what is here stays
    let known = about_user.iter().fold([false; 2], |k, t| {
        let is = starter::about_user(t);
        [k[0] || is[0], k[1] || is[1]]
    });
    let fits = |t: &str| !starter::about_user(t).iter().zip(known).any(|(is, known)| *is && known);
    let mut facts: Vec<(String, String)> = new.into_iter().cloned().collect();
    facts.extend(all.iter().filter(|(o, t)| o == USER && has(USER) && fits(t)).cloned());
    let mut told = json!({"in_pack": name, "comes_in": true, "facts": facts.len()});
    if known.contains(&true) && (!w.user.is_empty() || !w.call.is_empty()) {
        told["user"] = json!("who the user is or what to call them is written down here already, and stays");
    }
    Ok(World { facts, told, ..Default::default() })
}
