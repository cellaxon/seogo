//! Whether git has the registered files that it should have. `local_only` of a
//! kind says what is wanted: true = not in git, false = in git, left out = no
//! wish. How that is done are the rules of `.seogo/setup.toml` and
//! `.gitignore`; this only looks and tells, it changes nothing in git.

use crate::config::{Config, ResourceKind, ResourcesConfig};
use crate::fail::Fail;
use crate::git;
use crate::graph::{self, Graph, Node};
use crate::parts::{Entry, entries_of, paths_of};
use crate::places;
use crate::store::{Snapshot, Workspace};
use std::collections::{BTreeSet, HashMap, HashSet};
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
    /// Wanted in git, but only registered where they are: the next `seogo commit`
    /// takes them ([`absent`]).
    absent: Vec<&'a str>,
    /// The same, but HEAD has them and the index does not.
    taken_out: Vec<&'a str>,
    /// What to add to `.seogo/setup.toml` for the `open` ones.
    rules: Vec<String>,
}

/// What `check` and the guide say of the registered files.
#[derive(Default)]
pub(crate) struct Found {
    /// What only waits for `seogo setup --apply`, with the number of files.
    pub waits: Option<(String, usize)>,
    /// Files that nothing excludes yet, or that a rule excludes by mistake.
    pub wrong: Vec<String>,
    /// What a person has to decide or do in git, at any time.
    pub told: Vec<String>,
}

/// `files`: the paths, of kinds that say something of git. Without a snapshot the
/// `rules` are not looked for.
fn look<'a>(s: Option<&Snapshot>, ws: &Workspace, files: &[(&'a str, &ResourceKind)]) -> Result<Wrong<'a>, String> {
    let root = ws.root.as_path();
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
            (false, false, false) if kind.mode == "link" && root.join(p).is_file() => w.absent.push(p),
            _ => {}
        }
    }
    // git may have it with other capitals than the disk
    if !(w.open.is_empty() && w.absent.is_empty()) && cfg!(any(windows, target_os = "macos")) {
        let all: HashSet<String> = git::git_names(root, &["ls-files", "-z"])?.iter().map(|p| p.to_lowercase()).collect();
        let there = |p: &&str| all.contains(&p.to_lowercase());
        w.absent.retain(|p| !there(p));
        let (tracked, open) = w.open.into_iter().partition(there);
        w.open = open;
        w.tracked.extend::<Vec<&str>>(tracked);
    }
    if !w.absent.is_empty() {
        // HEAD has it and the index does not: a person takes it out
        let out = git::git_names(root, &["diff", "--cached", "--relative", "--no-renames", "--diff-filter=D", "--name-only", "-z"])?;
        let out: HashSet<String> = out.iter().map(|p| crate::files::fold(p)).collect();
        (w.taken_out, w.absent) = w.absent.into_iter().partition(|p| out.contains(&crate::files::fold(p)));
    }
    if !w.open.is_empty() {
        let kinds = files.iter().map(|(p, k)| (p.to_string(), k.name.clone())).collect();
        (w.waiting, w.open) = crate::setup::have_a_rule(root, kinds, w.open);
    }
    if let Some(s) = s.filter(|_| !w.open.is_empty()) {
        w.rules = places::of(s, ws, &w.open).rules.iter().map(|p| format!("path = \"{p}\"")).collect();
        if w.rules.is_empty() {
            let kinds: BTreeSet<&str> = files.iter().filter(|(p, _)| w.open.contains(p)).map(|(_, k)| k.name.as_str()).collect();
            w.rules = kinds.iter().map(|k| format!("kind = \"{k}\"")).collect();
        }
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

    fn wrong(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.open.is_empty() {
            let rules: Vec<String> = self.rules.iter().map(|r| format!("[[resources.tracking]] {r}, store = \"exclude\"")).collect();
            let again = if self.rules.iter().any(|r| r.starts_with("kind")) {
                " (other files lie next to them, so this takes the registered ones alone: run it again after new ones)"
            } else {
                ""
            };
            out.push(format!(
                "{} file(s) with local_only = true are not excluded from git: {}. `seogo commit` leaves them out, `git add` would not. Add to .seogo/setup.toml: {}; then `seogo setup --apply`{again}",
                self.open.len(),
                some(&self.open),
                rules.join(" and ")
            ));
        }
        if !self.ignored.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = false are excluded from git, so other computers do not get them: {}. Look at the rules in .seogo/setup.toml and .gitignore (`git check-ignore -v <file>` names the line)",
                self.ignored.len(),
                some(&self.ignored)
            ));
        }
        out
    }

    fn told(&self, cfg: &Config) -> Vec<String> {
        let mut out = Vec::new();
        if !self.tracked.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = true are in git already: {}. `git rm --cached <file>` takes one out and keeps it on this computer (other computers keep theirs when they get it with `seogo sync`; `git pull` deletes them there); older commits still have it. That is for a person to decide",
                self.tracked.len(),
                some(&self.tracked)
            ));
        }
        let (secret, absent): (Vec<&str>, Vec<&str>) = self.absent.iter().partition(|p| crate::files::private(p));
        if !secret.is_empty() {
            out.push(format!("{} file(s) with local_only = false stay out of git: {}. `seogo commit` leaves them out: {SECRET}", secret.len(), some(&secret)));
        }
        let (taken, left): (Vec<&str>, Vec<&str>) = absent.iter().partition(|p| crate::commit::takes(cfg, p));
        if !taken.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = false are not in git yet, so they are on this computer only: {}. The next `seogo commit` takes those that are still what was registered",
                taken.len(),
                some(&taken)
            ));
        }
        if !left.is_empty() {
            out.push(format!(
                "{} file(s) with local_only = false are not in git, so they are on this computer only: {}. `[commit] paths` in seogo.toml does not list them, so `seogo commit` leaves them out",
                left.len(),
                some(&left)
            ));
        }
        out
    }
}

/// For `check`: all registered files in use. In a git repository only.
pub(crate) fn problems(s: &Snapshot, ws: &Workspace) -> Vec<String> {
    let f = found(s, ws);
    f.wrong.into_iter().chain(f.told).chain(f.waits.map(|(text, _)| text)).collect()
}

pub(crate) fn found(s: &Snapshot, ws: &Workspace) -> Found {
    let files = in_use(&s.cfg, &s.graph, |_| true);
    let files: Vec<(&str, &ResourceKind)> = files.iter().map(|(e, k)| (e.path.as_str(), *k)).collect();
    if files.is_empty() {
        return Found::default();
    }
    match look(Some(s), ws, &files) {
        Ok(w) => Found { waits: w.waits().map(|t| (t, w.waiting.len())), wrong: w.wrong(), told: w.told(&s.cfg) },
        Err(e) => Found { told: vec![format!("could not ask git about the registered files: {e}")], ..Default::default() },
    }
}

/// The registered files in use whose kind says something of git, with what belongs to
/// them.
fn in_use<'a>(cfg: &'a Config, graph: &'a Graph, which: impl Fn(&ResourceKind) -> bool) -> Vec<(Entry, &'a ResourceKind)> {
    let Some(rc) = &cfg.resources else { return Vec::new() };
    let of = |n: &Node| wanted(rc, &n.get_str("kind")).filter(|k| which(k));
    let active = graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") == "active");
    let all = active.filter_map(|n| Some((entries_of(n), of(n)?))).flat_map(|(all, k)| all.into_iter().map(move |e| (e, k)));
    all.filter(|(e, _)| crate::txn::plain_path(&e.path).is_ok()).collect()
}

/// Why a file is not put into git although it is registered.
pub(crate) const SECRET: &str = "the name is one of files with secrets; when there is none in it, a person adds it with `git add`";

/// A registered file that belongs in git, is on this PC and is not in git.
pub(crate) struct Absent {
    pub path: String,
    /// HEAD has it: a person is taking it out.
    pub taken_out: bool,
    pub kind: String,
    /// As it was registered.
    pub sha256: String,
    pub bytes: u64,
}

/// Files that somebody registered where they are, of kinds with `local_only = false`:
/// seogo did not write them, so no audit entry has `seogo commit` take them.
pub(crate) fn absent(ws: &Workspace, cfg: &Config) -> Result<Vec<Absent>, String> {
    let which = |k: &ResourceKind| k.local_only == Some(false) && k.mode == "link";
    let Some(rc) = cfg.resources.as_ref().filter(|r| r.kinds.iter().any(which)) else { return Ok(Vec::new()) };
    let graph = graph::resources(ws, rc)?;
    let all = in_use(cfg, &graph, which);
    let files: Vec<(&str, &ResourceKind)> = all.iter().map(|(e, k)| (e.path.as_str(), *k)).collect();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let w = look(None, ws, &files)?;
    let mut left: HashMap<&str, bool> = w.absent.into_iter().map(|p| (p, false)).chain(w.taken_out.into_iter().map(|p| (p, true))).collect();
    let one = |(e, k): &(Entry, &ResourceKind)| {
        // (two lines may name one file)
        left.remove(e.path.as_str()).map(|taken_out| Absent {
            path: e.path.clone(),
            taken_out,
            kind: k.name.clone(),
            sha256: e.sha256.clone(),
            bytes: e.bytes.parse().unwrap_or(0),
        })
    };
    Ok(all.iter().filter_map(one).collect())
}

/// The kind, if it says something of git.
fn wanted<'a>(rc: &'a ResourcesConfig, kind: &str) -> Option<&'a ResourceKind> {
    rc.kinds.iter().find(|k| k.name == kind && k.local_only.is_some())
}

/// Whether [`note`] has anything to look at for this kind.
pub(crate) fn asked(ws: &Workspace, kind: &str) -> bool {
    ws.config().is_ok_and(|c| c.resources.as_ref().is_some_and(|rc| wanted(rc, kind).is_some()))
}

/// For the answer of a registration: whatever cannot be found
/// out here is only left out of the answer.
pub(crate) fn note(ws: &Workspace, kind: &str, files: &[&str]) -> Option<String> {
    let cfg = ws.config().ok()?;
    let kind = wanted(cfg.resources.as_ref()?, kind)?;
    let files: Vec<(&str, &ResourceKind)> = files.iter().map(|p| (*p, kind)).collect();
    if files.is_empty() {
        return None;
    }
    let s = ws.before_write().ok()?;
    let w = git::within(LIMIT, || look(Some(&s), ws, &files)).ok()?;
    let texts: Vec<String> = w.wrong().into_iter().chain(w.told(&s.cfg)).chain(w.waits()).collect();
    (!texts.is_empty()).then(|| texts.join(". "))
}

/// Whether git leaves out a new file of a kind with `local_only = true`, asked
/// before it is written. `pattern`: the places of all such files. A folder that is
/// in no repository has nothing to leave out.
pub(crate) fn stays_out(ws: &Workspace, kind: &ResourceKind, file: &str, pattern: &str) -> Result<(), String> {
    if !ws.root.ancestors().any(|d| d.join(".git").exists()) {
        return Ok(());
    }
    let look = git::within(LIMIT, || look(None, ws, &[(file, kind)]));
    let w = look.map_err(|e| {
        format!(
            "files of the kind {} stay out of git (local_only = true), and git could not be asked whether it leaves this one out ({e}); nothing was kept",
            kind.name
        )
    })?;
    if !w.waiting.is_empty() {
        return Err(format!(
            "files of the kind {} stay out of git (local_only = true). There is a rule for that in .seogo/setup.toml, but it is not in place yet, so `git add` would take the file; nothing was kept. Run `seogo setup --apply` (`seogo setup` alone shows what it will do), then call again",
            kind.name
        ));
    }
    if !w.open.is_empty() || !w.tracked.is_empty() {
        return Err(format!(
            "files of the kind {} stay out of git (local_only = true), but nothing keeps git from taking {file}; nothing was kept. Add to .seogo/setup.toml: [[resources.tracking]] path = \"{pattern}\", store = \"exclude\"; then `seogo setup --apply`, then call again",
            kind.name
        ));
    }
    Ok(())
}

/// The registered files that stay out of git, used or archived.
pub(crate) fn kept_out(ws: &Workspace) -> Result<HashSet<String>, String> {
    let cfg = ws.config()?;
    let Some(rc) = cfg.resources.as_ref().filter(|r| r.kinds.iter().any(|k| k.local_only == Some(true))) else { return Ok(HashSet::new()) };
    Ok(graph::resources(ws, rc)?
        .of_type(&rc.node_type)
        .filter(|(_, n)| wanted(rc, &n.get_str("kind")).is_some_and(|k| k.local_only == Some(true)))
        .flat_map(|(_, n)| paths_of(n))
        .collect())
}

/// Why it cannot be told which registered files stay out of git: a line of the
/// registry is broken, or the registry is gone. `written`: seogo wrote it before.
/// None in a folder that never had one, or where no kind stays out.
pub(crate) fn unsure(ws: &Workspace, cfg: &Config, written: bool) -> Result<Option<String>, String> {
    let Some(rc) = cfg.resources.as_ref().filter(|r| r.kinds.iter().any(|k| k.local_only == Some(true))) else { return Ok(None) };
    let file = &rc.registry;
    if let Some(why) = gone(ws, cfg, written) {
        return Ok(Some(format!("{why}. Nothing was committed")));
    }
    let unclear = graph::resources(ws, rc)?.unclear;
    Ok(unclear.first().map(|first| {
        format!(
            "{} line(s) of {file} cannot be used ({first}), {OPEN}. Nothing was committed. Correct them: `git diff {file}` shows what changed, `seogo check` names each line",
            unclear.len()
        )
    }))
}

const OPEN: &str = "so a file with local_only = true could get into git, where it is hard to take out again";

/// See [`unsure`]: git has the registry, or seogo wrote it, and it is not there.
pub(crate) fn gone(ws: &Workspace, cfg: &Config, written: bool) -> Option<String> {
    let file = &cfg.resources.as_ref().filter(|r| r.kinds.iter().any(|k| k.local_only == Some(true)))?.registry;
    if !matches!(ws.read_file(file), Ok(None)) {
        return None;
    }
    let paths = [file.as_str()];
    let in_git = || {
        let has = |r: Result<HashMap<String, git::Entry>, Fail>| r.is_ok_and(|m| !m.is_empty());
        (has(git::index_blobs(&ws.root, &paths, &[])), has(git::tree_blobs(&ws.root, "HEAD", &paths)))
    };
    let (index, head) = in_git();
    (written || index || head).then(|| {
        let back = if head { format!("`git checkout HEAD -- {file}`, or from a copy") } else { "from a copy, or from an older commit".into() };
        format!("the list of the registered files ({file}) was there and is gone, {OPEN}. Put it back ({back}); if this folder has no registered files any more, an empty file says so")
    })
}

/// The registered files with the name of one that holds secrets.
pub(crate) fn secret(ws: &Workspace) -> Result<HashSet<String>, String> {
    let cfg = ws.config()?;
    let Some(rc) = &cfg.resources else { return Ok(HashSet::new()) };
    Ok(graph::resources(ws, rc)?.of_type(&rc.node_type).flat_map(|(_, n)| paths_of(n)).filter(|p| crate::files::private(p)).collect())
}
