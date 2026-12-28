//! What `seogo init` puts into an empty folder for a team of people: the first
//! person, the first room, its rules, and the texts new people and rooms start
//! from. All of it is plain files that belong to the user. Nothing here is read
//! again after `init`, and no other command brings a file back.
//!
//! The texts are in `locales/init/<language>`: a new language is a new folder
//! there and a line in [`LANGUAGES`].

use crate::util;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};

struct Texts {
    code: &'static str,
    names: &'static str,
    profile: &'static str,
    notes: &'static str,
    room: &'static str,
    new_profile: &'static str,
    new_notes: &'static str,
    rules: [(&'static str, &'static str); 4],
    /// The rule `personal`, by the answer to its question.
    personal: [(&'static str, &'static str); 3],
    /// Instead of those of the same name where nothing can be written down.
    closed: [(&'static str, &'static str); 3],
    /// The rule about the world, with `@NAME@` for what it is.
    world: &'static str,
    /// What people do with what stays on this PC, with `@ID@` for its owner: an end of that rule.
    private: &'static str,
    /// The worlds to choose from, each a pack without files beside its list: `worlds/<id>/pack.toml`.
    worlds: [&'static str; 5],
    /// The two who come with the first person, as a pack: its list, and the texts of each of [`FRIENDS`].
    friends: &'static str,
    friend_texts: [(&'static str, &'static str); 2],
}

macro_rules! text {
    ($code:literal, $name:literal) => {
        include_str!(concat!("../locales/init/", $code, "/", $name))
    };
}

macro_rules! texts {
    ($code:literal) => {
        Texts {
            code: $code,
            names: text!($code, "names.toml"),
            profile: text!($code, "PROFILE.md"),
            notes: text!($code, "NOTES.md"),
            room: text!($code, "ROOM.md"),
            new_profile: text!($code, "person/PROFILE.md"),
            new_notes: text!($code, "person/NOTES.md"),
            rules: [
                ("common", text!($code, "rules/common.md")),
                ("work", text!($code, "rules/work.md")),
                ("records", text!($code, "rules/records.md")),
                ("talk", text!($code, "rules/talk.md")),
            ],
            personal: [
                ("invent", text!($code, "personal/invent.md")),
                ("ask", text!($code, "personal/ask.md")),
                ("unknown", text!($code, "personal/unknown.md")),
            ],
            closed: [("records", text!($code, "closed/records.md")), ("ask", text!($code, "closed/ask.md")), ("unknown", text!($code, "closed/unknown.md"))],
            world: text!($code, "world.md"),
            private: text!($code, "private.md"),
            worlds: [
                text!($code, "worlds/company/pack.toml"),
                text!($code, "worlds/school/pack.toml"),
                text!($code, "worlds/village/pack.toml"),
                text!($code, "worlds/kingdom/pack.toml"),
                text!($code, "worlds/ship/pack.toml"),
            ],
            friends: text!($code, "friends/pack.toml"),
            friend_texts: [
                (text!($code, "friends/people/bori/PROFILE.md"), text!($code, "friends/people/bori/NOTES.md")),
                (text!($code, "friends/people/dduktak/PROFILE.md"), text!($code, "friends/people/dduktak/NOTES.md")),
            ],
        }
    };
}

/// The first one is used when nothing is asked for.
const LANGUAGES: &[Texts] = &[texts!("en"), texts!("ko")];
const CONFIG: &str = include_str!("../locales/init/personas.toml");
const WORLD: &str = include_str!("../locales/init/world.toml");
const FACE: &[u8] = include_bytes!("../locales/init/seorangi-face-512.webp");

/// The keys of the two who come with the first person, in the order of their numbers, and their faces.
const FRIENDS: [(&str, &[u8]); 2] =
    [("bori", include_bytes!("../locales/init/bori-face-512.webp")), ("dduktak", include_bytes!("../locales/init/dduktak-face-512.webp"))];

/// Who [`crate::pack`] takes for a pack that is part of seogo: this and a language.
pub const FRIENDS_PACK: &str = "seogo:friends-";

/// Whom `init` puts in: the first person with their two friends, the first person alone, nobody.
pub const WHO: [&str; 3] = ["all", "one", "no"];

/// Between several facts about the world in one line.
pub const FACTS: &str = " / ";

/// The id of the first person and of the first room, and the folder of each.
const PERSON: (&str, &str) = ("0001", "0001-guide");
const ROOM: (&str, &str) = ("01", "01-home");

/// The owner whose memories stay on this PC ([`crate::private`]).
pub const PRIVATE: &str = "user-private";

/// Files and folders of the workspace that `init` writes to. When one of them
/// is there, the folder has people of its own and gets nobody.
const PLACES: &[&str] = &["people", "people.jsonl", "rooms", "rooms.jsonl", "rules", "templates", "resources.jsonl", "memories", "memory.db"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Names {
    name: String,
    short: String,
    aliases: Vec<String>,
    role: String,
    room: String,
    purpose: String,
    language_line: String,
    voice_line: String,
    notes: String,
    personal: String,
    world: String,
    world_name: String,
    world_facts: String,
    you: String,
    call: String,
    later: String,
    /// The question who comes in, one of [`WHO`].
    who: String,
    world_label: String,
    world_unknown: String,
    world_in_memory: String,
    own_pack: String,
    own_pack_where: String,
    called_only: String,
    world_default: String,
    user_default: String,
    private_default: String,
    private: String,
    world_memory: String,
    user_memory: String,
    call_memory: String,
    interview: String,
    /// What the line says is settled, and how it asks.
    interview_open: [String; 2],
    interview_rest: [String; 2],
    interview_parts: [String; 3],
    interview_token: String,
}

/// What people do when they are asked something about themselves that is not
/// written down: decide and remember it, ask the user, or say so.
pub const PERSONAL: [&str; 3] = ["invent", "ask", "unknown"];

/// What the user says about the world the people live in (the background
/// everybody shares) and about themselves. An empty answer is not written down.
#[derive(Default, Clone)]
pub struct World {
    pub kind: String,
    pub name: String,
    /// One sentence that says what it is like.
    pub line: String,
    pub facts: Vec<String>,
    /// Who the user is in it, and what people call them.
    pub user: String,
    pub call: String,
}

/// A made-up world to choose from: one of `locales/init/<language>/worlds`.
#[derive(Clone)]
pub struct Sample {
    /// What `--world` takes.
    pub id: String,
    /// The use it suits best: work, learning or play.
    pub suits: String,
    pub kind: String,
    pub name: String,
    pub line: String,
    pub facts: Vec<String>,
    pub user: String,
    pub call: String,
    /// The first company and a room to suggest.
    pub people: Vec<crate::pack::manifest::Person>,
    pub room: crate::pack::manifest::Room,
}

impl Sample {
    pub fn world(&self) -> World {
        let s = self.clone();
        World { kind: s.kind, name: s.name, line: s.line, facts: s.facts, user: s.user, call: s.call }
    }
}

/// The worlds to choose from, in a language or the first one.
pub fn worlds(language: &str) -> Result<Vec<Sample>, String> {
    let t = LANGUAGES.iter().find(|t| t.code == language).unwrap_or(&LANGUAGES[0]);
    let one = |text: &&str| {
        let m = crate::pack::manifest::read(text).manifest?;
        let w = m.world?;
        let (suits, room) = (m.uses.into_iter().next()?, m.rooms.into_iter().next()?);
        Some(Sample { id: m.id, suits, kind: w.kind, name: w.name, line: w.line, facts: w.facts, user: w.user, call: w.call, people: m.people, room })
    };
    t.worlds.iter().map(|text| one(text).ok_or_else(|| format!("a world in locales/init/{}/worlds cannot be read", t.code))).collect()
}

/// The questions about [`World`], in its order.
pub struct WorldQuestions<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub facts: &'a str,
    pub user: &'a str,
    pub call: &'a str,
}

/// The first person and what comes with them, in one language.
pub struct Starter {
    texts: &'static Texts,
    names: Names,
    /// The two friends of the first person come too.
    pub friends: bool,
    /// One of [`PERSONAL`].
    pub personal: &'static str,
    pub world: World,
    /// The world is that of a pack.
    pub from_pack: bool,
    /// Whether memories can be written.
    pub remembers: bool,
    /// Whether people, rooms and rules can be, and so a conversation can
    /// settle what `init` leaves open.
    pub writes: bool,
    /// Each write needs the token of a room.
    pub tokens: bool,
    /// Whether people keep what is private on this PC ([`PRIVATE`]).
    pub private: bool,
    /// What `init` settled: the world, who the user is, the personal details, what stays on this PC.
    pub settled: [bool; 4],
}

pub fn languages() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|t| t.code)
}

/// In the rule `personal`: the user chose what it says, so the first interview does not ask.
pub const CHOSEN: &str = "<!-- seogo:chosen -->";

/// The rule for each answer of [`PERSONAL`] that this folder can have, in a
/// language or the first one. `remembers`: memories can be written.
pub fn personal_rules(language: &str, remembers: bool) -> Vec<(&'static str, &'static str)> {
    let t = LANGUAGES.iter().find(|t| t.code == language).unwrap_or(&LANGUAGES[0]);
    let all: &[(&str, &str)] = if remembers { &t.personal } else { &t.closed };
    all.iter().copied().filter(|(answer, _)| PERSONAL.contains(answer)).collect()
}

/// The end of the rule `world` about what stays on this PC, for this owner.
pub fn private_rule(language: &str, owner: &str) -> String {
    let t = LANGUAGES.iter().find(|t| t.code == language).unwrap_or(&LANGUAGES[0]);
    t.private.replace("@ID@", owner)
}

/// The line of `seogo.toml` that makes [`PRIVATE`].
pub fn private_record(language: &str) -> Result<String, String> {
    let name = toml::Value::from(Starter::new(language)?.names.private_default);
    Ok(format!("{{ id = \"{PRIVATE}\", name = {name}, memory = \"private\" }}"))
}

/// Instead of this line of a room, which says that everybody answers a question to everybody: one
/// that does not. None: somebody wrote the line themselves.
pub(crate) fn called_only(line: &str) -> Option<String> {
    let t = LANGUAGES.iter().find(|t| t.room.lines().any(|l| l.trim_end() == line.trim_end()))?;
    Some(Starter::new(t.code).ok()?.names.called_only)
}

/// Whether a memory about the user says who they are in the world, and whether it says what to call
/// them, in any language of `init`.
pub(crate) fn about_user(text: &str) -> [bool; 2] {
    let begins = |of: &str| of.split('{').next().is_some_and(|b| !b.is_empty() && text.starts_with(b));
    let all: Vec<Names> = languages().filter_map(|l| Some(Starter::new(l).ok()?.names)).collect();
    [all.iter().any(|n| begins(&n.user_memory)), all.iter().any(|n| begins(&n.call_memory))]
}

/// What `init` wrote down with one of these texts, when this memory is that: what stood in the place
/// of `{...}`.
fn answer(text: &str, of: impl Fn(&Names) -> &String) -> Option<&str> {
    languages().filter_map(|l| Some(Starter::new(l).ok()?.names)).find_map(|n| {
        let (before, after) = of(&n).split_once('{')?;
        let after = after.split_once('}')?.1;
        text.trim().strip_prefix(before)?.strip_suffix(after).filter(|t| !t.is_empty())
    })
}

/// What people call the user, when this memory says that.
pub(crate) fn call_of(text: &str) -> Option<&str> {
    answer(text, |n| &n.call_memory)
}

/// What the world is called (its kind and its name as one text) and what it is like, when this
/// memory is the line that `init` and packs write about it.
pub(crate) fn world_in(text: &str) -> Option<(&str, &str)> {
    let all = answer(text, |n| &n.world_memory)?;
    Some(all.split_once(". ").unwrap_or((all, "")))
}

/// The kind and the name of a world in the text for both. `names`: names it may have.
pub(crate) fn kind_and_name(text: &str, names: &[&str]) -> (String, String) {
    for n in languages().filter_map(|l| Some(Starter::new(l).ok()?.names)) {
        let label = |kind: &str, name: &str| util::render_template(&n.world_label, |k| Some(if k == "kind" { kind } else { name }.to_string()));
        for name in names.iter().filter(|x| !x.is_empty()) {
            let kind = label("\0", name);
            if let Some((before, after)) = kind.split_once('\0')
                && let Some(kind) = text.strip_prefix(before).and_then(|t| t.strip_suffix(after)).filter(|t| !t.is_empty())
            {
                return (kind.into(), (*name).to_string());
            }
        }
        // a mark between the two, and not only a space
        let mark = label("\0", "\0").trim_matches('\0').to_string();
        if !mark.trim().is_empty()
            && let Some((a, b)) = text.split_once(&mark)
            && !b.contains(&mark)
        {
            return if label("1", "2").starts_with('1') { (a.into(), b.into()) } else { (b.into(), a.into()) };
        }
    }
    (String::new(), text.into())
}

/// What versions before 0.6.2 called them in new folders, and what those folders still have.
const FORMER_NAMES: [&str; 1] = ["User, on this PC only"];

/// Whether `init` gives one of the parts of the world this name, or gave it.
pub(crate) fn usual_name(name: &str) -> bool {
    let of = |n: &Names| [&n.world_default, &n.user_default, &n.private_default].iter().any(|d| d.as_str() == name);
    FORMER_NAMES.contains(&name) || languages().filter_map(|l| Some(Starter::new(l).ok()?.names)).any(|n| of(&n))
}

/// Whether this hash is that of a face that comes with seogo.
pub(crate) fn own_face(sha256: &str) -> bool {
    std::iter::once(FACE).chain(FRIENDS.map(|(_, f)| f)).any(|f| crate::txn::sha256(f) == sha256)
}

/// The files of the pack with the two friends of the first person, by its name ([`FRIENDS_PACK`]):
/// for a folder that is in use.
pub(crate) fn friends_pack(name: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let t = LANGUAGES.iter().find(|t| name.strip_prefix(FRIENDS_PACK) == Some(t.code))?;
    let mut out: Vec<(String, Vec<u8>)> = vec![("pack.toml".into(), t.friends.into())];
    for ((key, face), (profile, notes)) in FRIENDS.into_iter().zip(t.friend_texts) {
        let texts = [("PROFILE.md", profile.as_bytes()), ("NOTES.md", notes.as_bytes()), ("portrait.webp", face)];
        out.extend(texts.map(|(file, data)| (format!("people/{key}/{file}"), data.to_vec())));
    }
    Some(out)
}

/// The language of `init` for a tag such as `pt-BR`.
pub(crate) fn language(tag: &str) -> Option<&'static str> {
    let first = tag.split('-').next()?;
    languages().find(|l| *l == first)
}

/// What is in the way of a first person in this folder.
pub fn in_the_way(dir: &Path) -> Vec<&'static str> {
    PLACES.iter().copied().filter(|p| std::fs::symlink_metadata(dir.join(p)).is_ok()).collect()
}

/// Whether there is nothing in this folder that a workspace could be about:
/// only hidden files, and files in capitals such as README.md, LICENSE or the
/// instructions for agents.
pub fn is_empty(dir: &Path) -> bool {
    let about = |e: std::fs::DirEntry| {
        let name = e.file_name().to_string_lossy().to_string();
        let stem = name.split('.').next().unwrap_or_default();
        let capitals = stem.chars().any(char::is_uppercase) && !stem.chars().any(char::is_lowercase);
        !(name.starts_with('.') || (capitals && e.path().is_file()))
    };
    std::fs::read_dir(dir).map_or(true, |entries| !entries.flatten().any(about))
}

impl Starter {
    pub fn new(language: &str) -> Result<Starter, String> {
        let texts = LANGUAGES
            .iter()
            .find(|t| t.code == language)
            .ok_or_else(|| format!("unknown language {language} (known: {})", languages().collect::<Vec<_>>().join(", ")))?;
        let names = toml::from_str(texts.names).map_err(|e| format!("locales/init/{language}/names.toml: {e}"))?;
        Ok(Starter {
            texts,
            names,
            friends: false,
            personal: "unknown",
            from_pack: false,
            remembers: true,
            writes: true,
            tokens: false,
            private: false,
            settled: [false; 4],
            world: World::default(),
        })
    }

    pub fn name(&self) -> &str {
        &self.names.name
    }

    /// The name of the first room.
    pub fn room(&self) -> &str {
        &self.names.room
    }

    pub fn language(&self) -> &'static str {
        self.texts.code
    }

    /// The line after the worlds of the list, and the question that follows it.
    pub fn own_pack(&self) -> &str {
        &self.names.own_pack
    }

    pub fn own_pack_where(&self) -> &str {
        &self.names.own_pack_where
    }

    /// The people who come with the first person, each with number and folder.
    fn friends(&self) -> Vec<(String, String, crate::pack::manifest::Person)> {
        let list = crate::pack::manifest::read(self.texts.friends).manifest.map(|m| m.people).unwrap_or_default();
        let one = |(i, p): (usize, crate::pack::manifest::Person)| (format!("{:04}", i + 2), format!("{:04}-{}", i + 2, p.key), p);
        if self.friends { list.into_iter().enumerate().map(one).collect() } else { Vec::new() }
    }

    /// The names of everybody who is put in.
    pub fn people(&self) -> Vec<String> {
        std::iter::once(self.names.name.clone()).chain(self.friends().into_iter().map(|(_, _, p)| p.name)).collect()
    }

    /// The question who comes in.
    pub fn who(&self) -> &str {
        self.names.who.trim()
    }

    /// The first person and the first room, as somebody who is there already.
    pub(crate) fn there(&self) -> crate::pack::place::There {
        use crate::pack::place::{Known, There};
        let n = &self.names;
        let one = |id: &str, name: &str, more: &[String]| Known {
            id: id.into(),
            name: name.into(),
            names: std::iter::once(name.to_string()).chain(more.iter().cloned()).collect(),
            ..Default::default()
        };
        let friends = self.friends();
        let people: Vec<Known> =
            std::iter::once(one(PERSON.0, &n.name, &n.aliases)).chain(friends.iter().map(|(id, _, p)| one(id, &p.name, &p.aliases))).collect();
        There { last_person: people.len() as u64, people, rooms: vec![one(ROOM.0, &n.room, &[])], last_room: 1 }
    }

    /// The question that [`PERSONAL`] answers.
    pub fn question(&self) -> &str {
        self.names.personal.trim()
    }

    /// The question whether what is private stays on this PC.
    pub fn private_question(&self) -> &str {
        self.names.private.trim()
    }

    /// The questions about the world.
    pub fn world_questions(&self) -> WorldQuestions<'_> {
        let n = &self.names;
        WorldQuestions { kind: n.world.trim(), name: &n.world_name, facts: &n.world_facts, user: &n.you, call: &n.call }
    }

    /// The question whether the rest is settled now or in the first conversation.
    pub fn later(&self) -> String {
        self.names.later.trim().replace("{name}", &self.names.name)
    }

    pub fn worlds(&self) -> Result<Vec<Sample>, String> {
        worlds(self.texts.code)
    }

    /// What is written down about the world, each with the id of its owner.
    pub fn memories(&self) -> Vec<(&'static str, String)> {
        let (n, w) = (&self.names, &self.world);
        // one pass over the text of the locale: what somebody typed stays as it is
        let say = |text: &str, value: &str| util::render_template(text, |_| Some(value.to_string()));
        let mut out = Vec::new();
        if [&w.kind, &w.name].iter().any(|t| !t.trim().is_empty()) {
            let line = w.line.trim();
            let what = if line.is_empty() { self.world_name() } else { format!("{}. {line}", self.world_name()) };
            out.push(("world", say(&n.world_memory, &what)));
        }
        out.extend(w.facts.iter().map(|f| ("world", f.trim().to_string())));
        let about = [(&n.user_memory, w.user.trim()), (&n.call_memory, w.call.trim())];
        out.extend(about.into_iter().filter(|(_, v)| !v.is_empty()).map(|(text, v)| ("user", say(text, v))));
        out.retain(|(_, text)| !text.is_empty());
        out
    }

    /// What the world is, with its name: people have to recognize it in a question.
    fn world_name(&self) -> String {
        let line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let (kind, name) = (line(&self.world.kind), line(&self.world.name));
        match (kind.is_empty(), name.is_empty()) {
            (false, false) => util::render_template(&self.names.world_label, |key| match key {
                "kind" => Some(kind.clone()),
                "name" => Some(name.clone()),
                _ => None,
            }),
            (true, true) => self.names.world_unknown.clone(),
            _ => kind + &name,
        }
    }

    /// The types, relations and bundles for `seogo.toml`.
    pub fn config(&self) -> String {
        let n = &self.names;
        let text = CONFIG.replace("@LANGUAGE@", &n.language_line).replace("@VOICE@", &n.voice_line).replace("@NOTES@", &n.notes);
        if !self.remembers {
            return text.replace("@WORLD@", "");
        }
        // there from the start, answered or not: no tool can add it later
        let quoted = |t: &str| toml::Value::from(t).to_string();
        let world =
            WORLD.replace("@USER@", &quoted(&n.user_default)).replace("@NAME@", &quoted(&n.world_default)).replace("@PRIVATE@", &quoted(&n.private_default));
        text.replace("rules = [\"common\", \"personal\"]", "rules = [\"common\", \"personal\", \"world\"]").replace("@WORLD@", &world)
    }

    /// Every file, with its path in the workspace.
    pub fn files(&self, today: &str) -> Vec<(String, Vec<u8>)> {
        let (t, n) = (self.texts, &self.names);
        let fill = |text: &str, name: &str| {
            let get = |key: &str| match key {
                "name" => Some(name.to_string()),
                "short" => Some(n.short.clone()),
                "purpose" => Some(n.purpose.clone()),
                _ => None,
            };
            util::render_template(text, get).into_bytes()
        };
        let line = |v: serde_json::Value| format!("{}\n", crate::write::event_line(v.as_object().unwrap_or(&serde_json::Map::new()))).into_bytes();
        let (person, room) = (format!("people/{}", PERSON.1), format!("rooms/{}", ROOM.1));
        let avatar = format!("{person}/avatar.webp");
        let now = util::now_rfc3339();
        let mut home = fill(t.room, &n.room);
        if self.writes {
            let parts: Vec<&str> = n.interview_parts.iter().zip(self.settled).filter(|(_, s)| *s).map(|(p, _)| p.as_str()).collect();
            let [state, offer] = if parts.is_empty() { &n.interview_open } else { &n.interview_rest };
            let state = state.replace("@PARTS@", &parts.join(", "));
            let token = if self.tokens { n.interview_token.as_str() } else { "" };
            let line = n.interview.trim().replace("@STATE@", &state).replace("@OFFER@", offer).replace("@NAME@", &n.name).replace("@TOKEN@", token);
            home.extend(format!("{line}\n").into_bytes());
        }
        let mut out = vec![
            (format!("{person}/PROFILE.md"), fill(t.profile, &n.name)),
            (format!("{person}/NOTES.md"), fill(t.notes, &n.name)),
            (avatar.clone(), FACE.to_vec()),
            (format!("{room}/ROOM.md"), home),
            // a new person or room starts from these; the places are filled in by the write tools
            ("templates/person/PROFILE.md".into(), t.new_profile.into()),
            ("templates/person/NOTES.md".into(), t.new_notes.into()),
            ("templates/room/ROOM.md".into(), t.room.into()),
        ];
        let fits = |(name, text): &(&str, &'static str)| {
            let closed = t.closed.iter().find(|(n, _)| !self.remembers && n == name);
            Vec::from(closed.map_or(*text, |(_, c)| c))
        };
        out.extend(t.rules.iter().map(|r| (format!("rules/{}/RULE.md", r.0), fits(r))));
        let personal = t.personal.iter().find(|r| r.0 == self.personal).map(fits).unwrap_or_default();
        let name = self.world_name();
        if self.remembers {
            // (what somebody wrote into a pack is no part of a rule)
            let mut rule = t.world.replace("@NAME@", if self.from_pack { &n.world_in_memory } else { &name });
            if self.private {
                rule = format!("{}\n\n{}", rule.trim_end(), private_rule(t.code, PRIVATE));
            }
            out.push(("rules/world/RULE.md".into(), rule.into()));
        }
        // (`unknown` is also what is there when nobody was asked)
        let mark = if self.settled[2] { format!("{CHOSEN}\n") } else { String::new() };
        out.push(("rules/personal/RULE.md".into(), [personal, mark.into_bytes()].concat()));
        let portrait = |owner: &str, path: &str, face: &[u8], what: &str| {
            line(
                json!({"date": today, "recorded": now, "op": "register", "id": format!("r-{}", util::ulid()), "owner": owner, "owner_type": "person", "kind": "portrait", "path": path, "sha256": crate::txn::sha256(face), "bytes": face.len(), "mime": "image/webp", "description": what, "mode": "copy"}),
            )
        };
        // lines of one moment are in the order of these
        let mut events: Vec<String> = (0..=FRIENDS.len()).map(|_| util::ulid()).collect();
        events.sort_unstable();
        let mut events = events.into_iter();
        let mut joins = |id: &str, folder: &str, name: &str, aliases: &[String], emoji: &str, role: &str| {
            line(
                json!({"date": today, "op": "join", "id": id, "folder": folder, "name": name, "aliases": aliases, "emoji": emoji, "role": role, "rooms": [ROOM.0], "recorded": now, "event": events.next()}),
            )
        };
        let mut pictures = portrait(PERSON.0, &avatar, FACE, &n.name);
        let mut people = joins(PERSON.0, PERSON.1, &n.name, &n.aliases, "\u{1F431}", &n.role);
        // people know their picture by this, so it is the text that the pack has for it
        let told = crate::pack::manifest::read(t.friends).manifest.map(|m| m.pictures).unwrap_or_default();
        for (((id, folder, p), (key, face)), (profile, notes)) in self.friends().iter().zip(FRIENDS).zip(t.friend_texts) {
            let avatar = format!("people/{folder}/avatar.webp");
            let what = told.iter().find(|x| x.file == format!("people/{key}/portrait.webp")).map_or(p.name.as_str(), |x| x.description.as_str());
            pictures.extend(portrait(id, &avatar, face, what));
            people.extend(joins(id, folder, &p.name, &p.aliases, &p.emoji, &p.role));
            out.extend([(format!("people/{folder}/PROFILE.md"), profile.into()), (format!("people/{folder}/NOTES.md"), notes.into()), (avatar, face.to_vec())]);
        }
        out.push(("resources.jsonl".into(), pictures));
        out.push((
            "rooms.jsonl".into(),
            line(json!({"date": today, "op": "open", "id": ROOM.0, "folder": ROOM.1, "name": n.room, "purpose": n.purpose, "first": [PERSON.0], "rules": ["records"], "desk": true, "recorded": now, "event": util::ulid()})),
        ));
        out.push(("people.jsonl".into(), people));
        out
    }
}

/// New files of `init`. When a later step fails, [`New::undo`] takes back what
/// this run made, so that `init` can be run again.
#[derive(Default)]
pub struct New {
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
}

impl New {
    /// Write a file that is not there yet, and the folders above it.
    pub fn file(&mut self, dir: &Path, rel: &str, data: &[u8]) -> Result<(), String> {
        let path = dir.join(rel);
        let e = |e: std::io::Error| format!("{}: {e}", path.display());
        let above: Vec<&Path> = path.ancestors().skip(1).take_while(|p| *p != dir && !p.exists()).collect();
        for folder in above.into_iter().rev() {
            std::fs::create_dir(folder).map_err(e)?;
            self.folders.push(folder.to_path_buf());
        }
        util::write_new_file(&path, data).map_err(e)?;
        self.files.push(path);
        Ok(())
    }

    /// Remove the files, and the folders that are empty again.
    pub fn undo(self) {
        for f in self.files.iter().rev() {
            let _ = std::fs::remove_file(f);
        }
        for d in self.folders.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_writes_the_same_files() {
        let paths = |l: &str| Starter::new(l).unwrap().files("2026-01-01").into_iter().map(|(p, _)| p).collect::<Vec<_>>();
        for l in languages() {
            assert_eq!(paths(l), paths("en"), "{l}");
            let mut s = Starter::new(l).unwrap();
            assert_eq!(s.people().len(), 1);
            s.friends = true;
            let all: Vec<String> = s.friends().into_iter().map(|(_, folder, _)| folder).collect();
            assert_eq!(all, ["0002-bori", "0003-dduktak"], "{l}: the order of FRIENDS");
            assert!(!Starter::new(l).unwrap().config().contains('@'), "{l}: a place that was not filled in");
        }
    }

    #[test]
    fn every_language_has_the_same_worlds() {
        let ids = |l: &str| worlds(l).unwrap().into_iter().map(|w| (w.id, w.suits, w.facts.len(), w.people.len())).collect::<Vec<_>>();
        for l in languages() {
            assert_eq!(ids(l), ids("en"), "{l}");
            for w in worlds(l).unwrap() {
                assert!(["work", "learning", "play"].contains(&w.suits.as_str()), "{l} {}", w.id);
                assert!(
                    w.id.parse::<usize>().is_err() && !w.facts.iter().any(|f| f.contains(FACTS)),
                    "{l} {}: the menu takes a number, and facts are divided",
                    w.id
                );
            }
        }
    }

    #[test]
    fn the_names_of_older_folders_are_still_known() {
        for name in ["User, on this PC only", "User, on this computer only", "User", "World"] {
            assert!(usual_name(name), "{name}");
        }
        assert!(!usual_name("Sora"));
    }

    #[test]
    fn a_folder_with_only_a_readme_is_empty() {
        let d = tempfile::tempdir().unwrap();
        for name in ["README.md", "LICENSE", ".gitignore"] {
            std::fs::write(d.path().join(name), "x").unwrap();
        }
        assert!(is_empty(d.path()));
        std::fs::write(d.path().join("ideas.md"), "x").unwrap();
        assert!(!is_empty(d.path()));
    }

    #[test]
    fn what_was_written_is_taken_back() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("rooms")).unwrap();
        let mut new = New::default();
        new.file(d.path(), "rooms/01-home/ROOM.md", b"x").unwrap();
        new.file(d.path(), "people/a/b.md", b"x").unwrap();
        std::fs::write(d.path().join("people/mine.md"), "mine").unwrap();
        assert!(new.file(d.path(), "people/mine.md", b"x").is_err(), "never overwrites");
        new.undo();
        assert_eq!(std::fs::read_to_string(d.path().join("people/mine.md")).unwrap(), "mine");
        assert!(d.path().join("rooms").exists() && !d.path().join("rooms/01-home").exists() && !d.path().join("people/a").exists());
    }
}
