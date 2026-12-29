//! Backups: the folder as it is, for its owner alone. `seogo backup` makes one, `seogo restore` puts
//! one back. `docs/pack-format.md` says what one looks like.
//!
//! A backup is no pack and is never taken for one. A pack is put together from single values for
//! others; a backup has the files themselves, with the memories, the rules and the settings. So its
//! first file says that it is not to be given away, and neither command reads what the other made.
//!
//! Private memories are never in it. They get a second file of their own, and only when the user
//! says so.

pub mod make;
pub mod people;
pub mod restore;

use crate::memory::MemoryItem;
use crate::pack::zip::Zip;
use crate::{memory, server, txn, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "seogo-backup/1";
pub const LIST: &str = "backup.toml";
pub const NOTE: &str = "DO-NOT-SHARE.txt";
pub const ENDING: &str = ".seogo-backup.zip";
/// Before [`ENDING`] in the name of the file with the private memories.
pub const PRIVATE: &str = ".private";
/// Where the files of the folder are in it, and where the memories.
pub(crate) const WORKSPACE: &str = "workspace/";
pub(crate) const MEMORIES: &str = "memories/";

/// What a backup may have.
const MOST_FILES: usize = 200_000;
const MOST_LIST: u64 = 100 << 20;
const MOST_MEMORY: u64 = 4 << 20;
/// A text of the folder that is read while a backup is looked at.
pub(crate) const MOST_TEXT: u64 = 16 << 20;

/// What is in a backup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    #[default]
    Whole,
    /// Some people or rooms, or the world alone.
    Some,
    /// Private memories and nothing else.
    Private,
}

/// Somebody, or a room.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Who {
    pub id: String,
    pub name: String,
}

/// `backup.toml`. What a later version adds is passed over, unless `needs` names it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub format: String,
    pub made_with: String,
    /// When, in UTC.
    pub made: String,
    /// The name of the folder it was made of.
    pub folder: String,
    pub what: What,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// Which pictures are in it: `all`, `portraits` or `none`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pictures: String,
    pub memories: usize,
    /// Private memories that are not in it.
    pub private_left_out: usize,
    /// Registered files that were not on that PC.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// Numbers of private memories that were deleted for good: no older backup brings them back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub purged: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Who>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<Who>,
    /// Every other file of the zip with its SHA-256.
    pub files: BTreeMap<String, String>,
}

/// A backup whose list and names nothing speaks against. The content of a file is compared with its
/// hash when it is read.
pub(crate) struct Backup {
    zip: Zip<std::fs::File>,
    pub list: List,
    /// Path in the zip -> its number there.
    at: HashMap<String, usize>,
    /// What tells this backup from every other: the hash of its list, which has the hashes of all
    /// files.
    pub id: String,
}

const A_PACK: &str = "this is a pack, not a backup: `seogo pack import <file>` takes it in";

impl Backup {
    pub fn open(from: &Path) -> Result<Backup, String> {
        let of = |e: String| format!("{}: {e}", util::display_path(from));
        let about = std::fs::metadata(from).map_err(|e| of(e.to_string()))?;
        if !about.is_file() {
            return Err(of("a backup is one file, as `seogo backup` made it".into()));
        }
        let file = std::fs::File::open(from).map_err(|e| of(e.to_string()))?;
        let mut zip = Zip::open_large(file, MOST_FILES + 2).map_err(|f| of(f.what))?;
        let mut at = HashMap::new();
        for (i, e) in zip.entries.iter().enumerate() {
            if e.special || e.folder {
                return Err(of(format!("{:?} is a link or a folder of its own, and seogo makes no such backup; nothing was read", shown(&e.name))));
            }
            if at.insert(e.name.clone(), i).is_some() {
                return Err(of(format!("{:?} is in it twice; nothing was read", shown(&e.name))));
            }
        }
        if at.contains_key("pack.toml") && !at.contains_key(LIST) {
            return Err(of(A_PACK.into()));
        }
        let i = *at.get(LIST).ok_or_else(|| of(format!("there is no {LIST} in it, so it is no backup of seogo")))?;
        let text = zip.read(i, MOST_LIST).map_err(|f| of(f.what))?;
        let id = txn::sha256(&text);
        let text = String::from_utf8(text).map_err(|_| of(format!("{LIST} is no text")))?;
        // (a later format may have everything else in another form)
        #[derive(Deserialize)]
        struct First {
            format: String,
            #[serde(default)]
            needs: Vec<String>,
        }
        let wrong = |e: toml::de::Error| of(format!("{LIST}: {}", e.message()));
        let first: First = toml::from_str(&text).map_err(wrong)?;
        if first.format != FORMAT || !first.needs.is_empty() {
            return Err(of(match first.format.starts_with("seogo-backup/") {
                true => format!("a newer seogo made this backup ({:?}); `seogo update` first", shown(&first.format)),
                false => format!("{LIST} does not say that it is a backup of seogo"),
            }));
        }
        let list: List = toml::from_str(&text).map_err(wrong)?;
        let mut b = Backup { zip, list, at, id };
        b.names().map_err(of)?;
        Ok(b)
    }

    /// Every file is in the list and has a place, and everything in the list is there.
    fn names(&mut self) -> Result<(), String> {
        let damaged = |name: &str, what: &str| Err(format!("{:?} {what}: this backup was changed after it was made, or a part is missing", shown(name)));
        for name in self.at.keys().filter(|n| *n != LIST) {
            if !self.list.files.contains_key(name) {
                return damaged(name, "is not in its list");
            }
            let place = name.strip_prefix(WORKSPACE).or_else(|| name.strip_prefix(MEMORIES));
            let inside = place.is_some_and(|rel| txn::plain_path(rel).is_ok() && !rel.split('/').any(|p| p.is_empty() || p == ".") && !never(rel));
            if name != NOTE && !inside {
                return damaged(name, "has no place in a folder");
            }
        }
        if let Some(name) = self.list.files.keys().find(|n| !self.at.contains_key(*n)) {
            return damaged(name, "is not there");
        }
        // two names that are one file on this system
        let mut seen: HashMap<String, &str> = HashMap::new();
        for name in self.list.files.keys().filter(|n| n.starts_with(WORKSPACE)) {
            if let Some(other) = seen.insert(crate::files::fold(name), name) {
                return Err(format!("{:?} and {:?} are one file on this system", shown(other), shown(name)));
            }
        }
        Ok(())
    }

    /// The files of the folder: (path there, bytes).
    pub fn files(&self) -> impl Iterator<Item = (&str, u64)> {
        self.list.files.keys().filter_map(|n| Some((n.strip_prefix(WORKSPACE)?, self.zip.entries[self.at[n]].bytes)))
    }

    pub fn has(&self, rel: &str) -> bool {
        self.at.contains_key(&format!("{WORKSPACE}{rel}"))
    }

    pub fn bytes(&self, rel: &str) -> u64 {
        self.at.get(&format!("{WORKSPACE}{rel}")).map_or(0, |i| self.zip.entries[*i].bytes)
    }

    /// How large everything is that comes out of it.
    pub fn all_bytes(&self) -> u64 {
        self.zip.entries.iter().map(|e| e.bytes).fold(0, u64::saturating_add)
    }

    /// Write a file of the zip somewhere, and see that it is the one of the list.
    fn pour(&mut self, name: &str, to: &mut dyn std::io::Write) -> Result<(), String> {
        let i = *self.at.get(name).ok_or_else(|| format!("{:?} is not in the backup", shown(name)))?;
        let hash = self.zip.pour(i, to).map_err(|f| format!("{}: {}", shown(name), f.what))?;
        match self.list.files.get(name) {
            Some(h) if *h == hash => Ok(()),
            _ => Err(format!("{}: it is not the file that was put in: this backup was changed after it was made", shown(name))),
        }
    }

    pub fn file(&mut self, rel: &str, to: &mut dyn std::io::Write) -> Result<(), String> {
        self.pour(&format!("{WORKSPACE}{rel}"), to)
    }

    pub fn text(&mut self, rel: &str) -> Result<Vec<u8>, String> {
        if self.bytes(rel) > MOST_TEXT {
            return Err(format!("{}: it is too large for a text", shown(rel)));
        }
        let mut out = Vec::new();
        self.file(rel, &mut out)?;
        Ok(out)
    }

    /// Every memory in it.
    pub fn memories(&mut self) -> Result<Vec<MemoryItem>, String> {
        let names: Vec<String> = self.list.files.keys().filter(|n| n.starts_with(MEMORIES)).cloned().collect();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for name in names {
            // (a text of this kind may be about anything: no error has a line of it)
            let bad = |why: &str| format!("the memory {} {why}", shown(&name));
            if self.zip.entries[self.at[&name]].bytes > MOST_MEMORY {
                return Err(bad("is too large"));
            }
            let mut data = Vec::new();
            self.pour(&name, &mut data)?;
            let text = String::from_utf8(data).map_err(|_| bad("is no text"))?;
            let item = memory::markdown::parse_item(&text).map_err(|_| bad("cannot be read"))?;
            // (both may become names of files)
            let safe = |t: &str| memory::safe_owner(t).is_ok();
            if !safe(&item.owner) || !safe(&item.id) {
                return Err(bad("has an owner or a number that cannot be"));
            }
            if !seen.insert(item.id.clone()) {
                return Err(bad("has the number of another one"));
            }
            out.push(item);
        }
        Ok(out)
    }

    /// See that every file is the one that was put in. Whether `bad` says so of a file of the folder,
    /// by its path and its beginning.
    pub fn whole(&mut self, bad: &dyn Fn(&str, &[u8]) -> bool) -> Result<bool, String> {
        let names: Vec<String> = self.list.files.keys().cloned().collect();
        let mut found = false;
        for n in names {
            let mut head = Head(Vec::new());
            self.pour(&n, &mut head)?;
            found |= n.strip_prefix(WORKSPACE).is_some_and(|rel| bad(rel, &head.0));
        }
        Ok(found)
    }

    /// Files that only somebody else can have put in: seogo takes no programs into a backup. They
    /// stay out, and the rest comes back.
    pub fn programs(&self) -> Vec<&str> {
        self.files().map(|(rel, _)| rel).filter(|rel| crate::pack::files::is_a_program(rel)).collect()
    }

    /// What an answer says about it.
    pub fn json(&self, made: Option<&Made>) -> Value {
        let l = &self.list;
        let mut v = json!({
            "made": l.made, "made_with": l.made_with, "of_folder": shown(&l.folder), "what": l.what,
            "files": self.files().count(), "bytes": self.all_bytes(), "memories": l.memories,
        });
        if l.private_left_out > 0 {
            v["private_memories_not_in_it"] = json!(l.private_left_out);
        }
        if !l.missing.is_empty() {
            v["files_that_were_missing"] = json!({"count": l.missing.len(), "first": l.missing.iter().take(10).map(|m| shown(m)).collect::<Vec<_>>()});
        }
        if made.is_none() {
            v["from_elsewhere"] = json!(ELSEWHERE);
        }
        v
    }
}

/// The beginning of what is written to it.
struct Head(Vec<u8>);

/// So much of a file tells whether it is a memory or a database of memories.
const HEAD: usize = 64 << 10;

impl std::io::Write for Head {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let more = data.len().min(HEAD - self.0.len());
        self.0.extend_from_slice(&data[..more]);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Refuse to unpack more than there is room for.
fn room_for(dir: Option<&Path>, needs: u64) -> Result<(), String> {
    match dir.and_then(crate::copy::free).filter(|free| needs > free / 10 * 9) {
        Some(free) => Err(format!("the backup needs {} there, and {} are free", util::size_text(needs), util::size_text(free))),
        None => Ok(()),
    }
}

const ELSEWHERE: &str = "this computer did not make this backup. It has rules and settings that agents will follow, and texts that somebody else may have written: open it only when you trust who made it";

/// A name of the zip in an answer.
fn shown(name: &str) -> String {
    crate::pack::hidden::shown(name, 200)
}

/// What never gets into a backup nor out of one: the history of git and what belongs to one PC.
fn never(rel: &str) -> bool {
    let rel = crate::files::fold(rel);
    rel.split('/').any(|p| p == ".git") || rel == ".seogo/local" || rel.starts_with(".seogo/local/")
}

/// A backup that this PC made.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Made {
    id: String,
    /// The folder it was made of.
    pub root: String,
}

fn notes() -> PathBuf {
    server::state_dir().join("backup")
}

/// Remember a backup that was just made: only its hash and the folder.
fn remember(id: &str, root: &Path) -> Result<(), String> {
    use std::io::Write as _;
    let dir = notes();
    let e = |e: std::io::Error| format!("{}: {e}", util::display_path(&dir));
    std::fs::create_dir_all(&dir).map_err(e)?;
    let line = serde_json::to_string(&Made { id: id.into(), root: root.to_string_lossy().into() }).map_err(|e| e.to_string())?;
    // (one write, so two that end at once do not mix)
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(dir.join("made.jsonl")).map_err(e)?;
    f.write_all(format!("{line}\n").as_bytes()).map_err(e)
}

/// None: it came from elsewhere.
pub(crate) fn made_here(b: &Backup) -> Option<Made> {
    let text = std::fs::read_to_string(notes().join("made.jsonl")).unwrap_or_default();
    text.lines().filter_map(|l| serde_json::from_str::<Made>(l).ok()).find(|m| m.id == b.id)
}
