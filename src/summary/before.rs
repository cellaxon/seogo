//! Whether seogo ever wrote in a folder on this computer, for a folder without an audit log.
//!
//! A new folder has none, and a clone in which nobody wrote here either: that is nothing to look at.
//! Where the log is gone although something was written, what was written is not known. A write
//! leaves more than its line in the log, and one trace is enough. Taking the lock of the writer is
//! none: `seogo setup` and a server that starts do that, too. Not seen is a log that was lost where
//! no write is remembered any more, no memory was written and `seogo commit` never saw one.

use crate::config::Config;
use crate::store::Workspace;
use crate::{accept_place, commit, requests, saver, txn, undo, util};
use std::path::Path;

/// The error says that a trace is there and cannot be read: then it is not known either.
pub(super) fn wrote(ws: &Workspace, cfg: &Config) -> Result<bool, String> {
    let root = &ws.root;
    // the entries of a database are not in the audit log
    let files = cfg.memory.as_ref().is_some_and(|m| m.backend == "markdown");
    let counts = |tool: &str| files || !tool.starts_with("memory_");
    Ok(commit::saw_writes(root)?
        || unfinished(root)?
        || accept_place::had_writes(root, saver::log_folder(root)?.as_deref())?
        || (files && owner_locks(ws)?)
        || requests::answered(root, &counts)?
        || undo::wrote(root, &counts)?)
}

/// The names in a folder; none when it is not there.
fn names(dir: &Path) -> Result<Vec<String>, String> {
    let failed = |e: std::io::Error| format!("{}: {e}", util::display_path(dir));
    match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r.map_err(failed)?.map(|e| Ok(e.map_err(failed)?.file_name().to_string_lossy().to_string())).collect(),
    }
}

/// A write that a killed seogo left half done. (The mark of answered writes is looked at by itself.)
fn unfinished(root: &Path) -> Result<bool, String> {
    Ok(names(&txn::local_folder(root, &["txn"], false)?)?.iter().any(|n| n != accept_place::MARK))
}

/// Whoever writes a memory locks the files of its owner; a server that starts has a lock of its own.
fn owner_locks(ws: &Workspace) -> Result<bool, String> {
    let Some(store) = ws.memory()? else { return Ok(false) };
    Ok(names(&store.locks())?.iter().any(|n| n.ends_with(".lock") && n != "server.lock"))
}
