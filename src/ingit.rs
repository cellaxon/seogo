//! Whether git has the registered files that it should have. `local_only` of a
//! kind says what is wanted: true = not in git, false = in git, left out = no
//! wish. How that is done are the rules of `.seogo/setup.toml` and
//! `.gitignore`; this only looks and tells, it changes nothing in git.

use crate::config::{ResourceKind, ResourcesConfig};
use crate::git;
use crate::store::{Snapshot, Workspace};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

/// A write is not held up longer than this by a busy git.
const LIMIT: Duration = Duration::from_secs(5);

/// How many files a text names.
const NAMED: usize = 3;

/// Files that git treats in another way than their kind wants.
#[derive(Default)]
struct Wrong<'a> {
    /// Kept out, but nothing excludes them.
    open: Vec<&'a str>,
    /// The same, but there is a rule for them that was not applied yet.
    waiting: Vec<&'a str>,
    /// Kept out, but git has them.
    tracked: Vec<&'a str>,
    /// Wanted in git, but excluded.
    ignored: Vec<&'a str>,
}

/// `files`: the paths, of kinds that say something of git.
fn look<'a>(root: &Path, files: &[(&'a str, &ResourceKind)]) -> Result<Wrong<'a>, String> {
    let paths: Vec<&str> = files.iter().map(|(p, _)| *p).collect();
    let mut tracked = HashSet::new();
    // many: the whole list is one command, and the paths would be dozens
    if paths.len() > 500 {
        tracked.extend(git::git_names(root, &["ls-files", "-z"])?);
    } else {
        for b in git::batches(&paths) {
            tracked.extend(git::git_names(root, &[&["--literal-pathspecs", "ls-files", "-z", "--"], &b[..]].concat())?);
        }
    }
    // (a file that git has is never excluded)
    let args = ["check-ignore", "-z", "--stdin"];
    let out = git::git_output(root, &args, &[], Some(paths.join("\0").as_bytes()), LIMIT).map_err(|e| format!("git check-ignore: {e}"))?;
    // 1: none of them
    if !matches!(out.code, Some(0 | 1)) {
        return Err(format!("git check-ignore: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ignored: HashSet<&str> = text.split('\0').collect();
    let mut w = Wrong::default();
    for (p, kind) in files {
        match (kind.local_only == Some(true), tracked.contains(*p), ignored.contains(p)) {
            (true, true, _) => w.tracked.push(p),
            (true, false, false) => w.open.push(p),
            (false, false, true) => w.ignored.push(p),
            _ => {}
        }
    }
    // git may have it with other capitals than the disk
    if !w.open.is_empty() && cfg!(any(windows, target_os = "macos")) {
        let all: HashSet<String> = git::git_names(root, &["ls-files", "-z"])?.iter().map(|p| p.to_lowercase()).collect();
        let (tracked, open) = w.open.into_iter().partition(|p| all.contains(&p.to_lowercase()));
        w.open = open;
        w.tracked.extend::<Vec<&str>>(tracked);
    }
    if !w.open.is_empty() {
        let kinds = files.iter().map(|(p, k)| (p.to_string(), k.name.clone())).collect();
        (w.waiting, w.open) = crate::setup::have_a_rule(root, kinds, w.open);
    }
    Ok(w)
}

fn some(files: &[&str]) -> String {
    let more = if files.len() > NAMED { format!(" and {} more", files.len() - NAMED) } else { String::new() };
    format!("{}{more}", files[..files.len().min(NAMED)].join(", "))
}

impl Wrong<'_> {
    fn waits(&self) -> Option<String> {
        (!self.waiting.is_empty()).then(|| {
            format!(
                "{} file(s) with local_only = true have a rule in .seogo/setup.toml that is not in place yet: {}. `seogo commit` leaves them out already, `git add` would not. The rule is enough, add no other; `seogo setup --apply` puts it in place (`seogo setup` without anything shows before what it will do)",
                self.waiting.len(),
                some(&self.waiting)
            )
        })
    }

    /// What only waits for `seogo setup --apply` is not in it: see [`Self::waits`].
    fn others(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(first) = self.open.first() {
            let dir = |p: &'_ str| p.rsplit_once('/').map_or("<folder>", |(dir, _)| dir).to_string();
            let folder = dir(first);
            let folders = self.open.iter().map(|p| dir(p)).collect::<HashSet<_>>().len();
            let lie = if folders > 1 {
                format!(" (in {folders} folders; where they are alike, one path such as \"people/*/photos/**\" is enough for them)")
            } else {
                String::new()
            };
            out.push(format!(
                "{} file(s) with local_only = true are not excluded from git: {}{lie}. `seogo commit` leaves them out, `git add` would not. Add a rule to .seogo/setup.toml for their folder (or one above it that holds nothing else): [[resources.tracking]] path = \"{folder}/**\", store = \"exclude\"; then `seogo setup --apply`",
                self.open.len(),
                some(&self.open)
            ));
        }
        if !self.tracked.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = true are in git already: {}. `git rm --cached <file>` takes one out and keeps it on this PC (other PCs lose theirs with the next pull); older commits still have it. That is for a person to decide",
                self.tracked.len(),
                some(&self.tracked)
            ));
        }
        if !self.ignored.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = false are excluded from git, so other PCs do not get them: {}. Look at the rules in .seogo/setup.toml and .gitignore (`git check-ignore -v <file>` names the line)",
                self.ignored.len(),
                some(&self.ignored)
            ));
        }
        out
    }
}

/// For `check`: all registered files in use. In a git repository only.
pub(crate) fn problems(s: &Snapshot, root: &Path) -> Vec<String> {
    let (waits, mut others) = found(s, root);
    others.extend(waits.map(|(text, _)| text));
    others
}

/// What only waits for `seogo setup --apply`, with the number of files, and
/// everything else that is wrong.
pub(crate) fn found(s: &Snapshot, root: &Path) -> (Option<(String, usize)>, Vec<String>) {
    let nothing = (None, Vec::new());
    let Some(rc) = &s.cfg.resources else { return nothing };
    let files: Vec<(String, &ResourceKind)> = s
        .graph
        .of_type(&rc.node_type)
        .filter(|(_, n)| n.get_str("status") == "active")
        .filter_map(|(_, n)| Some((n.get_str("path"), wanted(rc, &n.get_str("kind"))?)))
        .collect();
    let files: Vec<(&str, &ResourceKind)> = files.iter().map(|(p, k)| (p.as_str(), *k)).filter(|(p, _)| crate::txn::plain_path(p).is_ok()).collect();
    if files.is_empty() {
        return nothing;
    }
    match look(root, &files) {
        Ok(w) => (w.waits().map(|t| (t, w.waiting.len())), w.others()),
        Err(e) => (None, vec![format!("could not ask git about the registered files: {e}")]),
    }
}

/// The kind, if it says something of git.
fn wanted<'a>(rc: &'a ResourcesConfig, kind: &str) -> Option<&'a ResourceKind> {
    rc.kinds.iter().find(|k| k.name == kind && k.local_only.is_some())
}

/// For the answer of a registration, which is done: whatever cannot be found
/// out here is only left out of the answer.
pub(crate) fn note(ws: &Workspace, kind: &str, files: &[&str]) -> Option<String> {
    let cfg = ws.config().ok()?;
    let kind = wanted(cfg.resources.as_ref()?, kind)?;
    let files: Vec<(&str, &ResourceKind)> = files.iter().map(|p| (*p, kind)).collect();
    if files.is_empty() {
        return None;
    }
    let wrong = git::within(LIMIT, || look(&ws.root, &files)).ok()?;
    let texts: Vec<String> = wrong.others().into_iter().chain(wrong.waits()).collect();
    (!texts.is_empty()).then(|| texts.join(". "))
}

/// The registered files that stay out of git, used or archived.
pub(crate) fn kept_out(ws: &Workspace) -> Result<HashSet<String>, String> {
    let cfg = ws.config()?;
    let Some(rc) = cfg.resources.as_ref().filter(|r| r.kinds.iter().any(|k| k.local_only == Some(true))) else { return Ok(HashSet::new()) };
    let s = ws.snapshot()?;
    Ok(s.graph
        .of_type(&rc.node_type)
        .filter(|(_, n)| wanted(rc, &n.get_str("kind")).is_some_and(|k| k.local_only == Some(true)))
        .map(|(_, n)| n.get_str("path"))
        .collect())
}
