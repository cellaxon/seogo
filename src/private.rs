//! Private memory: the entries of an owner whose record in `seogo.toml` says
//! `memory = "private"` stay on this PC.
//!
//! ```toml
//! records = [
//!   { id = "user", name = "The user" },
//!   { id = "user-private", name = "The user, private", memory = "private" },
//! ]
//! ```
//!
//! It is a field of a record and no key of the settings: a seogo that does not
//! know it goes on reading them. The entries are where all others are
//! (`memories/<owner>/`, or the database), and git is kept away from them twice:
//! by seogo itself (its commits, messages and pushes, and the committed copy of a
//! database), and by ignore rules, which also hold for `git add -A` and for an
//! older seogo ([`Fence`]).
//!
//! It is not a secret store: every program on this PC can read the files.

use crate::config::{Config, SourceDef};
use crate::files::fold;
use crate::store::{Snapshot, Workspace};
use crate::{git, txn, util};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The field of a record that says it.
pub(crate) const FIELD: &str = "memory";

/// How many files a text names.
const NAMED: usize = 3;

const GIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// (also in capitals: what is meant to be private must not be public by a slip)
fn says_so(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| s.trim().eq_ignore_ascii_case("private"))
}

/// The private owners, by the settings alone: they hold too when the workspace
/// cannot be loaded.
pub(crate) fn owners(cfg: &Config) -> Vec<String> {
    let Some(m) = &cfg.memory else { return Vec::new() };
    let mut out = Vec::new();
    for t in cfg.types.iter().filter(|t| m.owner_types.contains(&t.name)) {
        for s in &t.sources {
            let SourceDef::Inline { key, records } = s else { continue };
            let private = records.iter().filter_map(Value::as_object).filter(|r| says_so(r.get(FIELD)));
            out.extend(private.filter_map(|r| crate::graph::record_key(r, key)));
        }
    }
    out
}

pub(crate) fn is_owner(owners: &[String], id: &str) -> bool {
    owners.iter().any(|o| fold(o) == fold(id))
}

/// The folder with a folder of entry files for each owner: the store itself, or
/// the committed copy of a database.
fn base(cfg: &Config) -> Option<String> {
    let m = cfg.memory.as_ref()?;
    let dir = m.export_dir().unwrap_or_else(|| m.path.replace('\\', "/"));
    Some(dir.trim_start_matches("./").trim_end_matches('/').to_string())
}

/// Whether this workspace-relative path holds private memory: a file in the folder
/// of a private owner, or the owner's single file of the earlier layout.
pub(crate) fn has(cfg: &Config, rel: &str) -> bool {
    places(cfg).iter().any(|p| below(p, rel))
}

/// The folders of the private owners.
pub(crate) fn places(cfg: &Config) -> Vec<String> {
    let Some(base) = base(cfg) else { return Vec::new() };
    owners(cfg).iter().map(|o| format!("{base}/{o}")).collect()
}

/// See [`has`], for one of [`places`].
pub(crate) fn below(place: &str, rel: &str) -> bool {
    fold(rel).strip_prefix(&fold(place)).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest == ".md")
}

/// The lines for `.gitignore`.
pub(crate) fn ignore_lines(cfg: &Config) -> Vec<String> {
    let plain = |p: &str| p.chars().flat_map(|c| matches!(c, '*' | '?' | '[' | '\\').then_some('\\').into_iter().chain([c])).collect::<String>();
    places(cfg).iter().flat_map(|p| [format!("/{}/", plain(p)), format!("/{}.md", plain(p))]).collect()
}

/// What keeps the entries of private owners out of git on disk.
#[derive(Clone)]
pub(crate) struct Fence {
    root: PathBuf,
    owners: Vec<String>,
    base: String,
    /// The database, when the entries are in one.
    database: Option<String>,
}

impl Fence {
    /// None: there is no private owner.
    pub fn of(root: &Path, cfg: &Config) -> Option<Fence> {
        let owners = owners(cfg);
        let database = cfg.memory.as_ref().filter(|m| m.backend == "sqlite").map(|m| m.path.replace('\\', "/"));
        (!owners.is_empty()).then_some(Fence { root: root.to_path_buf(), owners, base: base(cfg)?, database })
    }

    /// For a store that is not (yet) the one of the settings.
    pub fn at(root: &Path, cfg: &Config, kind: &str, store: &Path) -> Option<Fence> {
        let owners = owners(cfg);
        // outside the workspace nothing goes into its git
        let store = std::path::absolute(store).ok()?;
        let rel = [root.to_path_buf(), PathBuf::from(util::display_path(root))]
            .iter()
            .find_map(|r| Some(util::rel(r, store.strip_prefix(r).ok().map(|x| r.join(x))?.as_path())))?;
        let database = (kind == "sqlite").then(|| rel.clone());
        let base = if kind == "sqlite" { crate::memory::export::dir_of(&rel) } else { rel };
        (!owners.is_empty()).then_some(Fence { root: root.to_path_buf(), owners, base, database })
    }

    pub fn has(&self, owner: &str) -> bool {
        is_owner(&self.owners, owner)
    }

    /// Put a `.gitignore` of `*` into the folder of `owner`. git reads it whatever
    /// the one of the workspace says, and it hides itself too.
    fn close(&self, owner: &str) -> Result<(), String> {
        let dir = txn::safe_path(&self.root, &format!("{}/{owner}", self.base))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let file = dir.join(".gitignore");
        if std::fs::symlink_metadata(&file).is_ok_and(|m| !m.is_file()) {
            return Err(format!("{} is not a plain file", util::display_path(&file)));
        }
        // a line of a person may take the rule back
        let good = |t: String| t.lines().any(|l| l.trim_end() == "*") && !t.lines().any(|l| l.starts_with('!'));
        if !std::fs::read_to_string(&file).is_ok_and(good) {
            util::replace_file(&file, b"*\n")?;
        }
        Ok(())
    }

    /// Make the rule again in every folder there is.
    pub fn close_all(&self) -> Result<(), String> {
        let mut there = self.owners.iter().filter(|o| self.root.join(&self.base).join(o).is_dir());
        there.try_for_each(|o| self.close(o))
    }

    /// Before entries of `owner` are written: put the rule in place and ask git
    /// whether it holds for the files with these ids. When it does not, or git cannot
    /// say, nothing is written. For other owners it does nothing.
    pub fn before_write<'a>(&self, owner: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), String> {
        if !self.has(owner) {
            return Ok(());
        }
        self.close(owner).map_err(|e| format!("nothing was written: this is private memory, and its folder cannot be kept out of git: {e}"))?;
        // (nor is there anything that could take it in)
        if !self.root.ancestors().any(|d| d.join(".git").exists()) {
            return Ok(());
        }
        let mut files: Vec<String> = ids.map(|id| format!("{}/{owner}/{id}.md", self.base)).collect();
        files.extend(self.database.clone());
        let open =
            not_ignored(&self.root, &files).map_err(|e| format!("nothing was written: git cannot say whether this private memory stays out of it: {e}"))?;
        if open.is_empty() {
            return Ok(());
        }
        Err(format!(
            "nothing was written: this is private memory, and git would take {} in (it has it already, or a rule in .gitignore lets it in; `git check-ignore -v <file>` and `git ls-files` show which). `git rm --cached <file>` takes a file out of git and keeps it here",
            some(&open)
        ))
    }
}

/// Those of `files` that `git add -A` or `git commit -a` would take: no rule
/// excludes them, or git has them already.
fn not_ignored(root: &Path, files: &[String]) -> Result<Vec<String>, String> {
    let out = git::git_output(root, &["check-ignore", "-z", "--stdin"], &[], Some(files.join("\0").as_bytes()), GIT_LIMIT).map_err(|e| e.to_string())?;
    // 1: none of them
    if !matches!(out.code, Some(0 | 1)) {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let ignored: std::collections::HashSet<&str> = text.split('\0').collect();
    Ok(files.iter().filter(|f| !ignored.contains(f.as_str())).cloned().collect())
}

/// Bring the rules in the `.gitignore` of the workspace up to date. The caller has
/// the writer lock. The change is noted like one of a write, so `seogo commit`
/// takes it: left out it would stop the next sync. A failure is only told, for the
/// folder has a rule of its own.
pub(crate) fn rules_in_place(ws: &Workspace, cfg: &Config) -> Option<String> {
    const FILE: &str = ".gitignore";
    if !ws.root.ancestors().any(|d| d.join(".git").exists()) {
        return None;
    }
    let put = || -> Result<(), String> {
        let before = std::fs::read(ws.root.join(FILE)).ok();
        let Some((_, new)) = crate::setup::ensure_blocks_in(ws, &[FILE.to_string()])?.pop() else { return Ok(()) };
        let file = txn::audit_file(FILE, before.as_deref(), Some(new.as_bytes()));
        let entry = json!({"time": util::now_rfc3339(), "actor": "seogo", "room": "", "tool": "gitignore", "targets": [FILE], "files": [file]});
        txn::append_audit(&ws.root, &cfg.write.audit_log, &entry)
    };
    put().err().map(|e| format!("the rule for private memory could not be put into {FILE} ({e}); the folder has its own, and seogo commits none of it"))
}

fn some(files: &[String]) -> String {
    let more = if files.len() > NAMED { format!(" and {} more", files.len() - NAMED) } else { String::new() };
    format!("{}{more}", files[..files.len().min(NAMED)].join(", "))
}

/// Private memory that git has: in its index.
fn in_index(root: &Path, cfg: &Config) -> Result<Vec<String>, String> {
    let Some(base) = base(cfg).filter(|_| !owners(cfg).is_empty()) else { return Ok(Vec::new()) };
    let mut v = git::git_names(root, &["--literal-pathspecs", "ls-files", "-z", "--", &base])?;
    v.retain(|p| has(cfg, p));
    Ok(v)
}

/// Why `commit` must not be pushed onto `up`: it has private memory, or one of the
/// commits before it that are not there yet does. (A database is looked at as well.)
pub(crate) fn holds_push(root: &Path, cfg: &Config, up: &str, commit: &str) -> Result<Option<String>, String> {
    let Some(base) = base(cfg).filter(|_| !owners(cfg).is_empty()) else { return Ok(None) };
    let database = cfg.memory.as_ref().filter(|m| m.backend == "sqlite").map(|m| m.path.replace('\\', "/"));
    let look: Vec<&str> = [Some(base.as_str()), database.as_deref()].into_iter().flatten().collect();
    let mine = |v: Vec<String>| -> Vec<String> { v.into_iter().filter(|p| has(cfg, p) || database.as_ref().is_some_and(|d| fold(d) == fold(p))).collect() };
    let now = mine(git::git_names(root, &[&["--literal-pathspecs", "ls-tree", "-r", "-z", "--name-only", commit, "--"], &look[..]].concat())?);
    if !now.is_empty() {
        return Ok(Some(format!(
            "private memory is in git: {}. `git rm --cached <file>` takes it out and keeps it on this PC; commit that. Commits that were pushed before still have it",
            some(&now)
        )));
    }
    let range = format!("{up}..{commit}");
    let args = ["--literal-pathspecs", "log", "--format=", "--name-only", "-z", "-m", "--no-renames", "--diff-filter=d", "--relative", &range, "--"];
    let mut then = mine(git::git_names(root, &[&args[..], &look[..]].concat())?.iter().map(|p| p.trim_start_matches('\n').to_string()).collect());
    then.sort();
    then.dedup();
    Ok((!then.is_empty()).then(|| {
        format!(
            "a commit that is not pushed yet has private memory: {}. It was taken out later, but the older commit would be pushed too. Make the commits anew without it: `git reset --soft {up}`, then commit again",
            some(&then)
        )
    }))
}

/// For `check` and doctor: (errors, warnings).
pub(crate) fn problems(s: &Snapshot, ws: &Workspace) -> (Vec<String>, Vec<String>) {
    let (cfg, mut errors, mut warnings) = (&s.cfg, Vec::new(), Vec::new());
    let known = owners(cfg);
    for n in s.graph.nodes.iter() {
        match n.fields.get(FIELD) {
            v if says_so(v) && !known.contains(&n.id) => errors.push(format!(
                "{} {}: memory = \"private\" has no effect there. It works for a record in seogo.toml (`records = [...]`) of a type in memory.owner_types; until then nothing is written to its memory",
                n.ty, n.id
            )),
            Some(Value::String(v)) if !says_so(n.fields.get(FIELD)) && cfg.memory.as_ref().is_some_and(|m| m.owner_types.contains(&n.ty)) => {
                warnings.push(format!("{} {}: memory = {v:?} says nothing to seogo; \"private\" keeps its memory out of git", n.ty, n.id))
            }
            _ => {}
        }
    }
    if !known.is_empty() && git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok() {
        match in_index(&ws.root, cfg) {
            Ok(v) if v.is_empty() => {}
            Ok(v) => errors.push(format!(
                "{} file(s) with private memory are in git: {}. `git rm --cached <file>` takes one out and keeps it on this PC; commit that. Commits that were pushed before still have it",
                v.len(),
                some(&v)
            )),
            Err(e) => warnings.push(format!("whether private memory is in git cannot be told: {e}")),
        }
        warnings.extend(open_places(&ws.root, cfg));
    }
    (errors, warnings)
}

/// A warning for folders with private memory that no rule excludes.
pub(crate) fn open_places(root: &Path, cfg: &Config) -> Option<String> {
    let there: Vec<String> = places(cfg).into_iter().filter(|p| root.join(p).is_dir()).map(|p| format!("{p}/x.md")).collect();
    if there.is_empty() {
        return None;
    }
    match not_ignored(root, &there) {
        Ok(open) if open.is_empty() => None,
        Ok(open) => Some(format!(
            "no rule keeps private memory out of git: {}. `seogo commit` leaves it out, `git add -A` would not; the next `seogo commit` or private entry makes the rule again",
            open.iter().map(|f| f.trim_end_matches("x.md")).collect::<Vec<_>>().join(", ")
        )),
        Err(e) => Some(format!("whether git ignores private memory cannot be told: {e}")),
    }
}

/// Refuse a write to an owner that is meant to be private and is not.
pub(crate) fn refuse_unkept(cfg: &Config, n: &crate::graph::Node) -> Result<(), String> {
    if says_so(n.fields.get(FIELD)) && !is_owner(&owners(cfg), &n.id) {
        return Err(format!(
            "nothing was written: {} says memory = \"private\", but that works only for a record in seogo.toml (`records = [...]`), so its memory would go into git",
            n.id
        ));
    }
    Ok(())
}
