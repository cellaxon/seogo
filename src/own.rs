//! Which commits seogo made on this PC: `.seogo/local/own-commits.json`.
//!
//! A commit that is not pushed gets a new id when newer ones of another PC come
//! before it. Nobody is asked for that when it is one of seogo's. A person's commit
//! keeps its id until they run `seogo sync` themselves. The message says nothing about
//! it, as a person can write the same; so each commit is noted. One that is not
//! here (of an older version, or on a list that is gone) counts as a person's.

use crate::{txn, util};
use std::collections::HashSet;
use std::path::Path;

const FILE: &str = "own-commits.json";
/// Only those that are not pushed yet matter.
const KEPT: usize = 5000;

fn load(root: &Path) -> Vec<String> {
    let file = txn::local_dir(root).join(FILE);
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub(crate) fn all(root: &Path) -> HashSet<String> {
    load(root).into_iter().collect()
}

pub(crate) fn note<'a>(root: &Path, commits: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut all = load(root);
    let before = all.len();
    for c in commits {
        if !all.iter().any(|a| a == c) {
            all.push(c.into());
        }
    }
    if all.len() == before {
        return Ok(());
    }
    all.drain(..all.len().saturating_sub(KEPT));
    let file = txn::local_folder(root, &[], true)?.join(FILE);
    util::replace_file(&file, serde_json::to_string(&all).map_err(|e| e.to_string())?.as_bytes())
}

/// The new ids of commits of seogo that got one.
pub(crate) fn moved(root: &Path, moved: &[(String, String)]) -> Result<(), String> {
    let own = all(root);
    note(root, moved.iter().filter(|(old, _)| own.contains(old)).map(|(_, new)| new.as_str()))
}
