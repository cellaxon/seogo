//! The people of a workspace for a panel beside the chats of an agent program:
//! who is in which room, with a small picture each, and a click that calls one.
//!
//! The panel itself (`adapters/<client>/panel/`) only shows what `seogo panel ...`
//! answers and holds no address, no token and no name. Every sentence that it
//! shows comes from here too (`[panel]` in `locales/<language>.toml`), so another
//! language needs no other panel.
//!
//! [`people`] is what a running server answers to `GET /panel`, so writes that are
//! answered and not in the files yet are in it; without a server the command makes
//! it from the files. Pictures are always read by the command: a server decodes none.

use crate::config::Config;
use crate::graph::{Graph, Node};
use crate::store::Workspace;
use crate::summary::text;
use crate::{client, persona, server, util};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod call;
pub mod install;

/// The form of the answers. A panel that does not know it says that it is too old.
pub const VERSION: u32 = 1;

/// Most people that one answer holds.
const MOST_PEOPLE: usize = 2_000;

/// Longest line under a name, in characters.
const LINE: usize = 80;

/// The client lets an answer be 1 MiB long; as base64 this many bytes of pictures fit.
const MOST_BYTES: usize = 700_000;

/// A picture up to this size is given as it is.
const AS_IT_IS: u64 = 200_000;

/// The side of a picture that was made smaller.
const SIDE: u32 = 96;

/// Largest file that is made smaller.
const MOST_FILE: u64 = 64 << 20;

/// Most small pictures kept on this PC.
const MOST_KEPT: usize = 2_000;

/// What a person chose for the panel, as far as the list depends on it.
#[derive(Debug, Default, Clone)]
pub struct Want {
    /// The field the list of everybody is grouped by; without it by the first room.
    pub group: Option<String>,
    /// Where the pictures are, e.g. `{_path}/avatar.webp`; without it the kind for portraits.
    pub picture: Option<String>,
}

/// One sentence of the panel.
pub(crate) fn say(lang: &str, name: &str, values: &[(&str, String)]) -> String {
    text::sentence(Some(lang), &format!("panel.{name}"), values)
}

/// What the panel itself shows: titles of its fields, and what it says when nothing answers.
const LABELS: [&str; 18] = [
    "refresh",
    "room",
    "open",
    "search",
    "everybody",
    "others",
    "nobody",
    "none-found",
    "calling",
    "opening",
    "yes",
    "no",
    "no-chat",
    "many-chats",
    "loading",
    "retry",
    "left-out",
    "nobody-here",
];

/// What a person typed after a question that takes Enter for a yes. None: no line at all, the input is over.
pub(crate) fn is_yes(line: &str) -> Option<bool> {
    let said = line.trim().to_lowercase();
    (!line.is_empty()).then(|| ["", "y", "yes", "\u{C608}", "\u{B124}", "\u{3147}"].contains(&said.as_str()))
}

fn labels(lang: &str) -> Value {
    LABELS.iter().map(|l| (l.to_string(), Value::String(say(lang, l, &[])))).collect::<Map<_, _>>().into()
}

fn one_line(s: &str) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(LINE) {
        Some((at, _)) => format!("{}...", line[..at].trim_end()),
        None => line,
    }
}

/// The people who work now.
pub(crate) fn working(cfg: &Config, g: &Graph) -> Vec<usize> {
    persona::types(cfg).iter().flat_map(|t| g.of_type(t)).filter(|(_, n)| persona::working(cfg, n)).map(|(i, _)| i).collect()
}

/// A room and those of its people who work now.
pub(crate) struct Room {
    pub id: String,
    pub label: String,
    pub people: Vec<usize>,
}

/// The rooms, by number.
pub(crate) fn rooms(cfg: &Config, g: &Graph) -> Vec<Room> {
    let mut all: BTreeMap<String, Room> = BTreeMap::new();
    let types = persona::types(cfg);
    for r in persona::rooms(cfg, g) {
        let (id, label) = (util::value_str(&r["id"]), util::value_str(&r["label"]));
        let mut people: Vec<usize> = Vec::new();
        for b in persona::bundles(cfg) {
            let Ok((t, cases)) = crate::bundle::chain(cfg, g, &b.name, &id) else { continue };
            for i in cases.iter().filter_map(|c| crate::bundle::members(g, t, c).ok()).flatten() {
                let n = &g.nodes[i];
                if types.contains(&n.ty) && persona::working(cfg, n) && !people.contains(&i) {
                    people.push(i);
                }
            }
        }
        all.entry(id.clone()).or_insert(Room { id, label, people });
    }
    all.into_values().collect()
}

/// `{field}` in a template becomes the field of the node. None: one of them is empty.
fn filled(template: &str, n: &Node) -> Option<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        let (key, behind) = after.split_once('}')?;
        let v = n.get_str(key);
        if v.is_empty() {
            return None;
        }
        out.push_str(before);
        out.push_str(&v);
        rest = behind;
    }
    Some(out + rest)
}

/// Whether the label says this beside the name already: `[designer]`, `(designer)`.
fn in_label(label: &str, line: &str) -> bool {
    let parts = label.split(['[', ']', '(', ')', '|', '/', '\u{B7}', '\u{2014}', '\u{2013}', ',']);
    parts.map(|p| p.trim().to_lowercase()).any(|p| p == line.trim().to_lowercase())
}

/// The letter for somebody without a picture: the first one of the name, not of what the label has
/// before it. Empty where the name has none.
fn letter(cfg: &Config, n: &Node) -> String {
    let name = call::written_name(cfg, n).unwrap_or_else(|| util::nfc(&n.label).into_owned());
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default()
}

/// The registered portrait of everybody who has one, by the id of the person.
fn portraits(cfg: &Config, g: &Graph) -> BTreeMap<(String, String), String> {
    let mut out = BTreeMap::new();
    let Some(rc) = &cfg.resources else { return out };
    for t in persona::types(cfg) {
        let Some(kind) = crate::guide::portrait(cfg, &t) else { continue };
        for (_, n) in g.of_type(&rc.node_type) {
            if n.get_str("status") == "active" && n.get_str("kind") == kind.name && n.get_str("owner_type") == t {
                out.insert((t.clone(), n.get_str("owner")), n.get_str("path"));
            }
        }
    }
    out
}

/// Everybody who works now and every room, as JSON. `files`: with the path of each
/// picture in the workspace, for the command; [`show`] takes them out again.
pub fn people(ws: &Workspace, want: &Want) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let all = working(cfg, g);
    let rooms = rooms(cfg, g);
    let portraits = if want.picture.is_none() { portraits(cfg, g) } else { BTreeMap::new() };
    let mut first: BTreeMap<usize, &str> = BTreeMap::new();
    for r in &rooms {
        for i in &r.people {
            first.entry(*i).or_insert(&r.label);
        }
    }
    let group = |i: usize, n: &Node| match &want.group {
        None => first.get(&i).map(|l| l.to_string()).unwrap_or_default(),
        Some(f) => {
            let v = match n.get(f) {
                Some(Value::Array(a)) => a.first().map(util::value_str).unwrap_or_default(),
                v => v.as_ref().map(util::value_str).unwrap_or_default(),
            };
            cfg.maps.get(f).and_then(|m| m.get(&v)).cloned().unwrap_or(v)
        }
    };
    let person = |i: usize| {
        let n = &g.nodes[i];
        let line = cfg.persona.basics.first().map(|f| one_line(&n.get_str(f))).filter(|l| !in_label(&n.label, l)).unwrap_or_default();
        let file = match &want.picture {
            Some(t) => filled(t, n),
            None => portraits.get(&(n.ty.clone(), n.id.clone())).cloned(),
        };
        let mut v = json!({"id": n.id, "name": one_line(&n.label), "line": line, "letter": letter(cfg, n), "group": one_line(&group(i, n))});
        if let Some(f) = file.filter(|f| picture(&ws.root, f).is_some()) {
            v["file"] = json!(f);
        }
        v
    };
    let shown: Vec<usize> = all.iter().copied().take(MOST_PEOPLE).collect();
    let room = |r: &Room| {
        let people: Vec<&String> = r.people.iter().filter(|i| shown.contains(i)).map(|i| &g.nodes[*i].id).collect();
        json!({"id": r.id, "name": one_line(&r.label), "people": people})
    };
    Ok(json!({
        "v": VERSION,
        "people": shown.iter().map(|i| person(*i)).collect::<Vec<_>>(),
        "left_out": all.len() - shown.len(),
        "rooms": rooms.iter().map(room).collect::<Vec<_>>(),
    }))
}

/// The first person of a room who works now: the name, and the file of the registered portrait.
pub(crate) fn first_portrait(root: &Path, cfg: &Config, g: &Graph, room: &str) -> Option<(String, PathBuf)> {
    let i = *rooms(cfg, g).iter().find(|r| r.id == room)?.people.first()?;
    let n = &g.nodes[i];
    let file = picture(root, portraits(cfg, g).get(&(n.ty.clone(), n.id.clone()))?)?;
    Some((call::written_name(cfg, n).unwrap_or_else(|| one_line(&n.label)), file))
}

/// The file of a picture, when it is a file of the workspace.
fn picture(root: &Path, rel: &str) -> Option<PathBuf> {
    crate::catalog::inside(root, rel).filter(|p| p.is_file())
}

/// What the server of the workspace knows, else what the files say. True: the server answered.
fn ask(ws: &Workspace, want: &Want) -> Result<(Value, bool), String> {
    match from_server(ws, want) {
        Some(v) => Ok((v, true)),
        None => people(ws, want).map(|v| (v, false)),
    }
}

fn from_server(ws: &Workspace, want: &Want) -> Option<Value> {
    let server::Running::Port(port) = server::running(ws) else { return None };
    let token = client::read_token(&ws.config().ok()?.server.token_file)?;
    let mut path = format!("/panel?workspace={}", client::enc(&ws.root.to_string_lossy()));
    for (k, v) in [("group", &want.group), ("picture", &want.picture)] {
        if let Some(v) = v {
            path.push_str(&format!("&{k}={}", client::enc(v)));
        }
    }
    let (status, body) = client::get_with_bearer(port, &token, &path, Duration::from_millis(500), Duration::from_secs(15)).ok()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    (status == 200 && v["v"] == VERSION).then_some(v)
}

/// That the server is off, with the command that starts it in this folder.
fn no_server(ws: &Workspace, lang: &str) -> String {
    let itself = crate::setup::load(&ws.root).ok().flatten().is_some_and(|s| s.server.autostart);
    say(lang, if itself { "no-server" } else { "no-server-by-hand" }, &[])
}

/// `seogo panel show`: everything the panel needs but the pictures.
pub fn show(ws: &Workspace, host: &crate::connect::Host, lang: Option<&str>) -> Result<Value, String> {
    let chosen = install::chosen(&ws.root)?;
    let lang = lang.map_or_else(|| chosen.language(), |l| text::language(Some(l)).to_string());
    let (mut v, server) = ask(ws, &chosen.want())?;
    for p in v["people"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        // where a file is on this PC is nothing the panel needs
        let has = p.remove("file").is_some();
        p.insert("face".into(), json!(has));
    }
    v["title"] = json!(chosen.name);
    v["lang"] = json!(lang);
    v["labels"] = labels(&lang);
    v["last"] = json!(call::last_room(&ws.root));
    let mut notes = Vec::new();
    match call::Chats::of(ws, host) {
        Ok(chats) => {
            for r in v["rooms"].as_array_mut().into_iter().flatten() {
                let n = chats.of_room(r["id"].as_str().unwrap_or_default()).len();
                r["hint"] = json!(if n == 1 { say(&lang, "hint", &[("room", util::value_str(&r["name"]))]) } else { String::new() });
                r["chats"] = json!(n);
            }
            v["home"] = json!(chats.home_room());
        }
        Err(e) => notes.push(e.say(&lang)),
    }
    if !server {
        notes.push(no_server(ws, &lang));
    }
    if let Some(n) = v["left_out"].as_u64().filter(|n| *n > 0) {
        notes.push(say(&lang, "left-out", &[("n", n.to_string())]));
    }
    if v["people"].as_array().is_none_or(Vec::is_empty) {
        notes = vec![say(&lang, "nobody", &[])];
    }
    v["notes"] = json!(notes);
    Ok(v)
}

// ------------------------------------------------------------------ pictures

/// What a picture is, by its first bytes. The panel gets no other kind.
fn mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// The picture of a file as the panel gets it: as it is, or a small one, which is
/// kept in the state folder of this PC. None: there is none that can be shown.
fn face(root: &Path, rel: &str) -> Option<(&'static str, Vec<u8>)> {
    let p = picture(root, rel)?;
    let about = std::fs::metadata(&p).ok()?;
    let as_it_is = |most: u64| {
        let b = (about.len() <= most).then(|| std::fs::read(&p).ok()).flatten()?;
        Some((mime(&b)?, b))
    };
    if about.len() <= AS_IT_IS {
        return as_it_is(AS_IT_IS);
    }
    // (a webp of others is not decoded by seogo: a big one is given while it fits)
    small(root, rel, &p, &about).map(|b| ("image/webp", b)).or_else(|| as_it_is(MOST_BYTES as u64))
}

fn small(root: &Path, rel: &str, p: &Path, about: &std::fs::Metadata) -> Option<Vec<u8>> {
    if about.len() > MOST_FILE {
        return None;
    }
    let changed = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let dir = crate::txn::local_folder(root, &["faces"], true).ok()?;
    let kept = dir.join(format!("{}.webp", &crate::txn::sha256(format!("{SIDE} {rel} {} {changed}", about.len()).as_bytes())[..32]));
    if let Ok(b) = std::fs::read(&kept) {
        // (an empty one: this file cannot be made smaller, which need not be tried each time)
        return (!b.is_empty()).then_some(b);
    }
    tidy(&dir);
    let new = dir.join(format!("{}.new", util::ulid()));
    let made = crate::convert::small(p, &new, SIDE, MOST_FILE).and_then(|()| std::fs::read(&new).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&new);
    let b = made.unwrap_or_default();
    let _ = util::replace_file(&kept, &b);
    (!b.is_empty()).then_some(b)
}

/// Make room for another small picture: they can all be made again.
fn tidy(dir: &Path) {
    let files = || std::fs::read_dir(dir).into_iter().flatten().flatten();
    if files().count() < MOST_KEPT {
        return;
    }
    let mut all: Vec<_> = files().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    all.sort();
    for (_, p) in all.iter().take(MOST_KEPT / 4) {
        let _ = std::fs::remove_file(p);
    }
}

/// `seogo panel faces`: the pictures of these people as far as they fit into one
/// answer; `left` are the others, to be asked for again.
pub fn faces(ws: &Workspace, ids: &[String]) -> Result<Value, String> {
    let chosen = install::chosen(&ws.root)?;
    let (v, _) = ask(ws, &chosen.want())?;
    let files: BTreeMap<&str, &str> = v["people"].as_array().into_iter().flatten().filter_map(|p| Some((p["id"].as_str()?, p["file"].as_str()?))).collect();
    let mut faces = Map::new();
    let mut left = Vec::new();
    let mut room = MOST_BYTES;
    for id in ids {
        if !left.is_empty() {
            left.push(id);
            continue;
        }
        let Some((kind, b)) = files.get(id.as_str()).and_then(|f| face(&ws.root, f)) else { continue };
        if b.len() > room {
            left.push(id);
            continue;
        }
        room -= b.len();
        faces.insert(id.clone(), json!(format!("data:{kind};base64,{}", util::base64(&b))));
    }
    Ok(json!({"v": VERSION, "faces": faces, "left": left}))
}
