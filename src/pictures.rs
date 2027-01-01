//! What a registered picture shows, in words. The registry keeps the text
//! (`description`) and, when somebody looked at the file for it, who, when and
//! at which file (`_checked`). An answer says of a picture without such a text,
//! or with one of an older file, that it is to be looked at first. The same of a
//! video, which an agent cannot simply open: it looks at stills of it.

use crate::config::{Config, ResourcesConfig};
use crate::files;
use crate::graph::{Lookup, Node};
use crate::resources::{self, Change};
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::waiting::Waiting;
use crate::{parts, perms, txn};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

/// Who looked at the file, when (`by`, `on`), and which file that was (`sha256`,
/// `bytes`). Without the first two nobody noted a look, and it is only known
/// that the description is of that file.
pub(crate) const CHECKED: &str = "_checked";

/// How the picture was made (`how`, a word of [`crate::pack::manifest::MADE`]), and `of` which file
/// that is said: an older seogo replaces a file and leaves the note. What a program for pictures
/// writes into its files to say that they are generated is gone once seogo converted them.
pub(crate) const MADE: &str = "_made";

/// How a picture was made, when somebody said it of the file that is registered now, or the pack did
/// that it came with.
pub(crate) fn made_of(n: &Node) -> Option<String> {
    let of_pack = || n.fields.get(crate::pack::place::FROM)?.get("made");
    resources::of_now(n, MADE).and_then(|m| m.get("how")).or_else(of_pack).map(value_str).filter(|m| !m.is_empty())
}

/// The note for the registry. `svg`: it was drawn from one, and nobody needs to say so.
pub(crate) fn made(given: Option<&str>, svg: bool) -> Result<Option<&str>, String> {
    let words = crate::pack::manifest::MADE;
    match given {
        Some(m) if !words.contains(&m) => Err(format!("made {m:?}: use one of {}", words.join(", "))),
        Some("photo") if svg => Err("made \"photo\": an SVG is no photo; leave made out, or say \"drawn\" or \"generated\"".into()),
        None if svg => Ok(Some("drawn")),
        m => Ok(m),
    }
}

pub(crate) fn note_of_made(how: &str, sha256: &str) -> Value {
    json!({"how": how, "of": sha256})
}

/// How it is shown, and how conditions name it.
pub(crate) const SHOWN: [&str; 2] = ["checked", "checked_by"];

/// Most descriptions from before that are told of a file.
const BEFORE: usize = 20;

/// What `describe` says of a picture.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// There is a description, and the file is the one it is of.
    Done,
    None,
    Changed,
}

impl State {
    pub fn parse(s: &str) -> Result<State, String> {
        match s {
            "done" => Ok(State::Done),
            "none" => Ok(State::None),
            "changed" => Ok(State::Changed),
            _ => Err(format!("describe {s:?}: use \"done\", \"none\" or \"changed\"")),
        }
    }
}

/// The note of a check, unless there is none (or it was taken back).
pub(crate) fn checked(n: &Node) -> Option<&Map<String, Value>> {
    of_file(n).filter(|c| c.contains_key("on"))
}

/// The file that the description is of, when that is noted.
fn of_file(n: &Node) -> Option<&Map<String, Value>> {
    n.fields.get(CHECKED)?.as_object()
}

/// The note that the description is of another file than the one that is
/// registered now, when nobody noted a look at it.
pub(crate) fn older(hash: &str, bytes: Option<&str>) -> Value {
    let mut v = json!({"sha256": hash});
    if let Some(n) = bytes.and_then(|b| b.parse::<u64>().ok()) {
        v["bytes"] = json!(n);
    }
    v
}

/// `checked` and `checked_by`, as an answer and a condition have them.
pub(crate) fn shown(check: Option<&Map<String, Value>>) -> impl Iterator<Item = (String, Value)> + '_ {
    SHOWN.into_iter().zip(["on", "by"]).filter_map(move |(name, key)| Some((name.to_string(), check?.get(key)?.clone())))
}

/// What a writer names to say which description it read.
pub(crate) fn sha(description: &str) -> String {
    txn::sha256(description.as_bytes())[..16].to_string()
}

/// Whether a description says what is seen in it: a picture or a video.
fn is_seen(n: &Node) -> bool {
    matches!(files::media(&n.get_str("path")), Some("image" | "video"))
}

fn is_video(n: &Node) -> bool {
    files::media(&n.get_str("path")) == Some("video")
}

fn plain(s: &str) -> String {
    util::nfc(s.trim()).to_lowercase()
}

/// The registered pictures of a workspace, to be told apart by their descriptions.
pub(crate) struct Pictures<'s> {
    ws: &'s Workspace,
    s: &'s Snapshot,
    rc: &'s ResourcesConfig,
    waiting: std::sync::Arc<Waiting>,
    /// Texts that nobody checked and that several files have: written when
    /// they were registered together, of none of them.
    shared: HashSet<String>,
    /// How many bytes may be read to see whether files changed.
    left: Cell<u64>,
}

impl<'s> Pictures<'s> {
    /// `read`: most bytes that are read; more files are told by their size alone.
    pub fn new(ws: &'s Workspace, s: &'s Snapshot, rc: &'s ResourcesConfig, read: u64) -> Self {
        let mut first: HashMap<String, String> = HashMap::new();
        let mut shared = HashSet::new();
        for (_, n) in s.graph.of_type(&rc.node_type).filter(|(_, n)| n.get_str("status") == "active" && checked(n).is_none()) {
            let (text, hash) = (plain(&n.get_str("description")), n.get_str("sha256"));
            if !text.is_empty() && *first.entry(text.clone()).or_insert_with(|| hash.clone()) != hash {
                shared.insert(text);
            }
        }
        Pictures { ws, s, rc, waiting: ws.unsaved(), shared, left: Cell::new(read) }
    }

    /// Whether the text says what the picture shows, and is not only its name,
    /// its scene, its owner or a text for many.
    fn described(&self, n: &Node) -> bool {
        let text = plain(&n.get_str("description"));
        if text.is_empty() || checked(n).is_some() {
            return !text.is_empty();
        }
        let path = plain(&n.get_str("path"));
        let file = path.rsplit('/').next().unwrap_or_default();
        let kind = self.rc.kinds.iter().find(|k| k.name == n.get_str("kind"));
        let values = kind.into_iter().flat_map(|k| &k.fields).filter_map(|f| n.fields.get(f));
        let mut values = values.flat_map(|v| v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice));
        let (ty, owner) = (n.get_str("owner_type"), n.get_str("owner"));
        let owner = self.s.graph.node(&ty, &owner);
        let of_owner = || {
            let named = matches!(self.s.graph.lookup_exact(&text, std::slice::from_ref(&ty)), Lookup::Found(i) if Some(i) == owner);
            named || owner.is_some_and(|i| plain(&self.s.graph.nodes[i].label) == text)
        };
        let name = text == path || text == file || file.rsplit_once('.').is_some_and(|(stem, _)| stem == text);
        !(name || self.shared.contains(&text) || values.any(|v| plain(&value_str(v)) == text) || of_owner())
    }

    /// What to note when this picture's file is replaced: that its description
    /// is of the one before. None: there is no description, or a check says it.
    pub fn replaced(&self, n: &Node) -> Option<Value> {
        let note = is_seen(n) && of_file(n).is_none() && self.described(n);
        note.then(|| older(&n.get_str("sha256"), Some(&n.get_str("bytes"))))
    }

    /// Whether the file is another one than the description is of.
    fn changed(&self, n: &Node) -> bool {
        let of = |k: &str| of_file(n).and_then(|c| c.get(k)).map_or_else(|| n.get_str(k), value_str);
        let (hash, bytes) = (of("sha256"), of("bytes"));
        let path = n.get_str("path");
        if let Some(name) = files::waits(&self.waiting, &path) {
            return self.ws.read_file(&name).ok().flatten().is_some_and(|b| txn::sha256(&b) != hash);
        }
        let p = self.ws.root.join(&path);
        let Some(m) = std::fs::metadata(&p).ok().filter(|m| m.is_file()) else { return false };
        if m.len().to_string() != bytes {
            return true;
        }
        // (a video is not read for this, it may be of any size)
        let now = resources::read_before(&p).or_else(|| {
            self.left.set(self.left.get().checked_sub(m.len()).filter(|_| !is_video(n))?);
            resources::read(&p, self.rc.max_bytes).ok()
        });
        // not read: a note without a look says that it is of another file
        now.map_or_else(|| checked(n).is_none() && hash != n.get_str("sha256"), |(now, ..)| now != hash)
    }

    /// Whether this is a picture or a video in that state. Its file is only looked at when
    /// that says something.
    pub fn is(&self, n: &Node, want: State) -> bool {
        is_seen(n) && if want == State::None { !self.described(n) } else { self.state(n) == Some(want) }
    }

    /// None: this is no picture and no video.
    pub fn state(&self, n: &Node) -> Option<State> {
        is_seen(n).then(|| {
            if !self.described(n) {
                State::None
            } else if self.changed(n) {
                State::Changed
            } else {
                State::Done
            }
        })
    }

    /// Say in an answer about this file what is known of the picture. `v` has
    /// the values of the registry already, and whether the file is `here`.
    pub fn tell(&self, n: &Node, v: &mut Value, here: bool) {
        parts::tell(self.ws, n, v);
        let Some(state) = self.state(n) else { return };
        for (k, x) in shown(checked(n)) {
            if v.get(&k).is_none() && v["fields"].get(&k).is_none() {
                v[k] = x;
            }
        }
        match state {
            State::None => v["describe"] = json!("none"),
            State::Changed => v["describe"] = json!("changed"),
            State::Done => {}
        }
        if state != State::None {
            v["description_sha"] = json!(sha(&n.get_str("description")));
        }
        if !here {
            let note = v["note"].as_str().map(|s| format!("{s}. ")).unwrap_or_default();
            let what = if is_video(n) { "video" } else { "picture" };
            v["note"] = json!(format!("{note}The {what} {NOT_HERE}"));
        }
    }

    /// Whether every word is in the description or in a value of the fields of
    /// the kind: as `node_search` finds texts.
    pub fn says(&self, n: &Node, words: &[String]) -> bool {
        let kind = self.rc.kinds.iter().find(|k| k.name == n.get_str("kind"));
        let values = kind.into_iter().flat_map(|k| &k.fields).map(|f| n.get_str(f));
        let text = std::iter::once(n.get_str("description")).chain(values).collect::<Vec<_>>().join("\n");
        has(&text, words)
    }
}

pub(crate) fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| util::nfc(w).to_lowercase()).collect()
}

pub(crate) fn has(text: &str, words: &[String]) -> bool {
    let text = util::nfc(text).to_lowercase();
    words.iter().all(|w| text.contains(w.as_str()))
}

const NOT_HERE: &str = "is not on this computer: speak of it by its description only, never as if you had seen it";

/// Whether the caller may write a description down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Rights {
    Yes,
    No,
    /// It depends on the room, which a read does not name.
    Unknown,
}

/// `bound`: the room of the connection and its token.
pub(crate) fn rights(cfg: &Config, bound: Option<(&str, &str)>) -> Rights {
    let p = &cfg.permissions;
    if !cfg.write.enabled {
        return Rights::No;
    }
    let group = "resource";
    let ask = |room: &str, room_token: Option<&str>| {
        perms::authorize(cfg, &perms::Request { group, node_type: None, room: Some(room), room_token, actor: Some("-"), write: true }).is_ok()
    };
    let may = |role: &str| p.roles.iter().any(|r| r.name == role && r.groups.iter().any(|g| g == group));
    match bound {
        Some((room, token)) if ask(room, Some(token)) => Rights::Yes,
        Some(_) => Rights::No,
        None if p.rooms.is_empty() && ask("-", None) => Rights::Yes,
        None if !p.rooms.is_empty() && (may(&p.default_role) || p.rooms.iter().any(|r| may(&r.role))) => Rights::Unknown,
        None => Rights::No,
    }
}

/// What to do about the pictures of an answer: those with a description are not
/// opened, those without or with an old one are. Said in every answer, because
/// the rules of a folder that is older than this say nothing of it. None: there
/// are no pictures that could be opened.
pub(crate) fn next(shown: &Value, rights: Rights) -> Option<String> {
    let here: Vec<&Value> = shown.as_array()?.iter().filter(|v| v["exists"] == true).collect();
    let (videos, here): (Vec<&Value>, Vec<&Value>) =
        here.into_iter().partition(|v| v["absolute_path"].as_str().is_some_and(|p| files::media(p) == Some("video")));
    let any = |of: &[&Value], f: &dyn Fn(&Value) -> bool| of.iter().any(|v| f(v) || f(&v["registered"]));
    let describe = |v: &Value| v.get("describe").is_some();
    let open = any(&here, &describe).then(|| to_open(rights));
    let done = any(&here, &|v| v.get("description_sha").is_some() && v.get("describe").is_none()).then(|| described(rights));
    let video = (!videos.is_empty()).then(|| SHOW_VIDEO.to_string());
    let look = any(&videos, &describe).then(|| to_look(rights));
    let all: Vec<String> = open.into_iter().chain(done).chain(video).chain(look).collect();
    (!all.is_empty()).then(|| all.join(" "))
}

/// How a video gets into a chat, where `![]()` is for pictures only.
const SHOW_VIDEO: &str = "To show a video: its preview, ![](preview.absolute_path), on a line of its own, and below it a link, \
                          [a few words of what it is](absolute_path). Without `preview` only the link. Never put a video into ![]().";

/// What to do about a video without a description.
fn to_look(rights: Rights) -> String {
    let look = "A video with `describe` has no description, or one of an older file. Leave that alone unless the user asks what is in it, or to keep or sort it. \
                You can hardly open a video: when you can take stills from it (e.g. with ffmpeg, if this computer has it), take 6 to 8 spread evenly over `media.seconds` and look at all of them";
    let not = "Never tell a whole video from its preview or the name of its file";
    let write = "write what happens, in order: resource_update(id, text, checked=true, actor=<you>; for changed also expect_sha = its description_sha). \
                 When you cannot, say what the preview shows and that it is one moment of it, and do not use checked. What the user tells you of it is written without checked";
    match rights {
        Rights::No => format!("{look}, then say what happens. {not}."),
        _ => format!("{look}, then {write}. {not}."),
    }
}

/// What the answer says of a video that was just registered.
pub(crate) fn of_new_video(media: Option<&Value>, preview: bool, description: &str) -> Map<String, Value> {
    let mut says = Map::new();
    if let Some(m) = media.and_then(Value::as_object) {
        says.insert("media".into(), m.iter().filter(|(k, _)| *k != "of").map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>().into());
    }
    let mut next = Vec::new();
    if !preview {
        next.push(
            "It has no preview: when you can make a small picture of one moment, put it into the workspace and call resource_update(id, preview=<its path>)."
                .to_string(),
        );
    }
    if description.trim().is_empty() {
        next.push(to_look(Rights::Yes));
    }
    if !next.is_empty() {
        says.insert("next".into(), json!(next.join(" ")));
    }
    says
}

fn described(rights: Rights) -> String {
    let new = "resource_update(id, add, checked=true, actor=<you>, expect_sha=its description_sha)";
    let write = if rights == Rights::No { String::new() } else { format!(", then write what is new: {new}") };
    format!(
        "A picture with a description and no `describe`: speak from the description and do not open the file. \"Show me\" means that the user \
         wants to see it, not that you look: put ![](absolute_path) on a line of its own in your answer. Open it only when they ask for something \
         that the description does not say{write}. Say no file name, no path, and not that you added or corrected something."
    )
}

fn to_open(rights: Rights) -> String {
    let what = "`describe`: this picture has no description (none; the name of a file or a scene is none), or the file changed since (changed). \
                Before you speak of one of these, open its absolute_path and look";
    let quiet = "Then answer, without a word about files, looking or writing. Only the ones you speak of now, not the others.";
    let write = "write down what it shows: resource_update(id, text, checked=true, actor=<you>; for changed also expect_sha = its description_sha)";
    match rights {
        Rights::Yes => format!("{what}, then {write}. {quiet}"),
        Rights::Unknown => format!("{what}, then {write}. If the write is refused, only say what you see. {quiet}"),
        Rights::No => format!("{what}, then say what you see: nothing can be written down here. {quiet}"),
    }
}

/// The day of a text, the text, and who looked at the file for it.
type Told = (String, String, Option<Map<String, Value>>);

/// The descriptions that files had before, the newest first, by id.
pub(crate) fn history(ws: &Workspace, rc: &ResourcesConfig, ids: &HashSet<String>) -> Result<HashMap<String, Value>, String> {
    let bytes = ws.read_file(&rc.registry)?.unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else { continue };
        let get = |k: &str| o.get(k).map(value_str).unwrap_or_default();
        if ids.contains(&get("id")) && (o.contains_key("description") || o.contains_key(CHECKED)) {
            lines.push((get("op") != "register", get("date"), get("recorded"), i, o));
        }
    }
    // the order in which the registry is read
    lines.sort_by(|a, b| (a.0, &a.1, &a.2, a.3).cmp(&(b.0, &b.1, &b.2, b.3)));
    let mut all: HashMap<String, Vec<Told>> = HashMap::new();
    for (_, date, _, _, o) in lines {
        let list = all.entry(o.get("id").map(value_str).unwrap_or_default()).or_default();
        let before = list.last().cloned().unwrap_or_default();
        let text = o.get("description").map_or(before.1.clone(), value_str);
        let check = o.get(CHECKED).map_or(before.2.clone(), |c| c.as_object().cloned());
        if text == before.1
            && let Some(last) = list.last_mut()
        {
            last.2 = check;
        } else {
            list.push((date, text, check));
        }
    }
    let told = |(date, text, check): Told| {
        let mut v = json!({"description": text, "date": date});
        v.as_object_mut().expect("an object").extend(shown(check.as_ref()));
        v
    };
    let before = |mut list: Vec<Told>| -> Value {
        list.pop(); // the one it has now
        list.into_iter().rev().filter(|(_, text, _)| !text.trim().is_empty()).take(BEFORE).map(told).collect()
    };
    Ok(all.into_iter().map(|(id, list)| (id, before(list))).collect())
}

/// The file that somebody looked at: its hash and size.
pub(crate) type Seen = (String, u64);

/// The file of a change with `checked`, as it is now. Read before the write, so
/// that no other write waits for it.
pub(crate) fn seen(ws: &Workspace, c: &Change) -> Result<Option<Seen>, String> {
    if !c.checked {
        return Ok(None);
    }
    let [id] = c.ids else { return Err(ONE.into()) };
    let s = ws.before_write()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    let n = &s.graph.nodes[i];
    if !is_seen(n) {
        return Err(format!("{id} is no picture and no video; checked is for those"));
    }
    let path = n.get_str("path");
    if let Some(name) = files::waits(&ws.unsaved(), &path) {
        let b = ws.read_file(&name)?.ok_or_else(|| format!("{path} is not there any more"))?;
        return Ok(Some((txn::sha256(&b), b.len() as u64)));
    }
    let p = ws.root.join(&path);
    let (hash, bytes, _) = resources::read_before(&p)
        .map_or_else(|| resources::read(&p, u64::MAX), Ok)
        .map_err(|e| format!("{path}: {e}. checked says that you looked at this file; leave it out for what the user told you"))?;
    Ok(Some((hash, bytes)))
}

const ONE: &str = "add, checked and expect_sha are for one file at a time (`id`)";

/// The values that a change gives the description and its check. Refuses a
/// change of a checked description by somebody who did not read it.
pub(crate) fn change(p: &Pictures, nodes: &[&Node], c: &Change, seen: Option<Seen>, by: &str, today: &str) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    if c.add.is_some() && c.description.is_some() {
        return Err("give text (the whole description) or add (what is new in it), not both".into());
    }
    let one = c.add.is_some() || c.checked || c.expect_sha.is_some();
    if one && c.checked && c.replace_with.is_some() {
        return Err("checked is of the file that is there; replace the file first, then look at the new one".into());
    }
    if let Some(d) = c.description {
        out.insert("description".into(), json!(d));
    }
    if nodes.len() != 1 {
        if one {
            return Err(ONE.into());
        }
        let kept = nodes.iter().filter(|n| checked(n).is_some() && !n.get_str("description").trim().is_empty()).count();
        if c.description.is_some() && kept > 0 {
            return Err(format!("{kept} of these files have a checked description; change those one at a time, with expect_sha"));
        }
        return Ok(out);
    }
    let n = nodes[0];
    let now = n.get_str("description");
    let is = sha(&now);
    let about = c.description.is_some() || c.add.is_some() || c.checked;
    match c.expect_sha {
        Some(e) if e != is => {
            return Err(format!(
                "the description is not the one you read. Now it is (description_sha {is}): {now:?}. Put your change into it and call again with expect_sha={is}"
            ));
        }
        None if about && checked(n).is_some() && !now.trim().is_empty() => {
            return Err(format!(
                "this file has a checked description (description_sha {is}): {now:?}. Read it, then call again with expect_sha={is}; `add` puts something new behind it"
            ));
        }
        _ => {}
    }
    if let Some(more) = c.add {
        if more.trim().is_empty() {
            return Err("add: give what is new in the description".into());
        }
        // behind a mere name of the file there is nothing to be kept
        let text = if is_seen(n) && !p.described(n) || now.trim().is_empty() { more.to_string() } else { format!("{}\n{more}", now.trim_end()) };
        out.insert("description".into(), json!(text));
    }
    let text = out.get("description").map(value_str);
    if let Some((hash, bytes)) = seen {
        if text.as_ref().map_or(!p.described(n), |t| t.trim().is_empty()) {
            return Err("there is no description yet: give what is seen in it as text".into());
        }
        out.insert(CHECKED.into(), json!({"on": today, "by": by, "sha256": hash, "bytes": bytes}));
    } else if of_file(n).is_some() && text.is_some_and(|t| t.trim().is_empty() || checked(n).is_none() && c.add.is_none()) {
        out.insert(CHECKED.into(), Value::Null);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_write_a_description() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rooms.toml").to_string_lossy().replace('\\', "/");
        let cfg = |text: &str| -> Config { toml::from_str(&format!("schema_version = 1\n{text}")).unwrap() };
        let role = |name: &str, group: &str| format!("[[permissions.roles]]\nname = \"{name}\"\ngroups = [\"read\", \"{group}\"]\n");
        let room = |name: &str, role: &str| format!("[[permissions.rooms]]\nroom = \"{name}\"\nrole = \"{role}\"\n");
        let text = format!(
            "[write]\nenabled = true\n[permissions]\ndefault_role = \"guest\"\nrequire_room = true\nroom_tokens_file = \"{file}\"\n{}",
            role("guest", "memory")
        );
        let open = cfg(&text.replace("\"memory\"", "\"resource\""));
        assert_eq!(rights(&open, None), Rights::Yes);
        assert_eq!(rights(&cfg(&text), None), Rights::No);
        let rooms = cfg(&format!("{text}{}{}{}", role("hr", "resource"), room("HR", "hr"), room("Dev", "guest")));
        let (hr, dev) = (perms::issue_room_token(&rooms, "HR").unwrap(), perms::issue_room_token(&rooms, "Dev").unwrap());
        assert_eq!(rights(&rooms, None), Rights::Unknown);
        assert_eq!(rights(&rooms, Some(("HR", &hr))), Rights::Yes);
        assert_eq!(rights(&rooms, Some(("Dev", &dev))), Rights::No);
        let mut off = rooms.clone();
        off.write.enabled = false;
        assert_eq!(rights(&off, Some(("HR", &hr))), Rights::No);
    }
}
