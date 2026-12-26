//! A click in the panel: whom it calls, in which chat, and with which words.
//!
//! Both numbers are looked up again here, so a panel that shows an old name calls
//! the right person. The words are tried first: [`speaker::called`] has to say that
//! they call these people and nobody else, as it will when the message arrives.

use super::{Room, VERSION, rooms, say, working};
use crate::connect::{self, Adapter, Chat, Connection, Host};
use crate::fail::{Fail, Kind};
use crate::graph::{self, Graph, Node};
use crate::speaker;
use crate::store::Workspace;
use crate::summary::text;
use crate::{config::Config, util};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// The same people are not called again in the same room for this many seconds.
const AGAIN: i64 = 10;

/// How long the client may take to answer.
const TIMEOUT: Duration = Duration::from_secs(30);

/// How long a message counts as being sent when nothing says what became of it: longer than the
/// client may take for it and for opening the chat.
const SENDING: i64 = 120;

/// Why there are no chats to look at.
pub(crate) enum NoChats {
    NotConnected,
    Silent(String),
}

impl NoChats {
    pub(crate) fn say(&self, lang: &str) -> String {
        match self {
            NoChats::NotConnected => say(lang, "not-connected", &[]),
            NoChats::Silent(client) => say(lang, "no-answer", &[("client", client.clone())]),
        }
    }
}

/// The open chats of the target that answers from this folder.
pub(crate) struct Chats {
    adapter: Adapter,
    c: Connection,
    /// The room of each one, and its number.
    open: Vec<(Option<String>, String)>,
    /// The title of a chat that has the name of one room, which was that of others before, and
    /// all these rooms.
    unclear: Vec<(String, Vec<String>)>,
}

impl Chats {
    pub(crate) fn of(ws: &Workspace, host: &Host) -> Result<Chats, NoChats> {
        let connections = connect::record(&ws.root).ok().flatten().map(|r| r.connections).unwrap_or_default();
        let c = connections.into_iter().next().ok_or(NoChats::NotConnected)?;
        let adapter = connect::adapters().into_iter().find(|a| a.client == c.client).ok_or(NoChats::NotConnected)?;
        let silent = |_| NoChats::Silent(adapter.title.clone());
        let all = connect::chats(host, &adapter, &c).map_err(silent)?;
        let s = ws.snapshot().map_err(silent)?;
        let room = |x: &Chat| if x.main { c.home_room.clone() } else { x.room(&s.cfg, &s.graph) };
        // a chat that belongs to no room is none that could be meant; without rooms there is only the main one
        let (mut open, mut unclear) = (Vec::new(), Vec::new());
        for x in all.iter().filter(|x| x.main || room(x).is_some()) {
            let before = if x.main { Vec::new() } else { connect::rooms_before(&s.cfg, &s.graph, x.called(&s.cfg, &s.graph)) };
            match before.is_empty() {
                true => open.push((room(x), x.id.clone())),
                false => unclear.push((x.title.clone(), room(x).into_iter().chain(before).collect())),
            }
        }
        Ok(Chats { adapter, c, open, unclear })
    }

    pub(crate) fn home_room(&self) -> &str {
        self.c.home_room.as_deref().unwrap_or_default()
    }

    /// The chats of a room ("" where there are no rooms).
    pub(crate) fn of_room(&self, room: &str) -> Vec<&str> {
        self.open.iter().filter(|(r, _)| r.as_deref().unwrap_or_default() == room).map(|(_, id)| id.as_str()).collect()
    }

    /// A command of the panel with everything in its place. The words are one argument each: no shell reads them.
    fn command(&self, words: &[String], chat: &str, message: &str) -> Vec<String> {
        words.iter().map(|w| connect::fill(w, &[("chat", chat), ("target", &self.c.target), ("text", message)])).collect()
    }
}

/// An answer to a click.
fn answer(state: &str, text: String) -> Value {
    json!({"v": VERSION, "state": state, "text": text})
}

/// The one chat of a room, or why there is not exactly one.
fn one<'c>(chats: &'c Chats, room: &Room, lang: &str) -> Result<&'c str, Value> {
    let name = [("room", room.label.clone())];
    let unclear = chats.unclear.iter().find(|(_, rooms)| rooms.contains(&room.id));
    match chats.of_room(&room.id).as_slice() {
        [] if unclear.is_some() => {
            let (title, rooms) = unclear.cloned().unwrap_or_default();
            Err(answer("unclear_chat", say(lang, "unclear-chat", &[("title", super::one_line(&title)), ("rooms", rooms.join(", "))])))
        }
        [] => Err(answer("no_chat", with_command(lang, "no-chat-in", room, Vec::new()))),
        [""] => Err(answer("old_client", say(lang, "old-client", &[("client", chats.adapter.title.clone())]))),
        [id] => Ok(id),
        all => Err(answer("many_chats", say(lang, "many-chats-in", &[&name[..], &[("n", all.len().to_string())]].concat()))),
    }
}

/// The sentence with the command that opens the chat of a room; without it where its name cannot stand in one.
fn with_command(lang: &str, sentence: &str, room: &Room, mut values: Vec<(&str, String)>) -> String {
    values.push(("room", super::one_line(&room.label)));
    match connect::for_command(&room.id, &room.label) {
        Some(word) => {
            values.push(("command", format!("seogo setup --open-chat \"{word}\"")));
            say(lang, sentence, &values)
        }
        None => say(lang, &format!("{sentence}-by-hand"), &values),
    }
}

/// The room with this number; "" is the whole folder where there are no rooms.
fn room_with(cfg: &Config, g: &Graph, id: &str) -> Option<Room> {
    let all = rooms(cfg, g);
    if id.is_empty() && all.is_empty() {
        return Some(Room { id: String::new(), label: String::new(), people: working(cfg, g) });
    }
    all.into_iter().find(|r| r.id == id)
}

/// `seogo panel open`: the chat of a room comes to the front.
pub fn open(ws: &Workspace, host: &Host, room: &str, lang: Option<&str>) -> Result<Value, String> {
    let lang = language(ws, lang)?;
    let s = ws.snapshot()?;
    let Some(room) = room_with(&s.cfg, &s.graph, room) else { return Ok(answer("no_room", say(&lang, "no-room", &[]))) };
    let chats = match Chats::of(ws, host) {
        Ok(c) => c,
        Err(e) => return Ok(answer("no_client", e.say(&lang))),
    };
    note_room(&ws.root, &room.id);
    let chat = match one(&chats, &room, &lang) {
        Ok(c) => c,
        Err(v) => return Ok(v),
    };
    Ok(match show(host, &chats, chat) {
        Ok(()) => answer("opened", String::new()),
        Err(()) => answer("not_opened", say(&lang, "not-opened", &[("room", room.label)])),
    })
}

fn show(host: &Host, chats: &Chats, chat: &str) -> Result<(), ()> {
    let said = host.run(&chats.command(&chats.adapter.panel.open, chat, ""), TIMEOUT).map_err(|_| ())?;
    if refused(&said) { Err(()) } else { Ok(()) }
}

fn language(ws: &Workspace, asked: Option<&str>) -> Result<String, String> {
    Ok(match asked {
        Some(l) => text::language(Some(l)).to_string(),
        None => super::install::chosen(&ws.root)?.language(),
    })
}

/// Whether an answer of the client says that it did nothing.
pub(super) fn refused(said: &str) -> bool {
    let v: Value = said.find('{').and_then(|at| serde_json::Deserializer::from_str(&said[at..]).into_iter().next()?.ok()).unwrap_or_default();
    v["ok"] == false
}

/// The same of a command that failed: only when it is certain that nothing arrived.
fn nothing_arrived(e: &Fail) -> bool {
    let bare: String = e.text.chars().filter(|c| !c.is_whitespace()).collect();
    bare.contains("\"effectsApplied\":false") || e.is(Kind::NotInstalled)
}

/// `seogo panel call`: call these people in a room, and bring its chat to the front.
pub fn call(ws: &Workspace, host: &Host, room: &str, ids: &[String], lang: Option<&str>) -> Result<Value, String> {
    let lang = language(ws, lang)?;
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    let Some(room) = room_with(cfg, g, room) else { return Ok(answer("no_room", say(&lang, "no-room", &[]))) };
    let all = working(cfg, g);
    let mut who: Vec<usize> = Vec::new();
    for id in ids {
        match all.iter().find(|i| g.nodes[**i].id == *id) {
            Some(i) if who.contains(i) => {}
            Some(i) => who.push(*i),
            None => return Ok(answer("gone", say(&lang, "gone", &[]))),
        }
    }
    if who.is_empty() {
        return Err("nobody to call; give --id".into());
    }
    let shown = who.iter().map(|i| super::one_line(&g.nodes[*i].label)).collect::<Vec<_>>().join(", ");
    // two clicks at once are one after the other here
    let dir = crate::txn::local_folder(&ws.root, &[], true)?;
    let _one = crate::txn::lock_file(&dir.join("panel.lock"), TIMEOUT)?;
    let chats = match Chats::of(ws, host) {
        Ok(c) => c,
        Err(e) => return Ok(answer("no_client", e.say(&lang))),
    };
    if let Some(i) = who.iter().find(|i| !room.people.contains(i)) {
        return Ok(elsewhere(cfg, g, &chats, &room, &who, *i, &lang));
    }
    let chat = match one(&chats, &room, &lang) {
        Ok(c) => c,
        Err(v) => return Ok(v),
    };
    let called = Called::new(&dir, &room.id, &who.iter().map(|i| g.nodes[*i].id.as_str()).collect::<Vec<_>>());
    if let Some(most) = called.lately() {
        let v = match show(host, &chats, chat) {
            // seogo was ended while it sent: nobody knows
            _ if most > AGAIN => answer("unknown", say(&lang, "unknown", &[])),
            Ok(()) => answer("just_called", say(&lang, "just-called", &[("name", shown)])),
            Err(()) => answer("sent_not_opened", say(&lang, "sent-not-opened", &[("name", shown)])),
        };
        called.again();
        return Ok(v);
    }
    let Some(message) = words(cfg, g, &room.people, &who, &lang) else {
        return Ok(answer("not_sent", say(&lang, "bad-name", &[("name", shown)])));
    };
    // noted before: whoever is stopped here may have sent it
    called.note(SENDING)?;
    match host.run(&chats.command(&chats.adapter.panel.send, chat, &message), TIMEOUT) {
        // the seconds count from now: the client may have taken longer than they are
        Ok(said) if !refused(&said) => called.again(),
        Err(e) if !nothing_arrived(&e) => {
            called.again();
            return Ok(answer("unknown", say(&lang, "unknown", &[])));
        }
        _ => {
            called.forget();
            return Ok(answer("not_sent", say(&lang, "not-sent", &[("client", chats.adapter.title.clone())])));
        }
    }
    note_room(&ws.root, &room.id);
    let mut v = match show(host, &chats, chat) {
        Ok(()) => answer("sent", say(&lang, "sent", &[("name", shown)])),
        Err(()) => answer("sent_not_opened", say(&lang, "sent-not-opened", &[("name", shown)])),
    };
    called.again();
    v["sent"] = json!(message);
    // the panel may have been open since before the server ended
    if matches!(crate::server::running(ws), crate::server::Running::No) {
        v["text"] = json!(format!("{} {}", util::value_str(&v["text"]), super::no_server(ws, &lang)));
        v["server"] = json!(false);
    }
    Ok(v)
}

/// What to do about somebody who is not in the room: the room with the most people
/// that has all of them and one open chat.
fn elsewhere(cfg: &Config, g: &Graph, chats: &Chats, room: &Room, who: &[usize], missing: usize, lang: &str) -> Value {
    let name = ("name", super::one_line(&g.nodes[missing].label));
    let with: Vec<Room> = rooms(cfg, g).into_iter().filter(|r| who.iter().all(|i| r.people.contains(i))).collect();
    // (of two with as many people the one with the lower number)
    let best = with.iter().filter(|r| chats.of_room(&r.id).len() == 1).rev().max_by_key(|r| r.people.len());
    let other = match (best, with.first()) {
        (Some(r), _) => r,
        (None, Some(r)) => {
            return answer("no_open_room", with_command(lang, "no-open-room", r, vec![name]));
        }
        (None, None) => return answer("in_no_room", say(lang, "in-no-room", &[name])),
    };
    let mut v = answer("elsewhere", say(lang, "elsewhere", &[name, ("here", room.label.clone()), ("room", other.label.clone())]));
    v["room"] = json!({"id": other.id, "name": other.label});
    v
}

/// Longest name that is sent, in characters.
const MOST_NAME: usize = 40;

/// Whether a name may be part of a message that the agent reads as the words of the user.
/// It comes from the workspace, so from whoever may push to it: it must be a name and
/// nothing that goes on as a sentence.
fn may_be_sent(name: &str) -> bool {
    // the end of a sentence or a part of one, in several scripts
    const ENDS: &str = "!?,;:\u{2026}\u{3002}\u{FF01}\u{FF1F}\u{FF0E}\u{FF61}\u{FF0C}\u{3001}\u{FF1B}\u{FF1A}\u{61F}\u{6D4}\u{60C}\u{61B}\u{964}\u{965}\u{589}\u{203C}\u{2047}\u{2048}\u{2049}";
    // marks that nobody sees, and those that turn the direction of a text (not the joiner in an emoji)
    let hidden = |c: char| matches!(c, '\u{AD}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{180E}' | '\u{200B}' | '\u{200C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}');
    let bad = |c: char| c.is_control() || hidden(c) || c.is_whitespace() && c != ' ' || ENDS.contains(c);
    // a point ends a short form: one letter, or a title
    let short = |word: &str| {
        let word = word.rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or_default();
        let one = word.chars().count() == 1 && word.chars().all(char::is_uppercase);
        one || ["dr", "mr", "mrs", "ms", "st", "jr", "sr", "prof"].contains(&word.to_lowercase().as_str())
    };
    !name.trim().is_empty() && name.chars().count() <= MOST_NAME && !name.contains(bad) && name.match_indices('.').all(|(at, _)| short(&name[..at]))
}

/// The first words that call exactly these people. None: also those with their numbers do not.
fn words(cfg: &Config, g: &Graph, members: &[usize], who: &[usize], lang: &str) -> Option<String> {
    let form = |names: Vec<String>| say(lang, "call", &[("names", names.join(", "))]);
    let called = |names: &[String]| form(names.iter().map(|n| say(lang, "called", &[("name", n.clone())])).collect());
    let exact = |text: &str| {
        let c = speaker::called(cfg, g, members, text);
        c.sure.len() == who.len() && who.iter().all(|i| c.sure.contains(i))
    };
    let label = |i: &usize| util::nfc(&g.nodes[*i].label).into_owned();
    let name = |i: &usize| written_name(cfg, &g.nodes[*i]).unwrap_or_else(|| label(i));
    let own: Vec<String> = who.iter().map(|i| own_call_name(cfg, &g.nodes[*i]).unwrap_or_else(|| name(i))).collect();
    let whole: Vec<String> = who.iter().map(name).collect();
    let long: Vec<String> = who.iter().map(label).collect();
    // the name that the panel shows first; a shorter one only where that calls somebody else too
    for names in [&whole, &own, &long].into_iter().filter(|names| names.iter().all(|n| may_be_sent(n))) {
        let text = called(names);
        if exact(&text) {
            return Some(text);
        }
    }
    // their numbers, with the names that may be sent
    if who.iter().map(|i| &g.nodes[*i].id).any(|id| !may_be_sent(id) || id.contains(char::is_whitespace)) {
        return None;
    }
    let numbered = |i: &usize, named: bool| {
        let id = ("id", g.nodes[*i].id.clone());
        match [label(i), name(i)].into_iter().find(|n| named && may_be_sent(n)) {
            Some(name) => say(lang, "with-number", &[("name", name), id]),
            None => say(lang, "by-number", &[id]),
        }
    };
    [true, false].into_iter().map(|named| form(who.iter().map(|i| numbered(i, named)).collect())).find(|text| exact(text))
}

/// The names of somebody that the ledger has.
fn names_in_ledger(cfg: &Config, n: &Node) -> Vec<String> {
    let t = cfg.types.iter().find(|t| t.name == n.ty);
    let fields = t.into_iter().flat_map(|t| graph::name_field(t).into_iter().chain(t.aliases.iter().map(String::as_str)));
    let all = fields.filter_map(|a| n.get(a)).flat_map(|v| match v {
        Value::Array(a) => a.iter().map(util::value_str).collect(),
        v => vec![util::value_str(&v)],
    });
    all.map(|a| util::nfc(a.trim()).into_owned()).filter(|a| !a.is_empty() && *a != n.id).collect()
}

/// The whole name as it is written down, without what else the label has. Nothing is taken off
/// it: whether the first syllable is a surname only the ledger could say.
pub(super) fn written_name(cfg: &Config, n: &Node) -> Option<String> {
    let label = util::nfc(&n.label).into_owned();
    let found = names_in_ledger(cfg, n).into_iter().find(|a| *a != label && label.contains(a.as_str()));
    found.or_else(|| {
        let bare = label.trim_matches(|c: char| !c.is_alphanumeric());
        (!bare.is_empty() && bare.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '.'))).then(|| bare.to_string())
    })
}

/// What somebody is called, where the ledger has that beside the name: a shorter form of it.
fn own_call_name(cfg: &Config, n: &Node) -> Option<String> {
    let name = written_name(cfg, n)?;
    names_in_ledger(cfg, n).into_iter().find(|a| *a != name && name.contains(a.as_str()))
}

/// The room that was chosen last: the panel begins with it. (The page of the panel
/// itself may keep nothing.) Without a note it begins with the room of the main chat.
const ROOM: &str = "panel-room";

fn note_room(root: &Path, id: &str) {
    if let Ok(dir) = crate::txn::local_folder(root, &[], true) {
        let _ = util::replace_file(&dir.join(ROOM), id.as_bytes());
    }
}

pub(crate) fn last_room(root: &Path) -> Option<String> {
    std::fs::read_to_string(crate::txn::local_folder(root, &[], false).ok()?.join(ROOM)).ok().filter(|r| r.len() < 300)
}

/// Who was called a moment ago.
struct Called {
    file: std::path::PathBuf,
    key: String,
}

impl Called {
    fn new(dir: &Path, room: &str, ids: &[&str]) -> Called {
        Called { file: dir.join("panel-called.json"), key: format!("{room} {}", ids.join(" ")) }
    }

    fn all(&self) -> serde_json::Map<String, Value> {
        let mut all: serde_json::Map<String, Value> = std::fs::read(&self.file).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        let now = util::now_secs();
        // [when, for how many seconds]
        all.retain(|_, v| matches!((v[0].as_i64(), v[1].as_i64()), (Some(at), Some(most)) if (0..most).contains(&(now - at))));
        all
    }

    /// For how many seconds that was noted.
    fn lately(&self) -> Option<i64> {
        self.all().get(&self.key)?[1].as_i64()
    }

    fn note(&self, most: i64) -> Result<(), String> {
        let mut all = self.all();
        all.insert(self.key.clone(), json!([util::now_secs(), most]));
        util::replace_file(&self.file, Value::Object(all).to_string().as_bytes())
    }

    /// It was sent, or may have been. (When this cannot be written the longer note stays.)
    fn again(&self) {
        let _ = self.note(AGAIN);
    }

    fn forget(&self) {
        let mut all = self.all();
        all.remove(&self.key);
        let _ = util::replace_file(&self.file, Value::Object(all).to_string().as_bytes());
    }
}
