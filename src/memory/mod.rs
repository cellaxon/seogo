//! Memory store: small, dated, one-fact entries owned by graph nodes.
//!
//! Two interchangeable backends hold the data (`markdown` and `sqlite`).
//! Policy (validation, append-only updates, archiving) lives in
//! [`MemoryService`] so both backends behave the same.

pub mod export;
mod loose;
pub mod markdown;
pub mod sqlite;
pub mod sqlite_mem;

use crate::fail::{Fail, Kind};
use crate::txn::Locked;
use crate::util;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::path::{Path, PathBuf};

pub const ACTIVE: &str = "active";
pub const ARCHIVED: &str = "archived";

/// One memory entry. Field order is the canonical serialisation order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub owner: String,
    /// The fact. May contain newlines (kept verbatim).
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Date of the fact (YYYY-MM-DD) or "" when undated.
    #[serde(default)]
    pub date: String,
    pub created: String,
    pub updated: String,
    pub status: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub reason: String,
    /// Optional expiry date (YYYY-MM-DD) for temporary facts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expires: String,
}

impl MemoryItem {
    pub fn to_fields(&self) -> Vec<(String, Value)> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m.into_iter().collect(),
            _ => Vec::new(),
        }
    }
    /// Stable content hash used by migrate verification.
    pub fn digest(&self) -> String {
        format!("{:016x}", util::fnv64(serde_json::to_string(self).unwrap_or_default().as_bytes()))
    }
    /// The text a search looks through.
    fn searched(&self) -> String {
        format!("{}\n{}", self.text, self.tags.join(" ")).to_lowercase()
    }
    /// Canonical ordering inside an owner: date, created, id.
    pub fn sort_key(&self) -> (String, String, String) {
        (self.date.clone(), self.created.clone(), self.id.clone())
    }
}

/// A change applied atomically to one owner's entries.
#[derive(Debug, Clone)]
pub enum Change {
    Insert(MemoryItem),
    /// Replace the entry with the same id; fails if it is not `old` any more
    /// (someone else changed it).
    Replace {
        item: MemoryItem,
        old: Box<MemoryItem>,
    },
}

impl Change {
    /// The entry it is about.
    pub fn id(&self) -> &str {
        match self {
            Change::Insert(m) | Change::Replace { item: m, .. } => &m.id,
        }
    }
}

pub trait Backend: Send + Sync {
    fn kind(&self) -> &'static str;
    fn location(&self) -> &Path;
    fn all(&self) -> Result<Vec<MemoryItem>, String>;
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String>;
    /// The entries of one owner (a write looks only at these).
    fn of_owner(&self, owner: &str) -> Result<Vec<MemoryItem>, String> {
        Ok(self.all()?.into_iter().filter(|m| m.owner == owner).collect())
    }
    /// What [`Backend::apply`] would do to the files of the workspace, to have it
    /// accepted now and done later ([`crate::saver`]). None: this store does not
    /// keep its entries in such files.
    fn plan(&self, _owner: &str, _changes: &[Change]) -> Result<Option<Vec<crate::accept_log::FileOp>>, String> {
        Ok(None)
    }
    /// Apply changes for one owner atomically.
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), Fail>;
    /// Replace the whole store content (used by migrate --force/--merge).
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String>;
    /// Delete these entries of one owner for good, with everything the store kept of
    /// them. The answer names what could not be cleaned.
    fn purge(&self, _owner: &str, _ids: &[String]) -> Result<Vec<String>, String> {
        Err(format!("the {} backend deletes nothing", self.kind()))
    }
    /// Cheap change detector for cache invalidation.
    fn signature(&self) -> String;
    /// Stored entries that could not be read (reported, never fatal).
    fn problems(&self) -> Vec<String> {
        Vec::new()
    }
    /// Every entry and the entries that could not be read, from one read of
    /// the store (so the two always describe the same state).
    fn all_checked(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        Ok((self.all()?, self.problems()))
    }
    /// Convert an older storage layout in place (Markdown only).
    fn upgrade(&self, _dry_run: bool) -> Result<Value, String> {
        Err(format!("the {} backend has nothing to upgrade", self.kind()))
    }
    /// Candidate entries for a search (backends may prefilter; the service
    /// applies the final, backend-independent match).
    fn candidates(&self, terms: &[String], owner: Option<&str>) -> Result<Vec<MemoryItem>, String> {
        let _ = terms;
        Ok(self.all()?.into_iter().filter(|m| owner.is_none_or(|o| m.owner == o)).collect())
    }
    /// Sync state of a store that writes to its file later (pending writes,
    /// last write to the file, conflicts); None when every write goes
    /// straight to the store.
    fn sync_status(&self) -> Option<Value> {
        None
    }
    /// Write pending changes to the store now (server shutdown).
    fn flush(&self) -> Result<(), String> {
        Ok(())
    }
    /// Every entry any process has accepted: what this process still holds
    /// is written first, then changes other processes (or ended servers)
    /// hold for this store are added without writing them. Also returns a
    /// note for each process whose changes could not be read.
    fn accepted(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        self.flush()?;
        Ok((self.all()?, Vec::new()))
    }
    /// Bring the committed copy of a store that git cannot merge up to date
    /// ([`export::Exported`]); None for stores whose own files are committed.
    fn export(&self, _dry_run: bool) -> Result<Option<export::Report>, String> {
        Ok(None)
    }
    /// Conflicts and unreadable files of that copy, for answers and checks.
    fn export_status(&self) -> Option<export::Status> {
        None
    }
}

/// Open a backend from "markdown:<dir>" / "sqlite:<file>" or from parts.
pub fn open(kind: &str, path: &Path) -> Result<Box<dyn Backend>, String> {
    open_with(kind, path, "Active", "Archived")
}

pub fn open_with(kind: &str, path: &Path, active: &str, archived: &str) -> Result<Box<dyn Backend>, String> {
    open_typed(kind, path, active, archived, None)
}

/// Like `open_with`; `owner_type` is written into Markdown entries as `<type>:<id>`.
pub fn open_typed(kind: &str, path: &Path, active: &str, archived: &str, owner_type: Option<String>) -> Result<Box<dyn Backend>, String> {
    match kind {
        "markdown" => Ok(Box::new(markdown::MarkdownStore::open_typed(path, active, archived, owner_type)?)),
        "sqlite" => Ok(Box::new(sqlite::SqliteStore::open(path)?)),
        other => Err(format!("unknown memory backend {other}")),
    }
}

pub fn parse_spec(spec: &str) -> Result<(String, PathBuf), String> {
    let (k, p) = spec.split_once(':').ok_or("expected <backend>:<path>, e.g. markdown:./memory or sqlite:./memory.db")?;
    // the path may itself contain a drive-letter colon
    if !matches!(k, "markdown" | "sqlite") {
        return Err(format!("unknown backend {k}"));
    }
    Ok((k.to_string(), PathBuf::from(p)))
}

/// Path components after resolving `.` and `..` lexically (lowercased, no prefix/root).
fn normal_parts(p: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            std::path::Component::Normal(x) => out.push(x.to_string_lossy().to_lowercase()),
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// Refuse locations listed in `settings.protected_paths` (folders owned by
/// other tools). Relative entries match whole path segments anywhere
/// (".tool/state" matches ".../.tool/state/..." but not ".tool/statement");
/// absolute entries match as a prefix. `..` is resolved first, and an
/// existing path is also checked after resolving symlinks.
pub fn guard_location(path: &Path, protected: &[String]) -> Result<(), String> {
    let mut candidates = vec![normal_parts(path)];
    if let Ok(c) = path.canonicalize() {
        candidates.push(normal_parts(&c));
    }
    for p in protected {
        let expanded = crate::perms::expand(p).replace('\\', "/");
        let pp = Path::new(&expanded);
        let seg = normal_parts(pp);
        if seg.is_empty() {
            continue;
        }
        let hit = candidates.iter().any(|parts| if pp.is_absolute() { parts.starts_with(&seg) } else { parts.windows(seg.len()).any(|w| w == seg.as_slice()) });
        if hit {
            return Err(format!("memory store may not live inside protected path {p}"));
        }
    }
    Ok(())
}

/// Lock file that running servers hold (shared) and migrate takes (exclusive).
/// Locks live in a `.locks` folder that git ignores by itself (see
/// [`lock_dir`]), so they never show up as changes in the workspace.
pub fn presence_lock_path(kind: &str, path: &Path) -> PathBuf {
    match kind {
        "markdown" => path.join(".locks").join("server.lock"),
        _ => {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "memory".into());
            path.parent().unwrap_or(Path::new(".")).join(".locks").join(format!("{name}.server.lock"))
        }
    }
}

/// Create a lock folder with a `.gitignore` of `*`: git then ignores the
/// folder's content, the `.gitignore` included, without any change to the
/// workspace's own ignore files.
pub fn lock_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let gi = dir.join(".gitignore");
    if !gi.exists() {
        std::fs::write(&gi, "*\n").map_err(|e| format!("{}: {e}", gi.display()))?;
    }
    Ok(())
}

fn open_lock(path: &Path) -> Result<File, String> {
    if let Some(d) = path.parent() {
        lock_dir(d)?;
    }
    std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Held by a running server for its lifetime.
pub fn hold_presence(kind: &str, path: &Path) -> Result<Locked, String> {
    let f = open_lock(&presence_lock_path(kind, path))?;
    let p = presence_lock_path(kind, path);
    let start = std::time::Instant::now();
    loop {
        match f.try_lock_shared() {
            Ok(()) => return Ok(Locked::of(f)),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < crate::txn::LOCK_TIMEOUT => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(std::fs::TryLockError::WouldBlock) => return Err(format!("timed out waiting for presence lock {} (a migration is running)", p.display())),
            Err(std::fs::TryLockError::Error(e)) => return Err(format!("presence lock {}: {e}", p.display())),
        }
    }
}

/// Taken by migrate; fails if any server holds the store.
pub fn exclusive_presence(kind: &str, path: &Path) -> Result<Locked, String> {
    let f = open_lock(&presence_lock_path(kind, path))?;
    match f.try_lock() {
        Ok(()) => Ok(Locked::of(f)),
        Err(_) => Err(format!("{kind}:{} is in use by a running server; stop it first", path.display())),
    }
}

/// Backend-independent search: every term must occur (case-insensitive)
/// in the text or the tags.
pub fn matches_terms(m: &MemoryItem, terms: &[String]) -> bool {
    let hay = m.searched();
    terms.iter().all(|t| hay.contains(t.as_str()))
}

pub fn split_terms(text: &str) -> Vec<String> {
    text.split_whitespace().map(|t| t.to_lowercase()).collect()
}

/// Write policy shared by both backends.
pub struct MemoryService {
    pub backend: Box<dyn Backend>,
    pub read_only: bool,
    pub update_mode: String,
    pub allowed_tags: Vec<String>,
    pub max_chars: usize,
    pub utc_offset_hours: i32,
    /// Owners whose entries stay on this PC ([`crate::private`]).
    pub private: Vec<String>,
    _presence: Option<Locked>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ListFilter {
    /// "active" (default), "archived" or "all".
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    /// Only entries dated on/after this YYYY-MM-DD.
    #[serde(default)]
    pub since: Option<String>,
}

impl MemoryService {
    pub fn new(backend: Box<dyn Backend>, cfg: &crate::config::MemoryConfig, utc_offset_hours: i32, hold: bool) -> Result<Self, String> {
        let presence = if hold { Some(hold_presence(backend.kind(), backend.location())?) } else { None };
        Ok(Self::with_presence(backend, cfg, utc_offset_hours, presence))
    }

    /// Like `new`, with a presence lock taken before the backend was opened.
    pub fn with_presence(backend: Box<dyn Backend>, cfg: &crate::config::MemoryConfig, utc_offset_hours: i32, presence: Option<Locked>) -> Self {
        MemoryService {
            backend,
            read_only: cfg.read_only,
            update_mode: cfg.update_mode.clone(),
            allowed_tags: cfg.allowed_tags.clone(),
            max_chars: cfg.max_chars,
            utc_offset_hours,
            private: Vec::new(),
            _presence: presence,
        }
    }

    fn writable(&self) -> Result<(), String> {
        if self.read_only { Err("memory store is read-only (set memory.read_only = false to allow writes)".into()) } else { Ok(()) }
    }

    fn check_text(&self, text: &str) -> Result<String, String> {
        let t = util::normalize_newlines(text).trim().to_string();
        if t.contains("<!-- seogo") {
            return Err("text may not contain a seogo metadata comment".into());
        }
        if t.is_empty() {
            return Err("text is empty".into());
        }
        if t.chars().count() > self.max_chars {
            return Err(format!("text longer than {} characters", self.max_chars));
        }
        Ok(t)
    }

    fn check_tags(&self, tags: &[String]) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for t in tags {
            let t = t.trim().to_string();
            if t.is_empty() || t.contains([',', '\n']) {
                return Err(format!("invalid tag {t:?}"));
            }
            if !self.allowed_tags.is_empty() && !self.allowed_tags.contains(&t) {
                return Err(format!("tag {t} not allowed (allowed: {})", self.allowed_tags.join(", ")));
            }
            if !out.contains(&t) {
                out.push(t);
            }
        }
        Ok(out)
    }

    /// A new entry id: a ULID (unique across PCs, sorts by time). Older ids
    /// (`m<date>-<hex>`) stay valid.
    pub fn new_id(&self) -> String {
        util::ulid()
    }

    pub fn add(&self, owner: &str, text: &str, tags: &[String], date: Option<&str>, source: &str) -> Result<MemoryItem, String> {
        let item = self.plan_add(owner, text, tags, date, None, source)?;
        self.backend.apply(owner, &[Change::Insert(item.clone())])?;
        Ok(item)
    }

    /// Validate everything an add needs (writable store, text, tags, dates)
    /// and return the entry that would be stored. Dry runs stop here.
    pub fn plan_add(&self, owner: &str, text: &str, tags: &[String], date: Option<&str>, expires: Option<&str>, source: &str) -> Result<MemoryItem, String> {
        self.writable()?;
        safe_owner(owner)?;
        let text = self.check_text(text)?;
        let tags = self.check_tags(tags)?;
        let date = match date {
            Some(d) if !d.is_empty() => {
                if !util::is_date(d) {
                    return Err(format!("date must be YYYY-MM-DD, got {d}"));
                }
                d.to_string()
            }
            _ => util::today(self.utc_offset_hours),
        };
        let now = util::now_rfc3339();
        let item = MemoryItem {
            id: self.new_id(),
            owner: owner.to_string(),
            text,
            tags,
            date,
            created: now.clone(),
            updated: now,
            status: ACTIVE.into(),
            source: source.to_string(),
            reason: String::new(),
            expires: match expires.filter(|x| !x.is_empty()) {
                Some(x) if util::is_date(x) => x.to_string(),
                Some(x) => return Err(format!("expires must be YYYY-MM-DD, got {x}")),
                None => String::new(),
            },
        };
        Ok(item)
    }

    /// The lock folder of the store.
    pub(crate) fn locks(&self) -> PathBuf {
        let at = self.backend.location();
        if self.backend.kind() == "markdown" { at.join(".locks") } else { sqlite_mem::state_dir(at) }
    }

    /// Held while an add looks for a duplicate and writes, so two adds of
    /// one owner (a call that timed out at the client but still runs, and
    /// its retry in another process) cannot both miss each other.
    pub fn add_lock(&self, owner: &str) -> Result<Locked, String> {
        safe_owner(owner)?;
        let dir = self.locks();
        lock_dir(&dir)?;
        crate::accept::lock_file(&dir.join(format!("{owner}.add.lock")))
    }

    /// Store a planned entry in one write.
    pub fn insert(&self, item: &MemoryItem) -> Result<(), String> {
        self.writable()?;
        Ok(self.backend.apply(&item.owner, &[Change::Insert(item.clone())])?)
    }

    fn existing(&self, id: &str) -> Result<MemoryItem, String> {
        let m = self.backend.get(id)?.ok_or_else(|| format!("memory {id} not found"))?;
        if m.status != ACTIVE {
            return Err(format!("memory {id} is {}", m.status));
        }
        Ok(m)
    }

    /// The time of a change to `old`. A sqlite store is merged with its
    /// exported files by `updated`, so a change is always later than the entry
    /// it replaces, also when that came from a PC whose clock is ahead.
    fn now_after(&self, old: &MemoryItem) -> String {
        let now = util::now_rfc3339();
        if self.backend.kind() == "markdown" || now > old.updated { now } else { util::just_after(&old.updated).unwrap_or(now) }
    }

    /// Returns (current entry, archived previous entry if append mode).
    pub fn update(&self, id: &str, text: &str) -> Result<(MemoryItem, Option<MemoryItem>), String> {
        self.update_opt(id, text, false)
    }

    /// `dry_run`: validate and return the result without writing.
    pub fn update_opt(&self, id: &str, text: &str, dry_run: bool) -> Result<(MemoryItem, Option<MemoryItem>), String> {
        let (new, old, changes) = self.plan_update(id, text)?;
        if !dry_run {
            self.backend.apply(&new.owner, &changes)?;
        }
        Ok((new, old))
    }

    /// (the entry, the archived one before it, the changes that make them)
    pub fn plan_update(&self, id: &str, text: &str) -> Result<(MemoryItem, Option<MemoryItem>, Vec<Change>), String> {
        self.writable()?;
        let text = self.check_text(text)?;
        let old = self.existing(id)?;
        let now = self.now_after(&old);
        // (of a private entry no older text is kept as an entry)
        if self.update_mode == "replace" || crate::private::is_owner(&self.private, &old.owner) {
            let mut item = old.clone();
            item.text = text;
            item.updated = now;
            let change = Change::Replace { item: item.clone(), old: Box::new(old) };
            return Ok((item, None, vec![change]));
        }
        let new = MemoryItem {
            id: self.new_id(),
            text,
            created: now.clone(),
            updated: now.clone(),
            source: format!("update-of:{}", old.id),
            reason: String::new(),
            date: util::today(self.utc_offset_hours),
            ..old.clone()
        };
        let mut archived = old.clone();
        archived.status = ARCHIVED.into();
        archived.reason = format!("superseded by {}", new.id);
        archived.updated = now;
        let changes = vec![Change::Replace { item: archived.clone(), old: Box::new(old) }, Change::Insert(new.clone())];
        Ok((new, Some(archived), changes))
    }

    /// Give an entry the text and the rest it had in `as_was` again.
    pub(crate) fn plan_back(&self, id: &str, as_was: &MemoryItem) -> Result<Change, String> {
        self.writable()?;
        let old = self.existing(id)?;
        let item = MemoryItem { updated: self.now_after(&old), id: old.id.clone(), owner: old.owner.clone(), created: old.created.clone(), ..as_was.clone() };
        Ok(Change::Replace { item, old: Box::new(old) })
    }

    /// Archive (never delete) an entry.
    pub fn forget(&self, id: &str, reason: &str) -> Result<MemoryItem, String> {
        self.forget_opt(id, reason, false)
    }

    /// `dry_run`: validate and return the archived entry without writing.
    pub fn forget_opt(&self, id: &str, reason: &str, dry_run: bool) -> Result<MemoryItem, String> {
        let (item, change) = self.plan_forget(id, reason)?;
        if !dry_run {
            self.backend.apply(&item.owner, &[change])?;
        }
        Ok(item)
    }

    /// (the entry as it is when archived, the change that makes it)
    pub fn plan_forget(&self, id: &str, reason: &str) -> Result<(MemoryItem, Change), String> {
        self.writable()?;
        let reason = reason.trim();
        if reason.is_empty() || reason.contains('\n') {
            return Err("reason must be a non-empty single line".into());
        }
        let old = self.existing(id)?;
        let mut item = old.clone();
        item.status = ARCHIVED.into();
        item.reason = reason.to_string();
        item.updated = self.now_after(&old);
        let change = Change::Replace { item: item.clone(), old: Box::new(old) };
        Ok((item, change))
    }

    /// Whether a list or a search for this owner, or for all, may return it: a
    /// private entry only for its owner.
    fn shows(&self, m: &MemoryItem, owner: Option<&str>) -> bool {
        owner.map_or_else(|| !crate::private::is_owner(&self.private, &m.owner), |o| m.owner == o)
    }

    /// Whether there are private entries in use.
    pub fn has_private(&self) -> Result<bool, String> {
        for o in &self.private {
            if self.backend.candidates(&[], Some(o))?.iter().any(|m| m.owner == *o && m.status == ACTIVE) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn list(&self, owner: Option<&str>, f: &ListFilter) -> Result<Vec<MemoryItem>, String> {
        let status = f.status.clone().unwrap_or_else(|| ACTIVE.into());
        let mut items: Vec<MemoryItem> = self
            .backend
            .all()?
            .into_iter()
            .filter(|m| self.shows(m, owner))
            .filter(|m| status == "all" || m.status == status)
            .filter(|m| f.tag.as_ref().is_none_or(|t| m.tags.contains(t)))
            .filter(|m| f.since.as_ref().is_none_or(|s| m.date.as_str() >= s.as_str()))
            .collect();
        items.sort_by_key(|m| (m.owner.clone(), m.sort_key()));
        Ok(items)
    }

    /// The entries that hold every word of the text as it is written. Whatever
    /// decides something by what it finds uses this one.
    pub fn search(&self, text: &str, owner: Option<&str>, include_archived: bool) -> Result<Vec<MemoryItem>, String> {
        let terms = split_terms(text);
        if terms.is_empty() {
            return Err("empty search".into());
        }
        let mut items = self.searchable(&terms, owner, include_archived)?;
        items.retain(|m| matches_terms(m, &terms));
        items.sort_by_key(|m| (m.owner.clone(), m.sort_key()));
        Ok(items)
    }

    /// For somebody who reads the answer: like [`MemoryService::search`], and
    /// when that finds nothing, the entries that are similar ([`loose`]).
    /// Returns whether they are only similar.
    pub fn search_or_similar(&self, text: &str, owner: Option<&str>, include_archived: bool) -> Result<(Vec<MemoryItem>, bool), String> {
        let items = self.search(text, owner, include_archived)?;
        if !items.is_empty() {
            return Ok((items, false));
        }
        // no terms: every entry, from both stores
        let mut items = loose::similar(self.searchable(&[], owner, include_archived)?, text);
        items.sort_by_key(|m| (m.owner.clone(), m.sort_key()));
        let similar = !items.is_empty();
        Ok((items, similar))
    }

    /// The entries a search may return.
    fn searchable(&self, terms: &[String], owner: Option<&str>, include_archived: bool) -> Result<Vec<MemoryItem>, String> {
        let mut items = self.backend.candidates(terms, owner)?;
        items.retain(|m| self.shows(m, owner) && (include_archived || m.status == ACTIVE));
        Ok(items)
    }
}

/// Apply a change list to an owner's in-memory entries (shared by backends).
pub fn apply_changes(items: &mut Vec<MemoryItem>, owner: &str, changes: &[Change]) -> Result<(), Fail> {
    for c in changes {
        match c {
            Change::Insert(m) => {
                if m.owner != owner {
                    return Err("owner mismatch".into());
                }
                if items.iter().any(|x| x.id == m.id) {
                    return Err(Kind::Exists.with(format!("memory {} already exists", m.id)));
                }
                items.push(m.clone());
            }
            Change::Replace { item, old } => {
                let slot = items.iter_mut().find(|x| x.id == item.id).ok_or_else(|| format!("memory {} not found", item.id))?;
                if *slot != **old {
                    return Err(Kind::Conflict.with(format!("conflict: memory {} was changed concurrently", item.id)));
                }
                *slot = item.clone();
            }
        }
    }
    Ok(())
}

/// Validate an owner key before it is used in a file name.
pub fn safe_owner(owner: &str) -> Result<(), String> {
    let ok = !owner.is_empty()
        && owner.len() <= 128
        && !owner.starts_with('.')
        && owner != ".."
        && owner.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok { Ok(()) } else { Err(format!("invalid owner key {owner:?}")) }
}
