//! Put the files of the workspace at another commit, one by one and always to
//! the end.
//!
//! git's own `rebase` and `reset` delete a file and write it again: ended in the
//! middle they leave half a file, a lock of the index, and no `seogo.toml` for a
//! moment. Here the commit is made and checked in a copy ([`crate::copy`]) before
//! anything of the workspace is touched. The new contents are written to
//! `.seogo/local/receive/`, then the journal `.seogo/local/receive.json` says what
//! goes where, and only then files are renamed into place, the branch is moved and
//! git's index follows. There is no way back, because none is needed: whoever
//! takes the writer lock next ([`crate::writer::hold`]) does the rest, so nothing is
//! ever written on top of a half changed folder.
//!
//! What a person changed meanwhile stays theirs. When HEAD is somewhere else by
//! then, nothing more is touched, and no write goes on until a person decides.
//!
//! A file that git does not have any more, but that belongs to this PC (it is
//! ignored, private memory, or registered with `local_only = true`), stays where it is ([`stays`]).

use crate::config::Config;
use crate::fail::Fail;
use crate::git::{self, Entry, git, git_input, git_names};
use crate::{commit, private, txn, util};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const JOURNAL: &str = "receive.json";
/// The new contents, each with the number that the journal has.
const STAGED: &str = "receive";
/// Keeps the commit from being cleaned up until the branch has it.
const REF: &str = "refs/seogo/receive";
/// So many files are read some at a time.
const MANY: usize = 32;
/// How long one file that another program has open is waited for.
const OPEN: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
struct Journal {
    /// `refs/heads/...`
    branch: String,
    before: String,
    after: String,
    /// The remote-tracking branch goes along, if it still is what it was.
    #[serde(default)]
    tracking: Option<Tracking>,
    /// Commits of seogo that have another id now: (old, new).
    #[serde(default)]
    moved: Vec<(String, String)>,
    /// Files that go last are those that are deleted.
    files: Vec<File>,
    /// Out of git, and still in the folder.
    #[serde(default)]
    left: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Tracking {
    pub name: String,
    pub before: String,
    pub after: String,
}

/// One file; the paths are those of the repository.
#[derive(Serialize, Deserialize, Clone)]
struct File {
    path: String,
    /// Hash of what is there before and after; None: no file.
    before: Option<String>,
    after: Option<String>,
    /// The new content: its number, and its blob in git should the file be gone.
    #[serde(default)]
    text: Option<(usize, String)>,
    /// Whether it can be run, when that changes (not on Windows).
    #[serde(default)]
    exec: Option<bool>,
}

fn journal(root: &Path) -> PathBuf {
    txn::local_dir(root).join(JOURNAL)
}

/// The top of the repository: the workspace may be a folder in it.
pub(crate) fn top(root: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?))
}

// ------------------------------------------------------------ what changes

/// A path that two commits have in another way.
pub(crate) struct Change {
    pub path: String,
    pub old: Option<Entry>,
    pub new: Option<Entry>,
}

pub(crate) fn changes(top: &Path, from: &str, to: &str) -> Result<Vec<Change>, String> {
    let words = git_names(top, &["diff-tree", "-r", "--no-renames", "--raw", "--no-abbrev", "-z", from, to])?;
    let mut out = Vec::new();
    let mut words = words.into_iter();
    // ":<mode> <mode> <blob> <blob> <letter>", then the path
    while let Some(w) = words.next() {
        let f: Vec<&str> = w.trim_start_matches(':').split(' ').collect();
        let (5, Some(path)) = (f.len(), words.next()) else { return Err(format!("git diff-tree answered {w:?}")) };
        let entry = |mode: &str, blob: &str| (mode != "000000").then(|| (mode.to_string(), blob.to_string()));
        out.push(Change { path, old: entry(f[0], f[2]), new: entry(f[1], f[3]) });
    }
    Ok(out)
}

/// Why something cannot be done file by file.
pub(crate) struct Unfit {
    pub why: String,
    /// Where it was made it is put right: git by hand would only bring it here.
    pub there: bool,
}

/// Why this cannot be done file by file, if so. Asked before anything is changed.
pub(crate) fn unfit(root: &Path, top: &Path, changes: &[Change], to: &str) -> Result<Option<Unfit>, String> {
    let unfit = |why: String| Ok(Some(Unfit { why, there: false }));
    let there = |why: String| Ok(Some(Unfit { why, there: true }));
    // what seogo keeps for itself on each PC, and believes
    // (on Linux too: another PC of theirs may take capitals for the same)
    let own = format!("{}.seogo/local", git(root, &["rev-parse", "--show-prefix"])?).to_lowercase();
    if let Some(c) = changes.iter().find(|c| c.new.is_some() && private::below(&own, &c.path.to_lowercase())) {
        return there(format!("{} is in the folder that seogo keeps for this computer alone; take it out on the computer that made it", c.path));
    }
    for c in changes {
        for (mode, _) in c.old.iter().chain(&c.new) {
            match mode.as_str() {
                "120000" => return unfit(format!("{} is a symbolic link", c.path)),
                "160000" => return unfit(format!("{} is a submodule", c.path)),
                _ => {}
            }
        }
        if let Err(e) = txn::plain_path(&c.path) {
            return there(format!("{e}; give it another name on the computer that made it"));
        }
        if let Err(e) = txn::safe_path(top, &c.path) {
            return unfit(e);
        }
    }
    // git refuses most of them too, but only when it has begun
    if cfg!(windows)
        && let Some((c, why)) = changes.iter().filter(|c| c.new.is_some()).find_map(|c| Some((c, c.path.split('/').find_map(txn::not_on_windows)?)))
    {
        return there(format!("{:?} cannot be on Windows ({why}); give it another name on the computer that made it", c.path));
    }
    let names = |which: fn(&Change) -> bool| changes.iter().filter(|c| which(c)).map(|c| c.path.as_str()).collect::<HashSet<&str>>();
    let (added, deleted) = (names(|c| c.old.is_none()), names(|c| c.new.is_none()));
    let folders = |p: &'_ str| p.match_indices('/').map(|(i, _)| p[..i].to_string()).collect::<Vec<_>>();
    for (some, others) in [(&added, &deleted), (&deleted, &added)] {
        for p in some.iter() {
            if let Some(f) = folders(p).into_iter().find(|f| others.contains(f.as_str())) {
                return unfit(format!("{f} is a file on one side and a folder on the other"));
            }
        }
    }
    // names a file system may take for one
    if !added.is_empty() {
        let same = |p: &str| util::nfc(p).to_lowercase();
        let mut there: HashMap<String, String> = HashMap::new();
        let all = git_names(top, &["ls-tree", "-r", "--full-tree", "--name-only", "-z", to])?;
        for p in all.into_iter().chain(deleted.iter().map(|p| p.to_string())) {
            if let Some(other) = there.insert(same(&p), p.clone())
                && other != p
                && (added.contains(p.as_str()) || added.contains(other.as_str()))
            {
                return unfit(format!("{other} and {p} differ only in capitals or in how an accent is written"));
            }
        }
    }
    // files git was told not to look at, or not to have in the folder
    let marked = git_names(top, &["ls-files", "-v", "-z"])?;
    let mine: HashSet<&str> = changes.iter().map(|c| c.path.as_str()).collect();
    for m in &marked {
        let (Some(tag), Some(path)) = (m.chars().next(), m.get(2..)) else { continue };
        if tag == 'S' {
            return unfit("this folder does not have all files of the repository (sparse checkout, `skip-worktree`)".into());
        }
        if tag.is_ascii_lowercase() && mine.contains(path) {
            return unfit(format!("git was told not to look at {path} (`git update-index --assume-unchanged`)"));
        }
    }
    Ok(None)
}

/// Files that are not in git here, at the place of a new one with another content.
pub(crate) fn in_the_way(top: &Path, changes: &[Change]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for c in changes.iter().filter(|c| c.old.is_none()) {
        let path = top.join(&c.path);
        // a file where the new one needs a folder
        let above = c.path.match_indices('/').map(|(i, _)| &c.path[..i]).find(|f| std::fs::symlink_metadata(top.join(f)).is_ok_and(|m| !m.is_dir()));
        if let Some(f) = above {
            out.push(f.to_string());
        } else if let Ok(m) = std::fs::symlink_metadata(&path)
            && !(m.is_file() && is_blob(top, &c.path, &path, c.new.as_ref())?)
        {
            out.push(c.path.clone());
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn is_blob(top: &Path, rel: &str, path: &Path, want: Option<&Entry>) -> Result<bool, String> {
    let data = std::fs::read(path).map_err(|e| format!("{rel}: {e}"))?;
    Ok(git::expected_blob(top, rel, Some(&data))?.as_ref() == want.map(|(_, b)| b))
}

// ------------------------------------------------------------ files that stay

/// A file that goes out of git and stays in the folder.
pub(crate) struct Stay {
    path: String,
    /// The text that git had last, when the one here is older.
    newer: Option<String>,
}

/// Files that `to` does not have any more and that stay on this PC: those the
/// `.gitignore` files of `to` leave out, private memory by the settings of either
/// side, and registered ones with `local_only = true` (`kept_out`, of the workspace). git cannot say whether
/// somebody took a file out of git or deleted it: one that stays can still be
/// deleted, the other way round it is gone. `copy` is the repository at `to`;
/// `theirs`: the commits that come.
pub(crate) fn stays(root: &Path, copy: &Path, changes: &[Change], theirs: &str, sides: &[Config], kept_out: &HashSet<String>) -> Result<Vec<Stay>, String> {
    let gone: Vec<&Change> = changes.iter().filter(|c| c.new.is_none()).collect();
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let paths: Vec<&str> = gone.iter().map(|c| c.path.as_str()).collect();
    let ignored = ignored(copy, &paths)?;
    // (a database has the texts itself, and git has no part in it)
    let markdown = || sides.iter().filter(|c| c.memory.as_ref().is_some_and(|m| m.backend == "markdown"));
    let places: Vec<String> = markdown().flat_map(private::places).collect();
    let mut dead: HashSet<String> = HashSet::new();
    for b in markdown().filter_map(private::base) {
        dead.extend(private::gone(&root.join(format!("{b}/.locks")))?);
    }
    let mut stay = Vec::new();
    for c in gone {
        let rel = c.path.strip_prefix(&prefix);
        let is_private = rel.is_some_and(|r| places.iter().any(|p| private::below(p, r)));
        if is_private && rel.is_some_and(|r| r.ends_with("/.gitignore") || dead.contains(id_of(r))) {
            continue;
        }
        if is_private || ignored.contains(&c.path) || rel.is_some_and(|r| kept_out.contains(r)) {
            stay.push(c);
        }
    }
    if stay.is_empty() {
        return Ok(Vec::new());
    }
    let last = touched(&top(root)?, theirs)?;
    let newer = |c: &Change| last.get(&c.path).cloned().flatten().filter(|b| c.old.as_ref().is_some_and(|(_, here)| here != b));
    Ok(stay.into_iter().map(|c| Stay { path: c.path.clone(), newer: newer(c) }).collect())
}

fn id_of(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.strip_suffix(".md").unwrap_or(name)
}

/// Those a `.gitignore` in git leaves out. The rules of this PC alone do not
/// count: they would make every PC another one.
fn ignored(copy: &Path, paths: &[&str]) -> Result<HashSet<String>, String> {
    let args = ["-c", "core.excludesFile=", "check-ignore", "--no-index", "-v", "-z", "--stdin"];
    let limit = git::GIT_TIMEOUT;
    let out = git::git_output(copy, &args, &[], Some(paths.join("\0").as_bytes()), limit).map_err(|e| format!("git check-ignore: {e}"))?;
    // 1: none of them
    if !matches!(out.code, Some(0 | 1)) {
        return Err(format!("git check-ignore: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let words: Vec<&str> = text.split('\0').collect();
    // file, line, rule, path
    let of_git = |file: &str| (file == ".gitignore" || file.ends_with("/.gitignore")) && !Path::new(file).is_absolute();
    Ok(words.as_chunks::<4>().0.iter().filter(|w| of_git(w[0]) && !w[2].starts_with('!')).map(|w| w[3].to_string()).collect())
}

/// What the commits of `range` do last with each path: the blob it had before it
/// was deleted, None when the last one does not delete it.
fn touched(top: &Path, range: &str) -> Result<BTreeMap<String, Option<String>>, String> {
    let words = git_names(top, &["log", "--format=", "--raw", "--no-abbrev", "-z", "-m", "--full-history", "--no-renames", range])?;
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

// ------------------------------------------------------------ getting ready

/// All that will be done, with the new contents written down. Nothing of the
/// workspace is changed yet.
pub(crate) struct Ready {
    before: String,
    after: String,
    files: Vec<File>,
    left: Vec<String>,
}

/// Write the new contents down. `copy`: the repository at `to`, as git checks it out here.
pub(crate) fn get_ready(root: &Path, copy: &Path, changes: &[Change], stay: Vec<Stay>, from: &str, to: &str) -> Result<Ready, String> {
    if pending(root) {
        return Err("another commit is on its way into this folder".into());
    }
    let top = top(root)?;
    let dir = txn::local_folder(root, &[STAGED], true)?;
    clear(root)?;
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
    let stays: HashMap<&str, &Stay> = stay.iter().map(|s| (s.path.as_str(), s)).collect();
    let (mut files, mut deleted) = (Vec::new(), Vec::new());
    let mut texts = 0;
    let mut write = |data: &[u8], exec: Option<bool>, blob: &str, f: &mut File| -> Result<(), String> {
        texts += 1;
        let file = dir.join(texts.to_string());
        util::write_new_file(&file, data).and_then(|()| run_right(&file, exec)).map_err(|e| format!("{}: {e}", util::display_path(&file)))?;
        (f.after, f.text) = (Some(txn::sha256(data)), Some((texts, blob.to_string())));
        Ok(())
    };
    let runs = |e: &Option<Entry>| e.as_ref().is_some_and(|(mode, _)| mode == "100755");
    for c in changes {
        let mut f = File { path: c.path.clone(), before: None, after: None, text: None, exec: None };
        match (&c.new, stays.get(c.path.as_str())) {
            (Some((_, blob)), _) => {
                f.exec = (cfg!(unix) && runs(&c.new) != runs(&c.old)).then(|| runs(&c.new));
                if c.old.as_ref().is_some_and(|(_, old)| old == blob) {
                    // only whether it can be run; without that there is nothing to do in the folder
                    files.extend(f.exec.is_some().then_some(f));
                    continue;
                }
                let data = std::fs::read(copy.join(&c.path)).map_err(|e| format!("{}: {e}", c.path))?;
                // the right of the file it replaces
                let exec = cfg!(unix).then(|| runs(&c.new));
                write(&data, exec, blob, &mut f)?;
                files.push(f);
            }
            (None, Some(Stay { newer: Some(blob), .. })) => {
                write(&as_checked_out(&top, &c.path, blob)?, None, blob, &mut f)?;
                files.push(f);
            }
            (None, Some(_)) => {}
            (None, None) => deleted.push(f),
        }
    }
    files.append(&mut deleted);
    Ok(Ready { before: from.into(), after: to.into(), files, left: stay.into_iter().map(|s| s.path).collect() })
}

/// A blob as git would write it at `path`.
fn as_checked_out(top: &Path, path: &str, blob: &str) -> Result<Vec<u8>, String> {
    Ok(git_input(top, &["cat-file", "--filters", &format!("--path={path}"), blob], &[], None)?)
}

#[cfg(unix)]
fn run_right(file: &Path, exec: Option<bool>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(exec) = exec else { return Ok(()) };
    let mut p = std::fs::metadata(file)?.permissions();
    let mode = p.mode();
    // as git does it: who may read may run
    p.set_mode(if exec { mode | ((mode & 0o444) >> 2) } else { mode & !0o111 });
    std::fs::set_permissions(file, p)
}

#[cfg(not(unix))]
fn run_right(_file: &Path, _exec: Option<bool>) -> std::io::Result<()> {
    Ok(())
}

/// Why nothing was begun. The workspace is as it was.
#[derive(Debug)]
pub(crate) enum No {
    /// HEAD or the branch is another one by now.
    Moved,
    /// Files that git has were changed.
    Changed(Vec<String>),
    /// Files that git does not have are where new ones go.
    InTheWay(Vec<String>),
    /// Another program has them open.
    Open(Vec<String>),
    Failed(String),
}

impl From<Fail> for No {
    fn from(e: Fail) -> No {
        No::Failed(e.text)
    }
}

impl From<String> for No {
    fn from(e: String) -> No {
        No::Failed(e)
    }
}

/// What was done.
#[derive(Default, Debug)]
pub(crate) struct Done {
    /// Files that somebody changed while it was under way: theirs stayed.
    pub theirs: Vec<String>,
    /// Out of git, and still in the folder.
    pub left: Vec<String>,
    /// What became of files that git does not have when a folder got another name.
    pub follow: Vec<String>,
}

/// Look at the folder once more and then change it. The caller has the writer lock.
pub(crate) fn begin(root: &Path, mut ready: Ready, tracking: Option<Tracking>, moved: Vec<(String, String)>) -> Result<Done, No> {
    txn::fault::run("receive_look");
    let top = top(root)?;
    if let Some(what) = git::git_busy(root)? {
        return Err(No::Failed(format!("a {what} is in progress")));
    }
    let branch = git(root, &["symbolic-ref", "-q", "HEAD"]).map_err(|_| No::Moved)?;
    if git(root, &["rev-parse", "HEAD"])? != ready.before {
        return Err(No::Moved);
    }
    let names: HashSet<&str> = ready.files.iter().map(|f| f.path.as_str()).collect();
    let mut now = changes(&top, &ready.before, &ready.after)?;
    now.retain(|c| names.contains(c.path.as_str()));
    // What is there is read first, and only then git is asked whether it is what git has:
    // a save before the reading is found by git, and one after it by [`put`].
    let new: HashSet<&str> = now.iter().filter(|c| c.old.is_none()).map(|c| c.path.as_str()).collect();
    let (mut open, mut deleted) = (Vec::new(), Vec::new());
    let there = txn::at_once(&ready.files, MANY, |f| {
        let path = txn::safe_path(&top, &f.path)?;
        let data = std::fs::read(&path);
        let held = !matches!(&data, Err(e) if e.kind() == std::io::ErrorKind::NotFound) && txn::held(&path);
        Ok::<_, String>((data.map(|d| txn::sha256(&d)), held))
    });
    for (f, there) in ready.files.iter_mut().zip(there) {
        let (hash, held) = there?;
        f.before = match hash {
            Ok(h) => Some(h),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) if held => {
                open.push(format!("{} ({e})", f.path));
                continue;
            }
            Err(e) => return Err(No::Failed(format!("{}: {e}", f.path))),
        };
        if f.before.is_none() && !new.contains(f.path.as_str()) {
            deleted.push(f.path.clone());
        }
        if f.text.is_none() && f.exec.is_some() {
            // only whether it can be run changes: without this it would be a deleted one
            f.after = f.before.clone();
        }
        if held {
            open.push(f.path.clone());
        }
    }
    txn::fault::run("receive_read");
    let mut changed = git::changed_and_same(&top)?.0;
    deleted.retain(|d| !changed.contains(d));
    changed.append(&mut deleted);
    if !changed.is_empty() {
        return Err(No::Changed(changed));
    }
    let way = in_the_way(&top, &now)?;
    if !way.is_empty() {
        return Err(No::InTheWay(way));
    }
    if !open.is_empty() {
        return Err(No::Open(open));
    }
    // the same content is there already
    ready.files.retain(|f| f.before != f.after || f.exec.is_some());
    txn::fault::run("receive_ref");
    git(root, &["update-ref", REF, &ready.after])?;
    txn::fault::run("receive_note");
    let j = Journal { branch, before: ready.before, after: ready.after, tracking, moved, files: ready.files, left: ready.left };
    let file = journal(root);
    util::replace_file(&file, serde_json::to_string(&j).map_err(|e| e.to_string())?.as_bytes())?;
    txn::sync_name(&file)?;
    finish(root).map_err(No::Failed)
}

// ------------------------------------------------------------ going on

/// Whether a commit is on its way into the folder.
pub(crate) fn pending(root: &Path) -> bool {
    journal(root).exists()
}

/// Do what is left, before the files are read, when nobody else is at it.
/// Says what is in the way.
pub fn go_on(root: &Path, wait: Duration) -> Option<String> {
    if !pending(root) {
        return None;
    }
    // the lock does it
    match crate::writer::hold(root, wait) {
        Ok(_) => None,
        Err(_) if !pending(root) => None,
        Err(e) => Some(format!("{RECEIVING}: {e}")),
    }
}

/// How the text of [`waiting`] begins.
pub(crate) const RECEIVING: &str = "this folder is just being put at a newer commit of another computer";

/// For `check`, the summary and `doctor`: that this did not end. (While it runs it
/// takes a moment, and whoever has the lock does it.)
pub(crate) fn waiting(root: &Path) -> Option<String> {
    if !pending(root) {
        return None;
    }
    let j = match read(root) {
        Ok(j) => j,
        Err(e) => return Some(e),
    };
    let why = elsewhere(root, &j).unwrap_or_else(|| "the next write, `seogo sync` or start of the server does the rest".into());
    Some(format!("{RECEIVING}, and that did not end: {} file(s) change; {why}", j.files.len()))
}

fn read(root: &Path) -> Result<Journal, String> {
    let file = journal(root);
    let name = util::display_path(&file);
    let data = std::fs::read(&file).map_err(|e| format!("{name}: {e}"))?;
    serde_json::from_slice(&data)
        .map_err(|e| format!("{name}: {e}. seogo notes there what it still has to do in this folder, writes nothing before that is done, and cannot read it. Look at `git status` and `git diff`: files that others changed may be new already, and look like changes made here. Then delete {name}; `git checkout -- <file>` puts such a file back to what HEAD has (it drops changes made here too), and `seogo sync` brings the newer ones again"))
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

/// Whether the branch is there already, maybe with newer commits on top.
fn has(root: &Path, j: &Journal, head: &str) -> bool {
    head == j.after || git(root, &["merge-base", "--is-ancestor", &j.after, head]).is_ok()
}

/// HEAD is neither where this began nor where it ends: what a person can do.
fn elsewhere(root: &Path, j: &Journal) -> Option<String> {
    let head = git(root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let branch = git(root, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_default();
    if branch == j.branch && (head == j.before || has(root, j, &head)) {
        return None;
    }
    let name = |b: &str| b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
    let now = if branch.is_empty() { "no branch".into() } else { format!("branch {}", name(&branch)) };
    let left: Vec<&str> = j.files.iter().filter(|f| hash_now(root, f).as_ref() != Ok(&f.after)).map(|f| f.path.as_str()).collect();
    let names = left.iter().take(10).copied().collect::<Vec<_>>().join(", ");
    let more = if left.len() > 10 { format!(" and {} more", left.len() - 10) } else { String::new() };
    let switch = if branch == j.branch { String::new() } else { format!("`git switch {}`, then ", name(&j.branch)) };
    Some(format!(
        "seogo was bringing this folder from {} to {} on branch {}, and meanwhile somebody went to {} ({now}). Nothing more is touched and nothing is written until this is settled. Not changed yet: {}{more}. Look at `git status` and `git diff` first. To have what was received: {switch}`git reset --hard {}` (it drops uncommitted changes; commits made meanwhile stay under their number, now {}). To leave it as it is now: delete {}, then `git checkout -- <file>` puts a file back to what HEAD has",
        short(&j.before),
        short(&j.after),
        name(&j.branch),
        short(&head),
        if left.is_empty() { "nothing" } else { &names },
        j.after,
        short(&head),
        util::display_path(&journal(root)),
    ))
}

fn hash_now(root: &Path, f: &File) -> Result<Option<String>, String> {
    let path = txn::safe_path(&top(root)?, &f.path)?;
    match std::fs::read(path) {
        Ok(d) => Ok(Some(txn::sha256(&d))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Do what the journal says and is not done yet. The caller has the writer lock.
/// An error: something is in the way, and nothing may be written until it is gone.
pub(crate) fn finish(root: &Path) -> Result<Done, String> {
    let j = read(root)?;
    if let Some(what) = git::git_busy(root)? {
        return Err(format!("nothing was written: {RECEIVING}, and a {what} is in progress; finish or abort it"));
    }
    if let Some(why) = elsewhere(root, &j) {
        return Err(format!("nothing was written: {why}"));
    }
    let top = top(root)?;
    let mut done = Done { left: j.left.clone(), ..Default::default() };
    // once the branch is there, the files are too, and what they hold is somebody's
    if !has(root, &j, &git(root, &["rev-parse", "HEAD"])?) {
        let dir = txn::local_folder(root, &[STAGED], false)?;
        // (one by one: several at once take four times as long on Windows)
        for f in &j.files {
            txn::fault::run("receive_file");
            if !put(&top, &dir, f)? {
                done.theirs.push(f.path.clone());
            }
        }
        txn::fault::run("receive_files");
        remove_empty_folders(&top, &j.files);
        let there: Vec<PathBuf> = j.files.iter().filter(|f| f.after.is_some()).map(|f| top.join(&f.path)).filter(|p| p.is_file()).collect();
        txn::sync_names(&there)?;
        let gone: BTreeSet<&Path> = j.files.iter().filter(|f| f.after.is_none()).filter_map(|f| Path::new(&f.path).parent()).collect();
        for d in gone.into_iter().map(|d| top.join(d)).filter(|d| d.is_dir()) {
            txn::sync_folder(&d).map_err(|e| format!("{}: {e}", util::display_path(&d)))?;
        }
        // before the branch: a commit with a new id must not look like a person's
        crate::own::moved(root, &j.moved)?;
        txn::fault::run("receive_branch");
        move_branch(root, &j)?;
        txn::fault::run("receive_moved");
    }
    let mut paths: Vec<String> = changes(&top, &j.before, &j.after)?.into_iter().map(|c| c.path).collect();
    paths.sort();
    if !commit::index_follows(root, &j.before, &j.after, &paths)? {
        // git's index is in use, or its lock was left: the next commit or sync does it
        commit::follows_later(root, &j.before, &j.after, &paths)?;
    }
    txn::fault::run("receive_index");
    // (settings that cannot be read: the rules are made again before the next private entry)
    if !j.left.is_empty()
        && let Ok(cfg) = Config::load(&root.join("seogo.toml"))
    {
        private::Fence::of(root, &cfg).map_or(Ok(()), |f| f.close_all())?;
    }
    let file = journal(root);
    std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", util::display_path(&file)))?;
    txn::fault::run("receive_done");
    let _ = clear(root);
    if !done.theirs.is_empty() {
        crate::receive::left_to_a_person(root, &done.theirs);
    }
    Ok(done)
}

/// Remove what is left of one that is over, or that was stopped before the folder changed.
pub(crate) fn clear(root: &Path) -> Result<(), String> {
    let dir = txn::local_folder(root, &[STAGED], false)?;
    if !dir.exists() || pending(root) {
        return Ok(());
    }
    // (the folder goes last: it says that there is something to remove)
    let _ = git(root, &["update-ref", "-d", REF]);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", util::display_path(&dir))),
        _ => Ok(()),
    }
}

/// Put one file in place. False: it is neither the old nor the new one, so it is
/// somebody's and stays.
fn put(top: &Path, dir: &Path, f: &File) -> Result<bool, String> {
    // (a folder became a link: not seogo's)
    let Ok(path) = txn::safe_path(top, &f.path) else { return Ok(false) };
    let begun = Instant::now();
    let staged = f.text.as_ref().map(|(n, blob)| (dir.join(n.to_string()), blob));
    let mut no_text = false;
    let done = txn::while_busy(&path, begun + OPEN, || {
        let now = match txn::hold(&path, begun + OPEN / 10) {
            Ok(now) => now,
            // a folder is there, or a file where a folder was
            Err(_) if path.is_dir() || path.parent().is_some_and(|d| d.is_file()) => return Ok(false),
            Err(e) => return Err(e),
        };
        let hash = now.data.as_ref().map(|d| txn::sha256(d));
        if hash == f.after {
            // it ended while the two took each other's place, and what came out is a person's
            if let Some((file, _)) = &staged
                && let Ok(d) = std::fs::read(file)
                && ![&f.before, &f.after].contains(&&Some(txn::sha256(&d)))
            {
                return std::fs::rename(file, &path).map(|()| false);
            }
            // (else it came into place with its right)
            if f.before == f.after {
                run_right(&path, f.exec)?;
            }
            return Ok(true);
        }
        if hash != f.before {
            return Ok(false);
        }
        if let (None, Some(d), Some(_)) = (&hash, path.parent(), &staged) {
            std::fs::create_dir_all(d)?;
        }
        if let Some((file, _)) = &staged {
            no_text = !file.is_file();
            if no_text {
                return Ok(true);
            }
        }
        txn::swap(staged.as_ref().map(|(p, _)| p.as_path()), &path, now)
    });
    if no_text && let Some((file, blob)) = staged {
        // somebody deleted it; git has it
        let data = as_checked_out(top, &f.path, blob)?;
        let d = file.parent().unwrap_or(dir);
        std::fs::create_dir_all(d)
            .and_then(|()| util::write_new_file(&file, &data))
            .and_then(|()| run_right(&file, f.exec))
            .map_err(|e| format!("{}: {e}", util::display_path(&file)))?;
        let as_it_was = File { after: Some(txn::sha256(&data)), ..f.clone() };
        return put(top, dir, &as_it_was);
    }
    done.map_err(|e| {
        let why = if txn::held(&path) { txn::HELD.to_string() } else { format!("cannot be replaced: {e}") };
        format!("nothing was written: {RECEIVING}, and {} {why}. seogo tries again with the next write", f.path)
    })
}

/// As git does it. (One that is not empty stays.)
fn remove_empty_folders(top: &Path, files: &[File]) {
    for f in files.iter().filter(|f| f.after.is_none()) {
        for d in Path::new(&f.path).ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            if std::fs::remove_dir(top.join(d)).is_err() && top.join(d).exists() {
                break;
            }
        }
    }
}

/// The branch and the remote-tracking branch in one step. When somebody fetched
/// meanwhile, theirs is newer, and only the branch moves.
fn move_branch(root: &Path, j: &Journal) -> Result<(), Fail> {
    let branch = format!("update {} {} {}\n", j.branch, j.after, j.before);
    let run = |input: &str| git_input(root, &["update-ref", "-m", "seogo: receive", "--stdin"], &[], Some(input.as_bytes())).map(|_| ());
    let same = |t: &&Tracking| git(root, &["rev-parse", "--verify", "-q", &t.name]).is_ok_and(|now| now == t.before);
    if let Some(t) = j.tracking.as_ref().filter(same) {
        match run(&format!("{branch}update {} {} {}\n", t.name, t.after, t.before)) {
            Err(_) if !same(&t) => {}
            r => return r,
        }
    }
    run(&branch)
}
