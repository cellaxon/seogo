//! Files that stay on this PC while git takes them out of its commits.
//!
//! After `git rm --cached` a file is out of git and still in the folder. But a
//! rebase first checks out the commits of the others, which have it: git writes the
//! old text over an ignored file without a word. Then it makes the commit without
//! the file again, and deletes it. On a PC that receives that commit it is deleted
//! too. So `seogo sync` sets such files aside before the rebase ([`Kept::take`]) and
//! puts them back after it.
//!
//! A sync may be ended in the middle. The copy in `.seogo/local/` stays then, and
//! whoever writes, commits or syncs next puts the files back ([`recover`]).

use crate::config::Config;
use crate::files::fold;
use crate::git::{self, git};
use crate::private::{self, below};
use crate::{txn, util};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const FOLDER: &str = "private-kept";
/// Written last: a copy without it was not finished, and no rebase began.
const LIST: &str = "list.json";
const FILES: &str = "files";

thread_local! {
    /// The sync that made the copy runs on this thread; it is not ended.
    static RUNS: Cell<bool> = const { Cell::new(false) };
}

/// Where files belong that are not for git.
#[derive(Default)]
struct Places {
    /// See [`private::below`].
    places: Vec<String>,
    /// Folders with the notes of what was deleted for good.
    locks: Vec<String>,
}

impl Places {
    /// Of these settings. (A database has the texts itself, and git has no part in it.)
    fn add(&mut self, cfg: &Config) {
        if cfg.memory.as_ref().is_some_and(|m| m.backend == "markdown") {
            self.places.extend(private::places(cfg));
            self.locks.extend(private::base(cfg).map(|b| format!("{b}/.locks")));
        }
    }
}

/// The files that were set aside for one rebase.
pub(crate) struct Kept {
    root: PathBuf,
    files: Vec<String>,
    locks: Vec<String>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        RUNS.set(false);
    }
}

fn folder(root: &Path) -> PathBuf {
    txn::local_dir(root).join(FOLDER)
}

/// What the commits of `range` do below `folders`: for each path the blob it had
/// before it was deleted, None when the last commit does not delete it.
fn touched(root: &Path, range: &str, folders: &[&str]) -> Result<BTreeMap<String, Option<String>>, String> {
    let args = ["--literal-pathspecs", "log", "--format=", "--raw", "--no-abbrev", "-z", "-m", "--full-history", "--no-renames", "--relative", range, "--"];
    let words = git::git_names(root, &[&args[..], folders].concat())?;
    let mut out = BTreeMap::new();
    let mut words = words.iter().map(|w| w.trim_start_matches('\n')).filter(|w| !w.is_empty());
    // ":<mode> <mode> <blob> <blob> <letter>", then the path; the last commit first
    while let Some(w) = words.next() {
        let f: Vec<&str> = w.split(' ').collect();
        let (true, Some(path)) = (w.starts_with(':') && f.len() == 5, words.next()) else {
            return Err(format!("git log answered {w:?}"));
        };
        out.entry(path.to_string()).or_insert_with(|| (f[4] == "D").then(|| f[2].to_string()));
    }
    Ok(out)
}

impl Kept {
    /// Set aside what a rebase onto `up` may write over or delete although it stays
    /// on this PC, by the settings here or those of `up`. The caller has the writer
    /// lock, and there are no uncommitted changes.
    pub fn take(root: &Path, cfg: &Config, up: &str) -> Result<Option<Kept>, String> {
        let mut p = Places::default();
        p.add(cfg);
        const SETTINGS: &str = "seogo.toml";
        if git::tree_blobs(root, up, &[SETTINGS])? != git::tree_blobs(root, "HEAD", &[SETTINGS])? {
            let theirs = git::file_in(root, up, SETTINGS)?.and_then(|b| toml::from_str::<Config>(&String::from_utf8(b).ok()?).ok());
            theirs.iter().for_each(|c| p.add(c));
        }
        if p.places.is_empty() {
            return Ok(None);
        }
        let folders: Vec<&str> = p.places.iter().filter_map(|x| x.rsplit_once('/')).map(|(dir, _)| dir).collect();
        let theirs = touched(root, &format!("HEAD..{up}"), &folders)?;
        let mut names: Vec<String> = touched(root, &format!("{up}..HEAD"), &folders)?.into_keys().chain(theirs.keys().cloned()).collect();
        names.retain(|f| p.places.iter().any(|x| below(x, f)) && !f.ends_with("/.gitignore"));
        names.sort();
        names.dedup_by_key(|f| fold(f));
        let dead = gone(root, &p.locks);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let tracked = git::index_blobs(root, &refs, &[])?;
        let mut files = Vec::new();
        for rel in &names {
            let path = txn::safe_path(root, rel)?;
            if dead.contains(id_of(rel)) || !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                continue;
            }
            // git here has it still: what the others wrote before they took it out is newer
            let newer = theirs.get(rel).cloned().flatten().filter(|b| tracked.get(rel).is_some_and(|(_, here)| here != b));
            let text = match newer {
                Some(blob) => git::git_input(root, &["cat-file", "blob", &blob], &[], None)?,
                None => std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?,
            };
            files.push((rel.clone(), text));
        }
        if files.is_empty() {
            return Ok(None);
        }
        recover(root)?;
        if waits(root) {
            return Err(format!("those of an earlier sync still wait in {}", util::display_path(&folder(root))));
        }
        let dir = txn::local_folder(root, &[FOLDER, FILES], true)?;
        for (rel, text) in &files {
            put(&dir.join(rel), text)?;
        }
        let files: Vec<String> = files.into_iter().map(|(f, _)| f).collect();
        util::replace_file(&folder(root).join(LIST), json!({"files": files, "locks": p.locks}).to_string().as_bytes())?;
        RUNS.set(true);
        Ok(Some(Kept { root: root.to_path_buf(), files, locks: p.locks }))
    }

    /// Put back what is missing or old: how many files. The copy stays.
    pub fn put_back(&self) -> Result<usize, String> {
        let root = &self.root;
        let dead = gone(root, &self.locks);
        let refs: Vec<&str> = self.files.iter().map(String::as_str).collect();
        // (git may have it with other letters)
        let tracked: HashSet<String> = git::index_blobs(root, &refs, &[])?.keys().map(|f| fold(f)).collect();
        let (mut n, mut failed) = (0, Vec::new());
        for rel in self.files.iter().filter(|f| !tracked.contains(&fold(f))) {
            match self.put_one(rel, dead.contains(id_of(rel))) {
                Ok(did) => n += usize::from(did),
                Err(e) => failed.push(format!("{rel}: {e}")),
            }
        }
        if failed.is_empty() { Ok(n) } else { Err(failed.join("; ")) }
    }

    fn put_one(&self, rel: &str, dead: bool) -> Result<bool, String> {
        let path = txn::safe_path(&self.root, rel)?;
        let read = |p: &Path| match std::fs::read(p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let now = read(&path)?;
        if dead {
            // git may have made it again
            return now.map_or(Ok(false), |_| std::fs::remove_file(&path).map(|()| false).map_err(|e| e.to_string()));
        }
        let Some(kept) = read(&folder(&self.root).join(FILES).join(rel))? else { return Ok(false) };
        if let Some(now) = now
            && (now == kept || !in_git(&self.root, rel, &now)?)
        {
            // a text git does not have is one that somebody wrote since
            return Ok(false);
        }
        put(&path, &kept).map(|()| true)
    }

    /// Take away again what [`Kept::put_back`] put there, before git goes back to a
    /// commit that has these files: where no rule ignores them it would refuse. The
    /// copy stays.
    pub fn take_away(&self) -> Result<(), String> {
        let refs: Vec<&str> = self.files.iter().map(String::as_str).collect();
        let tracked = git::index_blobs(&self.root, &refs, &[])?;
        for rel in self.files.iter().filter(|f| !tracked.contains_key(*f)) {
            let path = txn::safe_path(&self.root, rel)?;
            if std::fs::read(&path).is_ok_and(|now| std::fs::read(folder(&self.root).join(FILES).join(rel)).is_ok_and(|kept| kept == now)) {
                std::fs::remove_file(&path).map_err(|e| format!("{rel}: {e}"))?;
            }
        }
        Ok(())
    }

    /// Nothing changes the files any more: put back what is missing now, keep it out of
    /// git by these settings, and delete the copy.
    pub fn done(self, cfg: &Config) -> Result<usize, String> {
        let n = self.put_back()?;
        private::Fence::of(&self.root, cfg).map_or(Ok(()), |f| f.close_all())?;
        discard(&self.root).map(|()| n)
    }
}

fn put(path: &Path, text: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
    }
    util::replace_file(path, text)
}

fn id_of(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.strip_suffix(".md").unwrap_or(name)
}

fn gone(root: &Path, locks: &[String]) -> HashSet<String> {
    locks.iter().flat_map(|l| private::gone(&root.join(l))).collect()
}

/// Whether git has this text, in whatever commit.
fn in_git(root: &Path, rel: &str, text: &[u8]) -> Result<bool, String> {
    let blob = git::expected_blob(root, rel, Some(text))?.unwrap_or_default();
    Ok(git(root, &["cat-file", "-e", &blob]).is_ok())
}

fn discard(root: &Path) -> Result<(), String> {
    let dir = txn::local_folder(root, &[FOLDER], false)?;
    // the list goes last: without it nobody would look at the rest
    for d in [dir.join(FILES), dir] {
        match std::fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", util::display_path(&d))),
            _ => {}
        }
    }
    Ok(())
}

/// Whether a sync that was ended left files that are set aside.
pub(crate) fn waits(root: &Path) -> bool {
    !RUNS.get() && folder(root).exists()
}

/// Go on where a sync was ended in the middle: how many files were put back. The
/// caller has the writer lock. While git itself is not done, it waits.
pub(crate) fn recover(root: &Path) -> Result<usize, String> {
    if !waits(root) {
        return Ok(0);
    }
    let dir = txn::local_folder(root, &[FOLDER], false)?;
    let list = match std::fs::read(dir.join(LIST)) {
        Ok(b) => serde_json::from_slice::<Value>(&b).map_err(|e| format!("{}: {e}", util::display_path(&dir.join(LIST))))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return discard(root).map(|()| 0),
        Err(e) => return Err(format!("{}: {e}", util::display_path(&dir.join(LIST)))),
    };
    if git::rebasing(root) || crate::sync::index_lock(root).is_some() {
        return Ok(0);
    }
    let names = |k: &str| list[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>();
    let kept = Kept { root: root.to_path_buf(), files: names("files"), locks: names("locks") };
    match Config::load(&root.join("seogo.toml")) {
        Ok(cfg) => kept.done(&cfg),
        // the rules cannot be told now; the next run looks again
        Err(_) => kept.put_back(),
    }
}

/// [`recover`] before private entries are read, when nobody else writes just now.
pub(crate) fn recover_now(root: &Path) {
    if waits(root)
        && let Ok(_lock) = crate::writer::hold(root, std::time::Duration::ZERO)
    {
        let _ = recover(root);
    }
}

/// For who would miss them: files that are set aside, and when they come back.
pub(crate) fn waiting(root: &Path) -> Option<String> {
    if !waits(root) {
        return None;
    }
    // (without a list the copy was not finished, and nothing was taken away)
    let list: Value = serde_json::from_slice(&std::fs::read(folder(root).join(LIST)).ok()?).unwrap_or_default();
    let n = list["files"].as_array().map_or_else(|| "some".to_string(), |f| f.len().to_string());
    let when = if git::rebasing(root) {
        "git is in the middle of a rebase: finish it (`git rebase --continue`) or take it back (`git rebase --abort`), then run `seogo sync`"
    } else {
        "a sync runs or was ended in the middle; the next `seogo sync` or `seogo memory list` puts them back"
    };
    Some(format!("{n} file(s) of private memory are set aside in {} and may be missing in the folder: {when}", util::display_path(&folder(root))))
}

/// Delete the copies of entries that are deleted for good: those that are still there.
pub(crate) fn forget(root: &Path, ids: &[String]) -> Vec<String> {
    fn walk(d: &Path, ids: &[String], left: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&path, ids, left);
            } else if ids.iter().any(|i| e.file_name().to_string_lossy() == format!("{i}.md")) && std::fs::remove_file(&path).is_err() {
                left.push(util::display_path(&path));
            }
        }
    }
    let mut left = Vec::new();
    walk(&folder(root).join(FILES), ids, &mut left);
    left
}
