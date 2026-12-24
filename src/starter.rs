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
        }
    };
}

/// The first one is used when nothing is asked for.
const LANGUAGES: &[Texts] = &[texts!("en"), texts!("ko")];
const CONFIG: &str = include_str!("../locales/init/personas.toml");
const WORLD: &str = include_str!("../locales/init/world.toml");
const FACE: &[u8] = include_bytes!("../locales/init/seorangi-face-512.webp");

/// The id of the first person and of the first room, and the folder of each.
const PERSON: (&str, &str) = ("0001", "0001-guide");
const ROOM: (&str, &str) = ("01", "01-home");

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
    world_label: String,
    world_default: String,
    invent_world: String,
    user_default: String,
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
    pub facts: String,
    pub user: String,
}

impl World {
    /// Whether the user said anything. Without, the folder has no world.
    pub fn is_known(&self) -> bool {
        [&self.kind, &self.name, &self.facts, &self.user].iter().any(|t| !t.trim().is_empty())
    }

    /// What is written down, each with the id of its owner. What the world is
    /// and its name are in the configuration and in the rule.
    pub fn memories(&self) -> Vec<(&'static str, &str)> {
        let all = [("world", &self.facts), ("user", &self.user)];
        all.into_iter().map(|(owner, text)| (owner, text.trim())).filter(|(_, text)| !text.is_empty()).collect()
    }
}

/// The questions about [`World`], in its order.
pub struct WorldQuestions<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub facts: &'a str,
    pub user: &'a str,
}

/// The first person and what comes with them, in one language.
pub struct Starter {
    texts: &'static Texts,
    names: Names,
    /// One of [`PERSONAL`].
    pub personal: &'static str,
    pub world: World,
    /// Whether memories can be written.
    pub remembers: bool,
}

pub fn languages() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|t| t.code)
}

/// The rule for each answer of [`PERSONAL`] that this folder can have, in a
/// language or the first one. `remembers`: memories can be written.
pub fn personal_rules(language: &str, remembers: bool) -> Vec<(&'static str, &'static str)> {
    let t = LANGUAGES.iter().find(|t| t.code == language).unwrap_or(&LANGUAGES[0]);
    let all: &[(&str, &str)] = if remembers { &t.personal } else { &t.closed };
    all.iter().copied().filter(|(answer, _)| PERSONAL.contains(answer)).collect()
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
        Ok(Starter { texts, names, personal: "unknown", remembers: true, world: World::default() })
    }

    pub fn name(&self) -> &str {
        &self.names.name
    }

    /// The name of the first room.
    pub fn room(&self) -> &str {
        &self.names.room
    }

    /// The question that [`PERSONAL`] answers.
    pub fn question(&self) -> &str {
        self.names.personal.trim()
    }

    /// The questions about the world.
    pub fn world_questions(&self) -> WorldQuestions<'_> {
        let n = &self.names;
        WorldQuestions { kind: n.world.trim(), name: &n.world_name, facts: &n.world_facts, user: &n.you }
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
            (true, true) => self.names.world_default.clone(),
            _ => kind + &name,
        }
    }

    /// The types, relations and bundles for `seogo.toml`.
    pub fn config(&self) -> String {
        let n = &self.names;
        let text = CONFIG.replace("@LANGUAGE@", &n.language_line).replace("@VOICE@", &n.voice_line).replace("@NOTES@", &n.notes);
        if !self.world.is_known() {
            return text.replace("@WORLD@", "");
        }
        let quoted = |t: String| toml::Value::from(t).to_string();
        // what somebody typed comes last: nothing in it is replaced
        let world = WORLD.replace("@USER@", &quoted(n.user_default.clone())).replace("@NAME@", &quoted(self.world_name()));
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
        let mut out = vec![
            (format!("{person}/PROFILE.md"), fill(t.profile, &n.name)),
            (format!("{person}/NOTES.md"), fill(t.notes, &n.name)),
            (avatar.clone(), FACE.to_vec()),
            (format!("{room}/ROOM.md"), fill(t.room, &n.room)),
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
        let mut personal = t.personal.iter().find(|r| r.0 == self.personal).map(fits).unwrap_or_default();
        if self.world.is_known() {
            if self.personal == "invent" {
                personal.extend(format!("- {}\n", n.invent_world).into_bytes());
            }
            out.push(("rules/world/RULE.md".into(), t.world.replace("@NAME@", &self.world_name()).into()));
        }
        out.push(("rules/personal/RULE.md".into(), personal));
        out.push((
            "resources.jsonl".into(),
            line(json!({"date": today, "recorded": now, "op": "register", "id": format!("r-{}", util::ulid()), "owner": PERSON.0, "owner_type": "person", "kind": "avatar", "path": avatar, "sha256": crate::txn::sha256(FACE), "bytes": FACE.len(), "mime": "image/webp", "description": n.name, "mode": "link"})),
        ));
        out.push((
            "rooms.jsonl".into(),
            line(json!({"date": today, "op": "open", "id": ROOM.0, "folder": ROOM.1, "name": n.room, "purpose": n.purpose, "first": [PERSON.0], "rules": ["records"], "desk": true, "recorded": now, "event": util::ulid()})),
        ));
        out.push((
            "people.jsonl".into(),
            line(json!({"date": today, "op": "join", "id": PERSON.0, "folder": PERSON.1, "name": n.name, "aliases": n.aliases, "emoji": "\u{1F431}", "role": n.role, "rooms": [ROOM.0], "recorded": now, "event": util::ulid()})),
        ));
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
            assert!(!Starter::new(l).unwrap().config().contains('@'), "{l}: a place that was not filled in");
        }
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
