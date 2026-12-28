//! Which accept log ([`crate::accept_log`]) belongs to a workspace, and how a
//! seogo that knows nothing about it is kept from writing past it.
//!
//! **The number.** The log is outside the workspace, in a folder named by
//! `.seogo/local/workspace-id.json`. A folder that was moved keeps its number
//! and finds its log; a copy gets a new one, or it would save the waiting
//! writes of the original in the wrong place.
//!
//! **The mark.** `.seogo/local/txn/accept-log/journal.json` looks like an
//! interrupted write nobody can finish. Versions up to 0.3.1 then refuse file
//! writes and `seogo commit`, and print the text in its `txn` field (tried
//! with 0.2.1; without `files` and `new_dirs` they print something else).
//! Memory writes they do not refuse. The mark also says where the log is, for
//! a process with another state folder. It has to be there before the first
//! write is accepted, and may go only when nothing waits.

use crate::accept_log;
use crate::txn::sync_folders;
use crate::{server, txn, util, writer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Name of the mark's folder in `.seogo/local/txn/`.
pub const MARK: &str = "accept-log";

const ID_FILE: &str = "workspace-id.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct IdFile {
    id: String,
    /// Where the workspace was when this was written.
    path: String,
    /// Written to find out whether two paths are one folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<String>,
}

/// Where the log of this workspace is.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub id: String,
    pub log: PathBuf,
}

/// The folder of a log in the state folder of this PC.
pub fn default_log(id: &str) -> PathBuf {
    server::state_dir().join("accepted").join(id)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match std::fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        r => r.map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())).map(Some),
    }
    .map_err(|e| format!("{}: {e}", util::display_path(path)))
}

fn put_json(path: &Path, v: &impl Serialize) -> Result<(), String> {
    util::replace_file(path, serde_json::to_string(v).expect("plain JSON").as_bytes())?;
    // with its new name: on Windows a flush of the folder does nothing
    txn::sync_file(path)
}

/// The number of this workspace, made if it has none. Only the writer of the
/// workspace may ask.
pub fn workspace_id(root: &Path, _writer: &writer::Held) -> Result<String, String> {
    let file = txn::local_folder(root, &[], true)?.join(ID_FILE);
    let here = root.canonicalize().map_err(|e| format!("{}: {e}", util::display_path(root)))?.to_string_lossy().to_string();
    let fresh = || IdFile { id: util::ulid(), path: here.clone(), look: None };
    let known = read_json::<IdFile>(&file)?;
    if let Some(k) = &known
        && k.path == here
    {
        return Ok(k.id.clone());
    }
    let new = match (known, mark(root)?) {
        // nothing of this workspace waits anywhere: any number will do
        (_, None) => fresh(),
        (None, Some(m)) => {
            return Err(format!(
                "{} is missing, but answered writes may wait in {}. If this folder is no copy of another workspace, create the file with {}",
                util::display_path(&file),
                util::display_path(&m.log),
                json!({"id": m.id, "path": here}),
            ));
        }
        (Some(known), Some(m)) => match place(&file, &known, &m)? {
            Place::Same | Place::Moved => IdFile { path: here, look: None, ..known },
            Place::Copied => {
                // the mark came with the copy and speaks of the original's writes
                unmark(root)?;
                fresh()
            }
            Place::Unknown => {
                return Err(format!(
                    "answered writes may wait in {} for the workspace that was at {}, and seogo cannot tell whether this folder is that one or a copy. If it was moved, change \"path\" in {} to {}. If it is a copy, delete that file and the folder {}",
                    util::display_path(&m.log),
                    util::display_path(Path::new(&known.path)),
                    util::display_path(&file),
                    json!(here),
                    util::display_path(&mark_folder(root, false)?),
                ));
            }
        },
    };
    put_json(&file, &new)?;
    Ok(new.id)
}

enum Place {
    /// Two names of one folder.
    Same,
    Moved,
    Copied,
    Unknown,
}

/// What happened to the workspace that `known` (read from `file`) says was
/// somewhere else.
fn place(file: &Path, known: &IdFile, m: &Mark) -> Result<Place, String> {
    let there = Path::new(&known.path);
    let old_file = txn::local_dir(there).join(ID_FILE);
    let moved = match read_json::<IdFile>(&old_file) {
        Ok(Some(old)) if old.id == known.id => {
            // a mapped drive or a mount can show one folder under two names:
            // then a change made here is seen there. The old path stays in the
            // file, so stopping here changes nothing
            let look = IdFile { look: Some(util::random_hex()), ..known.clone() };
            put_json(file, &look)?;
            return Ok(if read_json::<IdFile>(&old_file)?.as_ref() == Some(&look) { Place::Same } else { Place::Copied });
        }
        // another workspace is there now
        Ok(Some(_)) => true,
        // gone, and not only because its drive is
        Ok(None) => !there.exists() && there.parent().is_some_and(Path::is_dir),
        Err(_) => false,
    };
    // of several copies of a workspace that is gone, one has the log
    let free = m.id == known.id && crate::accept_log::workspace_of(&m.log)?.is_none_or(|w| w == known.path);
    Ok(if moved && free { Place::Moved } else { Place::Unknown })
}

fn mark_folder(root: &Path, create: bool) -> Result<PathBuf, String> {
    txn::local_folder(root, &["txn", MARK], create)
}

/// Set the mark, on disk when this returns.
pub fn set_mark(root: &Path, m: &Mark, _writer: &writer::Held) -> Result<(), String> {
    let dir = mark_folder(root, true)?;
    let log = util::display_path(&m.log);
    let text = format!(
        "NOT AN INTERRUPTED WRITE. Do not delete this folder: a newer seogo keeps answered writes in {log} that are not in the files yet. Start that version again, or run its `seogo flush`"
    );
    let v = json!({"txn": text, "state": "staging", "files": [], "new_dirs": [], "v": 1, "workspace_id": m.id, "accept_log": m.log.to_string_lossy()});
    put_json(&dir.join("journal.json"), &v)?;
    // the names of the folders on the way
    dir.parent().map_or(Ok(()), |d| sync_folders(d, 4)).map_err(|e| format!("{}: {e}", util::display_path(&dir)))
}

/// The mark, if there is one.
pub fn mark(root: &Path) -> Result<Option<Mark>, String> {
    let path = mark_folder(root, false)?.join("journal.json");
    let Some(v) = read_json::<Value>(&path)? else { return Ok(None) };
    match (v["v"].as_u64(), v["workspace_id"].as_str(), v["accept_log"].as_str()) {
        (Some(1), Some(id), Some(log)) => Ok(Some(Mark { id: id.into(), log: log.into() })),
        _ => Err(format!("{}: not a mark this seogo understands; use the newer version that wrote it", util::display_path(&path))),
    }
}

/// Where the log of this workspace is, or was as long as something waited.
/// `dir`: the setting. None: it never had one.
pub(crate) fn log_of(root: &Path, dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(Some(m)) = mark(root) {
        return Some(m.log);
    }
    let id = read_json::<IdFile>(&txn::local_dir(root).join(ID_FILE)).ok()??.id;
    Some(dir.map_or_else(|| default_log(&id), |d| d.join(&id)))
}

/// Whether the log of answered writes of this workspace has any. `dir`: the setting.
pub(crate) fn had_writes(root: &Path, dir: Option<&Path>) -> Result<bool, String> {
    let log = match mark(root)? {
        Some(m) => m.log,
        None => {
            let Some(known) = read_json::<IdFile>(&txn::local_dir(root).join(ID_FILE))? else { return Ok(false) };
            let log = dir.map_or_else(|| default_log(&known.id), |d| d.join(&known.id));
            if !log.exists() {
                return Ok(false);
            }
            log
        }
    };
    Ok(!crate::accept_log::read(&log)?.writes.is_empty())
}

/// Take the mark away: nothing waits any more.
pub fn clear_mark(root: &Path, _writer: &writer::Held) -> Result<(), String> {
    unmark(root)
}

fn unmark(root: &Path) -> Result<(), String> {
    let dir = mark_folder(root, false)?;
    let journal = dir.join("journal.json");
    let remove = || {
        // journal.json last: until then the mark stands
        for e in std::fs::read_dir(&dir)? {
            let p = e?.path();
            if p != journal {
                std::fs::remove_file(p)?;
            }
        }
        if journal.exists() {
            std::fs::remove_file(&journal)?;
        }
        std::fs::remove_dir(&dir)
    };
    match remove() {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", util::display_path(&dir))),
        _ => Ok(()),
    }
}

/// Refuse to write past answered writes that no process looks after: the
/// server that has them is gone, and whoever writes now has not saved them.
/// Asked with the writer lock held. While a process has the log, that one
/// saves them and sees what was written here.
pub(crate) fn nobody_left(root: &Path) -> Result<(), String> {
    match mark(root)? {
        Some(m) if !owned(&m) => none_wait(root),
        _ => Ok(()),
    }
}

/// Whether a process has the log.
pub(crate) fn owned(m: &Mark) -> bool {
    let owner = m.log.join("owner.lock");
    owner.exists() && txn::lock_file(&owner, std::time::Duration::ZERO).is_err()
}

/// Refuse as long as any answered write is not in the files.
pub(crate) fn none_wait(root: &Path) -> Result<(), String> {
    let Some(m) = mark(root)? else { return Ok(()) };
    match accept_log::read(&m.log)?.writes.iter().filter(|w| w.done.is_none()).count() {
        0 => Ok(()),
        n => Err(format!("{n} answered write(s) in {} are not in the files yet; run `seogo flush` first. Nothing was written", util::display_path(&m.log))),
    }
}
