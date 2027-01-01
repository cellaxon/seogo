//! `seogo backup`: the files of the folder and its memories into one zip outside of it.
//!
//! What is small, the logs and the memories are read while nobody else writes, so they belong
//! together. Large files are read after that, for nobody should wait for them; one that changes
//! meanwhile is read again. The finished file is read once more from the disk before it gets its
//! name, and an existing file is never replaced.
//!
//! A file gets in because seogo knows what it is: nothing is taken from the folder only because it
//! lies there. What stays out is counted and said.

use super::{FORMAT, LIST, List, MEMORIES, MOST_FILES, NOTE, PRIVATE, WORKSPACE, What, Who, never};
use crate::config::{Config, SourceDef};
use crate::graph::Node;
use crate::hidden::{self, Hidden};
use crate::memory::MemoryItem;
use crate::pack::zip::Writer;
use crate::pack::{export, files as names, import};
use crate::perms::Caller;
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::{approval, bundle, convert, files, persona, private, secrets, txn};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// What the code for private memories is for.
pub const GATE: &str = "backup_private";

/// A file up to this size is read while nobody writes, as long as all of them together fit.
const SMALL: u64 = 1 << 20;
const SMALL_TOGETHER: u64 = 256 << 20;
/// More pictures than this are asked about.
const MANY: u64 = 2 << 30;
/// How often a file that changes while it is read is read.
const TRIES: usize = 4;
/// Of each picture, this much is looked through for the place where it was taken.
const HEAD: usize = 256 << 10;
/// Files that nobody knows are counted up to here.
const MOST_COUNTED: usize = 100_000;

const NOT_ENCRYPTED: &str = "a file with private memories is not encrypted: whoever has the file can read them";

/// One call.
#[derive(Debug, Clone, Default)]
pub struct Req {
    pub people: Vec<String>,
    pub rooms: Vec<String>,
    pub world_only: bool,
    /// The private memories too, in a file of their own.
    pub private: bool,
    /// `all`, `portraits` or `none`.
    pub pictures: Option<String>,
    /// Memories that git leaves out, though not those of others: `in` or `out`.
    pub hidden_memories: Option<String>,
    pub to: Option<PathBuf>,
    pub confirm: Option<String>,
}

/// Make a backup. Without private memories nobody has to say yes: it is one new file on this PC.
pub fn backup(ws: &Workspace, r: &Req) -> Result<Value, String> {
    let pictures = r.pictures.as_deref();
    if !matches!(pictures, None | Some("all" | "portraits" | "none")) {
        return Err("--pictures is all, portraits (how people look: portraits and references) or none".into());
    }
    if !matches!(r.hidden_memories.as_deref(), None | Some("in" | "out")) {
        return Err("--hidden-memories is in or out".into());
    }
    if r.world_only && !(r.people.is_empty() && r.rooms.is_empty()) {
        return Err("--world-only goes without --people and --room".into());
    }
    let taken = {
        let mut saved = ws.save_waiting_writes()?;
        if let Some(left) = saved.left {
            return Err(format!("some answered writes are not in the files yet, so the backup would be of an older folder; nothing was made: {left}"));
        }
        // git is asked while others may still write; under the lock only about what is new
        let mut hidden = Hidden::default();
        if let Some(svc) = ws.memory()? {
            hidden.look(&ws.root, &*ws.config()?, &svc.backend.accepted()?.0);
        }
        txn::fault::run("backup_asked_git");
        // from here on nobody else writes, until what belongs together is read
        let _lock = ws.write_lock()?;
        ws.invalidate();
        let s = ws.snapshot()?;
        let mut t = Taken::of(ws, &s, r, &mut hidden)?;
        if let Some(v) = t.questions(pictures) {
            return Ok(v);
        }
        t.notes.append(&mut saved.notes);
        t.read_small(ws)?;
        t.no_older_store(&s.cfg)?;
        t
    };
    txn::fault::run("backup_read");
    let (to, second) = target(ws, r, taken.list.what)?;
    if r.private && taken.private.is_empty() {
        return Err("there are no private memories of these in this folder: run it without --private".into());
    }
    let mut code = None;
    if r.private {
        let terminal = import::only_in_a_terminal(ws);
        // (which memories, not what is in them)
        let ids: Vec<[&str; 2]> = taken.private.iter().map(|m| [m.id.as_str(), m.updated.as_str()]).collect();
        let of = json!([ids, r.people, r.rooms, r.world_only, pictures, r.hidden_memories, to.to_string_lossy(), terminal]).to_string();
        let c = txn::sha256(of.as_bytes()).rsplit(':').next().unwrap_or_default()[..16].to_string();
        if r.confirm.as_deref() != Some(c.as_str()) {
            let who = Caller { role: String::new(), room: String::new(), actor: "seogo backup".into() };
            let file = util::display_path(&second);
            let shown =
                json!([{"path": file, "action": format!("{} private memories go into this file; it is not encrypted", taken.private.len()), "diff": ""}]);
            import::ask(&ws.root, (GATE, &c), std::slice::from_ref(&file), shown, &who, terminal)?;
            let mut v = json!({
                "dry_run": true, "file": util::display_path(&to), "private_file": file, "private_memories": taken.private.len(), "note": NOT_ENCRYPTED,
                "confirm": c, "confirmation_required": say_yes(&c, terminal),
            });
            if r.confirm.is_some() {
                v["next"] =
                    json!("the private memories, the choices or the place changed since that code, or it is another one: show this again and ask again");
            }
            return Ok(v);
        }
        approval::given(&ws.root, &c, GATE)?;
        code = Some(c);
    }
    let mut out = taken.write(ws, &to)?;
    if let Some(code) = code {
        let made = private_file(ws, &taken, &second);
        if let Err(e) = made {
            out["notice"] = json!(format!("the backup is made, but not the file with the private memories: {e}"));
        } else {
            let _ = approval::take(&ws.root, &code, GATE);
            out["private_file"] = json!(util::display_path(&second));
            out["private_memories"] = json!(taken.private.len());
            out["note"] = json!(NOT_ENCRYPTED);
        }
    }
    Ok(out)
}

fn say_yes(code: &str, terminal: bool) -> String {
    let show =
        "nothing was made. Tell the user how many private memories would get into a file of their own, where that file would be, and that it is not encrypted";
    if terminal {
        return format!(
            "{show}. This folder wants the yes in a terminal (`approval = \"terminal\"`): they run `seogo approve {code}` in a terminal; then run the same command again with --confirm {code}"
        );
    }
    format!("{show}. Ask. Only after a clear yes run the same command again with --confirm {code} (it works once, for 30 minutes)")
}

/// A file that goes in.
struct One {
    rel: String,
    /// Its content, when it was read already or is another one than in the folder.
    data: Option<Vec<u8>>,
    path: PathBuf,
    /// It is registered as a picture or another resource.
    registered: bool,
}

/// What stays out, by the reason.
#[derive(Default)]
struct Out(BTreeMap<&'static str, BTreeSet<String>>);

impl Out {
    fn add(&mut self, why: &'static str, rel: &str) {
        self.0.entry(why).or_default().insert(rel.into());
    }

    fn json(&self) -> Value {
        let first = |all: &BTreeSet<String>| all.iter().take(5).cloned().collect::<Vec<_>>();
        let one = |(why, all): (&&str, &BTreeSet<String>)| {
            let mut v = json!({"why": why, "count": all.len(), "first": first(all)});
            if *why == OLDER {
                // somebody's own text may be among them, so they are named, but for the numbers of memories
                let named: Vec<_> = all.iter().filter(|p| !private::has_number(p) && !private::in_locks(p)).take(20).collect();
                v["first"] = json!(named);
            }
            v
        };
        self.0.iter().map(one).collect()
    }
}

const SECRET: &str = "files with this name usually hold a secret";
const PROGRAM: &str = "programs and scripts";
const LINK: &str = "links to another place";
const UNKNOWN: &str = "files that seogo does not know";
const ODD: &str = "names that not every system has";
const OUTSIDE: &str = "the settings have it outside of the folder";
const OLDER: &str = "an older store of memories: what is private in it, or its database";

/// Everything that a backup is made of.
struct Taken {
    list: List,
    files: Vec<One>,
    memories: Vec<MemoryItem>,
    private: Vec<MemoryItem>,
    notes: Vec<String>,
    out: Out,
    of_pictures: u64,
    of_portraits: u64,
    /// Texts with something that looks like a password or a key.
    secrets: usize,
    /// Memories that git leaves out and nobody decided about, by owner.
    hidden: BTreeMap<String, usize>,
    /// Those of them that stay out, as the user chose.
    by_choice: usize,
}

/// Who and what was chosen. None: everything.
struct Some_ {
    /// Types whose nodes are in it only when they were chosen.
    types: Vec<String>,
    /// (type, id)
    nodes: HashSet<(String, String)>,
    /// Memories of the others too: the world and the user.
    world: bool,
    /// How many who were in the rooms rest or left, and were not named.
    away: usize,
}

impl Some_ {
    fn has(&self, n: &Node) -> bool {
        !self.types.contains(&n.ty) || self.nodes.contains(&(n.ty.clone(), n.id.clone()))
    }
}

impl Taken {
    /// What has to be asked before anything is made.
    fn questions(&self, pictures: Option<&str>) -> Option<Value> {
        let mut v = json!({"ok": false, "dry_run": true});
        let mut needs = Vec::new();
        if pictures.is_none() && self.of_pictures > MANY {
            let (all, portraits) = (util::size_text(self.of_pictures), util::size_text(self.of_portraits));
            needs.push(json!({
                "about": "pictures", "values": ["all", "portraits", "none"],
                "ask": format!(
                    "the registered files are large ({all}). Which of them go into the backup? --pictures all; --pictures portraits (only those that show how people look, {portraits}); --pictures none"
                ),
            }));
            v["pictures"] = json!({"all": all, "portraits": portraits});
        }
        if !self.hidden.is_empty() {
            needs.push(json!({
                "about": "hidden_memories", "values": ["in", "out"],
                "owners": self.hidden.iter().map(|(owner, n)| json!({"owner": owner, "count": n})).collect::<Vec<_>>(),
                "ask": format!(
                    "git leaves out {}, by a rule that is not about all memories, so somebody may want them private. Put them into this backup? --hidden-memories in; --hidden-memories out",
                    hidden::counted(&self.hidden)
                ),
            }));
        }
        (!needs.is_empty()).then(|| {
            v["needs"] = json!(needs);
            v["next"] = json!("nothing was made. Ask the user, and run the same command again with the answer");
            v
        })
    }

    fn of(ws: &Workspace, s: &Snapshot, r: &Req, hidden: &mut Hidden) -> Result<Taken, String> {
        let (cfg, g) = (&*s.cfg, &s.graph);
        let some = chosen(ws, s, r)?;
        let keeps = |n: &Node| some.as_ref().is_none_or(|c| c.has(n));
        let mut t = Taken {
            list: List {
                format: FORMAT.into(),
                made_with: util::version().into(),
                made: util::now_rfc3339(),
                folder: ws.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                what: if some.is_some() { What::Some } else { What::Whole },
                pictures: r.pictures.clone().unwrap_or_else(|| "all".into()),
                ..Default::default()
            },
            files: Vec::new(),
            memories: Vec::new(),
            private: Vec::new(),
            notes: Vec::new(),
            out: Out::default(),
            of_pictures: 0,
            of_portraits: 0,
            secrets: 0,
            hidden: BTreeMap::new(),
            by_choice: 0,
        };
        let people = persona::people_types(cfg);
        // (of every kind, also those that no pack can add to)
        let rooms: Vec<String> = persona::bundles_of(cfg, &people).into_iter().map(|b| b.target.clone()).collect();
        let who = |types: &[String]| -> Vec<Who> {
            let all = g.nodes.iter().filter(|n| types.contains(&n.ty) && keeps(n));
            all.map(|n| Who { id: n.id.clone(), name: name_of(cfg, n) }).collect()
        };
        (t.list.people, t.list.rooms) = (who(&people), who(&rooms));

        t.all_memories(ws, s, some.as_ref())?;
        t.hidden_memories(ws, &s.cfg, hidden, r.hidden_memories.as_deref())?;
        if let Some(n) = some.as_ref().map(|c| c.away).filter(|n| *n > 0) {
            t.notes.push(format!("{n} who were in these rooms rest or left, and are not in it: --people <names> takes them in too"));
        }
        let (known, outside) = known(ws, s, some.is_none(), &keeps);
        outside.iter().for_each(|p| t.out.add(OUTSIDE, p));
        // the registered files: their size is said before anything is read
        let mut registered: BTreeMap<String, bool> = BTreeMap::new();
        let mut resources = HashSet::new();
        if let Some(rc) = &cfg.resources {
            let owned = |x: &Node| {
                let owner = (x.get_str("owner_type"), x.get_str("owner"));
                some.as_ref().is_none_or(|c| c.nodes.iter().any(|(ty, id)| *id == owner.1 && (owner.0.is_empty() || *ty == owner.0)))
            };
            for (_, x) in g.of_type(&rc.node_type).filter(|(_, x)| owned(x)) {
                resources.insert(x.id.clone());
                let kind = rc.kinds.iter().find(|k| k.name == x.get_str("kind"));
                let looks = kind.is_some_and(|k| ["portrait", "reference", crate::config::ResourceKind::EXPRESSION].iter().any(|what| k.is_for(what)));
                for p in crate::parts::paths_of(x).into_iter().filter(|p| !p.is_empty()) {
                    let l = registered.entry(p.replace('\\', "/")).or_default();
                    *l = *l || looks;
                }
            }
        }
        let memory = memory_places(cfg);
        let sources = crate::parts::sources(s);
        let pictures = t.list.pictures.clone();
        let mut left_by_choice = 0;
        let mut all: BTreeMap<String, bool> = known.into_iter().map(|rel| (rel, false)).collect();
        for (rel, looks) in &registered {
            let size = regular(&ws.root, rel).map(|m| m.len());
            // (a text that is registered is no picture: it belongs to the folder)
            let text = files::media(rel).is_none() && !sources.contains(rel);
            match size {
                None => {
                    // (one that was taken out long ago may be gone for good)
                    let active = cfg.resources.as_ref().is_some_and(|rc| {
                        g.of_type(&rc.node_type)
                            .any(|(_, x)| x.get_str("status") == "active" && crate::parts::paths_of(x).iter().any(|p| p.replace('\\', "/") == *rel))
                    });
                    if active && std::fs::symlink_metadata(ws.root.join(rel)).is_err() {
                        t.list.missing.push(rel.clone());
                    } else if active {
                        t.out.add(LINK, rel);
                    }
                    all.remove(rel);
                }
                Some(size) => {
                    t.of_pictures += size;
                    t.of_portraits += if *looks { size } else { 0 };
                    if text || pictures == "all" || (pictures == "portraits" && *looks) {
                        all.insert(rel.clone(), true);
                    } else {
                        all.remove(rel);
                        left_by_choice += 1;
                    }
                }
            }
        }
        if left_by_choice > 0 {
            t.notes.push(format!("{left_by_choice} registered file(s) are not in it, as you chose (--pictures {pictures})"));
        }
        if !t.list.missing.is_empty() {
            t.notes.push(format!("{} registered file(s) are not on this computer, so they are not in the backup", t.list.missing.len()));
        }
        let config = config_of(ws);
        for (rel, registered) in all {
            // (the settings go in under their usual name, wherever they are)
            if rel == "seogo.toml" || Some(&rel) == config.as_ref() || memory.iter().any(|m| private::below(m, &rel)) {
                continue;
            }
            let path = ws.root.join(&rel);
            if never(&rel) || (std::fs::symlink_metadata(&path).is_err() && !registered) {
                continue;
            }
            if txn::plain_path(&rel).is_err() {
                t.out.add(ODD, &rel);
            } else if secret_name(cfg, &rel) {
                t.out.add(SECRET, &rel);
            } else if regular(&ws.root, &rel).is_none() {
                t.out.add(LINK, &rel);
            } else if names::is_a_program(&rel) {
                t.out.add(PROGRAM, &rel);
            } else {
                let data = some.as_ref().map(|c| only(ws, cfg, &rel, c, &resources)).transpose()?.flatten();
                t.files.push(One { rel, data, path, registered });
            }
        }
        t.files.push(One { rel: "seogo.toml".into(), data: None, path: ws.config_path.clone(), registered: false });
        t.files.sort_by(|a, b| a.rel.cmp(&b.rel));
        if t.files.len() + t.memories.len() > MOST_FILES {
            return Err(format!("the backup would have more than {MOST_FILES} files"));
        }
        if some.is_none() {
            let have: HashSet<&str> = t.files.iter().map(|f| f.rel.as_str()).chain(registered.keys().map(String::as_str)).collect();
            let own = private::owners(cfg);
            for rel in others(ws, cfg, &memory).into_iter().filter(|rel| !have.contains(rel.as_str()) && Some(rel) != config.as_ref()) {
                if !t.out.0.values().any(|all| all.contains(&rel)) {
                    let why = if private::in_older_store(&own, &rel, &[]) {
                        OLDER
                    } else if secret_name(cfg, &rel) {
                        SECRET
                    } else {
                        UNKNOWN
                    };
                    t.out.add(why, &rel);
                }
            }
        }
        Ok(t)
    }

    fn all_memories(&mut self, ws: &Workspace, s: &Snapshot, some: Option<&Some_>) -> Result<(), String> {
        let Some(svc) = ws.memory()? else { return Ok(()) };
        let (all, mut bad) = svc.backend.accepted()?;
        if let Some(m) = &s.cfg.memory {
            self.list.purged = private::gone_in(&m.backend, &ws.root.join(&m.path))?.into_iter().collect();
            self.list.purged.sort();
        }
        bad.extend(svc.backend.problems());
        if !bad.is_empty() {
            self.notes.push(format!("{} memories cannot be read and are not in it; `seogo check` names them", bad.len()));
        }
        let own = private::owners(&s.cfg);
        let owners = s.cfg.memory.as_ref().map(|m| m.owner_types.as_slice()).unwrap_or_default();
        let takes = |m: &MemoryItem| {
            let Some(c) = some else { return true };
            let node = owners.iter().find_map(|t| s.graph.node(t, &m.owner)).map(|i| &s.graph.nodes[i]);
            node.is_some_and(|n| if c.types.contains(&n.ty) { c.has(n) } else { c.world })
        };
        (self.private, self.memories) = all.into_iter().filter(takes).partition(|m| private::is_owner(&own, &m.owner));
        self.list.memories = self.memories.len();
        self.list.private_left_out = self.private.len();
        Ok(())
    }

    /// What becomes of the memories that git leaves out.
    fn hidden_memories(&mut self, ws: &Workspace, cfg: &Config, hidden: &mut Hidden, choice: Option<&str>) -> Result<(), String> {
        hidden.look(&ws.root, cfg, &self.memories);
        if let Some(e) = &hidden.failed {
            if choice == Some("out") {
                return Err(format!("git cannot say which memories it leaves out, so nothing was made: {e}"));
            }
            self.notes.push(format!("whether git leaves some of the memories out could not be looked at, and they are in it: {e}"));
            return Ok(());
        }
        let owners = hidden.owners(&self.memories);
        match choice {
            _ if owners.is_empty() => {}
            Some("out") => {
                self.memories.retain(|m| !hidden.has(&m.id));
                self.by_choice = owners.values().sum();
                self.list.memories = self.memories.len();
                self.notes.push(format!("{} are not in it, because git leaves them out and you chose that (--hidden-memories out)", hidden::counted(&owners)));
            }
            Some(_) => {}
            None if hidden.all() => self.notes.push("git has none of the memories of this folder; they are in this backup".into()),
            None => self.hidden = owners,
        }
        Ok(())
    }

    /// Read what is small, while nobody writes.
    fn read_small(&mut self, ws: &Workspace) -> Result<(), String> {
        let mut left = SMALL_TOGETHER;
        let mut now = Vec::new();
        for (i, f) in self.files.iter().enumerate().filter(|(_, f)| f.data.is_none()) {
            let size = std::fs::metadata(&f.path).map_err(|e| format!("{}: {e}", f.rel))?.len();
            // (a picture is not changed by anybody who writes; a log is read now, however large it is)
            let log = f.rel.ends_with(".jsonl");
            if log || (files::media(&f.rel).is_none() && size <= SMALL && size <= left) {
                left = left.saturating_sub(size);
                now.push(i);
            }
        }
        let read = files::together(&now, |i| std::fs::read(&self.files[*i].path));
        for (i, data) in now.into_iter().zip(read) {
            let f = &mut self.files[i];
            f.data = Some(data.map_err(|e| format!("{}: {e}", f.rel))?);
        }
        let settings = &ws.config()?.settings;
        let texts = self.files.iter().filter_map(|f| std::str::from_utf8(f.data.as_deref()?).ok()).chain(self.memories.iter().map(|m| m.text.as_str()));
        self.secrets = texts.filter(|t| secrets::look(t, settings).is_some()).count();
        Ok(())
    }

    /// The memories may have been in another store before, which still lies here or was copied: what
    /// is private in it is as private as in the one that is used now.
    fn no_older_store(&mut self, cfg: &Config) -> Result<(), String> {
        let own = private::owners(cfg);
        if own.is_empty() {
            return Ok(());
        }
        let look = |f: &One| {
            if f.data.is_some() || files::media(&f.rel).is_some() {
                return Ok(private::in_older_store(&own, &f.rel, f.data.as_deref().unwrap_or_default()));
            }
            let mut head = Vec::new();
            let read = std::fs::File::open(&f.path).and_then(|file| file.take(super::HEAD as u64).read_to_end(&mut head));
            read.map_err(|e| format!("{}: {e}", f.rel))?;
            Ok(private::in_older_store(&own, &f.rel, &head))
        };
        let old: Vec<bool> = self.files.iter().map(look).collect::<Result<_, String>>()?;
        let mut old = old.into_iter();
        let out = &mut self.out;
        self.files.retain(|f| {
            let old = old.next().unwrap_or(false);
            if old {
                out.add(OLDER, &f.rel);
            }
            !old
        });
        Ok(())
    }

    fn write(&self, ws: &Workspace, to: &Path) -> Result<Value, String> {
        let mut places = 0;
        let bytes = finished(ws, to, self.list.clone(), &mut |z, list| {
            for f in &self.files {
                let name = format!("{WORKSPACE}{}", f.rel);
                let (hash, place) = match &f.data {
                    Some(data) => (z.put(&name, data, files::media(&f.rel).is_none())?, false),
                    None => z.put_file(&name, &f.path, f.registered)?,
                };
                places += usize::from(place);
                list.files.insert(name, hash);
            }
            z.memories(&self.memories, list)
        })?;
        let mut v = json!({
            "ok": true, "file": util::display_path(to), "bytes": bytes, "what": self.list.what,
            "files": self.files.len(), "pictures": self.files.iter().filter(|f| f.registered).count(), "memories": self.memories.len(),
        });
        for (k, all) in [("people", &self.list.people), ("rooms", &self.list.rooms)] {
            v[k] = if self.list.what == What::Some { json!(all) } else { json!(all.len()) };
        }
        if !self.private.is_empty() {
            v["private_memories_not_in_it"] = json!(self.private.len());
        }
        if self.by_choice > 0 {
            v["left_out_by_choice"] = json!(self.by_choice);
        }
        if !self.list.missing.is_empty() {
            v["missing"] = json!({"count": self.list.missing.len(), "first": self.list.missing.iter().take(10).collect::<Vec<_>>()});
        }
        if !self.out.0.is_empty() {
            v["left_out"] = self.out.json();
        }
        let mut notes = self.notes.clone();
        if self.secrets > 0 {
            notes.push(format!("{} text(s) have something that looks like a password or a key, and are in it as they are", self.secrets));
        }
        if places > 0 {
            notes.push(format!("{places} photo(s) say where they were taken, and are in it as they are"));
        }
        if !notes.is_empty() {
            v["notes"] = json!(notes);
        }
        let back = match self.list.what {
            What::Whole => {
                "`seogo restore <file> --into <new folder>` makes the folder again, and `seogo restore <file> --people <names>` brings people back into this one"
            }
            _ => "`seogo restore <file> --people <names>` brings them back",
        };
        v["next"] = json!(format!(
            "tell the user where the file is, what is in it and what is not. It has memories and what is known about the user: it is for them alone, never for others (that is `seogo pack export`). {back}. It has no history of git"
        ));
        Ok(v)
    }
}

/// The private memories in a file of their own.
fn private_file(ws: &Workspace, t: &Taken, to: &Path) -> Result<(), String> {
    let list = List {
        what: What::Private,
        memories: t.private.len(),
        private_left_out: 0,
        missing: Vec::new(),
        people: Vec::new(),
        rooms: Vec::new(),
        pictures: String::new(),
        ..t.list.clone()
    };
    finished(ws, to, list, &mut |z, list| z.memories(&t.private, list)).map(|_| ())
}

/// The zip, with the hash of all that is put in.
struct Out_ {
    z: Writer,
}

impl Out_ {
    fn put(&mut self, name: &str, data: &[u8], pack: bool) -> Result<String, String> {
        self.z.add(name, data, pack).map_err(|e| e.to_string())?;
        Ok(txn::sha256(data).rsplit(':').next().unwrap_or_default().to_string())
    }

    /// Its hash, and whether it is a picture that says where it was taken.
    fn put_file(&mut self, name: &str, path: &Path, registered: bool) -> Result<(String, bool), String> {
        let fail = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::NotFound => format!("{} went away while the backup was made; run it again", util::display_path(path)),
            _ => format!("{}: {e}", util::display_path(path)),
        };
        let stamp = || std::fs::metadata(path).map(|m| (m.len(), m.modified().ok()));
        for _ in 0..TRIES {
            let before = stamp().map_err(fail)?;
            txn::fault::run("backup_file");
            let mark = self.z.mark();
            let mut from = Headed { from: std::fs::File::open(path).map_err(fail)?, head: Vec::new() };
            let hash = self.z.add_from(name, &mut from, before.0).map_err(fail)?;
            let same = stamp().map_err(fail)? == before;
            if let Some(hash) = hash.filter(|_| same) {
                return Ok((hash, registered && convert::says_where(&from.head)));
            }
            self.z.back(mark).map_err(fail)?;
        }
        Err(format!("{} changes all the time while it is read; run it again when nobody writes to it", util::display_path(path)))
    }

    fn memories(&mut self, all: &[MemoryItem], list: &mut List) -> Result<(), String> {
        for (n, m) in all.iter().enumerate() {
            let safe = |t: &str| crate::memory::safe_owner(t).is_ok() && txn::portable_name(t).is_ok();
            let own = format!("{MEMORIES}{}/{}.md", m.owner, m.id);
            // (what is in the file says whose it is, not its name)
            let name = if safe(&m.owner) && safe(&m.id) && !list.files.contains_key(&own) { own } else { format!("{MEMORIES}{}.md", n + 1) };
            let hash = self.put(&name, crate::memory::markdown::render_item(m, None).as_bytes(), true)?;
            list.files.insert(name, hash);
        }
        Ok(())
    }
}

/// The beginning of a file that goes by.
struct Headed<R> {
    from: R,
    head: Vec<u8>,
}

impl<R: Read> Read for Headed<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(buf)?;
        let more = n.min(HEAD.saturating_sub(self.head.len()));
        self.head.extend_from_slice(&buf[..more]);
        Ok(n)
    }
}

const DO_NOT_SHARE: &str = "DO NOT SHARE THIS FILE

This is a backup of a seogo folder. It has memories, what is known about its user, rules and
settings. It is for its owner alone, and it is not encrypted.

To give people or a world to somebody else, make a pack: seogo pack export
To put this backup back: seogo restore <this file> --into <new folder>
";

/// Write the zip beside its place, read it again, and give it its name.
fn finished(ws: &Workspace, to: &Path, mut list: List, fill: &mut dyn FnMut(&mut Out_, &mut List) -> Result<(), String>) -> Result<u64, String> {
    export::sweep(to, super::ENDING);
    let part = export::part_of(to);
    let of = |e: std::io::Error| format!("{}: {e}", util::display_path(&part));
    let made = (|| {
        let mut z = Out_ { z: Writer::new(create(&part).map_err(of)?) };
        let hash = z.put(NOTE, DO_NOT_SHARE.as_bytes(), false)?;
        list.files.insert(NOTE.into(), hash);
        fill(&mut z, &mut list)?;
        let text = toml::to_string(&list).map_err(|e| e.to_string())?;
        z.put(LIST, text.as_bytes(), true)?;
        z.z.finish().map_err(of)?;
        txn::fault::run("backup_part");
        let mut b = super::Backup::open(&part)?;
        let own = private::owners(&*ws.config()?);
        let older = b.whole(&|rel, head| private::in_older_store(&own, rel, head))?;
        let private = b.memories()?.iter().filter(|m| private::is_owner(&own, &m.owner)).count();
        if older || (list.what != What::Private && private > 0) {
            return Err("the finished file has private memories in it; nothing was made".into());
        }
        let id = b.id.clone();
        drop(b);
        let bytes = std::fs::metadata(&part).map_err(of)?.len();
        match txn::put_new(&part, to) {
            Ok(true) => txn::sync_name(to)?,
            Ok(false) => return Err(format!("{} is there by now, and is not written over; nothing was made", util::display_path(to))),
            Err(e) => return Err(format!("{}: {e}", util::display_path(to))),
        }
        // (without the note it is only asked about once more when it is put back)
        let _ = super::remember(&id, &ws.root);
        Ok(bytes)
    })();
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

/// A new file that only this user of the PC reads.
fn create(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// Where it goes, and where the private memories go.
fn target(ws: &Workspace, r: &Req, what: What) -> Result<(PathBuf, PathBuf), String> {
    let ending = super::ENDING;
    let free = |p: &Path| std::fs::symlink_metadata(p).is_err();
    let second = |to: &Path| {
        let name = to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let lower = name.to_lowercase();
        let end = if lower.ends_with(ending) { ending.len() } else { ".zip".len() };
        to.with_file_name(format!("{}{PRIVATE}{ending}", &name[..name.len() - end]))
    };
    if let Some(to) = r.to.as_ref().filter(|to| !to.is_dir()) {
        if !to.to_string_lossy().to_lowercase().ends_with(".zip") {
            return Err(format!("--to {}: a backup is a file whose name ends with .zip, or give a folder that is there", util::display_path(to)));
        }
        export::outside(ws, to)?;
        let private = second(to);
        for p in std::iter::once(to).chain(r.private.then_some(&private)) {
            if !free(p) {
                return Err(format!("{} is there already, and is not written over: give another name with --to", util::display_path(p)));
            }
        }
        return Ok((to.clone(), private));
    }
    let dir = match &r.to {
        Some(d) => d.clone(),
        None => {
            let d = crate::connect::home().join("seogo-backups");
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
            d
        }
    };
    export::outside(ws, &dir.join("x"))?;
    let folder = ws.root.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| txn::portable_name(n).is_ok()).unwrap_or_else(|| "folder".into());
    let day = util::today(ws.config()?.settings.utc_offset_hours);
    let some = if what == What::Some { "-some" } else { "" };
    for n in 1..1000 {
        let more = if n < 2 { String::new() } else { format!("-{n}") };
        let to = dir.join(format!("{folder}-{day}{some}{more}{ending}"));
        let private = second(&to);
        if free(&to) && free(&private) {
            return Ok((to, private));
        }
    }
    Err(format!("{} has too many backups of this day: --to", util::display_path(&dir)))
}

// ------------------------------------------------------------------ what is in the folder

fn name_of(cfg: &Config, n: &Node) -> String {
    let field = cfg.types.iter().find(|t| t.name == n.ty).and_then(crate::graph::name_field);
    Some(n.get_str(field.unwrap_or_default())).filter(|t| !t.is_empty()).unwrap_or_else(|| n.label.clone())
}

fn chosen(ws: &Workspace, s: &Snapshot, r: &Req) -> Result<Option<Some_>, String> {
    if !r.world_only && r.people.is_empty() && r.rooms.is_empty() {
        return Ok(None);
    }
    let (cfg, g) = (&*s.cfg, &s.graph);
    let people = persona::people_types(cfg);
    let rooms: Vec<String> = persona::bundles_of(cfg, &people).into_iter().map(|b| b.target.clone()).collect();
    let (mut nodes, mut away) = (HashSet::new(), HashSet::new());
    let of = |all: &[String]| all.iter().flat_map(|t| t.split(',')).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect::<Vec<_>>();
    for (option, asked, types) in [("--people", of(&r.people), &people), ("--room", of(&r.rooms), &rooms)] {
        if types.is_empty() && !asked.is_empty() {
            return Err(format!("{option}: this folder has none that seogo knows (`[persona] types`)"));
        }
        for name in asked {
            let i = bundle::resolve(g, &name, types).map_err(|e| format!("{option} {name}: {e}"))?;
            let n = &g.nodes[i];
            if option == "--room" {
                away.extend(were_in(cfg, g, n, &people));
                nodes.extend(export::members(ws, cfg, g, i)?.into_iter().map(|m| (g.nodes[m].ty.clone(), g.nodes[m].id.clone())));
            }
            nodes.insert((n.ty.clone(), n.id.clone()));
        }
    }
    let types = people.into_iter().chain(rooms).collect();
    let away = away.difference(&nodes).count();
    Ok(Some(Some_ { types, nodes, world: r.world_only, away }))
}

/// Who has this room in their fields and does not work now: a room only has those who do.
fn were_in(cfg: &Config, g: &crate::graph::Graph, room: &Node, people: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for r in &cfg.relations {
        let crate::config::RelationDef::Field { from, to, field, target_field, .. } = r else { continue };
        if *to != room.ty || !people.contains(from) {
            continue;
        }
        let key = room.get_str(target_field);
        let is = |n: &Node| match n.get(field) {
            Some(Value::Array(all)) => all.iter().any(|v| value_str(v) == key),
            Some(v) => value_str(&v) == key,
            None => false,
        };
        out.extend(g.of_type(from).map(|(_, n)| n).filter(|n| !persona::working(cfg, n) && is(n)).map(|n| (n.ty.clone(), n.id.clone())));
    }
    out
}

/// A plain file of the folder that no link leads to.
fn regular(root: &Path, rel: &str) -> Option<std::fs::Metadata> {
    let mut path = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (i, p) in parts.iter().enumerate() {
        path.push(p);
        let m = std::fs::symlink_metadata(&path).ok().filter(|m| !m.file_type().is_symlink())?;
        if i + 1 == parts.len() {
            return m.is_file().then_some(m);
        }
    }
    None
}

/// The settings, when they lie in the folder.
fn config_of(ws: &Workspace) -> Option<String> {
    ws.config_path.strip_prefix(&ws.root).ok().map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Where the memories are: they go in one by one, and nothing of the store itself.
fn memory_places(cfg: &Config) -> Vec<String> {
    let Some(m) = &cfg.memory else { return Vec::new() };
    let clean = |p: &str| p.replace('\\', "/").trim_start_matches("./").trim_end_matches('/').to_string();
    let store = clean(&m.path);
    let mut out = vec![store.clone()];
    if m.backend == "sqlite" {
        out.extend(["-wal", "-shm", "-journal"].iter().map(|e| format!("{store}{e}")));
        out.extend(m.export_dir().map(|d| clean(&d)));
        // (its locks and what waits lie beside it)
        out.push(clean(&crate::memory::sqlite_mem::state_dir(Path::new(&store)).to_string_lossy()));
    }
    out
}

fn secret_name(cfg: &Config, rel: &str) -> bool {
    let token = |f: &str| !f.is_empty() && files::fold(f.replace('\\', "/").trim_start_matches("./")) == files::fold(rel);
    // (the settings of seogo lie in a folder that is closed to agents)
    let own = rel.strip_prefix(".seogo/").unwrap_or(rel);
    files::private(own) || token(&cfg.server.token_file) || cfg.permissions.room_tokens_file.as_deref().is_some_and(token)
}

/// What seogo reads and keeps in this folder: the logs, the texts, the templates, the wiki, the
/// folders of people and rooms, what it may commit and what it opens for agents. And what of it is
/// not in this folder.
fn known(ws: &Workspace, s: &Snapshot, whole: bool, keeps: &dyn Fn(&Node) -> bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let (cfg, root) = (&*s.cfg, &ws.root);
    let mut out: BTreeSet<String> = [".gitignore", ".gitattributes"].map(String::from).into();
    let mut outside = BTreeSet::new();
    let clean = |p: &str| p.replace('\\', "/").trim_start_matches("./").trim_end_matches('/').to_string();
    let mut add = |p: &str| {
        let mut p = clean(p);
        if let Some(below) = Some(Path::new(&p)).filter(|p| p.is_absolute()).and_then(|p| util::below(root, p)) {
            p = below;
        }
        if !util::stays_inside(&p) {
            if root.join(&p).exists() {
                outside.insert(p);
            }
        } else if !p.is_empty() {
            out.insert(p);
        }
    };
    let mut folders: BTreeSet<String> = [".seogo".to_string()].into();
    for t in &cfg.types {
        for source in &t.sources {
            match source {
                SourceDef::Events(e) => add(&e.path),
                SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => add(path),
                _ => {}
            }
        }
    }
    let wiki = cfg.wiki.as_ref().map(|w| w.node_type.as_str());
    let taken = |n: &&Node| keeps(n) && (whole || wiki != Some(n.ty.as_str()));
    for n in s.graph.nodes.iter().filter(taken) {
        n.docs.iter().for_each(|d| add(&d.path));
        let path = n.get_str("_path");
        if !path.is_empty() && root.join(&path).is_dir() {
            folders.insert(clean(&path));
        }
    }
    for path in cfg.write.templates.values().flat_map(|t| t.values()) {
        add(path);
        if let Some((dir, _)) = clean(path).rsplit_once('/') {
            folders.insert(dir.into());
        }
    }
    if let Some(rc) = &cfg.resources {
        add(&rc.registry);
        for c in rc.catalogs.iter().filter(|_| whole) {
            add(&c.file);
            crate::catalog::listed(ws, cfg, &c.name, &[]).unwrap_or_default().iter().for_each(|l| add(&l.path));
        }
    }
    // the texts at the top say what the folder is, to people and to agents
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.to_lowercase().ends_with(".md") {
            add(&name);
        }
    }
    let mut globs: Vec<String> = Vec::new();
    if whole {
        if let Some(w) = &cfg.wiki {
            globs.extend(w.pages.list());
            w.index.iter().chain(&w.log).for_each(|p| add(p));
            folders.extend(w.page_dir.iter().chain(&w.raw_dir).map(|d| clean(d)));
            folders.extend(w.areas.iter().map(|a| clean(&a.path)));
        }
        globs.extend(cfg.commit.paths.iter().cloned());
        folders.extend(cfg.files.iter().flat_map(|f| &f.roots).map(|d| clean(d)));
    }
    let skip = skipped(cfg, &folders);
    for g in globs {
        for p in util::walk_glob(root, &g, &skip, false).unwrap_or_default() {
            add(&util::rel(root, &p));
        }
    }
    let open = files::Open::of(ws, &s.cfg).ok();
    let opened: Vec<String> = cfg.files.iter().flat_map(|f| &f.roots).map(|d| clean(d)).collect();
    for dir in folders {
        let only_open = opened.contains(&dir);
        for rel in below(root, &dir, &skip, usize::MAX) {
            if !only_open || open.as_ref().is_some_and(|o| o.has(&rel)) {
                add(&rel);
            }
        }
    }
    (out, outside)
}

/// Names of folders that are never walked, but those that are named themselves.
fn skipped(cfg: &Config, folders: &BTreeSet<String>) -> Vec<String> {
    let named = |x: &str| folders.iter().any(|f| f.split('/').any(|p| p == x));
    cfg.settings.exclude.iter().filter(|x| !named(x)).cloned().chain([".git".to_string()]).collect()
}

/// The files below a folder. A link is named and not followed.
fn below(root: &Path, dir: &str, skip: &[String], most: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut todo = vec![if dir.is_empty() || dir == "." { root.to_path_buf() } else { root.join(dir) }];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let (rel, name) = (util::rel(root, &e.path()), e.file_name().to_string_lossy().to_string());
            if never(&rel) || (kind.is_dir() && skip.contains(&name)) || (name.starts_with('.') && name.ends_with(".seogo-tmp")) {
                continue;
            }
            if kind.is_dir() {
                todo.push(e.path());
            } else {
                out.push(rel);
                if out.len() >= most {
                    return out;
                }
            }
        }
    }
    out
}

/// Every file of the folder outside of what is never walked.
fn others(ws: &Workspace, cfg: &Config, memory: &[String]) -> Vec<String> {
    let skip = skipped(cfg, &BTreeSet::new());
    let quiet = |rel: &str| memory.iter().any(|m| private::below(m, rel)) || names::of_the_computer(rel);
    below(&ws.root, "", &skip, MOST_COUNTED).into_iter().filter(|rel| !quiet(rel)).collect()
}

/// A log or the registry with the lines of those that were chosen alone. None: this file is no log.
fn only(ws: &Workspace, cfg: &Config, rel: &str, c: &Some_, resources: &HashSet<String>) -> Result<Option<Vec<u8>>, String> {
    let clean = |p: &str| p.replace('\\', "/").trim_start_matches("./") == rel;
    let registry = cfg.resources.as_ref().is_some_and(|rc| clean(&rc.registry));
    let logs: Vec<_> = cfg
        .types
        .iter()
        .flat_map(|t| t.sources.iter().filter_map(move |s| if let SourceDef::Events(e) = s { Some((t, e)) } else { None }))
        .filter(|(_, e)| clean(&e.path))
        .collect();
    if !registry && !logs.iter().any(|(t, _)| c.types.contains(&t.name)) {
        return Ok(None);
    }
    let Some(data) = ws.read_file(rel)? else { return Ok(None) };
    let text = String::from_utf8_lossy(&data);
    let keep = |line: &str| {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else { return false };
        let id = |k: &str| o.get(k).map(value_str).unwrap_or_default();
        if registry {
            return resources.contains(&id("id"));
        }
        logs.iter().any(|(t, e)| !c.types.contains(&t.name) || c.nodes.contains(&(t.name.clone(), id(&e.key))))
    };
    let mut out = String::new();
    for l in text.lines().filter(|l| keep(l)) {
        out.push_str(l);
        out.push('\n');
    }
    Ok(Some(out.into_bytes()))
}
