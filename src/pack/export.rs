//! A pack out of a folder: `seogo pack export`.
//!
//! Nothing is taken out of the folder and then cleaned: a pack is put together from single values
//! ([`super::manifest`]), and there is none for a memory, a rule, a token or a setting. Only the facts
//! about the world are memories, and each of them is shown. The memories of everybody else are read
//! for one thing: to look whether a text of the pack repeats them.
//!
//! The first call writes nothing but the whole text for a person to read, and gives a code. The second
//! one brings it back. The file is written beside its place, opened again from the disk and looked
//! through as an import does it, and only then gets its name. An existing file is never replaced, and
//! no pack is written into a seogo folder.

use super::check::{Found, Rule, Use, Verdict};
use super::files::{self, File};
use super::import::{keep_text, only_in_a_terminal};
use super::manifest::{self, Credit, Manifest, Person, Room};
use super::place::FROM;
use super::{Aside, Shows, checksums, look, same_name};
use crate::config::{CaseDef, Config, ResourceKind, Settings};
use crate::graph::Node;
use crate::hidden::Hidden;
use crate::memory::{ACTIVE, MemoryItem};
use crate::names::{self, Place, Word, Words};
use crate::perms::Caller;
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::{approval, bundle, everyone, persona, private, starter, txn};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// What a code is for.
pub const GATE: &str = "pack_export";
const ENDING: &str = ".seogo-pack.zip";
/// The answers about this folder, beside its other settings. (A key in `seogo.toml` would keep an
/// older seogo from opening the folder.)
const MAP: &str = ".seogo/pack-map.toml";
/// The largest file of the folder that becomes a picture of the pack.
const MOST_SOURCE: u64 = 100 << 20;
/// The tag of what people decided about themselves.
const PERSONAL: &str = "personal";
/// A file that is not finished is taken away by a later call after this time.
const LEFT: std::time::Duration = std::time::Duration::from_secs(3600);

const FIRST: &str = "This is everything that an AI would read in the pack that you are about to give away. What is hidden is written out.";
const REAL: &str = "Is one of them a real person, in a picture, a name or a way to talk? Give that away only when they agreed.";
const WORKS: &str = "Is one of them a character out of somebody else's work? To use it alone in a folder is one thing, to give it away another: do not, unless the owner of the rights allows it.";

/// One call.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Req {
    pub people: Vec<String>,
    pub rooms: Vec<String>,
    pub world_only: bool,
    pub no_world: bool,
    /// Pictures beside portraits and references, and photos: ids of the registry.
    pub photos: Vec<String>,
    /// `fact:<id>`, `picture:<id>`, `room:<id>` or a person.
    pub without: Vec<String>,
    /// `<what>.<field>=<value>`.
    pub set: Vec<String>,
    /// `<what>=<name in this folder>`.
    pub map: Vec<String>,
    /// The file, or the folder for it.
    pub to: Option<PathBuf>,
    #[serde(skip)]
    pub confirm: Option<String>,
}

/// Show what would be in the pack, or with the right code write it.
pub fn export(ws: &Workspace, r: &Req) -> Result<Value, String> {
    // what was answered belongs to the folder, also when no file has it yet
    let saved = ws.save_waiting_writes()?;
    if let Some(left) = saved.left {
        return Err(format!("some answered writes are not in the files yet, so the pack would be of an older folder; nothing was made: {left}"));
    }
    ws.invalidate();
    let s = ws.snapshot()?;
    let map = Map::of(&ws.root, &r.map)?;
    let memories = memories(ws)?;
    let mut d = Draft::of(ws, &s, r, &map, &memories)?;
    d.left_out_by_git(&Hidden::of(&ws.root, &s.cfg, &memories));
    let to = target(ws, r, &d.m.id)?;
    if !d.needs.is_empty() {
        let mut out = d.json(&[]);
        out["needs"] = json!(d.needs);
        out["next"] =
            json!("nothing was made. Ask the user what `needs` says, and run the same command again with the answers. The code comes with that answer");
        return Ok(out);
    }
    let settings = &s.cfg.settings;
    d.files.insert(0, File { path: manifest::FILE.into(), data: manifest::write(&d.m)?.into_bytes() });
    let mut found = std::mem::take(&mut d.found);
    let taken: Vec<File> = d.files.iter().map(|f| File { path: f.path.clone(), data: f.data.clone() }).collect();
    let mut wrong = Vec::new();
    let pack = super::through(files::Files { files: taken, found: Vec::new() }, Use::Export, settings, &mut wrong)?;
    // whatever would be left out of this pack would still be in the file
    let bad = |f: &Found| matches!(f.rule.verdict(Use::Export), Verdict::Refuse | Verdict::LeaveOut);
    let refused = wrong.iter().any(bad);
    let spy = Spy::of(ws, &s, &d, &memories);
    // (what was taken out is in no pack, but it would be in this answer)
    for (i, what) in &d.html {
        if spy.knows(what) {
            found[*i].text = None;
        }
    }
    let (more, quiet) = spy.look(&d.files);
    found.extend(more);
    let mut stop: Vec<Found> = wrong.extract_if(.., |f| bad(f)).collect();
    found.extend(wrong);
    for f in found.iter_mut().chain(&mut stop).filter(|f| f.line.is_some_and(|l| quiet.contains(&(f.file.clone(), l)))) {
        f.text = None;
    }
    let secret: BTreeSet<String> = stop.iter().filter(|f| f.rule == Rule::Secret).map(|f| f.file.clone()).collect();
    super::few(&mut found);
    super::few(&mut stop);
    super::no_secret_in(&mut found, &secret, settings);
    super::no_secret_in(&mut stop, &secret, settings);
    let of = |v: Verdict| found.iter().filter(|f| f.rule.verdict(Use::Export) == v).map(Found::json).collect::<Vec<_>>();
    let mut no: Vec<Value> = stop.iter().map(Found::json).collect();
    no.extend(of(Verdict::Refuse));
    let mut out = d.json(&found);
    for (k, list) in [("ask", of(Verdict::Ask)), ("left_out", of(Verdict::LeaveOut)), ("look_at", of(Verdict::Tell))] {
        if !list.is_empty() {
            out[k] = json!(list);
        }
    }
    let Some(p) = pack.filter(|_| no.is_empty() && !refused) else {
        out["ok"] = json!(false);
        out["refused"] = json!(no);
        out["next"] =
            json!("nothing was made, and there is no code: what `refused` says has to be put right first, in the texts of the folder or with another choice");
        return Ok(out);
    };
    out["pack"]["fingerprint"] = json!(p.fingerprint);
    out["to"] = json!(util::display_path(&to));
    let whole = keep_text(&ws.root, &p, &p.readable_after(FIRST))?;
    out["whole_text"] = json!(util::display_path(&whole));
    let terminal = only_in_a_terminal(ws);
    let shown: Vec<Value> = ["ask", "left_out"].iter().map(|k| out[*k].clone()).collect();
    let of = json!([p.fingerprint, to.to_string_lossy(), r, shown, terminal]).to_string();
    let code = txn::sha256(of.as_bytes()).rsplit(':').next().unwrap_or_default()[..16].to_string();
    if r.confirm.as_deref() != Some(code.as_str()) {
        let who = Caller { role: String::new(), room: String::new(), actor: "seogo pack export".into() };
        let listed = json!([{"path": util::display_path(&whole), "action": "the whole text of the pack: read it before you approve", "diff": ""}]);
        super::import::ask(&ws.root, (GATE, &code), &[util::display_path(&to)], listed, &who, terminal)?;
        out["confirm"] = json!(code);
        out["confirmation_required"] = json!(say_yes(&code, terminal));
        if r.confirm.is_some() {
            out["next"] = json!("the folder, the choices or the place changed since that code, or it is another one: show this again and ask again");
        }
        return Ok(out);
    }
    approval::given(&ws.root, &code, GATE)?;
    let mut all = std::mem::take(&mut d.files);
    let sums = checksums::of(&all);
    all.push(File { path: checksums::FILE.into(), data: serde_json::to_vec_pretty(&sums).map_err(|e| e.to_string())? });
    write(&to, &all, &sums.fingerprint, settings, &spy)?;
    let _ = approval::take(&ws.root, &code, GATE);
    let mut out = json!({
        "ok": true, "file": util::display_path(&to), "bytes": std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0), "fingerprint": p.fingerprint,
        "people": d.people, "rooms": d.rooms, "pictures": d.pictures.len(), "facts_about_the_world": d.facts.len(),
        "next": "tell the user where the file is and who and what is in it. Whoever gets it takes it in with `seogo pack import <file>`. seogo sends it nowhere",
    });
    if !r.map.is_empty() && s.cfg.write.enabled {
        match map.save(ws) {
            Ok(()) => out["remembered"] = json!(format!("what --map says is in {MAP}, and is not asked again")),
            Err(e) => out["notice"] = json!(format!("the pack is made, but not what --map says was written down: {e}")),
        }
    }
    Ok(out)
}

fn say_yes(code: &str, terminal: bool) -> String {
    let show = "nothing was made. Show the user all of this: who and what is in it, every fact about the world, every line under `ask`, `left_out` and `look_at`, what stays here, the questions under `ask_the_user`, and the file with the whole text. Ask.";
    match terminal {
        true => format!(
            "{show} This folder wants the yes in a terminal (`approval = \"terminal\"`): they run `seogo approve {code}` there, and then the same command runs again with --confirm {code}"
        ),
        false => format!("{show} Only after a clear yes run the same command again with --confirm {code} (it works once, for 30 minutes)"),
    }
}

/// Every memory that somebody was answered about. They are only compared, but for those of the world.
fn memories(ws: &Workspace) -> Result<Vec<MemoryItem>, String> {
    let Some(svc) = ws.memory()? else { return Ok(Vec::new()) };
    let (all, mut bad) = svc.backend.accepted()?;
    bad.extend(svc.backend.problems());
    if !bad.is_empty() {
        return Err(format!(
            "{} memories cannot be read, so nobody can tell whether the pack repeats them; nothing was made. `seogo check` names them",
            bad.len()
        ));
    }
    Ok(all)
}

// ------------------------------------------------------------- what is what here

/// Which type, field and text of this folder is which part of a pack. seogo finds out most of it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Map {
    #[serde(skip_serializing_if = "Option::is_none")]
    people: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rooms: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    world: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    emoji: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
}

impl Map {
    fn of(root: &Path, more: &[String]) -> Result<Map, String> {
        let text = match std::fs::read_to_string(root.join(MAP)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{MAP}: {e}")),
        };
        let mut t: toml::Table = toml::from_str(&text).map_err(|e| format!("{MAP}: {e}"))?;
        for m in more {
            let (k, v) = m.split_once('=').ok_or_else(|| format!("--map {m}: write it as <part>=<name in this folder>"))?;
            t.insert(k.trim().into(), v.trim().into());
        }
        t.try_into().map_err(|e| format!("--map or {MAP}: {e}"))
    }

    fn save(&self, ws: &Workspace) -> Result<(), String> {
        let _lock = ws.write_lock()?;
        let path = txn::safe_path(&ws.root, MAP)?;
        std::fs::create_dir_all(ws.root.join(".seogo")).map_err(|e| e.to_string())?;
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        util::replace_file(&path, format!("# What `seogo pack export --map` was told about this folder.\n{text}").as_bytes())
    }
}

/// The choices of `--set`.
struct Sets(BTreeMap<(String, String), String>, std::cell::RefCell<BTreeSet<(String, String)>>);

impl Sets {
    fn of(all: &[String]) -> Result<Sets, String> {
        let one = |s: &String| {
            let wrong = || format!("--set {s}: write it as <what>.<field>=<value>");
            let (at, value) = s.split_once('=').ok_or_else(wrong)?;
            let (about, field) = at.trim().rsplit_once('.').ok_or_else(wrong)?;
            Ok(((about.to_string(), field.to_string()), value.trim().to_string()))
        };
        Ok(Sets(all.iter().map(one).collect::<Result<_, String>>()?, Default::default()))
    }

    fn get(&self, about: &str, field: &str) -> Option<String> {
        let k = (about.to_string(), field.to_string());
        let v = self.0.get(&k).filter(|v| !v.is_empty()).cloned();
        self.1.borrow_mut().insert(k);
        v
    }

    fn all_known(&self) -> Result<(), String> {
        let known = self.1.borrow();
        match self.0.keys().find(|k| !known.contains(k)) {
            None => Ok(()),
            Some((about, field)) => {
                let list: Vec<String> = known.iter().map(|(a, f)| format!("{a}.{f}")).collect();
                Err(format!("--set {about}.{field}: nothing in this pack has that; there are {}", list.join(", ")))
            }
        }
    }
}

// ------------------------------------------------------------- putting it together

/// The pack as it would be.
#[derive(Default)]
struct Draft {
    m: Manifest,
    files: Vec<File>,
    needs: Vec<Value>,
    found: Vec<Found>,
    /// What was taken out of the texts, whole: its number in `found`, and the words.
    html: Vec<(usize, String)>,
    notes: Vec<String>,
    facts: Vec<Value>,
    /// The memory that the line about the world is from.
    line_from: Option<String>,
    people: Vec<Value>,
    rooms: Vec<Value>,
    pictures: Vec<Value>,
    stays: Value,
    taken: Value,
    /// Ids of those who are in it.
    in_it: BTreeSet<String>,
    /// The types of people, and the owner of the facts.
    types: Vec<String>,
    world: String,
}

/// What it asks with `needs`.
fn need(set: &str, ask: &str) -> Value {
    json!({"set": set, "ask": format!("{ask}: --set {set}=<value>")})
}

impl Draft {
    fn of(ws: &Workspace, s: &Snapshot, r: &Req, map: &Map, memories: &[MemoryItem]) -> Result<Draft, String> {
        let (cfg, g) = (&*s.cfg, &s.graph);
        if r.world_only && (r.no_world || !r.people.is_empty() || !r.rooms.is_empty()) {
            return Err("--world-only is the world alone: leave out --no-world, --people and --room".into());
        }
        let mut d = Draft { types: persona::people_types(cfg), ..Default::default() };
        if let Some(t) = &map.people {
            d.types = vec![t.clone()];
        }
        if let Some(t) = [&map.people, &map.rooms].into_iter().flatten().find(|t| !cfg.types.iter().any(|x| x.name == **t)) {
            return Err(format!("--map: this folder has no type {t:?}; it has {}", names_of(cfg.types.iter().map(|t| &t.name))));
        }
        let sets = Sets::of(&r.set)?;
        let without = Without::of(s, &d.types, &r.without, memories)?;
        let bundles = persona::bundles_of(cfg, &d.types);
        let room_type = map.rooms.clone().or_else(|| bundles.first().map(|b| b.target.clone()));
        let docs = Docs::of(cfg, &d.types, map);

        // who and which rooms
        let rooms: Vec<usize> = match &room_type {
            _ if r.world_only || (r.rooms.is_empty() && !r.people.is_empty()) => Vec::new(),
            None if r.rooms.is_empty() => Vec::new(),
            None => return Err("seogo cannot tell what the rooms of this folder are: --map rooms=<type>".into()),
            Some(t) if r.rooms.is_empty() => g.of_type(t).filter(|(_, n)| !persona::ended(cfg, n)).map(|(i, _)| i).collect(),
            Some(t) => r.rooms.iter().map(|k| bundle::resolve(g, k, std::slice::from_ref(t))).collect::<Result<_, _>>()?,
        };
        // (in the order of their numbers, unless somebody gave another one)
        let sorted = |mut all: Vec<usize>, given: bool| {
            if !given {
                all.sort_by(|a, b| g.nodes[*a].id.cmp(&g.nodes[*b].id));
            }
            all
        };
        let rooms = sorted(rooms, !r.rooms.is_empty());
        let rooms: Vec<usize> = unique(rooms).into_iter().filter(|i| !without.rooms.contains(i)).collect();
        let members: HashMap<usize, (Vec<usize>, Vec<usize>, bool)> = rooms.iter().map(|i| (*i, in_room(cfg, g, *i, &bundles, map))).collect();
        let people: Vec<usize> = if r.world_only {
            Vec::new()
        } else if !r.people.is_empty() {
            if d.types.is_empty() {
                return Err("seogo cannot tell who the people of this folder are: --map people=<type>".into());
            }
            r.people.iter().map(|k| bundle::resolve(g, k, &d.types)).collect::<Result<_, _>>()?
        } else if !r.rooms.is_empty() {
            rooms.iter().flat_map(|i| members[i].0.clone()).collect()
        } else {
            d.types.iter().flat_map(|t| g.of_type(t)).filter(|(_, n)| persona::working(cfg, n)).map(|(i, _)| i).collect()
        };
        let people = sorted(people, !r.people.is_empty());
        let mut people: Vec<usize> = unique(people).into_iter().filter(|i| !without.people.contains(i)).collect();
        if let Some(i) = people.iter().find(|i| persona::ended(cfg, &g.nodes[**i])) {
            return Err(format!("{} is not active any more: a pack has only people who are", g.nodes[*i].label));
        }
        if r.people.is_empty() {
            // those who are in every folder of seogo are no present to anybody
            let own = |i: &usize| of_seogo(cfg, g, &g.nodes[*i]);
            let all: Vec<&str> = people.iter().filter(|i| own(i)).map(|i| g.nodes[*i].label.as_str()).collect();
            if !all.is_empty() {
                d.notes
                    .push(format!("{} came with seogo, and everybody has them already, so they stay out; --people names them to have them in", all.join(", ")));
            }
            people.retain(|i| !own(i));
        }
        let rooms: Vec<usize> = match r.rooms.is_empty() {
            true => rooms.into_iter().filter(|i| members[i].0.iter().any(|m| people.contains(m))).collect(),
            false => rooms,
        };

        d.world(s, r, map, &sets, &without, memories)?;
        d.everybody(s, map, &sets, &people, &docs);
        d.all_rooms(s, map, &sets, &rooms, &members, &people);
        d.all_pictures(ws, s, r, &sets, &people, &without)?;
        d.top(cfg, &sets, s, &people);
        sets.all_known()?;
        d.what_stays(cfg, s, memories, &people, &docs);
        d.taken = json!({"people": d.types, "rooms": room_type, "PROFILE.md": docs.profile, "NOTES.md": docs.notes, "world": d.world});
        if d.m.people.is_empty() && d.m.world.is_none() {
            return Err("there is nobody and no world to give away: a pack needs one of them. --people says who".into());
        }
        Ok(d)
    }

    /// Facts that git leaves out, though not all memories: somebody may want them private.
    fn left_out_by_git(&mut self, hidden: &Hidden) {
        if let Some(e) = &hidden.failed {
            self.notes.push(hidden.unknown(e));
        }
        for f in self.facts.iter_mut().filter(|f| f["id"].as_str().is_some_and(|id| hidden.chosen(id))) {
            f["git"] = json!("left out");
        }
        if let Some(id) = self.line_from.as_deref().filter(|id| hidden.chosen(id)) {
            self.notes.push(format!("git leaves out the memory {id}, which the line about the world is from: --without fact:{id} takes it out here too"));
        }
    }

    fn world(&mut self, s: &Snapshot, r: &Req, map: &Map, sets: &Sets, without: &Without, memories: &[MemoryItem]) -> Result<(), String> {
        let cfg = &*s.cfg;
        self.world = map.world.clone().unwrap_or_else(|| "world".into());
        let owners = private::owners(cfg);
        if private::is_owner(&owners, &self.world) || self.world == "user" {
            return Err(format!("--map world={}: what is known about the user is in no pack", self.world));
        }
        if r.no_world {
            return Ok(());
        }
        let today = util::today(cfg.settings.utc_offset_hours);
        let mut facts: Vec<&MemoryItem> =
            memories.iter().filter(|m| m.owner == self.world && m.status == ACTIVE && (m.expires.is_empty() || m.expires >= today)).collect();
        facts.sort_by_key(|m| m.sort_key());
        let mut w = manifest::World::default();
        let given = |f: &str| sets.get("world", f);
        for (field, v) in [("user", &mut w.user), ("call", &mut w.call)] {
            *v = given(field).unwrap_or_default();
        }
        let said = facts.iter().find_map(|m| starter::world_in(&m.text).map(|t| (m.id.clone(), t)));
        if let Some((id, (label, line))) = &said {
            // (a name that the user gives helps to take the two apart)
            let name = given("name").unwrap_or_default();
            (w.kind, w.name) = starter::kind_and_name(label, &[&name]);
            w.line = line.to_string();
            facts.retain(|m| m.id != *id);
            if without.facts.contains(id) {
                (w.kind, w.name, w.line) = Default::default();
            } else {
                self.line_from = Some(id.clone());
            }
        }
        // or its record in the settings says it
        let record = s.graph.nodes.iter().find(|n| n.id == self.world && cfg.memory.as_ref().is_some_and(|m| m.owner_types.contains(&n.ty)));
        if let Some(name) =
            record.map(|n| one_line(&n.get_str("name"))).filter(|n| said.is_none() && !facts.is_empty() && !n.is_empty() && !starter::usual_name(n))
        {
            (w.kind, w.name) = starter::kind_and_name(&name, &[]);
        }
        for (field, v) in [("kind", &mut w.kind), ("name", &mut w.name), ("line", &mut w.line)] {
            if let Some(x) = given(field) {
                *v = x;
            }
        }
        for m in facts.into_iter().filter(|m| !without.facts.contains(&m.id)) {
            let text = one_line(&m.text);
            if text.chars().count() > 500 || text.contains('|') {
                self.notes.push(format!("the fact {} is not in it: a pack takes one line of up to 500 characters without |", m.id));
                continue;
            }
            self.facts.push(json!({"id": m.id, "text": text}));
            w.facts.push(text);
        }
        if w == Default::default() {
            if r.world_only {
                return Err(format!("nothing is written down about a world here (memories of {:?}); another owner: --map world=<id>", self.world));
            }
            return Ok(());
        }
        if w.kind.is_empty() && w.name.is_empty() {
            self.needs.push(need("world.name", "What is the world called"));
        }
        if w.user.is_empty() && w.call.is_empty() {
            self.notes.push(
                "who the user is in this world is not taken out of memories; when the pack shall say it, --set world.user=<...> and --set world.call=<...>"
                    .into(),
            );
        }
        self.m.world = Some(w);
        Ok(())
    }

    fn everybody(&mut self, s: &Snapshot, map: &Map, sets: &Sets, people: &[usize], docs: &Docs) {
        let mut keys = Keys::default();
        for n in people.iter().map(|i| &s.graph.nodes[*i]) {
            let key = keys.of(n, 'p');
            let field = |given: &Option<String>, usual: &[&str]| {
                let names = given.iter().map(String::as_str).chain(usual.iter().copied().filter(|_| given.is_none()));
                names.map(|f| one_line(&n.get_str(f))).find(|v| !v.is_empty()).unwrap_or_default()
            };
            let name = map.name.clone().or_else(|| s.cfg.types.iter().find(|t| t.name == n.ty).and_then(crate::graph::name_field).map(Into::into));
            let mut p = Person { name: field(&name, &[]), key, ..Default::default() };
            p.role = sets.get(&p.key, "role").unwrap_or_else(|| field(&map.role, &["role"]));
            p.emoji = sets.get(&p.key, "emoji").unwrap_or_else(|| field(&map.emoji, &["emoji", "tag_emoji"]));
            p.voice = sets.get(&p.key, "voice").unwrap_or_else(|| field(&map.voice, &["voice"]));
            if p.voice.chars().count() > 300 || p.voice.contains('|') {
                self.notes.push(format!("the voice of {} is not in the list: it is one line of up to 300 characters without |", p.name));
                p.voice.clear();
            }
            if p.name.is_empty() {
                p.name = n.label.clone();
            }
            p.aliases = crate::rename::texts_of(&n.get("aliases").unwrap_or_default()).iter().map(|a| one_line(a)).filter(|a| !a.is_empty()).collect();
            let mut seen = BTreeSet::from([same_name(&p.name)]);
            p.aliases.retain(|a| seen.insert(same_name(a)));
            if p.role.is_empty() {
                self.needs.push(need(&format!("{}.role", p.key), &format!("What is the role of {} (one or two words)", p.name)));
            }
            for (file, doc) in [("PROFILE.md", &docs.profile), ("NOTES.md", &docs.notes)] {
                let Some(text) = doc.as_ref().and_then(|d| n.doc(d)).map(|d| d.text()).filter(|t| !t.trim().is_empty()) else { continue };
                let path = format!("people/{}/{file}", p.key);
                let (text, html) = without_html(&text);
                self.html.extend(html.iter().enumerate().map(|(i, (_, what))| (self.found.len() + i, what.clone())));
                self.found.extend(html.into_iter().map(|(line, what)| {
                    Found::new(
                        Rule::Html,
                        &path,
                        "this does not show when the text is shown, but an AI reads it. It is taken out of the pack; the folder keeps it",
                    )
                    .line(line)
                    .text(&what)
                }));
                self.files.push(File { path, data: text.into_bytes() });
            }
            self.people.push(json!({"key": p.key, "id": n.id, "name": p.name, "role": p.role}));
            self.credit(n, &p.key, sets);
            self.in_it.insert(n.id.clone());
            self.m.people.push(p);
        }
    }

    /// Whoever came from somebody else's pack: that one is named.
    fn credit(&mut self, n: &Node, key: &str, sets: &Sets) {
        let from = n.fields.get(FROM).cloned().unwrap_or_default();
        if !from.is_object() {
            return;
        }
        let text = |v: &Value, k: &str| one_line(&value_str(v.get(k).unwrap_or(&Value::Null)));
        let mine = text(&from, "author") == sets.get("author", "name").unwrap_or_default();
        let mut all: Vec<Credit> = Vec::new();
        if !mine {
            let who = Some(text(&from, "author")).filter(|a| !a.is_empty()).unwrap_or_else(|| "not stated".into());
            let source =
                [text(&from, "name"), text(&from, "version"), text(&from, "url")].iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ");
            let license = Some(text(&from, "license")).filter(|l| !l.is_empty()).unwrap_or_else(|| "ask".into());
            self.notes.push(format!(
                "{key} came from a pack of {who} (license: {license}): it is named in the credits. Whether that license lets others give it on is for the user to look up"
            ));
            all.push(Credit { by: who, source, license, ..Default::default() });
        }
        for c in from["credits"].as_array().into_iter().flatten() {
            all.push(Credit { by: text(c, "by"), source: text(c, "source"), license: text(c, "license"), ..Default::default() });
        }
        for c in all.into_iter().filter(|c| !c.by.is_empty()) {
            match self.m.credits.iter_mut().find(|o| (&o.by, &o.source, &o.license) == (&c.by, &c.source, &c.license)) {
                Some(o) if !o.people.iter().any(|k| k == key) => o.people.push(key.into()),
                Some(_) => {}
                None => self.m.credits.push(Credit { people: vec![key.into()], ..c }),
            }
        }
    }

    fn all_rooms(&mut self, s: &Snapshot, map: &Map, sets: &Sets, rooms: &[usize], members: &HashMap<usize, (Vec<usize>, Vec<usize>, bool)>, people: &[usize]) {
        let mut keys = Keys::default();
        for i in rooms {
            let n = &s.graph.nodes[*i];
            let key = keys.of(n, 'r');
            let about = format!("room:{key}");
            let name = s.cfg.types.iter().find(|t| t.name == n.ty).and_then(crate::graph::name_field).map(|f| one_line(&n.get_str(f))).unwrap_or_default();
            let name = sets.get(&about, "name").unwrap_or(if name.is_empty() { n.label.clone() } else { name });
            let purpose = sets.get(&about, "purpose").unwrap_or_else(|| one_line(&n.get_str(map.purpose.as_deref().unwrap_or("purpose"))));
            if purpose.is_empty() {
                self.needs.push(need(&format!("{about}.purpose"), &format!("What is the room {name} for (one sentence)")));
            }
            let (here, first, everyone) = &members[i];
            let key_of = |m: &usize| people.iter().position(|p| p == m).map(|at| self.m.people[at].key.clone());
            let gone = here.iter().chain(first).filter(|m| !people.contains(m)).collect::<BTreeSet<_>>().len();
            if gone > 0 {
                self.notes.push(format!("{gone} who are in the room {name} are not in the pack"));
            }
            let first: Vec<String> = first.iter().filter(|m| here.contains(m)).filter_map(key_of).collect();
            for at in here.iter().filter_map(|m| people.iter().position(|p| p == m)) {
                self.m.people[at].rooms.push(key.clone());
            }
            self.rooms.push(json!({"key": key, "id": n.id, "name": name}));
            self.m.rooms.push(Room { key, name, purpose, first, everyone: *everyone });
        }
    }

    fn all_pictures(&mut self, ws: &Workspace, s: &Snapshot, r: &Req, sets: &Sets, people: &[usize], without: &Without) -> Result<(), String> {
        let Some(rc) = &s.cfg.resources else {
            return if r.photos.is_empty() { Ok(()) } else { Err("--photos: this folder has no pictures ([resources])".into()) };
        };
        let mut asked: BTreeSet<&str> = r.photos.iter().map(String::as_str).collect();
        let dir = std::env::temp_dir().join(format!("seogo-pack-{}", util::random_hex()));
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let aside = Aside(dir);
        let usual: Vec<(&str, Option<String>)> = ["made", "by", "source", "license"].iter().map(|f| (*f, sets.get("pictures", f))).collect();
        let mut unsaid = Vec::new();
        let mut drawn = 0;
        for (at, i) in people.iter().enumerate() {
            let n = &s.graph.nodes[*i];
            let (key, name) = (self.m.people[at].key.clone(), self.m.people[at].name.clone());
            let own =
                s.graph.of_type(&rc.node_type).map(|(_, x)| x).filter(|x| {
                    x.get_str("status") == "active" && x.get_str("owner") == n.id && [n.ty.as_str(), ""].contains(&x.get_str("owner_type").as_str())
                });
            let (mut portrait, mut references, mut others, mut expressions) = (0, 0, 0, 0);
            for x in own {
                let named = asked.remove(x.id.as_str());
                let kind = rc.kinds.iter().find(|k| k.name == x.get_str("kind"));
                let is = |what: &str| kind.is_some_and(|k| k.is_for(what));
                if without.pictures.contains(&x.id) || !(named || is("portrait") || is("reference") || is(ResourceKind::EXPRESSION)) {
                    continue;
                }
                let path = x.get_str("path");
                let mut say = |why: String| self.notes.push(format!("a picture of {name} is not in it ({}): {why}", x.id));
                let shows = if is("portrait") {
                    Shows::Portrait
                } else if is("reference") {
                    Shows::Reference(references + 1)
                } else if is(ResourceKind::EXPRESSION) {
                    Shows::Expression(expressions + 1)
                } else {
                    Shows::Other(others + 1)
                };
                match shows {
                    Shows::Portrait if portrait > 0 => {
                        say("there is another portrait".into());
                        continue;
                    }
                    Shows::Reference(k) if k > manifest::MOST_REFERENCES => {
                        say(format!("at most {} that show how somebody looks", manifest::MOST_REFERENCES));
                        continue;
                    }
                    Shows::Expression(_) if crate::faces::expression(&x.get_str(ResourceKind::EXPRESSION)).is_err() => {
                        say("it does not say which expression it is".into());
                        continue;
                    }
                    Shows::Expression(k) if k > manifest::MOST_EXPRESSIONS => {
                        say(format!("at most {} expressions of one person", manifest::MOST_EXPRESSIONS));
                        continue;
                    }
                    Shows::Other(k) if k > manifest::MOST_OTHERS => {
                        say(format!("at most {} others of one person", manifest::MOST_OTHERS));
                        continue;
                    }
                    _ => {}
                }
                let about = format!("picture:{}", x.id);
                let from = x.fields.get(FROM).cloned().unwrap_or_default();
                // another file may lie there by now: how that one was made nobody said
                let sha256 = x.get_str("sha256");
                let now = crate::faces::file(&ws.root, &path).and_then(|p| crate::txn::sha256_file(&p, MOST_SOURCE).ok());
                let same = sha256.is_empty() || now.is_none_or(|(is, _)| is == sha256);
                let value = |f: &str| {
                    let given = sets.get(&about, f);
                    let known = if f == "made" { crate::pictures::made_of(x).filter(|_| same) } else { from.get(f).map(value_str).filter(|v| !v.is_empty()) };
                    given.or(known).or_else(|| usual.iter().find(|(u, _)| *u == f).and_then(|(_, v)| v.clone())).unwrap_or_default()
                };
                let mut p =
                    manifest::Picture { made: value("made"), by: value("by"), source: value("source"), license: value("license"), ..Default::default() };
                if from.is_object() && p.license.is_empty() {
                    let of_pack = value_str(n.fields.get(FROM).and_then(|f| f.get("license")).unwrap_or(&Value::Null));
                    p.license = if of_pack.is_empty() { "ask".into() } else { of_pack };
                }
                if p.made == "photo" && !named {
                    say(format!("photos are asked for one by one: --photos {}", x.id));
                    continue;
                }
                if crate::files::private(&path) {
                    self.found.push(Found::new(Rule::SecretFile, &path, "files with this name usually hold a secret"));
                    continue;
                }
                let Some(file) = crate::faces::file(&ws.root, &path) else {
                    say(format!("its file is not on this computer ({path})"));
                    continue;
                };
                let copy = aside.0.join(&x.id);
                let made = match crate::convert::cleaned(&file, &copy, MOST_SOURCE) {
                    Ok(m) => m,
                    Err(e) => {
                        say(e);
                        continue;
                    }
                };
                let data = std::fs::read(&copy).map_err(|e| format!("{}: {e}", util::display_path(&copy)))?;
                let _ = std::fs::remove_file(&copy);
                if data.len() > super::MOST_PICTURE || crate::convert::pixels(&data).is_none_or(|n| n > super::MOST_PIXELS) {
                    say(format!("it is larger than {} MB or {} million pixels", super::MOST_PICTURE >> 20, super::MOST_PIXELS / 1_000_000));
                    continue;
                }
                let file = match shows {
                    Shows::Portrait => {
                        portrait += 1;
                        "portrait".into()
                    }
                    Shows::Reference(k) => {
                        references = k;
                        format!("reference-{k}")
                    }
                    Shows::Expression(k) => {
                        expressions = k;
                        p.expression = crate::faces::expression(&x.get_str(ResourceKind::EXPRESSION)).unwrap_or_default();
                        format!("expression-{k}")
                    }
                    Shows::Other(k) => {
                        others = k;
                        format!("picture-{k}")
                    }
                };
                p.file = format!("people/{key}/{file}.{}", made.ext);
                p.description = one_line(&sets.get(&about, "description").unwrap_or_else(|| x.get_str("description"))).replace('|', "/");
                p.description = p.description.chars().take(1000).collect::<String>().trim().into();
                if made.place {
                    self.found.push(Found::new(
                        Rule::PicturePlace,
                        &p.file,
                        "the picture of the folder says where it was taken. The copy in the pack does not",
                    ));
                }
                drawn += usize::from(same && crate::parts::part_of(x, crate::parts::SOURCE).is_some());
                if p.made.is_empty() || p.by.is_empty() {
                    unsaid.push(json!({"id": x.id, "of": name, "file": path}));
                }
                self.pictures.push(json!({"id": x.id, "of": name, "file": p.file, "made": p.made, "by": p.by, "license": p.license}));
                self.files.push(File { path: p.file.clone(), data });
                self.m.pictures.push(p);
            }
        }
        if let Some(id) = asked.first() {
            return Err(format!("--photos {id}: none of the people in this pack has an active picture with this id; `seogo call resource_list` shows them"));
        }
        if drawn > 0 {
            // (a pack has pictures and plain texts only: an SVG is a program, and may say more than it shows)
            self.notes.push(format!("the SVG of {drawn} drawn picture(s) stays here; the pictures themselves are in it"));
        }
        if !unsaid.is_empty() {
            for (field, ask) in [("made", "How were the pictures made: drawn, generated (by a program) or photo"), ("by", "Who made the pictures")] {
                let one = unsaid.iter().any(|u| self.pictures.iter().any(|p| p["id"] == u["id"] && p[field] == ""));
                if one {
                    let mut n = need(&format!("pictures.{field}"), ask);
                    n["ask"] = json!(format!("{}. For one of them alone: --set picture:<id>.{field}=<value>", n["ask"].as_str().unwrap_or_default()));
                    n["pictures"] = json!(unsaid);
                    self.needs.push(n);
                }
            }
        }
        Ok(())
    }

    /// The first lines of the list.
    fn top(&mut self, cfg: &Config, sets: &Sets, s: &Snapshot, people: &[usize]) {
        let get = |f: &str| sets.get("pack", f);
        self.m.made_with = util::version().into();
        self.m.created = util::today(cfg.settings.utc_offset_hours);
        self.m.version = get("version").unwrap_or_else(|| "1".into());
        self.m.summary = get("summary").unwrap_or_default();
        self.m.uses = get("uses").map(|u| u.split(',').map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect()).unwrap_or_default();
        let world = self.m.world.as_ref().map(|w| if w.name.is_empty() { w.kind.clone() } else { w.name.clone() }).filter(|n| !n.is_empty());
        let one = (self.m.people.len() == 1).then(|| self.m.people[0].name.clone());
        match get("name").or(world).or(one) {
            Some(n) => self.m.name = n,
            None => self.needs.push(need("pack.name", "What is the pack called")),
        }
        // (the key of one person alone is a good name too)
        let one = (self.m.people.len() == 1 && self.m.name == self.m.people[0].name).then(|| self.m.people[0].key.clone());
        match get("id").or_else(|| slug(&self.m.name)).or(one) {
            Some(id) => self.m.id = id,
            None => self.needs.push(need("pack.id", "A short name for the file, of small letters a-z, digits and -")),
        }
        let texts: Vec<&str> = self.files.iter().filter_map(|f| std::str::from_utf8(&f.data).ok()).collect();
        let facts = self.m.world.iter().flat_map(|w| &w.facts).map(String::as_str);
        let roles = self.m.people.iter().map(|p| p.role.as_str());
        match get("language").or_else(|| language(texts.into_iter().chain(facts).chain(roles)).map(Into::into)) {
            Some(l) => self.m.language = l,
            None => self.needs.push(need("pack.language", "In which language are the texts (such as en, ko or ja)")),
        }
        let (name, url) = (sets.get("author", "name"), sets.get("author", "url").unwrap_or_default());
        match name {
            Some(name) => self.m.author = Some(manifest::Author { name, url }),
            None => self.needs.push(need("author.name", "Who made it (a made-up name is fine; it stays the same in every version)")),
        }
        match get("license") {
            Some(l) => self.m.license = l,
            None => {
                let mut n = need("pack.license", "What may others do with it");
                n["values"] = json!(["CC-BY-4.0", "CC0-1.0", "CC-BY-SA-4.0", "CC-BY-NC-4.0", "ask"]);
                n["about"] = json!("CC-BY-4.0 (use it, and say who made it) suits most; ask: they ask the author first. Other words are fine too");
                self.needs.push(n);
            }
        }
        let other = |n: &Node| n.fields.get(FROM).is_some_and(|f| f["id"] == json!(self.m.id) && f["author"] != json!(self.m.author.as_ref().map(|a| &a.name)));
        if people.iter().any(|i| other(&s.graph.nodes[*i])) {
            self.notes.push(format!("the pack that some of them came from has the id {} too: give this one another, --set pack.id=<...>", self.m.id));
        }
    }

    /// What is not in the pack, by numbers and names: the user knows then what to write down elsewhere.
    fn what_stays(&mut self, cfg: &Config, s: &Snapshot, memories: &[MemoryItem], people: &[usize], docs: &Docs) {
        let owners = private::owners(cfg);
        let active = || memories.iter().filter(|m| m.status == ACTIVE);
        let of: BTreeSet<&str> = people.iter().map(|i| s.graph.nodes[*i].id.as_str()).collect();
        let theirs = active().filter(|m| of.contains(m.owner.as_str())).count();
        let personal = active().filter(|m| of.contains(m.owner.as_str()) && m.tags.iter().any(|t| t == PERSONAL)).count();
        let hidden = active().filter(|m| private::is_owner(&owners, &m.owner)).count();
        let used = ["name", "role", "emoji", "voice", "aliases", "rooms", "slug", "reason"];
        let mut fields = BTreeSet::new();
        for t in cfg.types.iter().filter(|t| self.types.contains(&t.name)) {
            let Some(w) = crate::write::events_of(t).and_then(|e| e.write.as_ref()) else { continue };
            fields.extend(w.fields.keys().filter(|f| !used.contains(&f.as_str())).cloned());
        }
        self.stays = json!({"memories_of_these_people": theirs, "private_memories": hidden});
        if personal > 0 {
            self.stays["personal"] = json!(format!(
                "{personal} of those memories are what people decided about themselves (`{PERSONAL}`). What others should have of it belongs into NOTES.md first"
            ));
        }
        if !fields.is_empty() {
            self.stays["fields"] = json!(fields);
        }
        if !docs.others.is_empty() {
            self.stays["texts"] = json!(docs.others);
        }
        self.stays["also"] = json!("rules, settings, what is known about the user, and the texts of rooms");
    }

    fn json(&self, found: &[Found]) -> Value {
        let m = &self.m;
        let mut v = json!({
            "dry_run": true,
            "pack": {"id": m.id, "version": m.version, "name": m.name, "language": m.language, "license": m.license, "author": m.author, "summary": m.summary},
            "people": self.people, "rooms": self.rooms, "pictures": self.pictures,
        });
        if let Some(w) = &m.world {
            v["world"] = json!({"kind": w.kind, "name": w.name, "line": w.line, "user": w.user, "call": w.call});
            v["facts"] = json!(self.facts);
        }
        if !m.credits.is_empty() {
            v["credits"] = json!(m.credits);
        }
        v["stays_here"] = self.stays.clone();
        v["taken_from"] = self.taken.clone();
        if !self.notes.is_empty() {
            v["notes"] = json!(self.notes);
        }
        if !m.people.is_empty() {
            v["ask_the_user"] = json!([REAL, WORKS]);
        }
        if found.iter().any(|f| f.rule == Rule::OtherName) {
            v["about_names"] = json!("seogo changes no text: leave the name as it is, take that person in too (--people), or stop and write the line anew");
        }
        v
    }
}

fn names_of<'a>(all: impl Iterator<Item = &'a String>) -> String {
    all.map(String::as_str).collect::<Vec<_>>().join(", ")
}

fn unique(all: Vec<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    all.into_iter().filter(|i| seen.insert(*i)).collect()
}

fn one_line(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Somebody who is in the folders of everybody.
fn of_seogo(cfg: &Config, g: &crate::graph::Graph, n: &Node) -> bool {
    let from = n.fields.get(FROM).is_some_and(|f| f["id"] == "seogo-friends" && f["author"] == "seogo");
    let faces = || {
        let rc = cfg.resources.as_ref()?;
        g.of_type(&rc.node_type).map(|(_, x)| x).find(|x| {
            x.get_str("status") == "active" && x.get_str("owner") == n.id && x.get_str("owner_type") == n.ty && starter::own_face(&x.get_str("sha256"))
        })
    };
    from || faces().is_some()
}

/// Which texts of people are which.
struct Docs {
    profile: Option<String>,
    notes: Option<String>,
    /// Of them nothing is taken.
    others: Vec<String>,
}

impl Docs {
    fn of(cfg: &Config, types: &[String], map: &Map) -> Docs {
        let targets: BTreeSet<&str> = persona::bundles_of(cfg, types).iter().map(|b| b.target.as_str()).collect();
        let cases: Vec<&CaseDef> = cfg.bundles.iter().filter(|b| targets.contains(b.target.as_str())).flat_map(|b| &b.cases).collect();
        let default = cfg.types.iter().filter(|t| types.contains(&t.name)).flat_map(|t| &t.default_docs).next().cloned();
        let profile = map.profile.clone().or_else(|| cases.iter().find_map(|c| c.docs.first()).cloned()).or(default);
        let later = || cases.iter().flat_map(|c| c.docs_on_demand.iter().map(|d| &d.name).chain(c.docs.iter().skip(1)).chain(&c.optional_docs));
        let notes = map.notes.clone().or_else(|| later().find(|d| Some(*d) != profile.as_ref()).cloned());
        let others: BTreeSet<String> = later().filter(|d| Some(*d) != profile.as_ref() && Some(*d) != notes.as_ref()).cloned().collect();
        Docs { profile, notes, others: others.into_iter().collect() }
    }
}

/// Who is in a room, who answers there first, and whether everybody answers a question to everybody.
pub(crate) fn members(ws: &Workspace, cfg: &Config, g: &crate::graph::Graph, room: usize) -> Result<Vec<usize>, String> {
    let map = Map::of(&ws.root, &[])?;
    let types = map.people.clone().map_or_else(|| persona::people_types(cfg), |t| vec![t]);
    Ok(in_room(cfg, g, room, &persona::bundles_of(cfg, &types), &map).0)
}

fn in_room(cfg: &Config, g: &crate::graph::Graph, i: usize, bundles: &[&crate::config::BundleDef], map: &Map) -> (Vec<usize>, Vec<usize>, bool) {
    let n = &g.nodes[i];
    let types = map.people.clone().map_or_else(|| persona::people_types(cfg), |t| vec![t]);
    for b in bundles.iter().filter(|b| b.target == n.ty) {
        let Ok((t, cases)) = bundle::chain(cfg, g, &b.name, &n.id) else { continue };
        for case in cases {
            let Ok(all) = bundle::members(g, t, case) else { continue };
            let all: Vec<usize> = all.into_iter().filter(|m| types.contains(&g.nodes[*m].ty) && persona::working(cfg, &g.nodes[*m])).collect();
            if all.is_empty() {
                continue;
            }
            let first = persona::leads(cfg, g, case, t, &all).unwrap_or_default();
            let says = n.doc(&case.target_doc).or(n.docs.first()).is_some_and(|d| d.text().contains(everyone::MARK));
            return (all, first, says);
        }
    }
    (Vec::new(), Vec::new(), false)
}

/// The names of folders in the pack. One stays the same in every version: it is the one of the pack
/// that somebody came from, or that of the folder here, or the number here.
#[derive(Default)]
struct Keys(BTreeSet<String>);

impl Keys {
    fn of(&mut self, n: &Node, letter: char) -> String {
        let from = n.fields.get(FROM).map(|f| value_str(&f["key"])).filter(|k| manifest::is_key(k));
        let folder = value_str(&n.get("folder").unwrap_or_default());
        let of_folder = || {
            let name = folder.rsplit('/').next().unwrap_or_default().trim_start_matches(|c: char| c.is_ascii_digit() || c == '-');
            slug(name).filter(|k| !["person", "room"].contains(&k.as_str()))
        };
        let id: String = n.id.to_lowercase().chars().filter(char::is_ascii_alphanumeric).take(30).collect();
        let mut key = from.or_else(of_folder).unwrap_or_else(|| format!("{letter}{id}"));
        if !self.0.insert(key.clone()) {
            key = format!("{letter}{id}");
            self.0.insert(key.clone());
        }
        key
    }
}

/// A name of small letters. None: it has others.
fn slug(name: &str) -> Option<String> {
    if name.chars().any(|c| c.is_alphanumeric() && !c.is_ascii()) {
        return None;
    }
    let words: Vec<String> =
        name.to_lowercase().replace(['\'', '\u{2019}'], "").split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(Into::into).collect();
    let mut key = String::new();
    for w in words {
        if key.len() + w.len() + 1 > 40 {
            break;
        }
        key = if key.is_empty() { w } else { format!("{key}-{w}") };
    }
    manifest::is_key(&key).then_some(key)
}

/// The language that most letters say. (`en` for all that are written with a to z: it is shown.)
fn language<'a>(texts: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    let (mut hangul, mut kana, mut ascii, mut others) = (0, 0, 0, 0);
    for c in texts.flat_map(str::chars).filter(|c| c.is_alphabetic()) {
        *match c {
            c if names::is_hangul(c) => &mut hangul,
            '\u{3040}'..='\u{30FF}' => &mut kana,
            c if c.is_ascii() => &mut ascii,
            _ => &mut others,
        } += 1;
    }
    let all = hangul + kana + ascii + others;
    match () {
        _ if all == 0 => None,
        _ if hangul * 5 > all => Some("ko"),
        _ if kana * 5 > all => Some("ja"),
        _ if ascii * 20 > all * 19 => Some("en"),
        _ => None,
    }
}

/// The text without comments and tags, and what was taken out: the line, and the words.
fn without_html(text: &str) -> (String, Vec<(usize, String)>) {
    static LINK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<(https?://[^\s<>]+)>").expect("a pattern of seogo"));
    // a comment that has a line of its own goes with the line
    static HTML: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?m)^[ \t]*<!--(?s:.*?)-->[ \t]*(?:\n|\z)|<!--(?s:.*?)-->|<[a-zA-Z/!?][^<>\n]*>").expect("a pattern of seogo"));
    let text = util::normalize_newlines(text.strip_prefix('\u{FEFF}').unwrap_or(text));
    let text = LINK.replace_all(&text, "$1").into_owned();
    let lines = look::Lines::of(&text);
    let found = HTML.find_iter(&text).map(|m| (lines.at(m.start()).0, one_line(m.as_str()))).collect();
    (HTML.replace_all(&text, "").into_owned(), found)
}

/// `--without`, looked up.
#[derive(Default)]
struct Without {
    people: Vec<usize>,
    rooms: Vec<usize>,
    facts: BTreeSet<String>,
    pictures: BTreeSet<String>,
}

impl Without {
    fn of(s: &Snapshot, people: &[String], all: &[String], memories: &[MemoryItem]) -> Result<Without, String> {
        let mut w = Without::default();
        for t in all {
            if let Some(id) = t.strip_prefix("fact:") {
                if !memories.iter().any(|m| m.id == id) {
                    return Err(format!("--without {t}: there is no fact with this id"));
                }
                w.facts.insert(id.into());
            } else if let Some(id) = t.strip_prefix("picture:") {
                w.pictures.insert(id.into());
            } else if let Some(k) = t.strip_prefix("room:") {
                let types: Vec<String> = persona::bundles_of(&s.cfg, people).iter().map(|b| b.target.clone()).collect();
                w.rooms.push(bundle::resolve(&s.graph, k, &types)?);
            } else {
                w.people.push(bundle::resolve(&s.graph, t, people)?);
            }
        }
        Ok(w)
    }
}

// ------------------------------------------------------------- what must not get out

/// What the texts of the pack are compared with. It knows the memories, and tells nothing of them.
struct Spy {
    /// Pieces of memories, as they compare, and whether they are of somebody who may be repeated
    /// after a question.
    pieces: Vec<(String, bool)>,
    /// Whole memories of others that are too short for that.
    short: BTreeSet<String>,
    private: Option<private::Names>,
    /// Those who are not in it, with their names.
    others: Vec<(String, Words)>,
    user: Option<Words>,
}

/// The shortest piece of a memory that is looked for, where a letter of Hangul, kana or Chinese
/// counts for one and a half.
const PIECE: usize = 12;
/// A whole memory from this length on is asked about.
const SHORT: usize = 6;

fn weight(t: &str) -> usize {
    t.chars().map(|c| if c as u32 >= 0x1100 { 3 } else { 2 }).sum::<usize>() / 2
}

/// The text as it compares: small letters, single spaces, and nothing that makes it bold.
fn plain(t: &str) -> String {
    util::nfc(&one_line(&util::nfc(t).replace(['*', '_', '`', '~'], "")).to_lowercase()).into_owned()
}

/// A line without what makes it one of a list, a quote or a heading.
fn bare(line: &str) -> &str {
    let marks = |c: char| c.is_whitespace() || matches!(c, '-' | '*' | '+' | '>' | '#' | '\u{2022}' | '\u{B7}');
    let l = line.trim_start_matches(marks);
    let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = (1..=3).contains(&(l.len() - rest.len()));
    let l = rest.strip_prefix(['.', ')']).filter(|r| number && r.starts_with(' ')).unwrap_or(l);
    l.trim_start_matches(marks)
}

fn ends(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '\n' | '\u{3002}')
}

/// Some lines as they compare.
fn joined(text: &str) -> String {
    let all: Vec<String> = text.lines().map(|l| plain(bare(l))).filter(|l| !l.is_empty()).collect();
    all.join(" ").trim_matches(|c: char| c.is_whitespace() || ends(c)).to_string()
}

/// Where the words are in the text, but not as a part of longer ones. A Korean word goes on with its
/// ending and is the same one.
fn words_at(text: &str, words: &str) -> Vec<usize> {
    let joins =
        |a: Option<char>, b: Option<char>| matches!((a, b), (Some(a), Some(b)) if a.is_alphanumeric() && b.is_alphanumeric() && a.is_ascii() == b.is_ascii());
    let korean = words.ends_with(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
    let alone = |(i, w): &(usize, &str)| {
        !joins(text[..*i].chars().next_back(), w.chars().next()) && (korean || !joins(w.chars().next_back(), text[i + w.len()..].chars().next()))
    };
    text.match_indices(words).filter(alone).map(|(i, _)| i).collect()
}

/// A memory, its lines and its sentences.
fn pieces(text: &str) -> BTreeSet<String> {
    let cut = text.split(ends).chain(text.lines()).chain([text]);
    cut.map(joined).filter(|p| weight(p) >= PIECE).collect()
}

fn words(all: Vec<String>, others: impl IntoIterator<Item = String>) -> Option<Words> {
    let all: Vec<Word> = all
        .into_iter()
        .filter(|n| n.trim().chars().count() > 1)
        .map(|old| Word { who: 0, kind: names::Kind::Full, old, new: "X".into(), shared: false })
        .collect();
    (!all.is_empty()).then(|| Words::new(&all, others))
}

fn names_in(w: &Words, line: &str) -> bool {
    w.may_be_in(&util::nfc(line)) && w.rewrite(line, Place { of: None, sure: true }, |_| true).count > 0
}

impl Spy {
    fn of(ws: &Workspace, s: &Snapshot, d: &Draft, memories: &[MemoryItem]) -> Spy {
        let cfg = &*s.cfg;
        let own = private::owners(cfg);
        let person = |id: &str| !private::is_owner(&own, id) && d.types.iter().any(|t| s.graph.node(t, id).is_some());
        let mut found: BTreeMap<String, bool> = BTreeMap::new();
        let mut short = BTreeSet::new();
        for m in memories.iter().filter(|m| m.owner != d.world) {
            for p in pieces(&m.text) {
                let may = person(&m.owner);
                found.entry(p).and_modify(|was| *was &= may).or_insert(may);
            }
            let whole = joined(&m.text);
            if !person(&m.owner) && (SHORT..PIECE).contains(&weight(&whole)) {
                short.insert(whole);
            }
        }
        let known = |n: &Node, i: usize| {
            let t = cfg.types.iter().find(|t| t.name == n.ty);
            let name = t.and_then(crate::graph::name_field).map(|f| n.get_str(f)).unwrap_or_default();
            let mut all = vec![name.clone()];
            all.extend(names::called_by(&name));
            all.extend(crate::rename::texts_of(&n.get("aliases").unwrap_or_default()));
            all.extend(s.graph.former_names(i).iter().cloned());
            all
        };
        let everybody: Vec<(usize, &Node)> = d.types.iter().flat_map(|t| s.graph.of_type(t)).collect();
        let ours: Vec<String> = everybody.iter().filter(|(_, n)| d.in_it.contains(&n.id)).flat_map(|(i, n)| known(n, *i)).collect();
        let is_ours = |x: &String| ours.iter().any(|o| same_name(o) == same_name(x));
        let others = everybody.iter().filter(|(_, n)| !d.in_it.contains(&n.id)).filter_map(|(i, n)| {
            let all: Vec<String> = known(n, *i).into_iter().filter(|x| !is_ours(x)).collect();
            Some((all.first()?.clone(), words(all, ours.clone())?))
        });
        let others = others.collect();
        let said = d.m.world.as_ref().map(|w| w.call.clone()).unwrap_or_default();
        let mut user: Vec<String> =
            memories.iter().filter(|m| m.status == ACTIVE && !person(&m.owner)).filter_map(|m| starter::call_of(&m.text)).map(Into::into).collect();
        // the records about the user have a name too, when somebody gave them one
        for n in s.graph.nodes.iter().filter(|n| n.id == "user" && cfg.memory.as_ref().is_some_and(|m| m.owner_types.contains(&n.ty))) {
            user.extend(Some(n.get_str("name")).filter(|x| !starter::usual_name(x) && !["The user", "User"].contains(&x.as_str())));
        }
        user.retain(|x| same_name(x) != same_name(&said) && !is_ours(x));
        Spy { pieces: found.into_iter().collect(), short, private: private::Names::of(&ws.root, cfg), others, user: words(user, ours.clone()) }
    }

    /// Whether a text has something of the user or something private.
    fn knows(&self, text: &str) -> bool {
        let t = joined(text);
        self.pieces.iter().any(|(p, may)| !may && t.contains(p.as_str()))
            || self.short.iter().any(|p| !words_at(&t, p).is_empty())
            || self.private.as_ref().is_some_and(|p| text.lines().any(|l| p.in_text(l)))
    }

    /// What of it is in the texts of the pack, and the lines (file, number) that no answer repeats.
    fn look(&self, files: &[File]) -> (Vec<Found>, BTreeSet<(String, usize)>) {
        let mut out = (Vec::new(), BTreeSet::new());
        for f in files.iter().filter(|f| f.path.ends_with(".md") || f.path == manifest::FILE) {
            let Ok(text) = std::str::from_utf8(&f.data) else { continue };
            if f.path == manifest::FILE {
                let list = manifest::read(text);
                for s in &list.said {
                    // (whoever made it said these on purpose)
                    let named = !(s.key.starts_with("author") || s.key.starts_with("credits") || s.key.contains("].by") || s.key == "world.call");
                    self.one(&f.path, &s.text, s.line, Some(&s.key), named, &mut out);
                }
            } else {
                self.one(&f.path, text, 1, None, true, &mut out);
            }
        }
        out
    }

    fn one(&self, file: &str, text: &str, first: usize, key: Option<&str>, named: bool, (out, quiet): &mut (Vec<Found>, BTreeSet<(String, usize)>)) {
        let mut say = |rule: Rule, what: String, line: usize, show: &str| {
            let mut f = Found::new(rule, file, what).line(first + line);
            f.key = key.map(Into::into);
            out.push(if show.is_empty() { f } else { f.text(show) });
        };
        let lines: Vec<&str> = text.lines().collect();
        // (a memory may be on several lines of the text)
        let (mut whole, mut starts) = (String::new(), Vec::new());
        for l in &lines {
            starts.push(whole.len());
            let l = plain(bare(l));
            if !l.is_empty() {
                whole += &l;
                whole.push(' ');
            }
        }
        let line_of = |at: usize| starts.partition_point(|s| *s <= at) - 1;
        let mut told = BTreeSet::new();
        for (piece, may) in &self.pieces {
            let Some(at) = whole.find(piece.as_str()) else { continue };
            let line = line_of(at);
            if !may {
                for (at, _) in whole.match_indices(piece.as_str()) {
                    quiet.extend((line_of(at)..=line_of(at + piece.len() - 1)).map(|l| (file.to_string(), first + l)));
                }
            }
            if !told.insert((line, *may)) {
                continue;
            }
            match may {
                true => say(Rule::OfPerson, "a memory of somebody here says the same. Is it meant for others?".into(), line, lines[line]),
                false => {
                    say(Rule::AboutUser, "this repeats something that is written down about the user, or that is private. It is in no pack".into(), line, "")
                }
            }
        }
        for words in &self.short {
            let at = words_at(&whole, words);
            let Some(one) = at.first() else { continue };
            quiet.extend(at.iter().flat_map(|at| line_of(*at)..=line_of(at + words.len() - 1)).map(|l| (file.to_string(), first + l)));
            say(Rule::ShortMemory, "a short memory about the user, or a private one, says the same. Is it meant for others?".into(), line_of(*one), "");
        }
        for (n, l) in lines.iter().enumerate() {
            if self.private.as_ref().is_some_and(|p| p.in_text(l)) {
                say(Rule::AboutUser, "this names what is private in this folder".into(), n, "");
            }
            if !named {
                continue;
            }
            for (name, _) in self.others.iter().filter(|(_, w)| names_in(w, l)) {
                say(Rule::OtherName, format!("{name} is not in the pack"), n, l);
            }
            if self.user.as_ref().is_some_and(|w| names_in(w, l)) {
                say(Rule::OtherName, "this is what the user is called here".into(), n, l);
            }
        }
    }
}

// ------------------------------------------------------------- the file

/// Where the pack goes. Never into a seogo folder, and never over a file.
fn target(ws: &Workspace, r: &Req, id: &str) -> Result<PathBuf, String> {
    let file = |n: usize| if n < 2 { format!("{id}{ENDING}") } else { format!("{id}-{n}{ENDING}") };
    match &r.to {
        Some(to) if !to.is_dir() => {
            if !to.to_string_lossy().to_lowercase().ends_with(".zip") {
                return Err(format!("--to {}: a pack is a file whose name ends with .zip, or give a folder that is there", util::display_path(to)));
            }
            outside(ws, to)?;
            if std::fs::symlink_metadata(to).is_ok() {
                return Err(format!("{} is there already, and is not written over: give another name with --to", util::display_path(to)));
            }
            Ok(to.clone())
        }
        to => {
            let dir = match to {
                Some(d) => d.clone(),
                None => {
                    let d = crate::connect::home().join("seogo-packs");
                    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
                    d
                }
            };
            outside(ws, &dir.join("x"))?;
            let free = (1..1000).map(|n| dir.join(file(n))).find(|p| std::fs::symlink_metadata(p).is_err());
            free.ok_or_else(|| format!("{} has too many packs of this name: --to", util::display_path(&dir)))
        }
    }
}

/// Refuse a place inside of this folder or of another one of seogo: git would take the file with it.
pub(crate) fn outside(ws: &Workspace, file: &Path) -> Result<(), String> {
    let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let above = parent.canonicalize().map_err(|_| format!("{} is not there; make it first, or choose another place", util::display_path(parent)))?;
    let root = ws.root.canonicalize().map_err(|e| e.to_string())?;
    let inside = above.ancestors().find(|a| *a == root || a.join("seogo.toml").exists());
    inside.map_or(Ok(()), |a| {
        Err(format!("{} is a seogo folder, and what is in it is saved and sent with it: choose a place outside of it", util::display_path(a)))
    })
}

/// The name of a file that is not finished.
pub(crate) fn part_of(to: &Path) -> PathBuf {
    let name = to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    to.with_file_name(format!("{name}.{}.part", util::random_hex()))
}

/// Take away what interrupted calls left beside it.
pub(crate) fn sweep(to: &Path, ending: &str) {
    let ours = |name: &str| {
        let Some((file, hex)) = name.strip_suffix(".part").and_then(|n| n.rsplit_once('.')) else { return false };
        file.ends_with(ending) && hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    };
    for e in to.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let old = e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|t| t > LEFT);
        if old && ours(&e.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Write it beside its place, look through what is on the disk, and give it its name.
fn write(to: &Path, files: &[File], fingerprint: &str, settings: &Settings, spy: &Spy) -> Result<(), String> {
    sweep(to, ENDING);
    let part = part_of(to);
    let made = fill(&part, files).map_err(|e| format!("{}: {e}", util::display_path(&part))).and_then(|()| {
        txn::fault::run("pack_export_part");
        let o = super::open(&part, Use::Import, settings)?;
        let p = o.pack.as_ref().filter(|p| p.fingerprint == fingerprint);
        let p = p.ok_or_else(|| format!("the finished file does not pass its own check; nothing was made: {}", o.json()))?;
        let again: Vec<File> = p.texts.iter().map(|(path, t)| File { path: path.clone(), data: t.clone().into_bytes() }).collect();
        if spy.look(&again).0.iter().any(|f| f.rule == Rule::AboutUser) {
            return Err("the finished file has something about the user in it; nothing was made".into());
        }
        match txn::put_new(&part, to) {
            Ok(true) => txn::sync_name(to),
            Ok(false) => Err(format!("{} is there by now, and is not written over; nothing was made", util::display_path(to))),
            Err(e) => Err(format!("{}: {e}", util::display_path(to))),
        }
    });
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

fn fill(part: &Path, files: &[File]) -> std::io::Result<()> {
    let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(part)?;
    let mut z = super::zip::Writer::new(f);
    for f in files {
        // (a picture is packed already)
        z.add(&f.path, &f.data, crate::convert::still(&f.data).is_none())?;
    }
    z.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_does_not_show_is_taken_out() {
        let (t, found) = without_html("# Sora\n<!-- seogo:faces -->\n- a <b>bold</b> word <!-- x\ny --> end\nsee <https://example.com/a>\n1 < 2, a <b\n");
        assert_eq!(t, "# Sora\n- a bold word  end\nsee https://example.com/a\n1 < 2, a <b\n");
        assert_eq!(found.iter().map(|(l, _)| *l).collect::<Vec<_>>(), [2, 3, 3, 3]);
    }

    #[test]
    fn a_name_becomes_a_key() {
        for (name, key) in
            [("Tidewater Lane", Some("tidewater-lane")), ("Ben's Boats!", Some("bens-boats")), ("\u{C18C}\u{B77C}", None), ("7", None), ("con", None)]
        {
            assert_eq!(slug(name).as_deref(), key, "{name}");
        }
    }

    #[test]
    fn the_language_is_what_most_letters_say() {
        let l = |t: &'static str| language([t].into_iter());
        assert_eq!((l("a round loaf"), l("\u{C18C}\u{B77C}\u{B294} Sora"), l("\u{421}\u{43E}\u{440}\u{430}"), l("1 2")), (Some("en"), Some("ko"), None, None));
    }

    #[test]
    fn a_memory_is_looked_for_in_pieces() {
        for t in ["- plays the cello", "* **plays** the cello", "3. plays the _cello_!", "> plays the\n> cello"] {
            assert_eq!(joined(t), "plays the cello", "{t}");
        }
        assert_eq!(joined("2026. was a year"), "2026. was a year");
        let at = |t: &str, w: &str| words_at(t, w).len();
        assert_eq!((at("the pin is 4829.", "pin is 4829"), at("pin is 48291", "pin is 4829"), at("dislikes tea", "likes tea")), (1, 0, 0));
        assert_eq!(at("\u{BE44}\u{BC88}\u{C740} 1234\u{C57C}", "\u{BE44}\u{BC88}\u{C740} 1234"), 1);
        // an ending of a Korean word belongs to the same words, and what is before does not
        let lives = "\u{AC15}\u{B0A8} \u{AC70}\u{C8FC}";
        assert_eq!((at(&format!("{lives}\u{D569}\u{B2C8}\u{B2E4}."), lives), at(&format!("\u{C2E0}{lives}"), lives)), (1, 0));
        assert_eq!(pieces("Likes tea. Has a scar on the left hand!\nshort").len(), 3);
        assert!(pieces("Likes tea").is_empty());
        // eight letters of Hangul and a space
        assert_eq!(pieces("\u{B545}\u{CF69}\u{C744} \u{BABB} \u{BA39}\u{B294}\u{B2E4}\u{ACE0}").len(), 1);
    }
}
