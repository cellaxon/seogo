//! Commits of seogo that hold more than seogo meant to commit.
//!
//! `git commit` runs the hooks of the person who uses the repository, and a
//! hook can put other files in the commit (`git add -A`). Such a commit is left
//! as it is, but seogo must never push it, also not days later, when it looks
//! like any commit a person made. So before every commit seogo writes down
//! what it means to commit (`.seogo/local/held-commits.json`); afterwards it
//! crosses that out, or, when the commit has more, writes down what. A note a
//! stopped seogo left is settled under the writer lock: once the commit is
//! found, or HEAD has moved without it. Until then a `git commit` that outlived
//! its seogo (a slow hook) can still make it.
//!
//! A held commit is recognised by its author's time and the files that should
//! not be in it, so a rebase does not free it. It is free when the files are
//! taken out of it, or when a person pushes it.

use crate::git::{git, git_input, git_names};
use crate::{txn, util};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Default)]
struct Book {
    commits: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    /// Names the commit in the reflog ([`action`]).
    #[serde(default)]
    id: String,
    /// HEAD before the commit.
    from: String,
    subject: String,
    /// Hash of the message.
    message: String,
    /// Repository paths seogo meant to commit.
    paths: Vec<String>,
    /// Set once the commit is known to hold more.
    #[serde(default)]
    held: Option<Found>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Found {
    commit: String,
    /// The author's time (seconds): a rebase and an amend keep it.
    at: i64,
    extra: Vec<String>,
    /// It has a second parent.
    merge: bool,
}

/// A commit that must not be pushed: (commit, what it should not hold).
pub(crate) type Held = (String, Vec<String>);

struct Commit {
    id: String,
    at: i64,
    parents: Vec<String>,
    subject: String,
    message: String,
}

fn file(root: &Path, create: bool) -> Result<std::path::PathBuf, String> {
    Ok(txn::local_folder(root, &[], create)?.join("held-commits.json"))
}

fn load(root: &Path) -> Result<Book, String> {
    let p = file(root, false)?;
    let why = |e: String| {
        format!(
            "{}: {e}. seogo notes there which of its commits hold files a git hook added; it does not commit or push while it cannot read that. Before you delete the file, look at seogo's commits that are not pushed (`git log @{{u}}..`, then `git show <commit>`) and take out what does not belong in them: without the file, seogo pushes them",
            util::display_path(&p)
        )
    };
    match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| why(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => Err(why(e.to_string())),
    }
}

fn save(root: &Path, book: &Book) -> Result<(), String> {
    let p = file(root, true)?;
    if book.commits.is_empty() && !p.exists() {
        return Ok(());
    }
    util::replace_file(&p, serde_json::to_string(book).map_err(|e| e.to_string())?.as_bytes())
}

/// The message as git keeps it.
fn hash(message: &str) -> String {
    let lines: Vec<&str> = message.trim().lines().map(str::trim_end).collect();
    txn::sha256(lines.join("\n").as_bytes())
}

fn commits(root: &Path, range: &[&str]) -> Result<Vec<Commit>, String> {
    let log = git(root, &[&["log", "-z", "--format=%H%x1f%at%x1f%P%x1f%s%x1f%B"], range].concat())?;
    let parse = |r: &str| {
        let mut f = r.splitn(5, '\u{1f}');
        Some(Commit {
            // anything else could pass for a file pattern in the next git command
            id: f.next().map(str::trim).filter(|h| h.len() >= 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))?.to_string(),
            at: f.next()?.parse().ok()?,
            parents: f.next()?.split_whitespace().map(String::from).collect(),
            subject: f.next()?.to_string(),
            message: hash(f.next()?),
        })
    };
    log.split('\0').filter(|r| !r.trim().is_empty()).map(|r| parse(r).ok_or_else(|| "git log gave an answer seogo cannot read".to_string())).collect()
}

/// Repository paths a commit changes.
fn paths_of(root: &Path, c: &Commit) -> Result<Vec<String>, String> {
    match c.parents.first() {
        Some(p) => git_names(root, &["diff-tree", "-r", "--no-renames", "--name-only", "-z", p, &c.id]),
        None => git_names(root, &["ls-tree", "-r", "--full-tree", "--name-only", "-z", &c.id]),
    }
}

/// What `c` holds beyond what `e` meant to commit.
fn beyond(root: &Path, e: &Entry, c: &Commit) -> Result<Option<Found>, String> {
    let extra: Vec<String> = paths_of(root, c)?.into_iter().filter(|p| !e.paths.contains(p)).collect();
    let merge = c.parents.len() > 1;
    Ok((merge || !extra.is_empty()).then(|| Found { commit: c.id.clone(), at: c.at, extra, merge }))
}

/// What the reflog says of the commit of an entry (`GIT_REFLOG_ACTION`). A hook
/// can change the message of the commit, but not this.
fn action(id: &str) -> String {
    format!("seogo-{id}")
}

/// (commit, action) of seogo's commits in the reflog; empty without a reflog.
fn named(root: &Path) -> Result<Vec<(String, String)>, String> {
    let log = git(root, &["log", "-g", "-z", "--format=%H%x1f%gs", "HEAD"])?;
    let parse = |r: &str| {
        let (id, what) = r.split_once('\u{1f}')?;
        let action = what.split(':').next().filter(|a| a.starts_with("seogo-"))?;
        Some((id.trim().to_string(), action.to_string()))
    };
    Ok(log.split('\0').filter_map(parse).collect())
}

/// The commit of an entry nobody crossed out (seogo was stopped around it).
struct Made {
    commit: String,
    /// It was made on the entry's `from`; not a copy that a rebase made.
    original: bool,
    beyond: Option<Found>,
}

/// Look for that commit. `None` = there is none.
fn made(root: &Path, e: &Entry, up: Option<&str>, tip: &str) -> Result<Option<Made>, String> {
    let names = named(root)?;
    let mine = |c: &Commit| !e.id.is_empty() && names.iter().any(|(id, a)| *id == c.id && *a == action(&e.id));
    // of another note, also when the message is the same
    let other = |c: &Commit| !mine(c) && names.iter().any(|(id, _)| *id == c.id);
    let mut found;
    let mut original = false;
    if git(root, &["cat-file", "-e", &format!("{}^{{commit}}", e.from)]).is_ok() {
        // on any branch and in the reflog: a person may have rebased it or
        // checked out another branch since
        found = commits(root, &["--all", "--reflog", &format!("^{}", e.from)])?;
        found.retain(|c| c.parents.first() == Some(&e.from) && (mine(c) || c.message == e.message || c.subject == e.subject) && !other(c));
        original = !found.is_empty();
        if !original {
            found = commits(root, &[&format!("{}..{tip}", e.from)])?;
        }
    } else {
        // that HEAD is gone: by the message
        found = commits(root, &[&up.map_or(tip.to_string(), |up| format!("{up}..{tip}"))])?;
    }
    found.retain(|c| original || (c.message == e.message && !other(c)));
    let Some(first) = found.first() else { return Ok(None) };
    let mut m = Made { commit: first.id.clone(), original, beyond: None };
    for c in &found {
        m.beyond = beyond(root, e, c)?;
        if m.beyond.is_some() {
            break;
        }
    }
    Ok(Some(m))
}

/// Before `git commit`: these repository paths, and nothing else. Returns the
/// `GIT_REFLOG_ACTION` for that commit.
pub(crate) fn begin(root: &Path, from: &str, message: &str, paths: Vec<String>) -> Result<String, String> {
    let mut book = load(root)?;
    let subject = message.trim().lines().next().unwrap_or_default().to_string();
    let id = util::random_hex();
    let action = action(&id);
    book.commits.push(Entry { id, from: from.into(), subject, message: hash(message), paths, held: None });
    save(root, &book)?;
    Ok(action)
}

/// After it: what the commit holds beyond that. Empty = as meant. git's index
/// follows the commit for those files too, as it does after a `git commit`
/// without seogo; otherwise they would show as staged changes that undo it.
pub(crate) fn finish(root: &Path, commit: &str) -> Result<Vec<String>, String> {
    let mut book = load(root)?;
    let Some(mut e) = book.commits.pop() else { return Err("the note of what seogo meant to commit is gone".into()) };
    let found = match commits(root, &[&format!("{commit}^!")])?.first() {
        Some(c) => beyond(root, &e, c)?,
        None => return Err(format!("commit {commit} cannot be read")),
    };
    // this commit took the place of one that was not made before on the same
    // HEAD: git does not let a `git commit` that is still running make it now
    book.commits.retain(|o| o.held.is_some() || o.from != e.from);
    let what = found.as_ref().map(describe).unwrap_or_default();
    if let Some(f) = &found
        && !crate::commit::index_follows(root, &e.from, &f.commit, &f.extra)?
    {
        return Ok(what); // git's index is in use: the note stays, [`settle`] does the rest
    }
    if found.is_some() {
        e.held = found;
        book.commits.push(e);
    }
    save(root, &book)?;
    Ok(what)
}

/// `git commit` failed and made no commit.
pub(crate) fn cancel(root: &Path) -> Result<(), String> {
    let mut book = load(root)?;
    book.commits.pop();
    save(root, &book)
}

fn describe(f: &Found) -> Vec<String> {
    let mut v = f.extra.clone();
    if f.merge {
        v.push("(it is a merge commit)".into());
    }
    v
}

/// Bring the notes up to date, with the writer lock held: look at the commits
/// of a seogo that was stopped, forget the ones that cannot be made
/// any more, and forget held commits a person pushed (to `up`).
pub(crate) fn settle(root: &Path, up: Option<&str>) -> Result<(), String> {
    let mut book = load(root)?;
    if book.commits.is_empty() {
        return Ok(());
    }
    // read before looking for the commits: one can still be made meanwhile
    let head = git(root, &["rev-parse", "HEAD"])?;
    let mut keep = Vec::new();
    for mut e in std::mem::take(&mut book.commits) {
        if e.held.is_none() {
            match made(root, &e, up, "HEAD")? {
                Some(m) => {
                    // stopped before git's index followed the commit
                    let mut behind = vec![(&m.commit, &e.paths)];
                    behind.extend(m.beyond.as_ref().map(|f| (&f.commit, &f.extra)));
                    let mut follows = true;
                    for (commit, paths) in behind.into_iter().filter(|_| m.original) {
                        follows &= crate::commit::index_follows(root, &e.from, commit, paths)?;
                    }
                    if !follows {
                        keep.push(e); // git's index is in use: next time
                        continue;
                    }
                    if m.beyond.is_none() {
                        continue; // as meant
                    }
                    e.held = m.beyond;
                }
                None if head != e.from => continue,
                // a `git commit` that outlived its seogo can still make it ([`finish`] forgets it)
                None => {}
            }
        }
        let pushed = e.held.as_ref().zip(up).is_some_and(|(f, up)| git(root, &["merge-base", "--is-ancestor", &f.commit, up]).is_ok());
        if !pushed {
            keep.push(e);
        }
    }
    book.commits = keep;
    save(root, &book)
}

/// Held commits among those that a push of `tip` to `up` would send.
pub(crate) fn between(root: &Path, up: &str, tip: &str) -> Result<Vec<Held>, String> {
    let book = load(root)?;
    if book.commits.is_empty() {
        return Ok(Vec::new());
    }
    let new = commits(root, &[&format!("{up}..{tip}")])?;
    let mut out: Vec<Held> = Vec::new();
    for e in &book.commits {
        let found = match &e.held {
            Some(f) => Some(f.clone()),
            None => made(root, e, Some(up), tip)?.and_then(|m| m.beyond),
        };
        let Some(f) = found else { continue };
        for c in new.iter().filter(|c| c.at == f.at) {
            let has = paths_of(root, c)?;
            let mut what: Vec<String> = f.extra.iter().filter(|p| has.contains(p)).cloned().collect();
            if f.merge && c.parents.len() > 1 {
                what.push("(it is a merge commit)".into());
            }
            if !what.is_empty() && !out.iter().any(|(id, _)| *id == c.id) {
                out.push((c.id.clone(), what));
            }
        }
    }
    Ok(out)
}

/// Files that commits of seogo among those from `up` to `tip` delete and that are
/// still in the folder: (commit, files). What seogo deletes is gone from the
/// folder too, so such a commit was made without them by mistake (by a `git
/// commit` that lost its index). This needs no note. A person's own commits are
/// not looked at (`git rm --cached`), nor are files git ignores.
pub(crate) fn lost(root: &Path, up: &str, tip: &str) -> Result<Vec<Held>, String> {
    // no common commit: git will say so
    let Ok(base) = git(root, &["merge-base", up, tip]) else { return Ok(Vec::new()) };
    let top = std::path::PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?);
    let deleted = |from: &str, to: &str| git_names(&top, &["diff-tree", "-r", "--no-renames", "--diff-filter=D", "--name-only", "-z", from, to]);
    let mut there = deleted(&base, tip)?;
    there.retain(|p| std::fs::symlink_metadata(top.join(p)).is_ok_and(|m| !m.is_dir()));
    if there.is_empty() {
        return Ok(Vec::new());
    }
    // (an error when it ignores none)
    let ignored = git_input(&top, &["check-ignore", "-z", "--no-index", "--stdin"], &[], Some(there.join("\0").as_bytes())).unwrap_or_default();
    let ignored = String::from_utf8_lossy(&ignored).into_owned();
    let ignored: std::collections::HashSet<&str> = ignored.split('\0').collect();
    let names = git_names(&top, &["ls-tree", "-r", "--full-tree", "--name-only", "-z", tip])?;
    // only the case of the name changed: the same file on these systems
    let lower: std::collections::HashSet<String> =
        if cfg!(any(windows, target_os = "macos")) { names.iter().map(|n| n.to_lowercase()).collect() } else { Default::default() };
    let there: Vec<String> = there.iter().filter(|p| !lower.contains(&p.to_lowercase()) && !ignored.contains(p.as_str())).cloned().collect();
    let named = named(root)?;
    let mut out = Vec::new();
    for c in commits(root, &[&format!("{base}..{tip}")])? {
        let of_seogo = c.subject.starts_with("seogo: ") || named.iter().any(|(id, _)| *id == c.id);
        if let Some(parent) = c.parents.first().filter(|_| of_seogo) {
            let gone = deleted(parent, &c.id)?;
            let what: Vec<String> = gone.into_iter().filter(|p| there.contains(p)).collect();
            if !what.is_empty() {
                out.push((c.id, what));
            }
        }
    }
    Ok(out)
}

/// What a person can do about [`lost`] files.
pub(crate) fn lost_advice(commit: &str, what: &[String]) -> String {
    let names = what.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let more = if what.len() > 10 { ", ..." } else { "" };
    format!(
        "seogo's commit {} deletes {} file(s) that are still in the folder: {names}{more}. seogo does not push that, because it was probably not meant. If they belong in git, add and commit them again (`git add`, then `git commit`). If not, delete them from the folder or add them to .gitignore. Then sync again. Or push it yourself with `git push` if it is right",
        &commit[..commit.len().min(12)],
        what.len()
    )
}

/// What a person can do about it.
pub(crate) fn advice(commit: &str, what: &[String]) -> String {
    let names = what.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let more = if what.len() > 10 { ", ..." } else { "" };
    format!(
        "seogo's commit {} holds what seogo did not mean to commit (a git hook added it?): {names}{more}. It was left as it is, and seogo does not push while it is on the branch. Look at it (`git show {0}`); take these out of it (`git commit --amend`, or a rebase), or push it yourself with `git push` if it is right. Correct the hook too",
        &commit[..commit.len().min(12)]
    )
}
