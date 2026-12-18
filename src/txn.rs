//! Atomic multi-file write transactions with conflict detection, rollback,
//! dry-run diffs and an append-only audit log.

use crate::util;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

pub fn sha256(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone)]
pub struct FileChange {
    /// Workspace-relative path with forward slashes.
    pub rel: String,
    /// Content when the plan was made (None = file did not exist).
    pub before: Option<Vec<u8>>,
    /// New content (None = delete).
    pub after: Option<Vec<u8>>,
}

#[derive(Debug, Default, Clone)]
pub struct Plan {
    pub files: Vec<FileChange>,
    /// Values that differ on every call (record times, event ids, new
    /// resource ids). They are left out of the confirmation code so that the
    /// approved dry run and the real call agree.
    pub volatile: Vec<String>,
}

pub struct Context<'a> {
    pub root: &'a Path,
    pub audit_log: &'a str,
    pub actor: &'a str,
    pub room: &'a str,
    pub tool: &'a str,
    pub targets: Vec<String>,
}

/// Refuse absolute paths, `..`, and symlinks anywhere on the way.
pub fn safe_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute() || rel.contains('\\') || rel.contains(':') {
        return Err(format!("path {rel:?} must be workspace-relative with forward slashes"));
    }
    let mut cur = root.to_path_buf();
    for c in p.components() {
        match c {
            Component::Normal(x) => {
                portable_name(&x.to_string_lossy()).map_err(|e| format!("path {rel:?}: {e}"))?;
                if let Some(why) = alias_name(&x.to_string_lossy()) {
                    return Err(format!("path {rel:?} is not allowed: {why}"));
                }
                cur.push(x);
                if std::fs::symlink_metadata(&cur).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                    return Err(format!("path {rel:?} goes through a symlink"));
                }
            }
            _ => return Err(format!("path {rel:?} is not allowed")),
        }
    }
    Ok(cur)
}

/// A file or folder name every OS can create and delete: no Windows device
/// names (`CON`, `NUL`, `COM1`, ... with any extension) and no trailing dot
/// or space.
pub fn portable_name(name: &str) -> Result<(), String> {
    if (name.ends_with('.') && name != "." && name != "..") || name.ends_with(' ') {
        return Err(format!("{name:?} ends with a dot or a space"));
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let b = stem.as_bytes();
    let numbered = b.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && b[3].is_ascii_digit() && b[3] != b'0';
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered {
        return Err(format!("{name:?} is a reserved device name on Windows"));
    }
    Ok(())
}

/// A name that can be a second spelling of another name: a Windows 8.3
/// short name (`GIT~1`, `SEOGO~1.TOM`: `~` and a digit) or a name with a
/// character that some file systems ignore (zero-width and direction marks,
/// the byte order mark). Such names could reach a protected path under
/// another spelling, so they are refused.
pub fn alias_name(name: &str) -> Option<&'static str> {
    let b = name.as_bytes();
    if b.windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit()) {
        return Some("it looks like a Windows 8.3 short name (`~` followed by a digit)");
    }
    if name.chars().any(|c| matches!(c, '\u{00ad}' | '\u{034f}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}')) {
        return Some("it has an invisible character that some file systems ignore");
    }
    None
}

/// Paths that write tools never touch: `.git` anywhere, `.seogo` and
/// `seogo.toml` at the top, and each `extra` path (whole segments). Case
/// is ignored so the check also holds on case-insensitive file systems; a
/// segment that may be another spelling of a name ([`alias_name`]) counts
/// as protected too.
pub fn protected(rel: &str, extra: &[String]) -> Option<String> {
    let parts: Vec<String> = rel.split('/').filter(|s| !s.is_empty() && *s != ".").map(|s| s.to_lowercase()).collect();
    if let Some(p) = parts.iter().find(|s| alias_name(s).is_some()) {
        return Some(format!("{p} (a possible short name or invisible character)"));
    }
    if parts.iter().any(|s| s == ".git") {
        return Some(".git".into());
    }
    if let Some(first) = parts.first()
        && (first == ".seogo" || (parts.len() == 1 && first == "seogo.toml"))
    {
        return Some(first.clone());
    }
    for e in extra {
        let seg: Vec<String> = e.replace('\\', "/").split('/').filter(|s| !s.is_empty() && *s != ".").map(|s| s.to_lowercase()).collect();
        if !seg.is_empty() && parts.starts_with(&seg) {
            return Some(e.clone());
        }
    }
    None
}

/// SHA-256 of a file read in chunks, refusing files over `max` bytes.
/// Returns (hash, size).
pub fn sha256_file(path: &Path, max: u64) -> Result<(String, u64), String> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    if len > max {
        return Err(format!("{} is {len} bytes, over the {max}-byte limit", path.display()));
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max {
            return Err(format!("{} grew over the {max}-byte limit", path.display()));
        }
        h.update(&buf[..n]);
    }
    Ok((h.finalize().iter().map(|b| format!("{b:02x}")).collect(), total))
}

impl Plan {
    pub fn read(root: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
        let p = safe_path(root, rel)?;
        match std::fs::read(&p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{rel}: {e}")),
        }
    }

    /// Set the new content of a file (reads its current content once).
    pub fn put(&mut self, root: &Path, rel: &str, after: Option<Vec<u8>>) -> Result<(), String> {
        if let Some(p) = protected(rel, &[]) {
            return Err(format!("{rel} is inside protected path {p}"));
        }
        if let Some(f) = self.files.iter_mut().find(|f| f.rel == rel) {
            f.after = after;
            return Ok(());
        }
        let before = Self::read(root, rel)?;
        self.files.push(FileChange { rel: rel.to_string(), before, after });
        Ok(())
    }

    /// Current planned content of a file.
    pub fn content(&self, root: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
        match self.files.iter().find(|f| f.rel == rel) {
            Some(f) => Ok(f.after.clone()),
            None => Self::read(root, rel),
        }
    }

    pub fn append_line(&mut self, root: &Path, rel: &str, line: &str) -> Result<(), String> {
        let mut cur = self.content(root, rel)?.unwrap_or_default();
        if !cur.is_empty() && !cur.ends_with(b"\n") {
            cur.push(b'\n');
        }
        cur.extend_from_slice(line.as_bytes());
        cur.push(b'\n');
        self.put(root, rel, Some(cur))
    }

    pub fn changed(&self) -> Vec<&FileChange> {
        self.files.iter().filter(|f| f.before != f.after).collect()
    }

    /// Mark a value that is new on every call (see `volatile`).
    pub fn volatile(&mut self, value: impl Into<String>) {
        let v = value.into();
        if !v.is_empty() && !self.volatile.contains(&v) {
            self.volatile.push(v);
        }
    }

    /// Token proving the caller saw this exact plan (for confirmation gates).
    /// It covers each file's path, its content before (a change made in
    /// between invalidates the code) and its new content with the volatile
    /// values masked, so the same intended change always gets the same code.
    pub fn confirm_token(&self) -> String {
        let mut s = String::new();
        for f in self.changed() {
            // a path can hold a new id too (`people/{id}/`)
            s.push_str(&String::from_utf8_lossy(&self.masked(f.rel.as_bytes())));
            s.push('\0');
            s.push_str(&f.before.as_ref().map(|b| sha256(b)).unwrap_or_default());
            s.push('\0');
            s.push_str(&f.after.as_ref().map(|a| sha256(&self.masked(a))).unwrap_or_default());
            s.push('\n');
        }
        // 128 bits of SHA-256: two different plans never share a code
        sha256(s.as_bytes())[..32].to_string()
    }

    fn masked(&self, data: &[u8]) -> Vec<u8> {
        if self.volatile.is_empty() {
            return data.to_vec();
        }
        let mut text = String::from_utf8_lossy(data).to_string();
        for v in &self.volatile {
            text = text.replace(v.as_str(), "\u{1}");
        }
        text.into_bytes()
    }

    pub fn preview(&self) -> Value {
        let files: Vec<Value> = self
            .changed()
            .iter()
            .map(|f| {
                let action = match (&f.before, &f.after) {
                    (None, Some(_)) => "create",
                    (Some(_), None) => "delete",
                    _ => "modify",
                };
                let d = diff(f.before.as_deref(), f.after.as_deref());
                let added = d.lines().filter(|l| l.starts_with('+')).count();
                let removed = d.lines().filter(|l| l.starts_with('-')).count();
                json!({"path": f.rel, "action": action, "bytes": f.after.as_ref().map(|a| a.len()), "added_lines": added, "removed_lines": removed, "diff": d})
            })
            .collect();
        json!({"dry_run": true, "files": files, "confirm": self.confirm_token()})
    }

    /// Apply all changes or none. `verify` runs after the files are in place;
    /// if it fails everything is rolled back.
    ///
    /// Guarantee (see docs/write-guarantees.md): each file is replaced by an
    /// atomic rename, so a reader sees the old or the new content, never a
    /// partial file. Several files are not switched at once: a crash between
    /// two renames leaves a mix, recorded in a journal under
    /// `.seogo/local/txn/<id>/`, and the next write (or server start)
    /// rolls it back from the backups before doing anything else.
    pub fn apply(&self, ctx: &Context, verify: impl FnOnce() -> Result<(), String>) -> Result<Value, String> {
        let changed = self.changed();
        if changed.is_empty() {
            return Ok(json!({"changed": []}));
        }
        let _lock = write_lock(ctx.root)?;
        recover_locked(ctx.root, ctx.audit_log)?;
        // conflict check
        for f in &changed {
            let now = Self::read(ctx.root, &f.rel)?;
            if now != f.before {
                return Err(format!("conflict: {} changed since it was read; nothing written", f.rel));
            }
        }
        // folders this transaction creates (removed again on failure)
        let mut new_dirs: Vec<PathBuf> = Vec::new();
        for f in &changed {
            let mut d = safe_path(ctx.root, &f.rel)?.parent().map(Path::to_path_buf);
            while let Some(x) = d {
                if x.exists() || x == ctx.root || new_dirs.contains(&x) {
                    break;
                }
                new_dirs.push(x.clone());
                d = x.parent().map(Path::to_path_buf);
            }
        }
        new_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        let stamp = unique_stamp();
        let dir = txn_root(ctx.root).join(&stamp);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
        let mut journal = Journal {
            txn: stamp.clone(),
            state: "staging".into(),
            files: changed
                .iter()
                .enumerate()
                .map(|(n, f)| JournalFile {
                    path: f.rel.clone(),
                    tmp: f.after.as_ref().map(|_| tmp_name(&f.rel, &stamp, n)),
                    backup: f.before.as_ref().map(|_| n.to_string()),
                    after: f.after.as_ref().map(|a| sha256(a)),
                })
                .collect(),
            new_dirs: new_dirs.iter().filter_map(|d| d.strip_prefix(ctx.root).ok()).map(|d| d.to_string_lossy().replace('\\', "/")).collect(),
        };
        let abort = |j: &Journal, err: String| -> Result<Value, String> {
            discard(ctx.root, &dir, j);
            Err(err)
        };
        journal.save(&dir)?;
        // stage new contents and copy old ones (the target is never missing)
        for (f, jf) in changed.iter().zip(&journal.files) {
            let path = safe_path(ctx.root, &f.rel)?;
            if let (Some(data), Some(tmp)) = (&f.after, &jf.tmp) {
                let parent = path.parent().unwrap();
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return abort(&journal, format!("{}: {e}", parent.display()));
                }
                if let Err(e) = write_synced(&ctx.root.join(tmp), data) {
                    return abort(&journal, format!("{tmp}: {e}"));
                }
            }
            if let (Some(before), Some(b)) = (&f.before, &jf.backup)
                && let Err(e) = write_synced(&dir.join(b), before)
            {
                return abort(&journal, format!("backup of {}: {e}", f.rel));
            }
        }
        // audit first: if the log cannot be written nothing changes
        let files: Vec<Value> = changed
            .iter()
            .map(|f| json!({"path": f.rel, "before": f.before.as_ref().map(|b| sha256(b)), "after": f.after.as_ref().map(|b| sha256(b))}))
            .collect();
        let entry =
            json!({"time": util::now_rfc3339(), "txn": stamp, "actor": ctx.actor, "room": ctx.room, "tool": ctx.tool, "targets": ctx.targets, "files": files});
        if let Err(e) = append_audit(ctx.root, ctx.audit_log, &entry) {
            return abort(&journal, e);
        }
        journal.state = "committing".into();
        if let Err(e) = journal.save(&dir) {
            // the audit entry is already written: mark it as never applied
            let note = json!({"time": util::now_rfc3339(), "txn": stamp, "rolled_back": true, "complete": true, "recovered": false});
            let _ = append_audit(ctx.root, ctx.audit_log, &note);
            return abort(&journal, e);
        }
        // commit: one atomic rename (or remove) per file
        let mut failure: Option<String> = None;
        for jf in &journal.files {
            let path = ctx.root.join(&jf.path);
            let r = match &jf.tmp {
                Some(t) => std::fs::rename(ctx.root.join(t), &path),
                None => std::fs::remove_file(&path),
            };
            if let Err(e) = r {
                failure = Some(format!("{}: {e}", jf.path));
                break;
            }
        }
        if failure.is_none()
            && let Err(e) = verify()
        {
            failure = Some(format!("verification failed, rolled back: {e}"));
        }
        if let Some(err) = failure {
            return Err(match roll_back(ctx.root, ctx.audit_log, &dir, &mut journal, false) {
                Ok(()) => err,
                Err(kept) => format!("{err}; {kept}"),
            });
        }
        // the commit point: the journal folder goes away
        let _ = std::fs::remove_dir_all(&dir);
        Ok(json!({"changed": files}))
    }
}

/// Per-PC state folder (never committed): locks, journals, commit state.
pub fn local_dir(root: &Path) -> PathBuf {
    root.join(".seogo").join("local")
}

fn txn_root(root: &Path) -> PathBuf {
    local_dir(root).join("txn")
}

/// How long writers wait for the write lock.
pub const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Take an exclusive lock on `path`, waiting up to `timeout`. The error
/// names the lock file so a stuck holder can be found.
pub fn lock_file(path: &Path, timeout: std::time::Duration) -> Result<std::fs::File, String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
    }
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(path).map_err(|e| format!("{}: {e}", util::display_path(path)))?;
    let start = std::time::Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < timeout => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "timed out after {}s waiting for lock {} (another seogo write or commit is running)",
                    timeout.as_secs(),
                    util::display_path(path)
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: {e}", util::display_path(path))),
        }
    }
}

/// The workspace write lock (`.seogo/local/write.lock`), shared by writes and commits.
pub fn write_lock(root: &Path) -> Result<std::fs::File, String> {
    lock_file(&local_dir(root).join("write.lock"), LOCK_TIMEOUT)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    txn: String,
    /// staging | committing | rollback_failed
    state: String,
    files: Vec<JournalFile>,
    new_dirs: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct JournalFile {
    path: String,
    /// Workspace-relative staged file (None = delete).
    tmp: Option<String>,
    /// Backup name inside the journal folder (None = file was new).
    backup: Option<String>,
    /// Hash of the new content (None = delete).
    after: Option<String>,
}

impl Journal {
    fn save(&self, dir: &Path) -> Result<(), String> {
        let p = dir.join("journal.json");
        let t = dir.join("journal.json.tmp");
        write_synced(&t, serde_json::to_string(self).unwrap().as_bytes())
            .and_then(|_| std::fs::rename(&t, &p))
            .map_err(|e| format!("{}: {e}", util::display_path(&p)))
    }
}

fn tmp_name(rel: &str, stamp: &str, n: usize) -> String {
    let dir = rel.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    format!("{dir}.seogo-tmp-{stamp}-{n}")
}

/// Drop a transaction that changed nothing yet.
fn discard(root: &Path, dir: &Path, j: &Journal) {
    for f in &j.files {
        if let Some(t) = &f.tmp {
            let _ = std::fs::remove_file(root.join(t));
        }
    }
    for d in &j.new_dirs {
        let _ = std::fs::remove_dir(root.join(d));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Put every file of a committing transaction back to its old content.
fn roll_back(root: &Path, audit_log: &str, dir: &Path, j: &mut Journal, recovered: bool) -> Result<(), String> {
    let mut failed = Vec::new();
    for f in j.files.iter().rev() {
        let path = root.join(&f.path);
        let r = match &f.backup {
            // copy back through a temporary file so the target is replaced
            // atomically, but only over what this transaction wrote (or the
            // old content itself): a person's edit after a crash is kept
            Some(b) => {
                let cur = match std::fs::read(&path) {
                    Ok(d) => Ok(Some(sha256(&d))),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e),
                };
                let old = std::fs::read(dir.join(b)).ok().map(|d| sha256(&d));
                match cur {
                    Ok(c) if c != f.after && c != old => Err(std::io::Error::other("changed after the transaction; left in place")),
                    Ok(_) => {
                        let t = root.join(tmp_name(&f.path, &j.txn, usize::MAX));
                        std::fs::copy(dir.join(b), &t).and_then(|_| std::fs::rename(&t, &path))
                    }
                    Err(e) => Err(e),
                }
            }
            // a new file: remove it only if it still holds what this transaction wrote
            None => match std::fs::read(&path) {
                Ok(d) if Some(sha256(&d)) == f.after => std::fs::remove_file(&path),
                Ok(_) => Err(std::io::Error::other("changed after the transaction; left in place")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            },
        };
        if let Err(e) = r {
            failed.push(format!("{}: {e}", f.path));
        }
        if let Some(t) = &f.tmp {
            let _ = std::fs::remove_file(root.join(t));
        }
    }
    let note = json!({"time": util::now_rfc3339(), "txn": j.txn, "rolled_back": true, "complete": failed.is_empty(), "recovered": recovered});
    let _ = append_audit(root, audit_log, &note);
    if failed.is_empty() {
        for d in &j.new_dirs {
            let _ = std::fs::remove_dir(root.join(d));
        }
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    } else {
        // never delete the only copy of the old content
        j.state = "rollback_failed".into();
        let _ = j.save(dir);
        Err(format!("rollback incomplete ({}), backup kept in {}", failed.join("; "), util::display_path(dir)))
    }
}

/// Finish transactions a crash left behind: staging ones are dropped,
/// committing ones are rolled back. Failed rollbacks are left for a person
/// (`seogo check` lists them). Returns what was done.
pub fn recover(root: &Path, audit_log: &str) -> Result<Vec<String>, String> {
    let _lock = write_lock(root)?;
    recover_locked(root, audit_log)
}

pub(crate) fn recover_locked(root: &Path, audit_log: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(txn_root(root)) else { return Ok(out) };
    let mut dirs: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join("journal.json")) else { continue };
        let Ok(mut j) = serde_json::from_str::<Journal>(&text) else { continue };
        match j.state.as_str() {
            "staging" => {
                discard(root, &dir, &j);
                out.push(format!("{}: dropped (nothing was written)", j.txn));
            }
            "committing" => match roll_back(root, audit_log, &dir, &mut j, true) {
                Ok(()) => out.push(format!("{}: rolled back", j.txn)),
                Err(e) => out.push(format!("{}: {e}", j.txn)),
            },
            _ => {}
        }
    }
    Ok(out)
}

fn unique_stamp() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Write a file and flush it to disk before it is renamed into place.
fn write_synced(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(data)?;
    f.sync_all()
}

/// Transactions left by a crash or a failed rollback (`.seogo/local/txn/*`).
/// `seogo check` reports them; the backups inside hold the old contents.
pub fn leftovers(root: &Path) -> Vec<String> {
    let mut out: Vec<String> =
        std::fs::read_dir(txn_root(root)).map(|rd| rd.filter_map(|e| e.ok()).map(|e| util::display_path(&e.path())).collect()).unwrap_or_default();
    out.sort();
    out
}

pub fn append_audit(root: &Path, audit_log: &str, entry: &Value) -> Result<(), String> {
    let path = safe_path(root, audit_log)?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("audit: {e}"))?;
    }
    // every entry gets an id; `seogo commit` remembers its position by id
    let mut entry = entry.clone();
    if let Some(o) = entry.as_object_mut()
        && !o.contains_key("id")
    {
        let mut m = serde_json::Map::new();
        m.insert("id".into(), json!(util::ulid()));
        m.extend(std::mem::take(o));
        *o = m;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("audit: {e}"))?;
    writeln!(f, "{}", serde_json::to_string(&entry).unwrap()).map_err(|e| format!("audit: {e}"))
}

/// Minimal line diff: common prefix and suffix are skipped, the middle is
/// shown as removed (-) and added (+) lines, with up to 2 lines of context.
pub fn diff(before: Option<&[u8]>, after: Option<&[u8]>) -> String {
    let a = before.map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
    let b = after.map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
    let al: Vec<&str> = a.lines().collect();
    let bl: Vec<&str> = b.lines().collect();
    let mut p = 0;
    while p < al.len() && p < bl.len() && al[p] == bl[p] {
        p += 1;
    }
    let mut s = 0;
    while s < al.len() - p && s < bl.len() - p && al[al.len() - 1 - s] == bl[bl.len() - 1 - s] {
        s += 1;
    }
    let mut out = format!("@@ line {} @@\n", p + 1);
    for l in &al[p.saturating_sub(2)..p] {
        out.push_str(&format!(" {l}\n"));
    }
    for l in &al[p..al.len() - s] {
        out.push_str(&format!("-{l}\n"));
    }
    for l in &bl[p..bl.len() - s] {
        out.push_str(&format!("+{l}\n"));
    }
    for l in al[al.len() - s..].iter().take(2) {
        out.push_str(&format!(" {l}\n"));
    }
    if out.len() > 20000 {
        out.truncate(crate::util::floor_boundary(&out, 20000));
        out.push_str("\n…(diff truncated)\n");
    }
    out
}
