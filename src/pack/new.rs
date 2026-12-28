//! A new folder with the world, the people and the rooms of a pack: `seogo pack import --into` and
//! `seogo init --pack`.
//!
//! It is the folder that `seogo init` makes for people, with its first person and its rules, and what
//! the pack has beside them. All of it is made in a folder next to the new one, looked through as
//! `seogo check` does it, and only then gets its name. So the new folder is there as a whole or not at
//! all; what an interrupted call leaves beside it, the next one takes away.
//!
//! There are two calls, as for a folder that is in use ([`super::import`]).

use super::check::Use;
use super::import::{self, TOOL, head};
use super::place::{self, Choice, Folder, Placed};
use super::{Opened, Pack};
use crate::perms::Caller;
use crate::server::{self, InitAnswers, InitOptions};
use crate::store::Workspace;
use crate::txn;
use crate::util;
use crate::{approval, tools, write};
use serde_json::{Value, json};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// In the name of a folder that is being made.
const MARK: &str = ".seogo-new-";

/// One call.
#[derive(Default, Clone)]
pub struct Req {
    pub from: PathBuf,
    pub into: PathBuf,
    pub choice: Choice,
    /// What `seogo init` takes about the folder.
    pub options: InitOptions,
    pub confirm: Option<String>,
    /// The option that brings the code back.
    pub flag: &'static str,
}

/// Show what the new folder would have, or with the right code make it.
pub fn new(r: &Req) -> Result<Value, String> {
    let into = target(&r.into)?;
    let root = state()?;
    sweep(&root);
    let opened = super::open(&r.from, Use::Import, &Default::default())?;
    let Some(p) = &opened.pack else { return Ok(opened.json()) };
    let whole = import::whole_text(&root, p)?;
    let d = Draft::of(r, p, &into)?;
    if !d.placed.needs.is_empty() {
        let mut out = shown(&opened, &d, &into, &whole);
        out["needs"] = json!(d.placed.needs);
        out["next"] = json!(import::NEEDS);
        return Ok(out);
    }
    // nothing but the pack, the choices and the place is in the code: the rest is made from them
    let of = json!([p.fingerprint, into.to_string_lossy(), r.choice, format!("{:?}", r.options), d.first()]).to_string();
    let code = txn::sha256(of.as_bytes()).rsplit(':').next().unwrap_or_default()[..16].to_string();
    if r.confirm.as_deref() != Some(code.as_str()) {
        let who = Caller { role: String::new(), room: String::new(), actor: "seogo pack import".into() };
        let files = json!([{"path": util::display_path(&whole), "action": "the whole text of the pack", "diff": ""}]);
        import::ask(&root, (TOOL, &code), &[util::display_path(&into)], files, &who, false)?;
        let mut out = shown(&opened, &d, &into, &whole);
        out["confirm"] = json!(code);
        out["confirmation_required"] = json!(import::say_yes(&code, r.flag));
        if r.confirm.is_some() {
            out["next"] = json!(import::CHANGED);
        }
        return Ok(out);
    }
    approval::given(&root, &code, TOOL)?;
    let kept = d.make(&into, &root, p)?;
    // (a second one with this code finds a folder that is not empty)
    let _ = approval::take(&root, &code, TOOL);
    let mut out = json!({
        "ok": true, "folder": util::display_path(&into), "people": import::all(&d.placed.people), "rooms": import::all(&d.placed.rooms),
        "pictures": d.placed.pictures.len(), "memories": kept,
        "next": "tell the user who is in the new folder. In it, `seogo setup` shows what it would do on this computer: show that too, and ask before `seogo setup --apply`",
    });
    d.more(&mut out);
    Ok(out)
}

fn shown(opened: &Opened, d: &Draft, into: &Path, whole: &Path) -> Value {
    let mut out = opened.json();
    head(&mut out, whole);
    out["would_make"] = json!({
        "folder": util::display_path(into), "first_person": d.first(), "with_them": d.with_them(), "people": import::all(&d.placed.people), "rooms": import::all(&d.placed.rooms),
        "pictures": d.placed.pictures.len(), "facts_about_the_world": d.facts(),
    });
    d.more(&mut out);
    out
}

/// The place of the new folder: nothing is there, or an empty folder.
pub(crate) fn target(into: &Path) -> Result<PathBuf, String> {
    let e = |e: std::io::Error| format!("{}: {e}", util::display_path(into));
    let whole = std::path::absolute(into).map_err(e)?;
    let (Some(name), Some(parent)) = (whole.file_name(), whole.parent()) else {
        return Err(format!("{} cannot be a new folder; give it a name", util::display_path(into)));
    };
    let above = parent.canonicalize().map_err(|_| format!("{} is not there; make it first, or choose another place", util::display_path(parent)))?;
    if let Some(a) = above.ancestors().find(|a| a.join("seogo.toml").exists()) {
        return Err(format!("{} is a seogo folder already, and one in the other would be saved with it: choose a place outside of it", util::display_path(a)));
    }
    let whole = above.join(name);
    match std::fs::symlink_metadata(&whole) {
        Err(x) if x.kind() == std::io::ErrorKind::NotFound => return Ok(whole),
        Err(x) => return Err(e(x)),
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => return Err(format!("{} is there already and is no folder", util::display_path(&whole))),
        Ok(_) => {}
    }
    if whole.join("seogo.toml").exists() {
        return Err(format!(
            "{} is a seogo folder already, and --into makes a new one: run the command in that folder, without --into",
            util::display_path(&whole)
        ));
    }
    if std::fs::read_dir(&whole).map_err(e)?.next().is_some() {
        return Err(format!("{} is not empty: this makes a new folder. Choose another name", util::display_path(&whole)));
    }
    if std::env::current_dir().ok().and_then(|d| d.canonicalize().ok()).is_some_and(|d| whole.canonicalize().is_ok_and(|w| d.starts_with(w))) {
        return Err("this is the folder you are in, and it cannot be put in place of itself: give the name of a new folder".into());
    }
    Ok(whole)
}

/// Whether a pack could be put there.
pub(crate) fn fits(into: &Path) -> bool {
    target(into).is_ok()
}

/// Where the codes, the texts and the notes about folders that are being made are: there is no
/// folder yet that could have them.
pub(crate) fn state() -> Result<PathBuf, String> {
    let dir = server::state_dir().join("pack");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
    Ok(dir)
}

/// The folder as it would be.
struct Draft {
    answers: InitAnswers,
    config: String,
    files: Vec<(String, Vec<u8>)>,
    placed: Placed,
    /// Lines with a name that is another one here.
    names: Vec<Value>,
    world: Value,
}

impl Draft {
    fn of(r: &Req, p: &Pack, into: &Path) -> Result<Draft, String> {
        let m = &p.manifest;
        let mut answers = server::usual_answers(into, &r.options, &m.language)?;
        let s = answers.starter.as_mut().ok_or("a folder for a pack has people")?;
        let (world, mut other) = (super::import::world_of(p), None);
        let skip = match r.choice.world.as_deref() {
            None | Some("add") => false,
            Some("skip") => true,
            _ => return Err(import::WORLD_IS.into()),
        };
        let mut told = Value::Null;
        if let Some(w) = world {
            let name = if w.name.is_empty() { w.kind.clone() } else { w.name.clone() };
            if skip || !s.remembers {
                let why = if skip { "you left it out" } else { "nothing can be written down in a folder that is read-only" };
                told = json!({"in_pack": name, "comes_in": false, "why": why});
                other = Some(name);
            } else {
                // who the user is may have been said
                let (user, call) = (std::mem::take(&mut s.world.user), std::mem::take(&mut s.world.call));
                s.world = w;
                for (said, of_pack) in [(user, &mut s.world.user), (call, &mut s.world.call)] {
                    if !said.is_empty() {
                        *of_pack = said;
                    }
                }
                s.from_pack = true;
                s.settled[0] = true;
                s.settled[1] |= !s.world.user.is_empty() || !s.world.call.is_empty();
                told = json!({"in_pack": name, "comes_in": true, "facts": s.memories().len()});
            }
        }
        let config = server::render_init(&answers);
        let cfg = server::read_config(&config)?;
        let s = answers.starter.as_ref().ok_or("a folder for a pack has people")?;
        let mut files = s.files(&write::today(&cfg));
        let read = |rel: &str| {
            let found = files.iter().find(|(p, _)| p == rel).and_then(|(_, t)| String::from_utf8(t.clone()).ok());
            found.ok_or_else(|| format!("{rel} is not there"))
        };
        let placed = place::place(&Folder { cfg: &cfg, there: s.there(), read: &read }, p, &r.choice, &mut write::records_plan())?;
        let registry = cfg.resources.as_ref().map(|r| r.registry.as_str()).unwrap_or_default();
        let pictures = placed.pictures.iter().map(|(line, _)| (registry, line));
        for (rel, line) in placed.lines.iter().map(|(rel, line)| (rel.as_str(), line)).chain(pictures) {
            let (_, log) = files.iter_mut().find(|(p, _)| p == rel).ok_or_else(|| format!("{rel} is not there"))?;
            log.extend(format!("{line}\n").into_bytes());
        }
        files.extend(placed.files.iter().cloned());
        let words: Vec<&str> = placed.people.iter().filter_map(|o| o.was.as_deref()).chain(other.as_deref()).collect();
        let names = place::lines_with(p, &placed, &words);
        Ok(Draft { answers, config, files, placed, names, world: told })
    }

    fn first(&self) -> &str {
        self.answers.starter.as_ref().map(|s| s.name()).unwrap_or_default()
    }

    /// Who comes from seogo beside the first person.
    fn with_them(&self) -> Vec<String> {
        self.answers.starter.as_ref().map(|s| s.people().split_off(1)).unwrap_or_default()
    }

    fn facts(&self) -> usize {
        self.answers.starter.as_ref().map_or(0, |s| s.memories().len())
    }

    fn more(&self, v: &mut Value) {
        import::more(&self.placed, &self.names, &self.world, v);
    }

    /// Make it beside its place, look through it, and give it its name. Returns how many memories
    /// were written.
    fn make(&self, into: &Path, root: &Path, p: &Pack) -> Result<usize, String> {
        made_beside(into, root, |dir| self.fill(dir, p))
    }

    fn fill(&self, dir: &Path, p: &Pack) -> Result<usize, String> {
        std::fs::create_dir(dir).map_err(|e| format!("{}: {e}", util::display_path(dir)))?;
        let (_, kept) =
            server::fill(dir, &self.answers, "en", &self.config, &self.files, &format!("pack:{}", p.manifest.id), &|| txn::fault::run("pack_new_files"))?;
        let kept = kept?;
        let check = tools::check(&Workspace::open(dir, None)?)?;
        if check["ok"] != true {
            return Err(format!("the new folder would have errors, so it was not made: {}", check["errors"]));
        }
        without_state(dir)?;
        Ok(kept)
    }
}

/// `fill` makes the folder beside its place; when it is finished, it gets its name. It is there as a
/// whole or not at all.
pub(crate) fn made_beside<T>(into: &Path, root: &Path, fill: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let name = into.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let dir = into.with_file_name(format!(".{name}{MARK}{}", util::random_hex()));
    let note = Note::write(root, &dir)?;
    let made = fill(&dir).and_then(|made| {
        txn::fault::run("pack_new_ready");
        in_place(&dir, into)?;
        Ok(made)
    });
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    txn::fault::run("pack_new_named");
    note.over(&dir);
    made
}

/// What this PC keeps about a folder is about it under the name it had while it was made.
pub(crate) fn without_state(dir: &Path) -> Result<(), String> {
    let local = dir.join(".seogo/local");
    crate::update::patiently(|| match std::fs::remove_dir_all(&local) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", util::display_path(&local))),
        _ => Ok(()),
    })
}

/// Give the finished folder its name.
fn in_place(dir: &Path, into: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}; nothing was made", util::display_path(into));
    // (only an empty one goes)
    let empty = match std::fs::remove_dir(into) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(fail(e)),
    };
    crate::update::patiently(|| txn::rename_new_folder(dir, into)).map_err(|e| {
        if empty {
            let _ = std::fs::create_dir(into);
        }
        fail(e)
    })
}

/// Which folder is being made. It is locked as long as somebody works on it, so one that is free
/// belongs to a call that was interrupted.
struct Note {
    lock: txn::Locked,
    path: PathBuf,
}

fn notes(root: &Path) -> Result<PathBuf, String> {
    txn::local_folder(root, &["new"], true)
}

impl Note {
    fn write(root: &Path, dir: &Path) -> Result<Note, String> {
        let path = notes(root)?.join(format!("{}.txt", util::random_hex()));
        let mut lock = txn::lock_file(&path, std::time::Duration::from_secs(10)).map_err(|e| e.to_string())?;
        let fail = |e: std::io::Error| format!("{}: {e}", util::display_path(&path));
        lock.write_all(dir.to_string_lossy().as_bytes()).and_then(|_| lock.sync_all()).map_err(fail)?;
        Ok(Note { lock, path })
    }

    /// The folder has its name, or is gone; otherwise the next call takes it away.
    fn over(self, dir: &Path) {
        drop(self.lock);
        if std::fs::symlink_metadata(dir).is_err() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Take away what interrupted calls left.
pub(crate) fn sweep(root: &Path) {
    let Ok(all) = notes(root).and_then(|d| std::fs::read_dir(d).map_err(|e| e.to_string())) else { return };
    for path in all.flatten().map(|e| e.path()) {
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&path) else { continue };
        if f.try_lock().is_err() {
            continue;
        }
        let mut lock = txn::Locked::of(f);
        let mut dir = String::new();
        // (an empty one was opened just now, and is about to be written)
        if lock.read_to_string(&mut dir).is_err() || dir.is_empty() {
            continue;
        }
        let dir = PathBuf::from(dir);
        let ours = dir.is_absolute() && dir.file_name().is_some_and(|n| n.to_string_lossy().contains(MARK));
        if ours && std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            let _ = std::fs::remove_dir_all(&dir);
        }
        Note { lock, path }.over(&dir);
    }
}
