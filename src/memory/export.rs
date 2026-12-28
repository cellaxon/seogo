//! The committed copy of a memory store that git cannot merge (sqlite).
//!
//! [`Exported`] wraps such a store. Next to the database it keeps a folder of
//! plain entry files (`memory.db` -> `memory-export/<owner>/<id>.md`, the
//! Markdown backend's format), which is what git carries; the database is a
//! per-PC file that can be rebuilt from it. The wrapper knows the store only
//! through [`Backend`], so it does not depend on the engine.
//!
//! - **Out** ([`Backend::export`], called by `seogo commit` and `seogo sync`
//!   just before they commit): every accepted entry ([`Backend::accepted`])
//!   whose file is missing or differs is written, all files or none. An entry
//!   whose file already says the same leaves the file alone.
//! - **In** (when the store is opened and whenever the folder changed, e.g.
//!   after `git clone` or `git pull`): files that changed are taken into the
//!   store.
//!
//! An entry that differs on both sides is settled by [`settle`], which looks
//! at the version both sides last agreed on (kept per PC in
//! `.locks/<db>.export.json`). The later `updated` wins. If the other version
//! is a change that is nowhere else, it is kept as an archived entry with
//! `source: conflict-of:<id>`, and doctor, `check` and commit answers name it.
//! Nothing is ever deleted on either side because it is missing on the other.

use super::markdown::{self, MarkdownStore};
use super::{ACTIVE, ARCHIVED, Backend, Change, MemoryItem};
use crate::fail::{Fail, Kind};
use crate::private::Fence;
use crate::util;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Conflicts are shown this many days.
const SHOW_DAYS: i64 = 30;

/// How long taking files in waits for another process that exports.
const IMPORT_WAIT: Duration = Duration::from_secs(5);

/// The folder of the entry files of a database: `memory.db` ->
/// `memory-export`. It does not start with the database's full name, so an
/// ignore rule such as `memory.db*` does not match it.
pub fn dir_of(db: &str) -> String {
    let db = db.trim_end_matches('/');
    let (dir, name) = db.rsplit_once('/').map_or(("", db), |(d, n)| (d, n));
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let stem = if stem.is_empty() { "memory" } else { stem };
    if dir.is_empty() { format!("{stem}-export") } else { format!("{dir}/{stem}-export") }
}

/// A version of an entry both sides had.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    digest: String,
    updated: String,
}

impl Seen {
    fn of(m: &MemoryItem) -> Seen {
        Seen { digest: m.digest(), updated: m.updated.clone() }
    }
}

/// An entry that was changed on both sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub id: String,
    pub owner: String,
    /// "file" or "store": which version was kept.
    pub kept: String,
    /// The archived entry that holds the other version.
    pub copy: String,
    pub at: String,
}

/// Per-PC state (`.locks/<db>.export.json`).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct State {
    /// [`folder_signature`] of the last folder taken in.
    #[serde(default)]
    signature: String,
    #[serde(default)]
    base: BTreeMap<String, Seen>,
    #[serde(default)]
    conflicts: Vec<Conflict>,
    #[serde(default)]
    problems: Vec<String>,
}

/// What an export did (or, dry, would do).
#[derive(Debug, Default)]
pub struct Report {
    /// Files written, relative to the export folder.
    pub written: Vec<String>,
    /// Every file that says what the store says: file -> digest.
    pub current: BTreeMap<String, String>,
    /// Files that were gone although this PC had seen them; written again.
    pub restored: usize,
    pub conflicts: Vec<Conflict>,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

/// Conflicts of the last [`SHOW_DAYS`] days and files that could not be read.
#[derive(Debug, Default, Clone)]
pub struct Status {
    pub conflicts: Vec<Conflict>,
    pub problems: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    In { force: bool },
    Out { dry_run: bool },
}

/// A store with its committed copy (see the module docs).
pub struct Exported {
    inner: Box<dyn Backend>,
    dir: PathBuf,
    files: MarkdownStore,
    /// Private entries are in the store only: they are neither written to files
    /// nor taken from them.
    fence: Option<Fence>,
    state_path: PathBuf,
    /// The folder as this process last took it in, and what it found.
    seen: Mutex<(String, Status)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Names, times and sizes of the entry files ("" without a folder).
fn folder_signature(dir: &Path) -> String {
    fn list(d: &Path) -> Vec<(String, std::fs::DirEntry)> {
        let mut v: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().to_string(), e)).collect();
        v.retain(|(n, _)| !n.starts_with('.'));
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
    if !dir.is_dir() {
        return String::new();
    }
    let mut s = String::from("v1;");
    let mut add = |name: &str, e: &std::fs::DirEntry| {
        // the entry's own data: on Windows this opens no file
        if let Ok(m) = e.metadata() {
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            s.push_str(&format!("{name}:{t}:{};", m.len()));
        }
    };
    for (name, e) in list(dir) {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            for (f, e) in list(&e.path()) {
                add(&format!("{name}/{f}"), &e);
            }
        } else {
            add(&name, &e);
        }
    }
    crate::txn::sha256(s.as_bytes())
}

/// Which version of an entry is kept when store and file differ.
#[derive(Debug, PartialEq)]
struct Verdict {
    file_wins: bool,
    /// The other version is a change that exists nowhere else.
    conflict: bool,
}

/// `base`: the version both sides last agreed on, if known.
fn settle(store: &MemoryItem, file: &MemoryItem, base: Option<&Seen>) -> Verdict {
    // same `updated`: a hand-edited file, unless the file is the old version
    let file_wins = file.updated > store.updated || (file.updated == store.updated && base.is_none_or(|b| b.digest != file.digest()));
    let (kept, other) = if file_wins { (file, store) } else { (store, file) };
    // an older version: an old branch is checked out, or an old database restored
    let history = base.is_some_and(|b| b.digest == other.digest() || other.updated < b.updated);
    // only the status went on: what the kept version was made from
    let same_fact = other.status == ACTIVE && (&other.text, &other.tags, &other.date, &other.expires) == (&kept.text, &kept.tags, &kept.date, &kept.expires);
    Verdict { file_wins, conflict: !history && !same_fact }
}

/// The version that was not kept, as an archived entry of its own. The same
/// two versions give the same entry on every PC.
fn conflict_copy(kept: &MemoryItem, other: &MemoryItem) -> MemoryItem {
    let was = if other.reason.is_empty() { other.status.clone() } else { format!("{}: {}", other.status, other.reason) };
    MemoryItem {
        id: format!("{}-c{}", other.id, &other.digest()[..8]),
        status: ARCHIVED.into(),
        source: format!("conflict-of:{}", other.id),
        reason: format!("{} was changed in two places; this version ({was}) was not kept, the one updated {} was", other.id, kept.updated),
        ..other.clone()
    }
}

impl Exported {
    /// Wrap the store `inner` whose database is at `db`. `fresh`: the
    /// database was just created, so whatever this PC remembers about the
    /// folder does not count. Files that are new to the store are taken in.
    pub fn open(inner: Box<dyn Backend>, db: &Path, owner_type: Option<String>, fresh: bool) -> Result<Exported, String> {
        Self::fenced(inner, db, owner_type, fresh, None)
    }

    /// [`Exported::open`] for a workspace that may have private memory.
    pub(crate) fn fenced(inner: Box<dyn Backend>, db: &Path, owner_type: Option<String>, fresh: bool, fence: Option<Fence>) -> Result<Exported, String> {
        let name = db.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let dir = db.with_file_name(dir_of(&name));
        let files = MarkdownStore::open_typed(&dir, "Active", "Archived", owner_type)?;
        let state_path = super::sqlite_mem::state_dir(db).join(format!("{name}.export.json"));
        let x = Exported { inner, dir, files, fence, state_path, seen: Mutex::new(Default::default()) };
        let force = fresh || {
            // a database put in place of the one the state describes
            let base = x.load_state().base;
            !base.is_empty() && {
                let have: HashSet<String> = x.inner.all()?.into_iter().map(|m| m.id).collect();
                base.keys().any(|id| !have.contains(id))
            }
        };
        x.take_in(force);
        Ok(x)
    }

    fn load_state(&self) -> State {
        std::fs::read_to_string(&self.state_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save_state(&self, s: &State) -> Result<(), String> {
        util::replace_file(&self.state_path, serde_json::to_string(s).map_err(|e| e.to_string())?.as_bytes())
    }

    /// One process at a time reads or writes the folder.
    fn lock(&self, wait: Duration) -> Result<crate::txn::Locked, String> {
        if let Some(d) = self.state_path.parent() {
            super::lock_dir(d)?;
        }
        Ok(crate::txn::lock_file(&self.state_path.with_extension("lock"), wait)?)
    }

    /// Take changed files into the store. A failure is kept for `check` and
    /// doctor and tried again at the next look: the store stays readable.
    fn take_in(&self, force: bool) {
        let signature = folder_signature(&self.dir);
        if signature.is_empty() || (!force && lock(&self.seen).0 == signature) {
            return;
        }
        // a write that only looks leaves itself time when another process has
        // the folder; the next look takes it in
        let left = crate::accept::look_until(0.5).filter(|_| !force).map(|t| t.saturating_duration_since(std::time::Instant::now()));
        let wait = left.map_or(IMPORT_WAIT, |t| t.min(IMPORT_WAIT));
        let taken = crate::accept::aside(|| crate::calllog::phase("memory.import", || self.reconcile(Mode::In { force }, wait)));
        if let Err(e) = taken {
            eprintln!("seogo: memory export folder: {e}");
            lock(&self.seen).1.problems = vec![format!("could not read {}: {e}", util::display_path(&self.dir))];
        }
    }

    /// The entry as its file gives it back, or why it cannot be a file.
    fn as_file(&self, m: &MemoryItem) -> Result<MemoryItem, String> {
        super::safe_owner(&m.owner)?;
        super::safe_owner(&m.id).map_err(|_| format!("invalid memory id {:?}", m.id))?;
        let back = markdown::parse_item(&self.files.render_item(m))?;
        // only line ends and blanks at the end of the text may differ
        let trimmed = |m: &MemoryItem| MemoryItem { text: util::normalize_newlines(&m.text).trim_end().to_string(), ..m.clone() };
        if trimmed(&back) == trimmed(m) { Ok(back) } else { Err("a file cannot hold it unchanged".into()) }
    }

    fn reconcile(&self, mode: Mode, wait: Duration) -> Result<Report, String> {
        let mut settled = Vec::new();
        let mut done = self.reconcile_once(mode, wait, &mut settled);
        // an entry was changed while it was compared: compare again
        for _ in 0..3 {
            if !done.as_ref().is_err_and(|e| matches!(e.kind, Kind::Conflict | Kind::Exists)) {
                break;
            }
            done = self.reconcile_once(mode, wait, &mut settled);
        }
        let mut r = done?;
        settled.append(&mut r.conflicts);
        Ok(Report { conflicts: settled, ..r })
    }

    /// `settled` gets the conflicts of owners that were taken in before another
    /// one failed: the next try does not find them again.
    fn reconcile_once(&self, mode: Mode, wait: Duration, settled: &mut Vec<Conflict>) -> Result<Report, Fail> {
        let _lock = self.lock(wait)?;
        let dry_run = mode == Mode::Out { dry_run: true };
        // taken before the files are read, so a later change is seen again
        let signature = folder_signature(&self.dir);
        let mut state = self.load_state();
        if mode == (Mode::In { force: false }) && state.signature == signature {
            // another process took this folder in; the store has it
            self.remember(&signature, &state);
            return Ok(Report::default());
        }
        // the rows a change is written over. Read before `accepted`, which adds
        // what a server has not written yet, so a row changed since is noticed
        self.inner.flush()?;
        let under: HashMap<String, MemoryItem> = self.inner.all()?.into_iter().map(|m| (m.id.clone(), m)).collect();
        let (mut rows, notes) = self.inner.accepted()?;
        let private = |m: &MemoryItem| self.fence.as_ref().is_some_and(|f| f.has(&m.owner));
        rows.retain(|m| !private(m));
        let mut report = Report { notes, ..Default::default() };
        let mut store: BTreeMap<String, MemoryItem> = rows.into_iter().map(|m| (m.id.clone(), m)).collect();
        let (mut files, mut problems) = self.files.scan();
        files.retain(|m| !private(m));
        // an id in two files: neither is taken, neither is written
        let mut count: HashMap<String, usize> = HashMap::new();
        for m in &files {
            *count.entry(m.id.clone()).or_default() += 1;
        }
        let mut files: BTreeMap<String, MemoryItem> = files.into_iter().filter(|m| count[&m.id] == 1).map(|m| (m.id.clone(), m)).collect();
        let mut skip: HashSet<String> = count.into_iter().filter(|(_, n)| *n > 1).map(|(id, _)| id).collect();

        // in: what the files changed
        let mut take: BTreeMap<String, Vec<MemoryItem>> = BTreeMap::new();
        for (id, f) in &files {
            let Some(s) = store.get(id) else {
                take.entry(f.owner.clone()).or_default().push(f.clone());
                continue;
            };
            let Ok(s) = self.as_file(s) else { continue };
            if &s == f {
                continue;
            }
            if s.owner != f.owner {
                problems.push(format!("{}/{id}.md: the store has this entry under owner {}; left as it is", f.owner, s.owner));
                skip.insert(id.clone());
                continue;
            }
            let v = settle(&s, f, state.base.get(id));
            let (kept, other) = if v.file_wins { (f, &s) } else { (&s, f) };
            if v.file_wins {
                take.entry(f.owner.clone()).or_default().push(f.clone());
            }
            if v.conflict {
                let copy = conflict_copy(kept, other);
                report.conflicts.push(Conflict {
                    id: id.clone(),
                    owner: f.owner.clone(),
                    kept: if v.file_wins { "file" } else { "store" }.into(),
                    copy: copy.id.clone(),
                    at: util::now_rfc3339(),
                });
                if !store.contains_key(&copy.id) && !files.contains_key(&copy.id) {
                    take.entry(copy.owner.clone()).or_default().push(copy);
                }
            }
        }
        for id in &skip {
            files.remove(id);
        }
        crate::txn::fault::run("memory_import");
        let mut done: Vec<String> = Vec::new();
        for (owner, items) in take {
            if !dry_run {
                let mut changes = Vec::new();
                for m in &items {
                    // `old` is the row of before the comparison, not the one of now: a
                    // change since then must not be overwritten
                    match under.get(&m.id) {
                        None => changes.push(Change::Insert(m.clone())),
                        Some(old) => changes.push(Change::Replace { item: m.clone(), old: Box::new(old.clone()) }),
                    }
                }
                if let Err(e) = self.inner.apply(&owner, &changes) {
                    report.conflicts.retain(|c| done.contains(&c.owner));
                    state.conflicts.extend(report.conflicts.iter().cloned());
                    settled.append(&mut report.conflicts);
                    self.save_state(&state)?;
                    return Err(e);
                }
                done.push(owner);
            }
            store.extend(items.into_iter().map(|m| (m.id.clone(), m)));
        }
        if !dry_run {
            self.inner.flush()?;
        }
        let known: HashSet<String> = state.base.keys().cloned().collect();
        state.base.extend(files.iter().map(|(id, f)| (id.clone(), Seen::of(f))));
        state.conflicts.extend(report.conflicts.iter().cloned());

        // out: what the store has and the files do not
        if let Mode::Out { .. } = mode {
            if !dry_run {
                self.files.sweep_staged();
            }
            let mut out: Vec<(MemoryItem, Option<MemoryItem>)> = Vec::new();
            for (id, m) in &store {
                if skip.contains(id) {
                    continue;
                }
                let rel = format!("{}/{id}.md", m.owner);
                let want = match self.as_file(m) {
                    Ok(w) => w,
                    Err(e) => {
                        problems.push(format!("{rel}: not exported: {e}"));
                        continue;
                    }
                };
                let have = files.get(id);
                if have != Some(&want) {
                    // a file that is there but was not read (reported by the
                    // scan, e.g. with conflict markers) is a person's to fix
                    if have.is_none() && self.dir.join(&m.owner).join(format!("{id}.md")).exists() {
                        continue;
                    }
                    report.restored += usize::from(have.is_none() && known.contains(id));
                    report.written.push(rel.clone());
                    out.push((m.clone(), have.cloned()));
                }
                report.current.insert(rel, want.digest());
                state.base.insert(id.clone(), Seen::of(&want));
            }
            if !dry_run {
                self.files.put(&out)?;
            }
        }
        report.problems = problems.clone();
        if !dry_run {
            // after an export the next look reads the folder once more, so an
            // edit made during it is not missed
            state.signature = if matches!(mode, Mode::In { .. }) { signature.clone() } else { String::new() };
            state.problems = problems;
            let since = util::rfc3339_days_ago(SHOW_DAYS);
            state.conflicts.retain(|c| c.at > since);
            if !(state.base.is_empty() && !self.state_path.exists()) {
                self.save_state(&state)?;
            }
            self.remember(&state.signature, &state);
        }
        Ok(report)
    }

    fn remember(&self, signature: &str, s: &State) {
        *lock(&self.seen) = (signature.to_string(), Status { conflicts: s.conflicts.clone(), problems: s.problems.clone() });
    }

    /// The digest of an entry file's content, as [`Report::current`] has it.
    pub fn digest_of(data: &[u8]) -> Option<String> {
        markdown::parse_item(std::str::from_utf8(data).ok()?).ok().map(|m| m.digest())
    }
}

impl Report {
    pub fn to_json(&self) -> Value {
        let mut v = json!({"entries": self.current.len(), "written": self.written.len()});
        if self.restored > 0 {
            v["restored"] = json!(self.restored);
        }
        for (k, x) in [("conflicts", json!(self.conflicts)), ("problems", json!(self.problems)), ("notes", json!(self.notes))] {
            if x.as_array().is_some_and(|a| !a.is_empty()) {
                v[k] = x;
            }
        }
        v
    }
}

impl Conflict {
    /// One line for a person.
    pub fn describe(&self) -> String {
        format!(
            "memory {} (owner {}) was changed on this computer and in git; kept the later version (from the {}), the other one is archived as {}",
            self.id,
            self.owner,
            if self.kept == "file" { "exported file" } else { "database" },
            self.copy
        )
    }
}

impl Backend for Exported {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn location(&self) -> &Path {
        self.inner.location()
    }
    fn all(&self) -> Result<Vec<MemoryItem>, String> {
        self.inner.all()
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        self.inner.get(id)
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), Fail> {
        if let Some(f) = &self.fence {
            f.before_write(owner, changes.iter().map(Change::id))?;
        }
        self.inner.apply(owner, changes)
    }
    fn purge(&self, owner: &str, ids: &[String]) -> Result<Vec<String>, String> {
        let _lock = self.lock(crate::txn::LOCK_TIMEOUT)?;
        // files from before the owner was private
        let mut left = if self.dir.join(owner).is_dir() { self.files.purge(owner, ids)? } else { Vec::new() };
        let mut state = self.load_state();
        state.base.retain(|id, _| !ids.contains(id));
        state.conflicts.retain(|c| !ids.contains(&c.id));
        if self.state_path.exists() {
            self.save_state(&state)?;
        }
        left.extend(self.inner.purge(owner, ids)?);
        Ok(left)
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        self.inner.replace_all(items)
    }
    fn signature(&self) -> String {
        self.take_in(false);
        self.inner.signature()
    }
    fn problems(&self) -> Vec<String> {
        let mut v = self.inner.problems();
        let name = self.dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        v.extend(lock(&self.seen).1.problems.iter().map(|p| format!("{name}: {p}")));
        v
    }
    fn upgrade(&self, dry_run: bool) -> Result<Value, String> {
        self.inner.upgrade(dry_run)
    }
    fn candidates(&self, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
        self.inner.candidates(terms, owner)
    }
    fn sync_status(&self) -> Option<Value> {
        self.inner.sync_status()
    }
    fn flush(&self) -> Result<(), String> {
        self.inner.flush()
    }
    fn accepted(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        self.inner.accepted()
    }
    fn export(&self, dry_run: bool) -> Result<Option<Report>, String> {
        crate::calllog::phase("memory.export", || self.reconcile(Mode::Out { dry_run }, crate::txn::LOCK_TIMEOUT)).map(Some)
    }
    fn export_status(&self) -> Option<Status> {
        Some(lock(&self.seen).1.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, status: &str, updated: &str) -> MemoryItem {
        MemoryItem {
            id: "a".into(),
            owner: "p".into(),
            text: text.into(),
            tags: vec![],
            date: "2026-01-01".into(),
            created: "t0".into(),
            updated: updated.into(),
            status: status.into(),
            source: String::new(),
            reason: String::new(),
            expires: String::new(),
        }
    }

    #[test]
    fn the_later_version_wins_and_only_a_unique_change_is_a_conflict() {
        let v1 = item("one", ACTIVE, "t1");
        let v2 = item("two", ACTIVE, "t2");
        let v3 = item("three", ACTIVE, "t3");
        let base = |m: &MemoryItem| Some(Seen::of(m));
        let is = |s: &MemoryItem, f: &MemoryItem, b: Option<Seen>, file_wins, conflict| {
            assert_eq!(settle(s, f, b.as_ref()), Verdict { file_wins, conflict }, "store {} file {}", s.text, f.text);
        };
        // one side changed
        is(&v1, &v2, base(&v1), true, false);
        is(&v2, &v1, base(&v1), false, false);
        // both changed
        is(&v2, &v3, base(&v1), true, true);
        is(&v3, &v2, base(&v1), false, true);
        // an old branch checked out, an old database restored
        is(&v2, &v1, base(&v2), false, false);
        is(&v1, &v2, base(&v2), true, false);
        is(&v3, &v1, base(&v2), false, false);
        // a file edited by hand keeps its `updated`
        is(&v1, &item("one!", ACTIVE, "t1"), base(&v1), true, false);
        // nothing known: different facts are a conflict, a status change is not
        is(&v1, &v2, None, true, true);
        is(&v1, &item("one", ARCHIVED, "t2"), None, true, false);
        is(&item("one", ARCHIVED, "t2"), &v1, None, false, false);
    }

    #[test]
    fn the_folder_is_next_to_the_database() {
        assert_eq!(dir_of("memory.db"), "memory-export");
        assert_eq!(dir_of("data/mem.v2.db"), "data/mem.v2-export");
        assert_eq!(dir_of("store"), "store-export");
    }
}
