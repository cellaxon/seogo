//! What becomes of a pack in a folder: the numbers its people and rooms get there, the lines of the
//! logs, the texts and the pictures. Nothing is written here. A new folder ([`super::new`]) and one
//! that is in use ([`super::import`]) take the same things from it.
//!
//! No text of a pack is ever part of a path, and none becomes a rule, a setting or a right.

use super::{Pack, Shows, check, manifest, same_name};
use crate::config::{Config, EventWrite, EventsDef, FieldKind, FieldSpec, RelationDef, ResourceKind, SourceDef, TypeDef};
use crate::txn::{self, Plan};
use crate::util::{self, value_str};
use crate::{everyone, persona, resources, starter, write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// In the line of a person, a room or a picture: which pack it came from. (An older seogo leaves a
/// name with `_` alone.)
pub(crate) const FROM: &str = "_from_pack";

/// Most lines of a pack that an answer shows for a name in them.
const MOST_LINES: usize = 20;

/// What the user chose about a pack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    /// Keys of people and rooms that stay out (`room:<key>` for a room).
    pub without: Vec<String>,
    /// `<key>.<field>=<value>`, such as another name.
    pub set: Vec<String>,
    /// For a folder with a world of the same name: `add` or `skip`.
    pub world: Option<String>,
}

/// Somebody, or a room, that the folder has already.
#[derive(Debug, Default)]
pub(crate) struct Known {
    pub id: String,
    pub name: String,
    /// Every word it is found by.
    pub names: Vec<String>,
    /// [`FROM`] of its line.
    pub from: Value,
    pub left: bool,
}

/// What the folder has already.
#[derive(Debug, Default)]
pub(crate) struct There {
    pub people: Vec<Known>,
    pub rooms: Vec<Known>,
    /// The highest numbers so far.
    pub last_person: u64,
    pub last_room: u64,
}

/// One that comes in.
#[derive(Debug)]
pub(crate) struct One {
    pub key: String,
    pub id: String,
    /// The type of its node.
    pub ty: String,
    pub name: String,
    /// Its name in the pack, when the folder has it under another one.
    pub was: Option<String>,
}

/// What comes in, and what does not.
#[derive(Debug, Default)]
pub(crate) struct Placed {
    pub people: Vec<One>,
    pub rooms: Vec<One>,
    /// Lines of the logs: (file, line).
    pub lines: Vec<(String, String)>,
    /// Lines of the registry, and each without what is new in it every time.
    pub pictures: Vec<(String, String)>,
    /// New files.
    pub files: Vec<(String, Vec<u8>)>,
    /// Who and what stays out, and why.
    pub out: Vec<Value>,
    /// What the user has to say first.
    pub needs: Vec<Value>,
    pub notes: Vec<String>,
}

/// A type whose nodes seogo can add: a line in a log and a folder.
struct Kind<'a> {
    t: &'a TypeDef,
    ev: &'a EventsDef,
    w: &'a EventWrite,
    /// The field with the name.
    name: &'a str,
}

impl<'a> Kind<'a> {
    fn of(cfg: &'a Config, ty: &str) -> Option<Kind<'a>> {
        let t = cfg.types.iter().find(|t| t.name == ty)?;
        let ev = write::events_of(t)?;
        let w = ev.write.as_ref()?;
        (w.folder.is_some() && w.folder_field.is_some()).then_some(())?;
        Some(Kind { t, ev, w, name: crate::graph::name_field(t)? })
    }

    fn spec(&self, field: &str) -> Option<&FieldSpec> {
        self.w.fields.get(field)
    }

    /// Whether a line may have this field.
    fn takes(&self, field: &str) -> bool {
        self.w.fields.is_empty() || self.spec(field).is_some()
    }

    fn docs(&self, cfg: &Config) -> HashSet<String> {
        let written = cfg.write.docs.get(&self.t.name).into_iter().flatten();
        written.chain(cfg.write.templates.get(&self.t.name).into_iter().flat_map(|t| t.keys())).cloned().collect()
    }

    /// The number of a new one.
    fn next(&self, last: &mut u64, plan: &mut Plan) -> String {
        match self.w.id_width {
            Some(width) => {
                *last += 1;
                format!("{:0width$}", *last)
            }
            None => {
                let id = util::ulid();
                plan.volatile(id.clone());
                id
            }
        }
    }

    /// The name of its folder and where that is. Of all fields only the number is in it: the rest
    /// may be what somebody wrote into the pack.
    fn folder(&self, id: &str, plain: &str) -> Result<(String, String), String> {
        let name = util::render_template(self.w.folder.as_deref().unwrap_or_default(), |k| Some(if k == "id" { id } else { plain }.to_string()));
        let path = self.w.folder_root.as_ref().map_or(name.clone(), |r| format!("{r}/{name}"));
        txn::plain_path(&path)?;
        Ok((name, path))
    }
}

/// The type of the people of a folder, and that of its rooms.
pub(crate) fn types(cfg: &Config) -> (Option<String>, Option<String>) {
    let people = persona::people_types(cfg);
    let rooms = persona::bundles_of(cfg, &people).into_iter().map(|b| b.target.clone()).find(|t| Kind::of(cfg, t).is_some());
    (people.into_iter().find(|t| Kind::of(cfg, t).is_some()), rooms)
}

/// Which pack it is: what stands in the line of everybody who comes from it.
pub(crate) fn from(p: &Pack, key: &str) -> Value {
    let m = &p.manifest;
    let mut v = json!({
        "id": m.id, "author": m.author.as_ref().map(|a| &a.name), "key": key, "language": m.language, "version": m.version, "fingerprint": p.fingerprint, "name": m.name
    });
    if let Some(s) = &p.source {
        v["source"] = json!(s);
    }
    if let Some(a) = m.author.as_ref().filter(|a| !a.url.is_empty()) {
        v["url"] = json!(a.url);
    }
    if !m.license.is_empty() {
        v["license"] = json!(m.license);
    }
    let of = |c: &&manifest::Credit| c.people.is_empty() || c.people.iter().any(|k| k == key);
    let credits: Vec<Value> = m.credits.iter().filter(of).map(|c| json!({"by": c.by, "source": c.source, "license": c.license})).collect();
    if !credits.is_empty() {
        v["credits"] = json!(credits);
    }
    v
}

/// Whether this one came from an earlier or another edition of the same pack: the `id` and the name
/// of the author are there and the same.
fn same_pack(from: &Value, m: &manifest::Manifest) -> bool {
    let author = m.author.as_ref().map(|a| a.name.as_str());
    from["id"] == json!(m.id) && author.is_some() && from["author"].as_str() == author
}

/// The choices, read.
#[derive(Default)]
struct Chosen<'a> {
    /// (it is a room, key)
    without: HashSet<(bool, &'a str)>,
    set: HashMap<(bool, &'a str), BTreeMap<&'a str, &'a str>>,
}

impl<'a> Chosen<'a> {
    fn of(m: &manifest::Manifest, c: &'a Choice) -> Result<Chosen<'a>, String> {
        let who = |t: &'a str| -> Result<(bool, &'a str), String> {
            let (room, key) = t.trim().strip_prefix("room:").map_or((false, t.trim()), |k| (true, k));
            let (person, place) = (m.people.iter().any(|p| p.key == key), m.rooms.iter().any(|r| r.key == key));
            match (room, person, place) {
                (false, true, _) => Ok((false, key)),
                (_, _, true) => Ok((true, key)),
                _ => {
                    let keys: Vec<String> = m.people.iter().map(|p| p.key.clone()).chain(m.rooms.iter().map(|r| format!("room:{}", r.key))).collect();
                    Err(format!("nobody and no room in the pack has the key {:?}; it has: {}", super::hidden::shown(t, 60), keys.join(", ")))
                }
            }
        };
        let mut out = Chosen::default();
        for t in c.without.iter().flat_map(|t| t.split(',')).filter(|t| !t.trim().is_empty()) {
            out.without.insert(who(t)?);
        }
        for t in &c.set {
            let how = || format!("{:?}: write <key>.<field>=<value>, for example sora.name=Sora Kim or room:home.name=Attic", super::hidden::shown(t, 60));
            let (left, value) = t.split_once('=').ok_or_else(how)?;
            let (key, field) = left.trim().rsplit_once('.').ok_or_else(how)?;
            if value.trim().is_empty() {
                return Err(how());
            }
            out.set.entry(who(key)?).or_default().insert(field.trim(), value.trim());
        }
        Ok(out)
    }
}

/// A value that the user gave, as the type of the field wants it.
fn typed(value: &str, spec: Option<&FieldSpec>) -> Value {
    let one = |v: &str| match spec.map(|s| s.kind) {
        Some(FieldKind::Bool) => v.parse::<bool>().map_or(json!(v), |b| json!(b)),
        Some(FieldKind::Integer) => v.parse::<i64>().map_or(json!(v), |n| json!(n)),
        _ => json!(v),
    };
    if spec.is_some_and(|s| s.list) { value.split(',').map(|v| one(v.trim())).collect() } else { one(value) }
}

/// Names that are taken, each with who has it.
struct Taken(HashMap<String, String>);

impl Taken {
    fn of(cfg: &Config, there: &[Known]) -> Taken {
        let mut t = Taken(HashMap::new());
        // whoever has the name of such a room gets what the settings allow there
        for r in &cfg.permissions.rooms {
            t.0.insert(same_name(&r.room), "a room that [permissions] in seogo.toml gives something to".into());
        }
        for k in there {
            for n in k.names.iter().chain([&k.id]) {
                t.0.insert(same_name(n), format!("{} {}{}", k.id, k.name, if k.left { " (not there any more)" } else { "" }));
            }
        }
        t
    }

    fn by(&self, name: &str) -> Option<&String> {
        self.0.get(&same_name(name))
    }

    fn take(&mut self, name: &str, who: &str) {
        self.0.insert(same_name(name), who.into());
    }
}

/// What everything here is made from.
pub(crate) struct Folder<'a> {
    pub cfg: &'a Config,
    pub there: There,
    /// Reads a template.
    pub read: &'a dyn Fn(&str) -> Result<String, String>,
}

/// Put a pack into a folder, on paper. `plan` learns which values are new every time.
pub(crate) fn place(f: &Folder, p: &Pack, c: &Choice, plan: &mut Plan) -> Result<Placed, String> {
    let (cfg, m) = (f.cfg, &p.manifest);
    let chosen = Chosen::of(m, c)?;
    let (people, rooms) = types(cfg);
    let mut out = Placed::default();
    let date = write::today(cfg);

    // the rooms first: people name them
    let mut room_ids: HashMap<&str, String> = HashMap::new();
    let mut new_rooms = Vec::new();
    let kind = rooms.as_deref().and_then(|t| Kind::of(cfg, t));
    let mut taken = Taken::of(cfg, &f.there.rooms);
    let mut last = f.there.last_room;
    for r in &m.rooms {
        let own = chosen.set.get(&(true, r.key.as_str())).cloned().unwrap_or_default();
        let stays = |why: String| json!({"room": r.key, "name": r.name, "why": why});
        let Some(k) = &kind else {
            out.out.push(stays("this folder has no rooms that seogo can add".into()));
            continue;
        };
        if chosen.without.contains(&(true, r.key.as_str())) {
            out.out.push(stays("you left it out".into()));
            continue;
        }
        if let Some(old) = f.there.rooms.iter().find(|o| same_pack(&o.from, m) && o.from["key"] == json!(r.key))
            && !own.contains_key("name")
        {
            if !old.left {
                room_ids.insert(&r.key, old.id.clone());
            }
            out.out.push(stays(before(old, m, "room:")));
            continue;
        }
        let name = own.get("name").copied().unwrap_or(&r.name).to_string();
        if let Some(who) = taken.by(&name) {
            out.needs.push(other_name(true, &r.key, &name, who));
            continue;
        }
        let id = k.next(&mut last, plan);
        taken.take(&name, &format!("room:{} of the pack", r.key));
        room_ids.insert(&r.key, id.clone());
        new_rooms.push((r, own, name, id));
    }

    let kind_of_people = people.as_deref().and_then(|t| Kind::of(cfg, t));
    if kind_of_people.is_none() && !m.people.is_empty() {
        return Err("this folder has no type for people that seogo can add somebody to (`[persona] types`, with a log and a folder for each); \
                    put the pack into a new folder: --into <new folder>"
            .into());
    }
    let in_room = people.as_deref().zip(rooms.as_deref()).and_then(|(person, room)| {
        cfg.relations.iter().find_map(|r| match r {
            RelationDef::Field { from, to, field, target_field, .. } if from == person && to == room && target_field == "id" => Some(field.as_str()),
            _ => None,
        })
    });
    let mut ids: HashMap<&str, String> = HashMap::new();
    let mut taken = Taken::of(cfg, &f.there.people);
    let mut last = f.there.last_person;
    let mut new_people = Vec::new();
    for h in &m.people {
        let own = chosen.set.get(&(false, h.key.as_str())).cloned().unwrap_or_default();
        let stays = |why: String| json!({"person": h.key, "name": h.name, "why": why});
        if chosen.without.contains(&(false, h.key.as_str())) {
            out.out.push(stays("you left them out".into()));
            continue;
        }
        if let Some(old) = f.there.people.iter().find(|o| same_pack(&o.from, m) && o.from["key"] == json!(h.key))
            && !own.contains_key("name")
        {
            if !old.left {
                ids.insert(&h.key, old.id.clone());
            }
            out.out.push(stays(before(old, m, "")));
            continue;
        }
        let name = own.get("name").copied().unwrap_or(&h.name).to_string();
        if let Some(who) = taken.by(&name) {
            out.needs.push(other_name(false, &h.key, &name, who));
            continue;
        }
        let Some(k) = &kind_of_people else { continue };
        let id = k.next(&mut last, plan);
        taken.take(&name, &format!("{} of the pack", h.key));
        ids.insert(&h.key, id.clone());
        new_people.push((h, own, name, id));
    }

    if let Some(k) = &kind {
        for (r, own, name, id) in new_rooms {
            let mut fields = Map::new();
            fields.insert(k.name.into(), json!(name));
            let first: Vec<&String> = r.first.iter().filter_map(|key| ids.get(key.as_str())).collect();
            let leads = cfg.bundles.iter().filter(|b| b.target == k.t.name).flat_map(|b| &b.cases).find_map(|c| c.lead_from.as_deref());
            let more = [Some(("purpose", json!(r.purpose))), leads.filter(|_| !first.is_empty()).map(|l| (l, json!(first)))];
            for (field, v) in more.into_iter().flatten().filter(|(field, _)| k.takes(field)) {
                fields.insert(field.into(), v);
            }
            out.needs.extend(filled(k, &mut fields, &own, &format!("room:{}", r.key))?);
            fields.insert(FROM.into(), from(p, &r.key));
            let (folder, line) = line(k, &id, "room", &fields, &date, plan)?;
            out.lines.push((k.ev.path.clone(), line));
            for (doc, text) in write::from_templates(cfg, k.t, &id, &fields, f.read)? {
                out.files.push((format!("{folder}/{doc}"), room_text(&text, r.everyone).into_bytes()));
            }
            if r.everyone && !out.files.iter().any(|(p, t)| p.starts_with(&folder) && std::str::from_utf8(t).is_ok_and(|t| t.contains(everyone::MARK))) {
                out.notes.push(format!("in {name} a question to everybody is not answered by everybody: the rooms of this folder have no such line"));
            }
            out.rooms.push(One { key: r.key.clone(), id, ty: k.t.name.clone(), was: (name != r.name).then(|| r.name.clone()), name });
        }
    }
    let Some(k) = &kind_of_people else { return Ok(out) };
    let docs = k.docs(cfg);
    let (mut no_place, mut too_large) = (0, 0);
    for (h, own, name, id) in new_people {
        let mut fields = Map::new();
        fields.insert(k.name.into(), json!(name));
        let mut aliases = h.aliases.clone();
        aliases.retain(|a| match taken.by(a).filter(|_| same_name(a) != same_name(&name)) {
            Some(who) => {
                out.notes.push(format!("{} does not get the other name {a:?}: it belongs to {who}", h.key));
                false
            }
            None => {
                taken.take(a, &format!("{} of the pack", h.key));
                true
            }
        });
        let in_rooms: Vec<&String> = h.rooms.iter().filter_map(|r| room_ids.get(r.as_str())).collect();
        let list = |field: &str| k.spec(field).is_some_and(|s| s.list);
        let more = [
            (!h.emoji.is_empty()).then(|| ("emoji", json!(h.emoji))),
            Some(("role", json!(h.role))),
            (!h.voice.is_empty() && k.spec("voice").is_some()).then(|| ("voice", json!(h.voice))),
            (!aliases.is_empty() && list("aliases")).then(|| ("aliases", json!(aliases))),
            in_room.filter(|field| list(field) || !in_rooms.is_empty()).map(|field| (field, if list(field) { json!(in_rooms) } else { json!(in_rooms[0]) })),
        ];
        for (field, v) in more.into_iter().flatten().filter(|(field, _)| k.takes(field)) {
            fields.insert(field.into(), v);
        }
        out.needs.extend(filled(k, &mut fields, &own, &h.key)?);
        let somewhere = in_room.is_some_and(|f| fields.get(f).is_some_and(|v| v.as_array().map_or(!v.is_null(), |a| !a.is_empty())));
        if !somewhere {
            out.notes.push(format!("{name} is in no room yet: node_update of the person says in which"));
        }
        fields.insert(FROM.into(), from(p, &h.key));
        let (folder, line) = line(k, &id, "person", &fields, &date, plan)?;
        out.lines.push((k.ev.path.clone(), line));
        let mut texts: BTreeMap<String, String> = write::from_templates(cfg, k.t, &id, &fields, f.read)?.into_iter().collect();
        if let Some(t) = texts.get_mut("PROFILE.md") {
            *t = with_voice(k.t, t, &h.voice);
        }
        for doc in ["PROFILE.md", "NOTES.md"] {
            let Some(text) = p.texts.get(&format!("people/{}/{doc}", h.key)) else { continue };
            if docs.contains(doc) {
                texts.insert(doc.into(), text.clone());
            } else {
                out.out.push(json!({"person": h.key, "name": h.name, "why": format!("this folder has no {doc} for people, so that text stays out")}));
            }
        }
        if docs.contains("PROFILE.md") {
            texts.entry("PROFILE.md".into()).or_insert_with(|| format!("# {name}\n\n- Voice: {}\n", h.voice));
        }
        out.files.extend(texts.into_iter().map(|(doc, text)| (format!("{folder}/{doc}"), text.into_bytes())));
        for pic in p.pictures.iter().filter(|c| c.person == h.key) {
            match picture(cfg, (&k.t.name, &id, &folder), p, pic, &name, &date)? {
                Some((path, line, same)) => {
                    out.files.push((path, pic.data.clone()));
                    out.pictures.push((line, same));
                }
                None if cfg.resources.as_ref().is_some_and(|rc| pic.data.len() as u64 > rc.max_bytes) => too_large += 1,
                None => no_place += 1,
            }
        }
        out.people.push(One { key: h.key.clone(), id, ty: k.t.name.clone(), was: (name != h.name).then(|| h.name.clone()), name });
    }
    if too_large > 0 {
        let most = cfg.resources.as_ref().map_or(0, |rc| rc.max_bytes);
        out.notes.push(format!("{too_large} picture(s) stay out: they are larger than this folder takes (`[resources] max_bytes`, {})", util::size_text(most)));
    }
    if no_place > 0 {
        out.notes.push(format!("{no_place} picture(s) stay out: this folder has no kind of picture with a place for them (`[resources]`)"));
    }
    // (they are about who comes in, and that is not known yet)
    if !out.needs.is_empty() {
        out.notes.clear();
    }
    Ok(out)
}

/// Why one that is there already does not come again.
fn before(old: &Known, m: &manifest::Manifest, of: &str) -> String {
    let version = value_str(&old.from["version"]);
    let which = match manifest::compare(&m.version, &version) {
        std::cmp::Ordering::Greater => format!(", from version {version}, and this is the newer {}", m.version),
        std::cmp::Ordering::Less => format!(", from version {version}, and this is the older {}", m.version),
        std::cmp::Ordering::Equal => String::new(),
    };
    let gone = if old.left { "; it is not active any more, and node_restore brings it back" } else { "" };
    format!(
        "here already as {} {}{which}{gone}. Nothing of it is changed. With another name (--set {of}{}.name=...) it comes in once more",
        old.id,
        old.name,
        value_str(&old.from["key"])
    )
}

fn other_name(room: bool, key: &str, name: &str, who: &str) -> Value {
    let key = if room { format!("room:{key}") } else { key.to_string() };
    json!({
        "about": key, "name": name, "taken_by": who,
        "ask": format!("the name is taken. Another name for the one from the pack: --set {key}.name=<name>; or leave it out: --without {key}. Whoever is here is never written over"),
    })
}

/// Put in what the user said, and tell what is still missing.
fn filled(k: &Kind, fields: &mut Map<String, Value>, own: &BTreeMap<&str, &str>, key: &str) -> Result<Vec<Value>, String> {
    for (field, value) in own.iter().filter(|(f, _)| **f != "name") {
        fields.insert(field.to_string(), typed(value, k.spec(field)));
    }
    let missing: Vec<&String> = k.w.required.iter().filter(|r| *r != "slug" && !fields.contains_key(*r)).collect();
    let needs = missing.iter().map(|r| {
        let value = match k.spec(r) {
            Some(s) if !s.values.is_empty() => format!("one of: {}", s.values.join(", ")),
            Some(FieldSpec { kind: FieldKind::Bool, .. }) => "true or false".into(),
            Some(FieldSpec { kind: FieldKind::Integer, .. }) => "a number".into(),
            Some(FieldSpec { kind: FieldKind::Date, .. }) => "a date as 2026-01-31".into(),
            _ => "value".to_string(),
        };
        let ask = format!("everybody in this folder has the field {r:?}, and the pack does not say it: --set {key}.{r}=<{value}>");
        json!({"about": key, "field": r, "value": value, "ask": ask})
    });
    let needs = needs.collect();
    write::check_event_fields(k.ev, k.w, fields)
        .map_err(|e| format!("{key} of the pack does not fit into this folder: {e}. Another value: --set {key}.<field>=<value>"))?;
    Ok(needs)
}

/// The folder of a new one and its line in the log.
fn line(k: &Kind, id: &str, plain: &str, fields: &Map<String, Value>, date: &str, plan: &mut Plan) -> Result<(String, String), String> {
    let (name, folder) = k.folder(id, plain)?;
    let mut all = Map::new();
    all.insert(k.w.folder_field.clone().unwrap_or_default(), json!(name));
    all.extend(fields.clone());
    Ok((folder, write::event_line(&write::event(plan, k.ev, date, &k.w.create, id, all))))
}

/// The text of a new room, which is made from the template of the folder.
fn room_text(text: &str, everyone: bool) -> String {
    if everyone || !text.contains(everyone::MARK) {
        return text.into();
    }
    let line = |l: &str| match l.contains(everyone::MARK) {
        true => starter::called_only(l).unwrap_or_else(|| l.replace(everyone::MARK, "").trim_end().to_string()),
        false => l.to_string(),
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n") + "\n"
}

/// The template of a person with the voice in the line that the folder reads it from.
fn with_voice(t: &TypeDef, text: &str, voice: &str) -> String {
    let of = |s: &SourceDef| match s {
        SourceDef::Dirs { extract, .. } | SourceDef::Files { extract, .. } => extract.iter().find(|e| e.field == "voice").map(|e| e.pattern.clone()),
        _ => None,
    };
    let Some(pattern) = t.sources.iter().find_map(of).filter(|_| !voice.is_empty()).and_then(|p| util::regex(&p).ok()) else { return text.into() };
    let line = |l: &str| {
        let new = format!("{} {voice}", l.trim_end());
        if !pattern.is_match(l) && l.trim_end().ends_with(':') && pattern.captures(&new).is_some_and(|c| c.get(1).is_some_and(|g| g.as_str() == voice)) {
            new
        } else {
            l.to_string()
        }
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n") + "\n"
}

/// Where a picture goes and its line in the registry, with and without what is new every time. None:
/// the folder has no place for it.
#[allow(clippy::type_complexity)]
fn picture(
    cfg: &Config,
    (ty, owner, folder): (&str, &str, &str),
    p: &Pack,
    pic: &super::Picture,
    name: &str,
    date: &str,
) -> Result<Option<(String, String, String)>, String> {
    let (what, file) = match pic.shows {
        Shows::Portrait => ("portrait", "portrait".to_string()),
        Shows::Reference(n) => ("reference", format!("reference-{n}")),
        Shows::Other(n) => ("photo", format!("picture-{n}")),
        Shows::Expression(n) => (ResourceKind::EXPRESSION, format!("expression-{n}")),
    };
    let fits = |k: &&ResourceKind| k.is_for(what) && k.owner_types.iter().any(|t| t == ty);
    let Some((rc, kind)) = cfg.resources.as_ref().and_then(|rc| Some((rc, rc.kinds.iter().find(fits)?))) else { return Ok(None) };
    let sha256 = txn::sha256(&pic.data);
    let file = resources::named_by_content(&format!("{file}.{}", pic.ext), &sha256);
    // (only what seogo chose: the name or the role may be any text of the pack)
    let whole = std::cell::Cell::new(kind.store.as_ref().is_some_and(|s| s.contains("{file}")));
    let known: HashMap<&str, &str> =
        [("file", file.as_str()), ("id", owner), ("_path", folder), ("_name", folder.rsplit('/').next().unwrap_or(folder))].into_iter().collect();
    let path = util::render_template(kind.store.as_deref().unwrap_or_default(), |k| {
        whole.set(whole.get() && known.contains_key(k));
        known.get(k).map(|v| v.to_string())
    });
    if !whole.get() || pic.data.len() as u64 > rc.max_bytes {
        return Ok(None);
    }
    txn::plain_path(&path)?;
    let said = p.manifest.pictures.iter().find(|x| x.file == pic.file);
    let mut origin = json!({"id": p.manifest.id, "version": p.manifest.version, "fingerprint": p.fingerprint, "file": pic.file});
    for (k, v) in said.iter().flat_map(|s| [("made", &s.made), ("by", &s.by), ("source", &s.source), ("license", &s.license)]).filter(|(_, v)| !v.is_empty()) {
        origin[k] = json!(v);
    }
    let text = said.map(|s| s.description.as_str()).filter(|d| !d.is_empty()).unwrap_or(name);
    let of = resources::File { rel: &path, hash: &sha256, bytes: pic.data.len() as u64 };
    let mut fields = Map::new();
    if let (Shows::Expression(_), Some(s)) = (pic.shows, said) {
        fields.insert(ResourceKind::EXPRESSION.into(), json!(s.expression));
    }
    let line = |id: &str, recorded: &str| resources::register_event(kind, (ty, owner), &of, text, (&fields, &[(FROM, &origin)]), id, (date, recorded));
    let (new, same) = (line(&format!("r-{}", util::ulid()), &util::now_rfc3339()), line("", ""));
    Ok(Some((path, new, same)))
}

/// The lines of the texts that come in with one of these words in them: somebody has another name
/// here, or the world of the pack is not here. They are shown and stay as they are.
pub(crate) fn lines_with(p: &Pack, placed: &Placed, words: &[&str]) -> Vec<Value> {
    let words: Vec<String> = words.iter().map(|w| same_name(w)).filter(|w| w.chars().count() > 1).collect();
    let comes = |path: &str| placed.people.iter().any(|o| path.starts_with(&format!("people/{}/", o.key)));
    let mut out = Vec::new();
    for (path, text) in p.texts.iter().filter(|(path, _)| comes(path)) {
        for (n, l) in text.lines().enumerate().filter(|(_, l)| words.iter().any(|w| same_name(l).contains(w.as_str()))) {
            if out.len() == MOST_LINES {
                return out;
            }
            out.push(json!({"file": path, "line": n + 1, "text": super::hidden::shown(l, check::MOST_SHOWN)}));
        }
    }
    out
}
