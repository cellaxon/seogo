//! Commits of seogo that hold more than seogo meant to commit.
//!
//! `git commit` runs the hooks of the person who uses the repository, and a
//! hook can put other files in the commit (`git add -A`). Such a commit is left
//! as it is, but seogo must never push it, also not days later, when it looks
//! like any commit a person made. So before every commit seogo writes down
//! what it means to commit (`.seogo/local/held-commits.json`); afterwards it
//! crosses that out, or, when the commit has more, writes down what.
//!
//! A held commit is recognised by its author's time and the files that should
//! not be in it, so a rebase does not free it. It is free when the files are
//! taken out of it, or when a person pushes it.

use crate::{txn, util, write::git};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Default)]
struct Book {
    commits: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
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
    match std::fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", util::display_path(&p))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => Err(format!("{}: {e}", util::display_path(&p))),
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

fn commits(root: &Path, range: &str) -> Result<Vec<Commit>, String> {
    let log = git(root, &["log", "-z", "--format=%H%x1f%at%x1f%P%x1f%s%x1f%B", range])?;
    let parse = |r: &str| {
        let mut f = r.splitn(5, '\u{1f}');
        Some(Commit {
            id: f.next()?.trim().to_string(),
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
    let names = match c.parents.first() {
        Some(p) => git(root, &["diff-tree", "-r", "--no-renames", "--name-only", "-z", p, &c.id])?,
        None => git(root, &["ls-tree", "-r", "--full-tree", "--name-only", "-z", &c.id])?,
    };
    Ok(names.split('\0').filter(|s| !s.is_empty()).map(String::from).collect())
}

/// What `c` holds beyond what `e` meant to commit.
fn beyond(root: &Path, e: &Entry, c: &Commit) -> Result<Option<Found>, String> {
    let extra: Vec<String> = paths_of(root, c)?.into_iter().filter(|p| !e.paths.contains(p)).collect();
    let merge = c.parents.len() > 1;
    Ok((merge || !extra.is_empty()).then(|| Found { commit: c.id.clone(), at: c.at, extra, merge }))
}

/// The commit of an entry nobody crossed out (seogo was stopped right after
/// it): what it holds beyond the entry, and whether there is such a commit.
fn unfinished(root: &Path, e: &Entry, up: &str, tip: &str) -> Result<(Option<Found>, bool), String> {
    let all = match commits(root, &format!("{}..{tip}", e.from)) {
        Ok(v) => v,
        // that HEAD is gone
        Err(_) => commits(root, &format!("{up}..{tip}"))?,
    };
    let mut made = false;
    for c in all.iter().filter(|c| c.message == e.message || (c.subject == e.subject && c.parents.first() == Some(&e.from))) {
        made = true;
        if let Some(f) = beyond(root, e, c)? {
            return Ok((Some(f), true));
        }
    }
    Ok((None, made))
}

/// Before `git commit`: these repository paths, and nothing else.
pub(crate) fn begin(root: &Path, from: &str, message: &str, paths: Vec<String>) -> Result<(), String> {
    let mut book = load(root)?;
    let subject = message.trim().lines().next().unwrap_or_default().to_string();
    book.commits.push(Entry { from: from.into(), subject, message: hash(message), paths, held: None });
    save(root, &book)
}

/// After it: what the commit holds beyond that. Empty = as meant.
pub(crate) fn finish(root: &Path, commit: &str) -> Result<Vec<String>, String> {
    let mut book = load(root)?;
    let Some(mut e) = book.commits.pop() else { return Err("the note of what seogo meant to commit is gone".into()) };
    let found = match commits(root, &format!("{commit}^!"))?.first() {
        Some(c) => beyond(root, &e, c)?,
        None => return Err(format!("commit {commit} cannot be read")),
    };
    let what = found.as_ref().map(describe).unwrap_or_default();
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

/// Bring the notes up to date, with the writer lock held: name the commits of
/// a seogo that was stopped, and forget held commits a person pushed.
pub(crate) fn settle(root: &Path, up: &str) -> Result<(), String> {
    let mut book = load(root)?;
    if book.commits.is_empty() {
        return Ok(());
    }
    let mut keep = Vec::new();
    for mut e in std::mem::take(&mut book.commits) {
        if e.held.is_none() {
            let (found, made) = unfinished(root, &e, up, "HEAD")?;
            if made && found.is_none() {
                continue; // as meant
            }
            e.held = found;
        }
        let pushed = e.held.as_ref().is_some_and(|f| git(root, &["merge-base", "--is-ancestor", &f.commit, up]).is_ok());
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
    let new = commits(root, &format!("{up}..{tip}"))?;
    let mut out: Vec<Held> = Vec::new();
    for e in &book.commits {
        let found = match &e.held {
            Some(f) => Some(f.clone()),
            None => unfinished(root, e, up, tip)?.0,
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

/// What a person can do about it.
pub(crate) fn advice(commit: &str, what: &[String]) -> String {
    let names = what.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let more = if what.len() > 10 { ", ..." } else { "" };
    format!(
        "seogo's commit {} holds what seogo did not mean to commit (a git hook added it?): {names}{more}. It was left as it is, and seogo does not push while it is on the branch. Look at it (`git show {0}`); take these out of it (`git commit --amend`, or a rebase), or push it yourself with `git push` if it is right. Correct the hook too",
        &commit[..commit.len().min(12)]
    )
}
