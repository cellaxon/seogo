//! `pack.toml`, the list of a pack. What each key may be is said once, in [`TOP`] and
//! [`TABLES`]; `docs/pack-format.md` says the same for people.
//!
//! A key that is not in them is left out and named, unlike in the settings of seogo: a later
//! version may add some, and an older one still reads the pack.

use super::check::{Found, Rule};
use super::look::Lines;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

pub const FILE: &str = "pack.toml";
pub const FORMAT: &str = "seogo-pack/1";
/// How a picture was made, in the words of the format.
pub const MADE: &[&str] = &["drawn", "generated", "photo"];
/// What `needs` may name: nothing yet.
const KNOWN_NEEDS: &[&str] = &[];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub created: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub made_with: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<Author>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<World>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<Room>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Picture>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<Credit>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Author {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct World {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub line: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub call: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub emoji: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub voice: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Room {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub first: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub everyone: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub expression: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub made: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credit {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
}

/// The text of a `pack.toml`, for [`super::export`]: what no key is for cannot get into it.
pub fn write(m: &Manifest) -> Result<String, String> {
    Ok(format!("format = \"{FORMAT}\"\n{}", toml::to_string(m).map_err(|e| e.to_string())?))
}

/// What a value may be.
#[derive(Clone, Copy)]
enum Kind {
    /// One line of at most so many characters.
    Line(usize),
    /// At most so many lines of at most so many characters.
    Lines(usize, usize),
    /// `a-z`, `0-9` and `-`, with a letter first.
    Key,
    Keys(usize),
    /// Words of a list that later versions may add to: another one is left out.
    Word(&'static [&'static str]),
    Words(&'static [&'static str]),
    Version,
    Language,
    Day,
    Https,
    Yes,
}

/// Where no other length is given.
const MOST_LINE: usize = 100;

/// A key, whether it must be there, and what it may be.
type Key = (&'static str, bool, Kind);

const MOST_KEY: usize = 40;
pub(super) const MOST_PEOPLE: usize = 50;
const MOST_ROOMS: usize = 20;
/// Pictures of one person: a portrait, references and others.
pub(super) const MOST_REFERENCES: usize = 5;
pub(super) const MOST_OTHERS: usize = 20;
pub(super) const MOST_EXPRESSIONS: usize = crate::faces::MOST_EXPRESSIONS;
const NAME: Kind = Kind::Line(80);
const LICENSE: Key = ("license", false, Kind::Line(MOST_LINE));
const SOURCE: Key = ("source", false, Kind::Line(300));

const TOP: &[Key] = &[
    // (`format` and `needs` are looked at before the others: [`first_look`])
    ("id", true, Kind::Key),
    ("version", true, Kind::Version),
    ("name", true, NAME),
    ("language", true, Kind::Language),
    ("summary", false, Kind::Line(300)),
    ("uses", false, Kind::Words(&["work", "learning", "play"])),
    LICENSE,
    ("created", false, Kind::Day),
    ("made_with", false, Kind::Line(MOST_LINE)),
];

/// The tables: whether there may be several, and how many, and their keys.
const TABLES: &[(&str, Option<usize>, &[Key])] = &[
    ("author", None, &[("name", true, NAME), ("url", false, Kind::Https)]),
    (
        "world",
        None,
        &[
            ("kind", false, NAME),
            ("name", false, NAME),
            ("line", false, Kind::Line(300)),
            ("facts", false, Kind::Lines(100, 500)),
            ("user", false, NAME),
            ("call", false, Kind::Line(40)),
        ],
    ),
    (
        "people",
        Some(MOST_PEOPLE),
        &[
            ("key", true, Kind::Key),
            ("name", true, NAME),
            ("role", true, NAME),
            ("emoji", false, Kind::Line(16)),
            ("voice", false, Kind::Line(300)),
            ("aliases", false, Kind::Lines(20, 80)),
            ("rooms", false, Kind::Keys(MOST_ROOMS)),
        ],
    ),
    (
        "rooms",
        Some(MOST_ROOMS),
        &[
            ("key", true, Kind::Key),
            ("name", true, NAME),
            ("purpose", true, Kind::Line(200)),
            ("first", false, Kind::Keys(MOST_PEOPLE)),
            ("everyone", false, Kind::Yes),
        ],
    ),
    (
        "pictures",
        Some(super::files::MOST_FILES),
        &[
            ("file", true, Kind::Line(120)),
            ("expression", false, Kind::Line(24)),
            ("description", false, Kind::Line(1000)),
            ("made", false, Kind::Word(MADE)),
            ("by", false, NAME),
            SOURCE,
            LICENSE,
        ],
    ),
    ("credits", Some(100), &[("people", false, Kind::Keys(MOST_PEOPLE)), ("by", true, NAME), SOURCE, LICENSE]),
];

/// Names of keys and tables that no version of a pack has anywhere, but for `user` in `[world]`.
const NEVER: &[&str] = &["memory", "memories", "rules", "settings", "user"];
/// Keys of the top that are looked at before the others.
const FIRST: &[&str] = &["format", "needs"];
const MOST_NEEDS: usize = 20;

/// A text of the list, with its place: what [`super::text`] looks through.
pub struct Said {
    pub key: String,
    pub line: usize,
    pub text: String,
}

/// What is in a `pack.toml`.
pub struct Read {
    /// None: something that must be there is not, or it is of another format.
    pub manifest: Option<Manifest>,
    pub found: Vec<Found>,
    pub said: Vec<Said>,
    /// Names and texts that this version does not know. They get nowhere, but what is hidden or
    /// secret in them is in the pack.
    pub unknown: Vec<Said>,
}

/// Read the list. Everything that is wrong is found at once, except in one of another format.
pub fn read(text: &str) -> Read {
    let mut r = Reader { lines: Lines::of(text), found: Vec::new(), said: Vec::new(), unknown: Vec::new(), world: 0 };
    let table = match DeTable::parse(text) {
        Ok(t) => t,
        Err(e) => {
            let at = e.span().map_or(1, |s| r.line(s.start));
            // (its message may show a part of the file)
            r.found.push(Found::new(Rule::Value, FILE, "it is no TOML that can be read from here on").line(at));
            return Read { manifest: None, found: r.found, said: Vec::new(), unknown: Vec::new() };
        }
    };
    let table = table.into_inner();
    if !r.first_look(&table) {
        return Read { manifest: None, found: r.found, said: Vec::new(), unknown: Vec::new() };
    }
    let clean = r.table(&table);
    let manifest = clean.try_into::<Manifest>().ok().filter(|_| !r.found.iter().any(|f| f.rule == Rule::Value));
    if let Some(m) = &manifest {
        r.fits(m);
    }
    Read { manifest, found: r.found, said: r.said, unknown: r.unknown }
}

struct Reader {
    lines: Lines,
    found: Vec<Found>,
    said: Vec<Said>,
    unknown: Vec<Said>,
    /// The line of `[world]`.
    world: usize,
}

type Table<'i> = DeTable<'i>;

impl Reader {
    fn line(&self, at: usize) -> usize {
        self.lines.at(at).0
    }

    fn find(&mut self, rule: Rule, at: usize, key: &str, what: impl Into<String>) {
        let line = self.line(at);
        self.found.push(Found::new(rule, FILE, what).line(line).key(key));
    }

    /// Whether this version can read it at all.
    fn first_look(&mut self, t: &Table) -> bool {
        let before = self.found.len();
        match t.get("format").map(|v| (v.span().start, v.get_ref().as_str())) {
            Some((_, Some(FORMAT))) => {}
            Some((at, Some(f))) if f.starts_with("seogo-backup/") => self.find(Rule::Backup, at, "format", super::A_BACKUP),
            Some((at, Some(f))) if f.starts_with("seogo-pack/") => {
                self.find(Rule::Format, at, "format", format!("this pack needs a newer seogo: it is {f}, and this one reads {FORMAT}. Run `seogo update`"));
            }
            Some((at, _)) => self.find(Rule::Format, at, "format", format!("this is no pack that seogo knows; it must be \"{FORMAT}\"")),
            None => self.found.push(Found::new(Rule::Format, FILE, format!("format = \"{FORMAT}\" is missing")).key("format")),
        }
        if let Some(v) = t.get("needs") {
            let at = v.span().start;
            let form = "it must be a list of up to 20 names of small letters, digits and -";
            match v.get_ref().as_array() {
                Some(all) if all.len() <= MOST_NEEDS => {
                    for n in all.iter() {
                        match n.get_ref().as_str() {
                            Some(n) if KNOWN_NEEDS.contains(&n) => {}
                            Some(n) if n.len() <= MOST_KEY && !n.is_empty() && n.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')) => self.find(
                                Rule::Needs,
                                at,
                                "needs",
                                format!("this pack needs something that this seogo does not know ({n}). Run `seogo update`"),
                            ),
                            _ => self.find(Rule::Value, at, "needs", form),
                        }
                    }
                }
                _ => self.find(Rule::Value, at, "needs", form),
            }
        }
        self.found.len() == before
    }

    /// The table with what is known and right.
    fn table(&mut self, t: &Table) -> toml::Table {
        let mut out = toml::Table::new();
        for (name, value) in t.iter() {
            let name = name.get_ref().as_ref();
            if FIRST.contains(&name) {
                continue;
            }
            let Some((_, many, keys)) = TABLES.iter().find(|(n, ..)| *n == name) else { continue };
            let at = value.span().start;
            match (many, value.get_ref()) {
                (None, DeValue::Table(t)) => {
                    if name == "world" {
                        self.world = self.line(at);
                    }
                    out.insert(name.into(), self.keys(t, keys, name, at).into());
                }
                (Some(most), DeValue::Array(all)) if all.iter().all(|v| v.get_ref().is_table()) => {
                    if all.len() > *most {
                        self.find(Rule::Limit, at, name, format!("there are {}, and at most {most} may be there", all.len()));
                    }
                    let items = all.iter().take(*most).enumerate().filter_map(|(i, v)| {
                        let t = v.get_ref().as_table()?;
                        Some(toml::Value::from(self.keys(t, keys, &format!("{name}[{}]", i + 1), v.span().start)))
                    });
                    let items: Vec<toml::Value> = items.collect();
                    out.insert(name.into(), items.into());
                }
                (None, _) => self.find(Rule::Value, at, name, format!("write it as [{name}]")),
                (Some(_), _) => self.find(Rule::Value, at, name, format!("write each of them as [[{name}]]")),
            }
        }
        out.extend(self.keys(t, TOP, "", 0));
        out
    }

    fn keys(&mut self, t: &Table, known: &[Key], place: &str, at: usize) -> toml::Table {
        let full = |k: &str| if place.is_empty() { k.to_string() } else { format!("{place}.{k}") };
        let mut out = toml::Table::new();
        for (name, value) in t.iter() {
            let (start, name) = (name.span().start, name.get_ref().as_ref());
            if place.is_empty() && (FIRST.contains(&name) || TABLES.iter().any(|(n, ..)| *n == name)) {
                continue;
            }
            let key = full(name);
            match known.iter().find(|(n, ..)| *n == name) {
                Some((_, _, kind)) => {
                    if let Some(v) = self.value(value, *kind, &key) {
                        out.insert(name.into(), v);
                    }
                }
                None => {
                    let before = self.found.len();
                    self.not_known(name, start, value, &key);
                    if self.found.len() == before {
                        self.find(Rule::UnknownKey, start, &key, left_out(name, known.iter().map(|(n, ..)| *n)));
                    }
                }
            }
        }
        for (name, ..) in known.iter().filter(|(n, must, _)| *must && t.get(*n).is_none()) {
            self.find(Rule::Value, at, &full(name), "it is missing");
        }
        out
    }

    /// Something of a later version, or a typo. It may hold anything but what no pack has and what
    /// was meant for the top.
    fn not_known(&mut self, name: &str, at: usize, v: &Spanned<DeValue>, key: &str) {
        let line = self.line(at);
        self.unknown.push(Said { key: key.into(), line, text: name.into() });
        if NEVER.contains(&name.to_lowercase().as_str()) {
            self.find(Rule::NotForOthers, at, key, "a pack has no memories, nothing about the user, no rules and no settings");
        } else if FIRST.contains(&name) {
            self.find(Rule::Value, at, key, format!("write {name} at the top, before the first [table]: here it is a part of the table above it"));
        }
        self.in_not_known(v, key);
    }

    fn in_not_known(&mut self, v: &Spanned<DeValue>, key: &str) {
        match v.get_ref() {
            DeValue::Table(t) => {
                for (name, v) in t.iter() {
                    let name_at = name.span().start;
                    self.not_known(name.get_ref(), name_at, v, &format!("{key}.{}", name.get_ref()));
                }
            }
            DeValue::Array(all) => {
                for (i, v) in all.iter().enumerate() {
                    self.in_not_known(v, &format!("{key}[{}]", i + 1));
                }
            }
            DeValue::String(s) => {
                let line = self.line(v.span().start);
                self.unknown.push(Said { key: key.into(), line, text: s.to_string() });
            }
            _ => {}
        }
    }

    fn value(&mut self, v: &Spanned<DeValue>, kind: Kind, key: &str) -> Option<toml::Value> {
        let at = v.span().start;
        let one = |r: &mut Self, v: &Spanned<DeValue>, key: &str, most: usize| r.one(v, key, most);
        match kind {
            Kind::Yes => {
                let b = v.get_ref().as_bool();
                if b.is_none() {
                    self.find(Rule::Value, at, key, "it must be true or false");
                }
                b.map(Into::into)
            }
            Kind::Lines(..) | Kind::Keys(_) | Kind::Words(_) => {
                let (most, each) = match kind {
                    Kind::Lines(n, each) => (n, each),
                    Kind::Keys(n) => (n, MOST_KEY),
                    _ => (20, MOST_KEY),
                };
                let Some(all) = v.get_ref().as_array() else {
                    self.find(Rule::Value, at, key, "it must be a list of texts: [\"...\"]");
                    return None;
                };
                if all.len() > most {
                    self.find(Rule::Limit, at, key, format!("it has {}, and at most {most} may be there", all.len()));
                }
                let mut out: Vec<toml::Value> = Vec::new();
                for (i, v) in all.iter().take(most).enumerate() {
                    let key = format!("{key}[{}]", i + 1);
                    let Some(t) = one(self, v, &key, each) else { continue };
                    if matches!(kind, Kind::Keys(_)) && !is_key(&t) {
                        self.find(Rule::Value, v.span().start, &key, KEY);
                    } else if let Kind::Words(words) = kind
                        && !words.contains(&t.as_str())
                    {
                        self.unknown_word(v.span().start, &key, words);
                    } else if out.iter().any(|o| o.as_str() == Some(&t)) {
                        self.find(Rule::KeyTwice, v.span().start, &key, "it is there twice in this list");
                    } else {
                        out.push(t.into());
                    }
                }
                Some(out.into())
            }
            _ => {
                let most = match kind {
                    Kind::Line(n) => n,
                    Kind::Https => 300,
                    _ => MOST_LINE,
                };
                let t = one(self, v, key, most)?;
                let wrong = match kind {
                    Kind::Key if !is_key(&t) => KEY,
                    Kind::Version if !is_version(&t) => "it must be one to four numbers with dots between them, such as \"1\" or \"1.2\"",
                    Kind::Language if !is_language(&t) => "it must be the tag of a language, such as \"en\", \"ko\" or \"pt-BR\"",
                    Kind::Day if !crate::util::is_date(&t) => "it must be a day in quotation marks, such as \"2026-12-27\"",
                    Kind::Https if !is_https(&t) => "it must be a whole address that begins with https://",
                    _ => "",
                };
                if let Kind::Word(words) = kind
                    && !words.contains(&t.as_str())
                {
                    self.unknown_word(at, key, words);
                    return None;
                }
                if !wrong.is_empty() {
                    self.find(Rule::Value, at, key, wrong);
                    return None;
                }
                Some(t.into())
            }
        }
    }

    fn unknown_word(&mut self, at: usize, key: &str, words: &[&str]) {
        self.find(Rule::UnknownKey, at, key, format!("this seogo does not know this word; it knows {}", words.join(", ")));
    }

    /// One line of at most `most` characters.
    fn one(&mut self, v: &Spanned<DeValue>, key: &str, most: usize) -> Option<String> {
        let at = v.span().start;
        let Some(t) = v.get_ref().as_str() else {
            self.find(Rule::Value, at, key, "it must be a text in quotation marks");
            return None;
        };
        self.said.push(Said { key: key.into(), line: self.line(at), text: t.into() });
        let long = crate::util::nfc(t).chars().count();
        let wrong = if t.trim().is_empty() {
            "it is empty: leave the key out".to_string()
        } else if t.trim() != t {
            "it has a space at its beginning or its end".into()
        } else if t.contains(['\n', '\r', '|']) {
            "it must be one line without |".into()
        } else if long > most {
            format!("it has {long} characters, and at most {most} may be there")
        } else {
            return Some(t.into());
        };
        self.find(Rule::Value, at, key, wrong);
        None
    }

    /// Whether its parts fit each other.
    fn fits(&mut self, m: &Manifest) {
        let say = |r: &mut Self, rule: Rule, key: String, what: &str| {
            let line = r.said.iter().find(|s| s.key == key).map(|s| s.line);
            r.found.push(Found { line, ..Found::new(rule, FILE, what).key(&key) });
        };
        if m.world.is_none() && m.people.is_empty() {
            self.found.push(Found::new(Rule::Value, FILE, "a pack needs a [world] or somebody in [[people]]"));
        }
        if m.world.as_ref().is_some_and(|w| w.kind.is_empty() && w.name.is_empty()) {
            self.found.push(Found::new(Rule::Value, FILE, "a [world] needs a kind or a name").line(self.world).key("world.kind"));
        }
        let keys = [("people", m.people.iter().map(|p| &p.key).collect::<Vec<_>>()), ("rooms", m.rooms.iter().map(|r| &r.key).collect())];
        for (what, keys) in &keys {
            for (i, k) in keys.iter().enumerate().filter(|(i, k)| keys[..*i].contains(k)) {
                say(self, Rule::KeyTwice, format!("{what}[{}].key", i + 1), &format!("the key {k} is there twice"));
            }
        }
        let mut names = BTreeSet::new();
        for (i, p) in m.people.iter().enumerate() {
            let own: Vec<(String, &String)> = std::iter::once((format!("people[{}].name", i + 1), &p.name))
                .chain(p.aliases.iter().enumerate().map(|(n, a)| (format!("people[{}].aliases[{}]", i + 1, n + 1), a)))
                .collect();
            for (key, name) in own {
                if !names.insert(super::same_name(name)) {
                    say(self, Rule::KeyTwice, key, "two people have the same name or alias, or it is there twice");
                }
            }
            for (n, room) in p.rooms.iter().enumerate().filter(|(_, r)| !keys[1].1.contains(r)) {
                say(self, Rule::KeyMissing, format!("people[{}].rooms[{}]", i + 1, n + 1), &format!("there is no room with the key {room}"));
            }
        }
        let mut rooms = BTreeSet::new();
        for (i, r) in m.rooms.iter().enumerate() {
            if !rooms.insert(super::same_name(&r.name)) {
                say(self, Rule::KeyTwice, format!("rooms[{}].name", i + 1), "two rooms have the same name");
            }
            for (n, k) in r.first.iter().enumerate() {
                let what = match m.people.iter().find(|p| p.key == *k) {
                    None => format!("there is nobody with the key {k}"),
                    Some(p) if !p.rooms.contains(&r.key) => format!("{k} is not in this room: `rooms` of that person says who is where"),
                    Some(_) => continue,
                };
                say(self, Rule::KeyMissing, format!("rooms[{}].first[{}]", i + 1, n + 1), &what);
            }
        }
        for (i, c) in m.credits.iter().enumerate() {
            for (n, k) in c.people.iter().enumerate().filter(|(_, k)| !keys[0].1.contains(k)) {
                say(self, Rule::KeyMissing, format!("credits[{}].people[{}]", i + 1, n + 1), &format!("there is nobody with the key {k}"));
            }
        }
        let mut files = BTreeSet::new();
        for (i, p) in m.pictures.iter().enumerate().filter(|(_, p)| !files.insert(p.file.as_str())) {
            say(self, Rule::KeyTwice, format!("pictures[{}].file", i + 1), &format!("{} is there twice", p.file));
        }
    }
}

const KEY: &str =
    "it must be up to 40 small letters a-z, digits and -, with a letter first and no - at the end, and no name that Windows keeps for itself (con, aux, nul)";

/// What is said about a key that is not known, and which one was perhaps meant.
fn left_out<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> String {
    let meant = known.chain(TABLES.iter().map(|(n, ..)| *n)).find(|k| typo(&name.to_lowercase(), k));
    let ask = meant.map(|k| format!(" Is it a typo for {k}?")).unwrap_or_default();
    format!("it is left out: this seogo does not know it.{ask}")
}

/// Whether one letter more, less, or another one, or two that changed places, makes the one word of the other.
fn typo(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    a.len() > 2 && (x.len().max(y.len()) <= 1 || matches!((x, y), ([p, q], [r, s]) if p == s && q == r))
}

pub(super) fn is_key(t: &str) -> bool {
    t.len() <= MOST_KEY
        && t.starts_with(|c: char| c.is_ascii_lowercase())
        && !t.ends_with('-')
        && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        // it is the name of a folder
        && crate::txn::portable_name(t).is_ok()
}

fn is_version(t: &str) -> bool {
    let number = |n: &str| (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
    t.split('.').count() <= 4 && t.split('.').all(number)
}

/// Which of two versions is the higher one: number by number, and one that is missing counts as 0.
pub(crate) fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let of = |t: &str| -> Vec<u32> {
        let mut n: Vec<u32> = t.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        n.resize(4, 0);
        n
    };
    of(a).cmp(&of(b))
}

fn is_language(t: &str) -> bool {
    let mut parts = t.split('-');
    let first = parts.next().unwrap_or("");
    (2..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn is_https(t: &str) -> bool {
    let host = t.strip_prefix("https://").map(|r| r.split(['/', '?', '#']).next().unwrap_or(""));
    host.is_some_and(|h| h.contains('.') && !h.starts_with('.') && h.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
        && t.bytes().all(|b| b.is_ascii_graphic() && !b"<>[]\"\\".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = "format = \"seogo-pack/1\"\nid = \"sora\"\nversion = \"1\"\nname = \"Sora\"\nlanguage = \"en\"\n\n[[people]]\nkey = \"sora\"\nname = \"Sora\"\nrole = \"Baker\"\n";

    fn codes(text: &str) -> Vec<(String, String, usize)> {
        read(text).found.into_iter().map(|f| (f.rule.code().to_string(), f.key.unwrap_or_default(), f.line.unwrap_or(0))).collect()
    }

    fn with(more: &str) -> String {
        format!("{SMALL}{more}")
    }

    #[test]
    fn the_smallest_pack() {
        let r = read(SMALL);
        assert!(r.found.is_empty(), "{:?}", r.found);
        assert_eq!(r.manifest.unwrap().people[0].role, "Baker");
        // as Windows writes it
        assert!(read(&SMALL.replace('\n', "\r\n")).found.is_empty());
    }

    #[test]
    fn versions_are_numbers() {
        use std::cmp::Ordering::*;
        for (a, b, is) in [("1.10", "1.9", Greater), ("1", "1.0", Equal), ("1.0.0.1", "1", Greater), ("2", "10", Less), ("01", "1", Equal)] {
            assert_eq!((compare(a, b), compare(b, a)), (is, is.reverse()), "{a} {b}");
        }
    }

    /// The document names every key, and has the small pack of this test.
    #[test]
    fn the_document_has_every_key() {
        let doc = include_str!("../../docs/pack-format.md").replace("\r\n", "\n");
        let mut rest = doc.as_str();
        for (table, many, keys) in std::iter::once(&("", None, TOP)).chain(TABLES) {
            let head = match (table.is_empty(), many) {
                (true, _) => "### At the top".to_string(),
                (_, None) => format!("### `[{table}]`"),
                (_, Some(_)) => format!("### `[[{table}]]`"),
            };
            rest = &rest[rest.find(&head).unwrap_or_else(|| panic!("{head}")) + head.len()..];
            let part = &rest[..rest.find("\n#").unwrap()];
            for (k, must, kind) in *keys {
                let row = part.lines().find(|l| l.starts_with(&format!("| `{k}` |"))).unwrap_or_else(|| panic!("{head} {k}"));
                assert!(!*must || row.contains("must be there"), "{row}");
                if let Kind::Line(n) | Kind::Lines(_, n) = kind
                    && !matches!(*k, "made_with" | "file")
                    && !(*k == "license" && !table.is_empty())
                {
                    assert!(row.contains(&n.to_string()), "{row}: {n}");
                }
                if let Kind::Word(words) | Kind::Words(words) = kind {
                    assert!(words.iter().all(|w| row.contains(&format!("\"{w}\""))), "{row}");
                }
            }
            for row in part.lines().filter(|l| l.starts_with("| `")) {
                let k = row[3..].split('`').next().unwrap();
                assert!(keys.iter().any(|(n, ..)| *n == k) || matches!(k, "format" | "needs"), "only the document has {k}");
            }
        }
        let small = doc.split("```toml\n").nth(1).unwrap().split("```").next().unwrap();
        assert!(read(small).found.is_empty(), "{:?}", read(small).found);
    }

    #[test]
    fn another_format_is_told_first() {
        let f = |t: &str| read(&SMALL.replace("seogo-pack/1", t)).found;
        assert!(f("seogo-pack/2")[0].what.contains("newer seogo") && f("seogo-pack/2").len() == 1);
        assert_eq!(f("seogo-backup/1")[0].rule, Rule::Backup);
        assert_eq!(f("zip")[0].rule, Rule::Format);
        assert_eq!(codes("id = \"a\"\n")[0].0, "format");
        let needs = |n: &str| codes(&SMALL.replace("id = ", &format!("needs = {n}\nid = ")));
        assert_eq!(needs("[]"), []);
        assert_eq!(needs("[\"voices\"]"), [("needs".into(), "needs".into(), 2)]);
        assert_eq!((needs("3")[0].0.as_str(), needs("[\"No name\"]")[0].0.as_str()), ("value", "value"));
        // below the first table they are a part of it, and nobody would see them
        for (more, key) in [("needs = [\"x\"]\n", "people[1].needs"), ("\n[later]\nformat = \"x\"\n", "later.format")] {
            let c = codes(&with(more));
            assert!(c.iter().any(|c| (c.0.as_str(), c.1.as_str()) == ("value", key)), "{c:?}");
        }
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let t = with("team = \"Bread\"\n\n[weather]\nrain = true\n").replace("version", "uses = [\"play\", \"sleep\"]\nversion");
        let r = read(&t);
        let m = r.manifest.unwrap();
        assert_eq!(m.uses, ["play"]);
        let keys: Vec<_> = r.found.iter().map(|f| (f.rule, f.key.as_deref().unwrap(), f.line.unwrap())).collect();
        assert_eq!(keys, [(Rule::UnknownKey, "people[1].team", 12), (Rule::UnknownKey, "uses[2]", 3), (Rule::UnknownKey, "weather", 14)]);
        // whatever its form is, and it is still looked through
        let r = read(&with(&format!("later = {{ a = [\"\", \"x | y{}\"] }}\n", "z".repeat(999))));
        assert!(r.manifest.is_some() && r.found.len() == 1, "{:?}", r.found);
        assert_eq!(
            r.unknown.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            ["people[1].later", "people[1].later.a", "people[1].later.a[1]", "people[1].later.a[2]"]
        );
        for (typed, meant) in [("licence", "license"), ("nmae", "name"), ("aliasse", "aliases"), ("weather", "")] {
            let what = left_out(typed, TOP.iter().chain(TABLES[2].2).map(|k| k.0));
            assert_eq!(what.contains("typo for"), !meant.is_empty(), "{typed}");
            assert!(what.contains(meant), "{what}");
        }
    }

    #[test]
    fn what_is_not_for_others_is_refused() {
        for (more, key) in [
            ("\n[user]\nname = \"x\"\n", "user"),
            ("\n[[memories]]\ntext = \"x\"\n", "memories"),
            ("\n[Rules]\na = 1\n", "Rules"),
            ("rules = [\"x\"]\n", "people[1].rules"),
            ("later = [{ settings = 1 }]\n", "people[1].later[1].settings"),
        ] {
            let c = codes(&with(more));
            assert_eq!((c[0].0.as_str(), c[0].1.as_str()), ("not_for_others", key), "{c:?}");
        }
        assert!(codes(&with("\n[world]\nkind = \"a street\"\nuser = \"a guest\"\n")).is_empty());
    }

    #[test]
    fn a_wrong_value_has_its_place() {
        let world = "\n[world]\nkind = \"a street\"\n";
        for (text, code, key) in [
            (SMALL.replace("\"Baker\"", "3"), "value", "people[1].role"),
            (SMALL.replace("role = \"Baker\"\n", ""), "value", "people[1].role"),
            (SMALL.replace("\"Baker\"", "\" \""), "value", "people[1].role"),
            (SMALL.replace("\"Baker\"", "\"a | b\""), "value", "people[1].role"),
            (SMALL.replace("\"Baker\"", "\"a\\nb\""), "value", "people[1].role"),
            (SMALL.replace("\"Baker\"", &format!("{:?}", "x".repeat(81))), "value", "people[1].role"),
            (SMALL.replace("key = \"sora\"", "key = \"So ra\""), "value", "people[1].key"),
            (SMALL.replace("key = \"sora\"", "key = \"con\""), "value", "people[1].key"),
            (SMALL.replace("key = \"sora\"", "key = \"../x\""), "value", "people[1].key"),
            (SMALL.replace("key = \"sora\"", "key = \"9a\""), "value", "people[1].key"),
            (SMALL.replace("key = \"sora\"", "key = \"a-\""), "value", "people[1].key"),
            (SMALL.replace("id = \"sora\"", "id = \"9\""), "value", "id"),
            (with("aliases = [\"a\", \"a\"]\n"), "key_twice", "people[1].aliases[2]"),
            (with("aliases = [\"so ra\"]\n"), "key_twice", "people[1].aliases[1]"),
            (with(&"\n[[credits]]\nby = \"a\"\n".repeat(101)), "limit", "credits"),
            (SMALL.replace("version = \"1\"", "version = \"1.x\""), "value", "version"),
            (SMALL.replace("version = \"1\"", "version = 1"), "value", "version"),
            (SMALL.replace("\"en\"", "\"English\""), "value", "language"),
            (SMALL.replace("id = ", "created = \"soon\"\nid = "), "value", "created"),
            (with("\n[author]\nname = \"a\"\nurl = \"http://example.com\"\n"), "value", "author.url"),
            (with("\n[people2]\n").replace("[[people]]", "[people]"), "value", "people"),
            (with("\n[[world]]\nkind = \"x\"\n"), "value", "world"),
            (with("\n[world]\nline = \"x\"\n"), "value", "world.kind"),
            (with(&format!("{world}facts = \"one\"\n")), "value", "world.facts"),
            (with(&format!("{world}facts = [{}]\n", "\"x\",".repeat(101))), "limit", "world.facts"),
            (with("\n[[people]]\nkey = \"sora\"\nname = \"Ben\"\nrole = \"x\"\n"), "key_twice", "people[2].key"),
            (with("\n[[people]]\nkey = \"ben\"\nname = \"SORA\"\nrole = \"x\"\n"), "key_twice", "people[2].name"),
            (with("rooms = [\"home\"]\n"), "key_missing", "people[1].rooms[1]"),
            (with("\n[[rooms]]\nkey = \"a\"\nname = \"A\"\npurpose = \"x\"\nfirst = [\"ben\"]\n"), "key_missing", "rooms[1].first[1]"),
            (with("\n[[rooms]]\nkey = \"a\"\nname = \"A\"\npurpose = \"x\"\nfirst = [\"sora\"]\n"), "key_missing", "rooms[1].first[1]"),
            (with("\n[[credits]]\nby = \"a\"\npeople = [\"ben\"]\n"), "key_missing", "credits[1].people[1]"),
            (with("\n[[pictures]]\nfile = \"a\"\n[[pictures]]\nfile = \"a\"\n"), "key_twice", "pictures[2].file"),
            (with("\n[[people\n"), "value", ""),
        ] {
            let c = codes(&text);
            assert!(c.iter().any(|(a, k, line)| a == code && k == key && *line > 0), "{code} {key}: {c:?}\n{text}");
        }
        for version in ["0.1", "2026.01.05", "1.2.3.4"] {
            assert_eq!(codes(&SMALL.replace("version = \"1\"", &format!("version = \"{version}\""))), [], "{version}");
        }
        // 80 letters of Korean, also when each of them is written in parts
        assert_eq!(codes(&SMALL.replace("\"Baker\"", &format!("\"{}\"", "\u{1112}\u{1161}\u{11AB}".repeat(80)))), []);
        assert_eq!(codes(SMALL.split("\n[[").next().unwrap())[0].0, "value", "nobody and no world");
        let many = (0..51).map(|i| format!("[[people]]\nkey = \"p{i}\"\nname = \"P{i}\"\nrole = \"x\"\n")).collect::<String>();
        assert_eq!(codes(&(SMALL.split("[[").next().unwrap().to_string() + &many))[0].0, "limit");
    }
}
