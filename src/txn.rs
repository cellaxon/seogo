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

    /// Token proving the caller saw this exact plan (for confirmation gates).
    pub fn confirm_token(&self) -> String {
        let mut s = String::new();
        for f in self.changed() {
            s.push_str(&f.rel);
            s.push_str(&f.after.as_ref().map(|a| sha256(a)).unwrap_or_default());
        }
        format!("{:016x}", util::fnv64(s.as_bytes()))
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
                json!({"path": f.rel, "action": action, "diff": diff(f.before.as_deref(), f.after.as_deref())})
            })
            .collect();
        json!({"dry_run": true, "files": files, "confirm": self.confirm_token()})
    }

    /// Apply all changes or none. `verify` runs after the files are in place;
    /// if it fails everything is rolled back.
    pub fn apply(&self, ctx: &Context, verify: impl FnOnce() -> Result<(), String>) -> Result<Value, String> {
        let changed = self.changed();
        if changed.is_empty() {
            return Ok(json!({"changed": []}));
        }
        let seogo_dir = ctx.root.join(".seogo");
        std::fs::create_dir_all(&seogo_dir).map_err(|e| format!(".seogo: {e}"))?;
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(seogo_dir.join("write.lock")).map_err(|e| format!("write lock: {e}"))?;
        lock.lock().map_err(|e| format!("write lock: {e}"))?;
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
        // deepest first
        new_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        let remove_new_dirs = |dirs: &Vec<PathBuf>| {
            for d in dirs {
                let _ = std::fs::remove_dir(d);
            }
        };
        // stage
        let stamp = format!("{}-{}", std::process::id(), util::now_secs());
        let mut staged: Vec<(PathBuf, Option<PathBuf>, &FileChange)> = Vec::new();
        let cleanup = |staged: &Vec<(PathBuf, Option<PathBuf>, &FileChange)>| {
            for (_, tmp, _) in staged {
                if let Some(t) = tmp {
                    let _ = std::fs::remove_file(t);
                }
            }
        };
        for (n, f) in changed.iter().enumerate() {
            let path = safe_path(ctx.root, &f.rel)?;
            let tmp = match &f.after {
                Some(data) => {
                    let dir = path.parent().unwrap();
                    if let Err(e) = std::fs::create_dir_all(dir) {
                        cleanup(&staged);
                        remove_new_dirs(&new_dirs);
                        return Err(format!("{}: {e}", dir.display()));
                    }
                    let t = dir.join(format!(".seogo-tmp-{stamp}-{n}"));
                    if let Err(e) = std::fs::write(&t, data) {
                        cleanup(&staged);
                        remove_new_dirs(&new_dirs);
                        return Err(format!("{}: {e}", t.display()));
                    }
                    Some(t)
                }
                None => None,
            };
            staged.push((path, tmp, f));
        }
        // commit (keep backups for rollback)
        let backup_dir = seogo_dir.join("txn").join(&stamp);
        let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
        let rollback = |done: &Vec<(PathBuf, Option<PathBuf>)>| {
            for (path, backup) in done.iter().rev() {
                match backup {
                    Some(b) => {
                        let _ = std::fs::rename(b, path);
                    }
                    None => {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        };
        let mut failure: Option<String> = None;
        for (i, (path, tmp, f)) in staged.iter().enumerate() {
            let backup = if f.before.is_some() {
                let b = backup_dir.join(i.to_string());
                if let Err(e) = std::fs::create_dir_all(&backup_dir).and_then(|_| std::fs::rename(path, &b)) {
                    failure = Some(format!("{}: {e}", f.rel));
                    break;
                }
                Some(b)
            } else {
                None
            };
            done.push((path.clone(), backup));
            if let Some(t) = tmp
                && let Err(e) = std::fs::rename(t, path)
            {
                failure = Some(format!("{}: {e}", f.rel));
                break;
            }
        }
        if failure.is_none()
            && let Err(e) = verify()
        {
            failure = Some(format!("verification failed, rolled back: {e}"));
        }
        if let Some(err) = failure {
            rollback(&done);
            cleanup(&staged);
            remove_new_dirs(&new_dirs);
            let _ = std::fs::remove_dir_all(&backup_dir);
            return Err(err);
        }
        let _ = std::fs::remove_dir_all(&backup_dir);
        // audit
        let files: Vec<Value> = changed
            .iter()
            .map(|f| json!({"path": f.rel, "before": f.before.as_ref().map(|b| sha256(b)), "after": f.after.as_ref().map(|b| sha256(b))}))
            .collect();
        let entry = json!({"time": util::now_rfc3339(), "actor": ctx.actor, "room": ctx.room, "tool": ctx.tool, "targets": ctx.targets, "files": files});
        append_audit(ctx.root, ctx.audit_log, &entry)?;
        Ok(json!({"changed": files}))
    }
}

pub fn append_audit(root: &Path, audit_log: &str, entry: &Value) -> Result<(), String> {
    let path = safe_path(root, audit_log)?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("audit: {e}"))?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("audit: {e}"))?;
    writeln!(f, "{}", serde_json::to_string(entry).unwrap()).map_err(|e| format!("audit: {e}"))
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
        out.truncate(20000);
        out.push_str("\n…(diff truncated)\n");
    }
    out
}
