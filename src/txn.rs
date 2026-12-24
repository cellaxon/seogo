//! Atomic multi-file write transactions with conflict detection, rollback,
//! dry-run diffs and an append-only audit log.

use crate::{util, writer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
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
    /// Files whose new content seogo derives from the current one (a line
    /// appended to a log, the wiki index). When such a file changes before the
    /// write, the write is planned again; for any other it is a conflict.
    pub derived: std::collections::BTreeSet<String>,
    /// Lines with the time of the call in them that were appended last: file ->
    /// (the end of the file, what of it is in the confirmation code). `volatile`
    /// would also leave out other text of the same minute, and only until that
    /// minute is over.
    timed: std::collections::BTreeMap<String, (Vec<u8>, String)>,
    /// (type, id) of who leaves with this write: somebody else must keep the
    /// workspace by the time it is written.
    pub(crate) leaving: Option<(String, String)>,
}

pub struct Context<'a> {
    pub root: &'a Path,
    pub audit_log: &'a str,
    pub actor: &'a str,
    pub room: &'a str,
    pub tool: &'a str,
    pub targets: Vec<String>,
    /// The workspace's own protected paths (`[write] protected` and the
    /// config file; see `write::protected_paths`). Recovery refuses a journal
    /// that names one of them, like a write does.
    pub protected: &'a [String],
}

/// Refuse absolute paths, `..`, and symlinks anywhere on the way.
pub fn safe_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    plain_path(rel)?;
    let mut cur = root.to_path_buf();
    for c in Path::new(rel).components() {
        cur.push(c);
        if std::fs::symlink_metadata(&cur).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("path {rel:?} goes through a symlink"));
        }
    }
    Ok(cur)
}

/// The part of [`safe_path`] that is about the path as it is written; nothing
/// is looked at on the disk.
pub(crate) fn plain_path(rel: &str) -> Result<(), String> {
    let p = Path::new(rel);
    if p.is_absolute() || rel.contains('\\') || rel.contains(':') {
        return Err(format!("path {rel:?} must be workspace-relative with forward slashes"));
    }
    for c in p.components() {
        let Component::Normal(x) = c else { return Err(format!("path {rel:?} is not allowed")) };
        portable_name(&x.to_string_lossy()).map_err(|e| format!("path {rel:?}: {e}"))?;
        if let Some(why) = alias_name(&x.to_string_lossy()) {
            return Err(format!("path {rel:?} is not allowed: {why}"));
        }
    }
    Ok(())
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
    listed(rel, extra)
}

/// The path of `extra` that this file is, or is in.
pub(crate) fn listed(rel: &str, extra: &[String]) -> Option<String> {
    let segments = |p: &str| -> Vec<String> { p.replace('\\', "/").split('/').filter(|s| !s.is_empty() && *s != ".").map(|s| s.to_lowercase()).collect() };
    let parts = segments(rel);
    for e in extra {
        let seg = segments(e);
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

/// How the last line of a text that has one ends.
pub(crate) fn line_end(text: &[u8]) -> &'static str {
    let last = text.iter().rposition(|b| *b == b'\n');
    if last.is_some_and(|i| text[..i].ends_with(b"\r")) { "\r\n" } else { "\n" }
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
        let before = crate::accept::read(root, rel)?;
        self.files.push(FileChange { rel: rel.to_string(), before, after });
        Ok(())
    }

    /// [`Plan::put`] for a text that seogo writes as a whole. The file keeps the
    /// line ends it has (`git checkout` may have written it with CRLF), and a
    /// text that differs only in them changes nothing: git would name the file
    /// as changed and have nothing to commit.
    pub fn put_text(&mut self, root: &Path, rel: &str, text: &str) -> Result<(), String> {
        let after = match self.content(root, rel)? {
            Some(now) => {
                let text = text.replace("\r\n", "\n");
                if std::str::from_utf8(&now).is_ok_and(|n| n.replace("\r\n", "\n") == text) { now } else { text.replace('\n', line_end(&now)).into_bytes() }
            }
            None => text.as_bytes().to_vec(),
        };
        self.put(root, rel, Some(after))
    }

    /// Current planned content of a file.
    pub fn content(&self, root: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
        match self.files.iter().find(|f| f.rel == rel) {
            Some(f) => Ok(f.after.clone()),
            None => crate::accept::read(root, rel),
        }
    }

    /// The line ends as the last one of the file does: `git checkout` may have
    /// written it with CRLF, and a file with both is like nothing git writes.
    pub fn append_line(&mut self, root: &Path, rel: &str, line: &str) -> Result<(), String> {
        self.append_lines(root, rel, &[line.to_string()]).map(|_| ())
    }

    /// [`Plan::append_line`] for many lines at once. Returns what was added.
    fn append_lines(&mut self, root: &Path, rel: &str, lines: &[String]) -> Result<Vec<u8>, String> {
        let mut cur = self.content(root, rel)?.unwrap_or_default();
        let end = line_end(&cur).as_bytes();
        if !cur.is_empty() && !cur.ends_with(b"\n") {
            cur.extend_from_slice(end);
        }
        let from = cur.len();
        for line in lines {
            cur.extend_from_slice(line.as_bytes());
            cur.extend_from_slice(end);
        }
        let added = cur[from..].to_vec();
        self.derived.insert(rel.to_string());
        self.put(root, rel, Some(cur))?;
        Ok(added)
    }

    /// [`Plan::append_line`] for a line that has the time in it: of this line only
    /// `known` is in the confirmation code.
    pub fn append_timed_line(&mut self, root: &Path, rel: &str, line: &str, known: &str) -> Result<(), String> {
        self.append_timed_lines(root, rel, &[line.to_string()], known)
    }

    /// [`Plan::append_timed_line`] for many lines at once.
    pub fn append_timed_lines(&mut self, root: &Path, rel: &str, lines: &[String], known: &str) -> Result<(), String> {
        let added = self.append_lines(root, rel, lines)?;
        self.timed.insert(rel.to_string(), (added, known.to_string()));
        Ok(())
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
            let after = f.after.as_ref().map(|a| match self.timed.get(&f.rel).and_then(|(end, known)| Some((a.strip_suffix(&end[..])?, known))) {
                Some((text, known)) => sha256(&[&self.masked(text)[..], b"\x01", known.as_bytes()].concat()),
                None => sha256(&self.masked(a)),
            });
            s.push_str(&after.unwrap_or_default());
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

    /// Replace the config file with this plan's only change, while the caller
    /// holds the write lock ([`crate::keeper`]). One rename, so it needs no
    /// journal. The audit entry comes first, as in [`Plan::apply_locked`].
    pub(crate) fn replace_config(&self, ws: &crate::store::Workspace, audit_log: &str, o: &crate::write::Opts, targets: &[String]) -> Result<(), String> {
        let [FileChange { rel, before: Some(before), after: Some(after) }] = self.files.as_slice() else {
            return Err("a change of the config is one file".into());
        };
        let path = safe_path(&ws.root, rel)?;
        if path != ws.config_path {
            return Err(format!("{rel} is not the config"));
        }
        let stamp = unique_stamp();
        let files = json!([{"path": rel, "before": sha256(before), "after": sha256(after)}]);
        let c = o.caller;
        append_audit(
            &ws.root,
            audit_log,
            &json!({"time": util::now_rfc3339(), "txn": stamp, "actor": c.actor, "room": c.room, "tool": o.tool, "targets": targets, "files": files}),
        )?;
        util::replace_file(&path, after).map_err(|e| {
            let note = json!({"time": util::now_rfc3339(), "txn": stamp, "rolled_back": true, "complete": true, "recovered": false});
            match append_audit(&ws.root, audit_log, &note) {
                Ok(()) => e,
                Err(a) => format!("{e}; {a}"),
            }
        })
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
                let d = line_diff(f.before.as_deref(), f.after.as_deref());
                json!({"path": f.rel, "action": action, "bytes": f.after.as_ref().map(|a| a.len()), "added_lines": d.added, "removed_lines": d.removed, "diff": d.text})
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
        if self.changed().is_empty() {
            return Ok(json!({"changed": []}));
        }
        let _lock = lock_when_free(ctx.root, self, None, || write_lock(ctx.root))?;
        // a journal that cannot be finished blocks every write
        recover_locked(ctx.root, ctx.audit_log, ctx.protected)?;
        self.apply_locked(ctx, verify)
    }

    /// [`Plan::apply`] while the caller holds the write lock and has finished
    /// earlier transactions ([`recover_locked`]).
    pub(crate) fn apply_locked(&self, ctx: &Context, verify: impl FnOnce() -> Result<(), String>) -> Result<Value, String> {
        let changed = self.changed();
        for f in &changed {
            if let Some(p) = protected(&f.rel, ctx.protected) {
                return Err(format!("{} is inside protected path {p}", f.rel));
            }
        }
        // an earlier write whose files are not back yet must not be built on
        for rel in not_undone(ctx.root) {
            if changed.iter().any(|f| f.rel.to_lowercase() == rel.to_lowercase()) {
                return Err(format!(
                    "{rel} {HELD}, so an earlier write to it is not undone yet; close it there, then send the request again; nothing was written"
                ));
            }
        }
        // conflict check
        for f in &changed {
            let now = Self::read(ctx.root, &f.rel)?;
            if now != f.before {
                return Err(changed_meanwhile(&f.rel));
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
                    settled: false,
                    stuck: None,
                })
                .collect(),
            new_dirs: new_dirs.iter().filter_map(|d| d.strip_prefix(ctx.root).ok()).map(|d| d.to_string_lossy().replace('\\', "/")).collect(),
        };
        let abort = |j: &Journal, err: String| -> Result<Value, String> {
            discard(ctx.root, &dir, j, false);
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
                if let Err(e) = util::write_new_file(&ctx.root.join(tmp), data) {
                    return abort(&journal, format!("{tmp}: {e}"));
                }
            }
            if let (Some(before), Some(b)) = (&f.before, &jf.backup)
                && let Err(e) = util::write_new_file(&dir.join(b), before)
            {
                return abort(&journal, format!("backup of {}: {e}", f.rel));
            }
        }
        fault::run("txn_staged");
        // opened by another program since [`lock_when_free`] looked? Rare, and the
        // last moment to stop with nothing to take back
        if let Err(e) = wait_free(ctx.root, self, BUSY, "txn_waits_locked") {
            return abort(&journal, e);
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
            return match append_audit(ctx.root, ctx.audit_log, &note) {
                Ok(()) => abort(&journal, e),
                // recovery adds the note when it drops the journal
                Err(a) => Err(format!("{e}; {a}")),
            };
        }
        // commit: one atomic rename (or remove) per file
        let mut failure: Option<String> = None;
        let until = std::time::Instant::now() + BUSY;
        for (n, f) in changed.iter().enumerate() {
            fault::run("txn_replace");
            if let Err(e) = replace(ctx.root, f, journal.files[n].tmp.as_deref(), until) {
                failure = Some(e);
                // this one and the rest are as they were, or as someone else left them
                journal.files[n..].iter_mut().for_each(|f| f.settled = true);
                break;
            }
        }
        if failure.is_none()
            && let Err(e) = verify()
        {
            failure = Some(format!("verification failed, rolled back: {e}"));
        }
        if let Some(err) = failure {
            return Err(match roll_back(ctx.root, ctx.audit_log, &dir, &mut journal, false, BUSY) {
                Ok(()) => err,
                Err(kept) => format!("{err}; {}", kept.why),
            });
        }
        // the commit point: the journal is marked `committed` (one atomic
        // rename). If that fails the write did not happen: roll back.
        journal.state = "committed".into();
        let marked = if fault::hit("mark_committed") { Err("injected failure".to_string()) } else { journal.save(&dir) };
        if let Err(e) = marked {
            journal.state = "committing".into();
            let err = format!("could not record the commit ({e}); rolled back");
            return Err(match roll_back(ctx.root, ctx.audit_log, &dir, &mut journal, false, BUSY) {
                Ok(()) => err,
                Err(kept) => format!("{err}; {}", kept.why),
            });
        }
        // cleanup is safe to retry: a `committed` journal is never rolled back
        let cleaned = if fault::hit("cleanup") { Err(std::io::Error::other("injected failure")) } else { remove_txn_dir(&dir) };
        let mut out = json!({"changed": files});
        if let Err(e) = cleaned {
            out["note"] =
                json!(format!("committed; the journal folder {} could not be removed ({e}) and is removed by the next write", util::display_path(&dir)));
        }
        Ok(out)
    }
}

/// How long a write waits for files that another program has open: before it has
/// the writer lock, and again for one that is opened after that.
const BUSY: std::time::Duration = std::time::Duration::from_secs(2);
/// The same for the look right after taking the lock, which can be given back,
/// and for the files of an earlier write: every other write waits meanwhile.
const BUSY_LOCKED: std::time::Duration = std::time::Duration::from_millis(200);
/// Said of a file that cannot be replaced for this reason.
pub(crate) const HELD: &str = "is open in another program that does not let it be replaced";

fn changed_meanwhile(rel: &str) -> String {
    format!("conflict: {rel} changed since it was read; nothing written")
}

/// Windows: the file is open without the right for others to replace it.
fn is_busy(e: &std::io::Error) -> bool {
    // access denied (also: being deleted), sharing violation, lock violation
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Whether another program has the file open without sharing its removal, which
/// a rename over it needs. Elsewhere than on Windows an open file can be replaced.
fn held(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const DELETE: u32 = 0x0001_0000;
        OpenOptions::new().access_mode(DELETE).share_mode(7).open(path).is_err_and(|e| e.raw_os_error() == Some(32))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Whether `e`, from replacing or reading `path`, is due to another program that
/// has it open: that passes by itself. Access can also be denied for good.
fn open_elsewhere(path: &Path, e: &std::io::Error) -> bool {
    is_busy(e) && (e.raw_os_error() != Some(5) || held(path))
}

/// Do `f`, again and again until `until` while another program has `path` open.
fn while_busy<T>(path: &Path, until: std::time::Instant, mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut longest = 2;
    let mut once_more = true;
    loop {
        match f() {
            Err(e) if is_busy(&e) && std::time::Instant::now() < until && !path.is_dir() => {
                // not at a fixed pace: a program that opens the file again and
                // again could have it open at every single try
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_micros());
                std::thread::sleep(std::time::Duration::from_micros(u64::from(500 + now % (longest * 1000))));
                longest = (longest * 2).min(10);
            }
            // closed right after the last try, or access is denied for good
            Err(e) if once_more && is_busy(&e) && !held(path) => once_more = false,
            r => return r,
        }
    }
}

fn not_replaced(rel: &str, path: &Path, e: &std::io::Error) -> String {
    if open_elsewhere(path, e) { format!("{rel} {HELD}; close it there, then send the request again") } else { format!("{rel}: {e}") }
}

/// Wait at most `wait` until no other program has a file of this plan open.
/// `point` is where the tests step in while it waits.
fn wait_free(root: &Path, plan: &Plan, wait: std::time::Duration, point: &str) -> Result<(), String> {
    let until = std::time::Instant::now() + wait;
    for f in plan.changed().iter().filter(|f| f.before.is_some()) {
        let path = safe_path(root, &f.rel)?;
        let free = || {
            if !held(&path) {
                return Ok(());
            }
            fault::run(point);
            Err(std::io::Error::from_raw_os_error(32))
        };
        while_busy(&path, until, free).map_err(|e| format!("{}; nothing was written", not_replaced(&f.rel, &path, &e)))?;
    }
    Ok(())
}

/// Take the writer lock (`lock`) for a plan once no other program has its files
/// open. The wait for them is without the lock, so it holds up no other write: a
/// file opened again meanwhile is waited for without it once more, [`BUSY`] in
/// all and not beyond `until`.
pub(crate) fn lock_when_free<L>(root: &Path, plan: &Plan, until: Option<std::time::Instant>, lock: impl Fn() -> Result<L, String>) -> Result<L, String> {
    let mut left = BUSY;
    loop {
        let start = std::time::Instant::now();
        left = until.map_or(left, |u| left.min(u.saturating_duration_since(start)));
        wait_free(root, plan, left, "txn_waits")?;
        left = left.saturating_sub(start.elapsed());
        fault::run("txn_lock");
        let locked = lock()?;
        match wait_free(root, plan, BUSY_LOCKED, "txn_waits_locked") {
            Ok(()) => return Ok(locked),
            Err(e) if left <= BUSY_LOCKED => return Err(e),
            Err(_) => left -= BUSY_LOCKED,
        }
    }
}

/// The content of a file; None when there is none.
fn content_now(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(d) => Ok(Some(d)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A file as it is now, and on Windows held open.
struct Now {
    /// None: there is no such file.
    data: Option<Vec<u8>>,
    /// While this is open, other programs can read the file, but not write into
    /// it, nor replace it (except with a rename of the newer, POSIX kind).
    held: Option<std::fs::File>,
}

/// Read a file to compare and then replace it, on Windows holding it from before
/// the comparison on ([`Now::held`]). A program that has it open for writing
/// makes this busy (like a file that is [`held`]) until `until`; after that the
/// file is only read.
fn hold(path: &Path, until: std::time::Instant) -> std::io::Result<Now> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // others may read, rename and delete it
        match OpenOptions::new().read(true).share_mode(1 | 4).open(path) {
            Ok(mut f) => {
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut f, &mut data)?;
                return Ok(Now { data: Some(data), held: Some(f) });
            }
            Err(e) if e.raw_os_error() == Some(32) && std::time::Instant::now() < until => return Err(e),
            Err(_) => {}
        }
    }
    let _ = until;
    Ok(Now { data: content_now(path)?, held: None })
}

/// Rename `from` over `path` (None: remove `path`), which is what it was when it
/// was compared; `held` is let go only after that.
fn swap(from: Option<&Path>, path: &Path, held: Option<std::fs::File>) -> std::io::Result<()> {
    fault::run("txn_swap");
    let go = || match from {
        Some(t) => std::fs::rename(t, path),
        None => std::fs::remove_file(path),
    };
    match go() {
        // some file systems replace no open file, whatever it shares
        Err(e) if held.is_some() && is_busy(&e) => {
            drop(held);
            go()
        }
        r => r,
    }
}

/// Put the new content of one file in place, unless someone changed the file
/// since the plan was made: it is compared again right before the rename.
fn replace(root: &Path, f: &FileChange, tmp: Option<&str>, until: std::time::Instant) -> Result<(), String> {
    let path = safe_path(root, &f.rel).map_err(|e| format!("{}: {e}", f.rel))?;
    let writers = std::time::Instant::now() + BUSY_LOCKED;
    let done = while_busy(&path, until, || {
        // checked again right before use: a folder may have become a link
        safe_path(root, &f.rel).map_err(std::io::Error::other)?;
        let now = hold(&path, writers.min(until))?;
        if now.data != f.before {
            return Ok(false);
        }
        swap(tmp.map(|t| root.join(t)).as_deref(), &path, now.held).map(|()| true)
    });
    match done {
        Ok(true) => Ok(()),
        Ok(false) => Err(changed_meanwhile(&f.rel)),
        Err(e) => Err(not_replaced(&f.rel, &path, &e)),
    }
}

/// Per-PC state folder (never committed): locks, journals, commit state.
pub fn local_dir(root: &Path) -> PathBuf {
    root.join(".seogo").join("local")
}

fn txn_root(root: &Path) -> PathBuf {
    local_dir(root).join("txn")
}

/// How long commands (commit, sync, server start) wait for a lock.
pub const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A locked file; dropping it lets the lock go. Closing the file is not enough
/// on Linux: the lock belongs to every copy of the open file, and a child that
/// is being started has a copy of all of them until its program runs. So a
/// lock that was only closed can live on for a moment.
#[derive(Debug)]
pub struct Locked(File);

impl Locked {
    /// Take over a file this process has just locked.
    pub(crate) fn of(file: File) -> Locked {
        Locked(file)
    }
}

impl std::ops::Deref for Locked {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

impl std::ops::DerefMut for Locked {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // if this fails, closing the file lets it go
        let _ = self.0.unlock();
    }
}

/// Take an exclusive lock on `path`, waiting up to `timeout`. The error
/// names the lock file so a stuck holder can be found.
pub fn lock_file(path: &Path, timeout: std::time::Duration) -> Result<Locked, String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
    }
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(path).map_err(|e| format!("{}: {e}", util::display_path(path)))?;
    let start = std::time::Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(Locked(f)),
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

/// [`LOCK_TIMEOUT`]; tests of a debug build may set less.
pub(crate) fn command_wait() -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(s) = std::env::var("SEOGO_TEST_LOCK_SECS").ok().and_then(|s| s.parse().ok()) {
        return std::time::Duration::from_secs(s);
    }
    LOCK_TIMEOUT
}

/// Become the writer of the workspace ([`crate::writer`]) for a command, which
/// waits longer than a write tool ([`crate::accept::LIMIT`]).
pub fn write_lock(root: &Path) -> Result<writer::Held, String> {
    writer::hold(root, command_wait()).map_err(|e| format!("{e}; nothing was written"))
}

/// `.seogo`, `.seogo/local` and `.seogo/local/txn` must be real folders
/// (not links or junctions), so journals and locks stay inside the workspace.
pub fn check_local_chain(root: &Path) -> Result<(), String> {
    local_folder(root, &["txn"], false).map(|_| ())
}

/// The folder `.seogo/local/<sub...>`. Every folder on the way (`.seogo`,
/// `local` and each of `sub`) must be a real folder, not a link or a
/// junction, so per-PC state (journals, locks, approvals, setup and
/// schedule state) is never read from or written to a place outside the
/// workspace. With `create`, missing folders are made (and checked again);
/// without it a missing folder ends the check and its path is returned.
pub fn local_folder(root: &Path, sub: &[&str], create: bool) -> Result<PathBuf, String> {
    let mut cur = root.to_path_buf();
    let mut missing = false;
    for seg in [".seogo", "local"].iter().chain(sub) {
        cur.push(seg);
        if missing {
            continue;
        }
        let mut made = false;
        loop {
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(format!("{} is a link; seogo keeps its local state only in real folders", util::display_path(&cur)));
                }
                Ok(m) if !m.is_dir() => return Err(format!("{} is not a folder", util::display_path(&cur))),
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && create && !made => match std::fs::create_dir(&cur) {
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("{}: {e}", util::display_path(&cur))),
                    _ => made = true,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => {
                    missing = true;
                    break;
                }
                Err(e) => return Err(format!("{}: {e}", util::display_path(&cur))),
            }
        }
    }
    Ok(cur)
}

/// Failure injection for seogo's own tests (thread-local, so parallel tests
/// do not see each other's). Only with the `fault-injection` feature, which
/// only the test suite turns on; not part of the public API.
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub mod fault {
    use std::cell::RefCell;
    type Hook = Box<dyn FnOnce()>;
    thread_local! {
        static POINTS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        static HOOKS: RefCell<Vec<(&'static str, Hook)>> = RefCell::new(Vec::new());
    }
    /// Run `f` once when the named step is reached on this thread.
    pub fn on(point: &'static str, f: impl FnOnce() + 'static) {
        HOOKS.with(|h| h.borrow_mut().push((point, Box::new(f))));
    }
    pub(crate) fn run(point: &str) {
        let hook = HOOKS.with(|h| {
            let mut v = h.borrow_mut();
            v.iter().position(|(p, _)| *p == point).map(|i| v.remove(i).1)
        });
        if let Some(f) = hook {
            f();
        }
    }
    /// Make the named step fail once on this thread.
    pub fn set(point: &'static str) {
        POINTS.with(|p| p.borrow_mut().push(point));
    }
    pub(crate) fn hit(point: &str) -> bool {
        POINTS.with(|p| {
            let mut v = p.borrow_mut();
            match v.iter().position(|x| *x == point) {
                Some(i) => {
                    v.remove(i);
                    true
                }
                None => false,
            }
        })
    }
}

/// Without the `fault-injection` feature no step ever fails on purpose.
#[cfg(not(feature = "fault-injection"))]
pub(crate) mod fault {
    #[inline(always)]
    pub(crate) fn run(_point: &str) {}
    #[inline(always)]
    pub(crate) fn hit(_point: &str) -> bool {
        false
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    txn: String,
    /// staging | committing | committed | rollback_failed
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
    /// Nothing is left to roll back: the old content is back, or the file was
    /// never replaced. What it holds from then on is somebody else's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    settled: bool,
    /// Why the last try to put it back failed, when it was not a program that
    /// has it open: this does not pass by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stuck: Option<String>,
}

impl Journal {
    /// Written under a fresh random name (never an existing file, so never
    /// through a hard link someone placed there) and renamed into place.
    fn save(&self, dir: &Path) -> Result<(), String> {
        let p = dir.join("journal.json");
        let text = serde_json::to_string(self).unwrap();
        let until = std::time::Instant::now() + BUSY;
        while_busy(&p, until, || util::replace_via(&dir.join(format!("{JOURNAL_TMP}{}", util::random_hex())), &p, text.as_bytes()))
            .map_err(|e| format!("{}: {e}", util::display_path(&p)))
    }
}

/// Prefix of the temporary file a journal is saved through.
const JOURNAL_TMP: &str = "journal.json.tmp-";

fn tmp_name(rel: &str, stamp: &str, n: usize) -> String {
    let dir = rel.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    format!("{dir}.seogo-tmp-{stamp}-{n}")
}

/// Drop a transaction that changed nothing yet. With `check`, a staged file
/// is removed only if it holds what the journal says it staged.
fn discard(root: &Path, dir: &Path, j: &Journal, check: bool) {
    for f in &j.files {
        if let Some(t) = &f.tmp
            && let Ok(p) = safe_path(root, t)
        {
            let ours = !check || std::fs::read(&p).is_ok_and(|d| Some(sha256(&d)) == f.after);
            if ours {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    remove_new_dirs(root, j);
    let _ = remove_txn_dir(dir);
}

/// Remove the folders a transaction created, if they are empty.
fn remove_new_dirs(root: &Path, j: &Journal) {
    for d in &j.new_dirs {
        if let Ok(p) = safe_path(root, d) {
            let _ = std::fs::remove_dir(p);
        }
    }
}

/// Remove a journal folder: backups first, `journal.json` last, so a folder
/// that is only partly removed still has its journal (or nothing at all).
fn remove_txn_dir(dir: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if e.file_name() == "journal.json" {
            continue;
        }
        let ft = e.file_type()?;
        if ft.is_dir() && !ft.is_symlink() {
            std::fs::remove_dir_all(e.path())?;
        } else {
            std::fs::remove_file(e.path()).or_else(|_| std::fs::remove_dir(e.path()))?;
        }
    }
    match std::fs::remove_file(dir.join("journal.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::remove_dir(dir)
}

fn valid_stamp(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.len() <= 40 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Check a journal read from disk before acting on it: its id is its folder
/// name, every path is a safe workspace path (no `..`, no link on the way,
/// not protected), staged and backup names are the ones seogo itself gives,
/// and each new folder is a parent of one of its files.
fn validate(root: &Path, dir: &Path, j: &Journal, extra: &[String]) -> Result<(), String> {
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if j.txn != name || !valid_stamp(&j.txn) {
        return Err(format!("journal id {:?} does not match its folder {name:?}", j.txn));
    }
    if !matches!(j.state.as_str(), "staging" | "committing" | "committed" | "rollback_failed") {
        return Err(format!("unknown journal state {:?}", j.state));
    }
    let mut seen = std::collections::HashSet::new();
    for (n, f) in j.files.iter().enumerate() {
        if !seen.insert(f.path.to_lowercase()) {
            return Err(format!("{} is listed twice", f.path));
        }
        if let Some(p) = protected(&f.path, extra) {
            return Err(format!("{} is inside protected path {p}", f.path));
        }
        safe_path(root, &f.path)?;
        let want_tmp = f.after.as_ref().map(|_| tmp_name(&f.path, &j.txn, n));
        if f.tmp != want_tmp {
            return Err(format!("{}: unexpected staged file name", f.path));
        }
        if f.backup.as_ref().is_some_and(|b| *b != n.to_string()) {
            return Err(format!("{}: unexpected backup name", f.path));
        }
        if f.after.as_ref().is_some_and(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(format!("{}: bad hash", f.path));
        }
    }
    for d in &j.new_dirs {
        safe_path(root, d)?;
        let prefix = format!("{d}/");
        if protected(d, extra).is_some() || !j.files.iter().any(|f| f.path.starts_with(&prefix)) {
            return Err(format!("new folder {d} is not a parent of a file in the journal"));
        }
    }
    Ok(())
}

/// What rolling back one file takes.
enum Undo {
    /// It holds the old content, or was never replaced.
    Nothing,
    /// It holds what the transaction wrote; put this back (None: remove it).
    Restore(Option<Vec<u8>>),
    /// Somebody changed it after the transaction.
    Changed,
}

fn undo_of(root: &Path, dir: &Path, f: &JournalFile) -> std::io::Result<Undo> {
    undo_read(root, dir, f, |p| Ok(Now { data: content_now(p)?, held: None })).map(|(undo, _)| undo)
}

/// The same with the file read by `read`, and still held if that holds it.
fn undo_read(root: &Path, dir: &Path, f: &JournalFile, read: impl Fn(&Path) -> std::io::Result<Now>) -> std::io::Result<(Undo, Option<std::fs::File>)> {
    let path = safe_path(root, &f.path).map_err(std::io::Error::other)?;
    // the staged file is still there: it never took the place of this one
    let staged = |t: &String| safe_path(root, t).is_ok_and(|p| std::fs::read(p).is_ok_and(|d| Some(sha256(&d)) == f.after));
    if f.settled || f.tmp.as_ref().is_some_and(staged) {
        return Ok((Undo::Nothing, None));
    }
    // the backup must be a plain file in the journal folder, not a link
    let old = match &f.backup {
        Some(b) => Some(read_regular(&dir.join(b)).map_err(|e| std::io::Error::other(format!("backup {b}: {e}")))?),
        None => None,
    };
    if path.is_dir() {
        return Ok((Undo::Changed, None));
    }
    let Now { data, held } = read(&path)?;
    let undo = match data {
        now if now == old => Undo::Nothing,
        now if now.as_ref().map(|d| sha256(d)) == f.after => Undo::Restore(old),
        _ => Undo::Changed,
    };
    Ok((undo, held))
}

/// Why a rollback did not finish.
struct Unfinished {
    why: String,
    /// Only files that other programs have open are in the way: everything else
    /// can be written, and a later write finishes it.
    held: bool,
}

/// Put every file of a committing transaction back to its old content; files
/// that another program has open are tried for `wait`. What is back is noted in
/// the journal, so a later try does not look at it again.
fn roll_back(root: &Path, audit_log: &str, dir: &Path, j: &mut Journal, recovered: bool, wait: std::time::Duration) -> Result<(), Unfinished> {
    let again = j.state == "rollback_failed";
    let until = std::time::Instant::now() + wait;
    let (mut failed, mut held_only) = (Vec::new(), true);
    let txn = j.txn.clone();
    for f in j.files.iter_mut().rev() {
        let path = root.join(&f.path);
        let writers = (std::time::Instant::now() + BUSY_LOCKED).min(until);
        // looked at again before each try: a person's edit is kept
        let done = while_busy(&path, until, || {
            match undo_of(root, dir, f)? {
                Undo::Nothing => {}
                Undo::Changed => return Ok(false),
                Undo::Restore(None) => match undo_read(root, dir, f, |p| hold(p, writers))? {
                    (Undo::Restore(_), held) => swap(None, &path, held)?,
                    (now, _) => return Ok(matches!(now, Undo::Nothing)),
                },
                // through a fresh random name next to the target: the target is
                // replaced atomically, and an existing file (or a hard link to
                // one elsewhere) is never opened
                Undo::Restore(Some(old)) => {
                    let t = path.with_file_name(format!(".seogo-tmp-{txn}-restore-{}", util::random_hex()));
                    util::write_new_file(&t, &old)?;
                    fault::run("txn_restore");
                    // an edit while that was written
                    let r = match undo_read(root, dir, f, |p| hold(p, writers)) {
                        Ok((Undo::Restore(_), held)) => swap(Some(&t), &path, held).map(|()| true),
                        Ok((now, _)) => Ok(matches!(now, Undo::Nothing)),
                        Err(e) => Err(e),
                    };
                    if !matches!(r, Ok(true)) || t.exists() {
                        let _ = std::fs::remove_file(&t);
                    }
                    return r;
                }
            }
            Ok(true)
        });
        f.stuck = None;
        match done {
            Ok(true) => f.settled = true,
            Ok(false) => {
                held_only = false;
                let old = f.backup.as_ref().map_or("there was no such file before".into(), |b| format!("its old content is the file {b} in that folder"));
                failed.push(format!("{}: changed after the transaction; left in place ({old})", f.path));
            }
            Err(e) if open_elsewhere(&path, &e) => {
                failed.push(format!("{} {HELD}", f.path));
            }
            Err(e) => {
                held_only = false;
                failed.push(format!("{}: {e}", f.path));
                f.stuck = Some(e.to_string());
            }
        }
    }
    let done = failed.is_empty();
    // first what is settled, then the staged files that say so too
    j.state = if done { "committing" } else { "rollback_failed" }.into();
    let _ = j.save(dir);
    for t in j.files.iter().filter(|f| f.settled).filter_map(|f| f.tmp.as_ref()) {
        if let Ok(p) = safe_path(root, t) {
            let _ = std::fs::remove_file(p);
        }
    }
    let note = json!({"time": util::now_rfc3339(), "txn": j.txn, "rolled_back": true, "complete": done, "recovered": recovered});
    let noted = if fault::hit("rollback_note") {
        Err("injected failure".to_string())
    } else if done || !again {
        append_audit(root, audit_log, &note)
    } else {
        Ok(())
    };
    if done {
        // without the note the audit log says that the write is in place, so the
        // journal stays for the next recovery. As "staging" it only says that
        // nothing was written: the files are a person's to change again
        if let Err(e) = noted {
            j.state = "staging".into();
            let _ = j.save(dir);
            return Err(Unfinished { why: format!("the old files are back, but this could not be recorded ({e}); the next write tries again"), held: false });
        }
        remove_new_dirs(root, j);
        let _ = remove_txn_dir(dir);
        return Ok(());
    }
    if let Err(e) = noted {
        held_only = false;
        failed.push(e);
    }
    let what = if again { "an earlier rollback did not finish" } else { "rollback incomplete" };
    // the only copy of the old content is never deleted
    Err(Unfinished { why: format!("{what} ({}), backup kept in {}; the next write tries again", failed.join("; "), util::display_path(dir)), held: held_only })
}

/// The files of earlier writes that could not be put back yet, because another
/// program has them open.
fn not_undone(root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(txn_root(root)) else { return Vec::new() };
    let journals = rd.flatten().filter_map(|e| serde_json::from_slice::<Journal>(&read_regular(&e.path().join("journal.json")).ok()?).ok());
    let open = journals.filter(|j| matches!(j.state.as_str(), "committing" | "rollback_failed"));
    open.flat_map(|j| j.files).filter(|f| !f.settled).map(|f| f.path).collect()
}

/// Finish transactions a crash left behind: staging ones are dropped,
/// committing ones are rolled back, committed ones only lose their journal
/// folder. A rollback that did not finish is tried again. While only files that
/// other programs have open are in the way, it waits for the next write and
/// stops only writes to these files; when somebody changed a file meanwhile it
/// is left for a person (`seogo check` lists it).
/// A journal that cannot be read or does not pass [`validate`] is not
/// touched and is an error, so no write runs until a person looks at it.
/// `protected` are the workspace's own protected paths
/// (`write::protected_paths`): a journal that names one is not acted on
/// either. Returns what was done.
pub fn recover(root: &Path, audit_log: &str, protected: &[String]) -> Result<Vec<String>, String> {
    // a server starts also while another process stays the writer
    check_local_chain(root)?;
    if !txn_root(root).exists() || std::fs::read_dir(txn_root(root)).is_ok_and(|mut d| d.next().is_none()) {
        return Ok(Vec::new());
    }
    let _lock = write_lock(root)?;
    recover_locked(root, audit_log, protected)
}

pub(crate) fn recover_locked(root: &Path, audit_log: &str, protected: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    check_local_chain(root)?;
    let txns = txn_root(root);
    let rd = match std::fs::read_dir(&txns) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(format!("{}: {e}", util::display_path(&txns))),
    };
    let mut dirs = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", util::display_path(&txns)))?;
        let ft = e.file_type().map_err(|err| format!("{}: {err}", util::display_path(&e.path())))?;
        if !ft.is_dir() || ft.is_symlink() {
            return Err(format!("{} is not a journal folder; move it away, then retry", util::display_path(&e.path())));
        }
        dirs.push(e.path());
    }
    dirs.sort();
    // journals that stop every write until a person looks at them
    let mut bad = Vec::new();
    for dir in dirs {
        let jp = dir.join("journal.json");
        let text = match read_regular(&jp).and_then(|b| String::from_utf8(b).map_err(std::io::Error::other)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // created but nothing staged yet (the journal comes first),
                // or a cleanup that already removed the journal: only
                // journal save files may be left, and only they are removed
                match remove_journal_leftover(&dir) {
                    Ok(true) => {}
                    Ok(false) => bad.push(format!("{}: no journal", util::display_path(&dir))),
                    Err(e) => bad.push(format!("{}: no journal ({e})", util::display_path(&dir))),
                }
                continue;
            }
            Err(e) => {
                bad.push(format!("{}: {e}", util::display_path(&jp)));
                continue;
            }
        };
        let mut j = match serde_json::from_str::<Journal>(&text) {
            Ok(j) => j,
            Err(e) => {
                bad.push(format!("{}: {e}", util::display_path(&jp)));
                continue;
            }
        };
        if let Err(e) = validate(root, &dir, &j, protected) {
            bad.push(format!("{}: {e}", util::display_path(&jp)));
            continue;
        }
        match j.state.as_str() {
            "staging" => {
                // stopped between the audit entry and the first change
                if let Err(e) = unaudit(root, audit_log, &j.txn) {
                    bad.push(format!("{}: {e}", j.txn));
                    continue;
                }
                discard(root, &dir, &j, true);
                out.push(format!("{}: dropped (nothing was written)", j.txn));
            }
            "committing" | "rollback_failed" => match roll_back(root, audit_log, &dir, &mut j, true, BUSY_LOCKED) {
                Ok(()) => out.push(format!("{}: rolled back", j.txn)),
                Err(e) if e.held => out.push(format!("{}: {}", j.txn, e.why)),
                Err(e) => bad.push(format!("{}: {}", j.txn, e.why)),
            },
            "committed" => match remove_txn_dir(&dir) {
                Ok(()) => out.push(format!("{}: already committed; journal removed", j.txn)),
                Err(e) => out.push(format!("{}: already committed; journal folder not removed yet ({e})", j.txn)),
            },
            _ => {}
        }
    }
    if !bad.is_empty() {
        let done = if out.is_empty() { "nothing else was changed".to_string() } else { format!("finished before stopping: {}", out.join("; ")) };
        return Err(format!(
            "{BLOCKED}: an interrupted write left a journal seogo will not act on by itself ({}); {done}. If a file was changed: compare the backup in that folder with it, put into the file what you want to keep, then delete the folder; reads and memory entries go on meanwhile (`seogo check` lists it; see docs/write-guarantees.md)",
            bad.join("; ")
        ));
    }
    Ok(out)
}

/// Note in the audit log that a transaction never happened, if it is there.
fn unaudit(root: &Path, audit_log: &str, txn: &str) -> Result<(), String> {
    let text = crate::audit::text(&safe_path(root, audit_log)?)?;
    let entries: Vec<Value> =
        text.lines().filter(|l| l.contains(txn)).filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["txn"] == txn).collect();
    if entries.is_empty() || entries.iter().any(|v| v["rolled_back"] == true) {
        return Ok(());
    }
    append_audit(root, audit_log, &json!({"time": util::now_rfc3339(), "txn": txn, "rolled_back": true, "complete": true, "recovered": true}))
}

/// A journal save file: `journal.json.tmp-` and 16 lowercase hex digits
/// ([`util::random_hex`]), or `journal.json.tmp` from development builds
/// before 0.1.0.
fn journal_tmp_name(name: &str) -> bool {
    name == "journal.json.tmp"
        || name.strip_prefix(JOURNAL_TMP).is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The files of a journal folder without `journal.json` that recovery
/// removes by itself ([`remove_journal_leftover`]), or None if it is not
/// such a leftover. Nothing is changed.
fn journal_leftover_files(dir: &Path) -> std::io::Result<Option<Vec<std::path::PathBuf>>> {
    if !dir.file_name().is_some_and(|n| valid_stamp(&n.to_string_lossy())) {
        return Ok(None);
    }
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let ft = e.file_type()?;
        if !ft.is_file() || ft.is_symlink() || !e.file_name().to_str().is_some_and(journal_tmp_name) {
            return Ok(None);
        }
        files.push(e.path());
    }
    Ok(Some(files))
}

/// Remove a journal folder that has no `journal.json`, if it is one seogo
/// left: its name is a transaction id and it holds nothing but plain files
/// with journal save names. Those files and then the empty folder are
/// removed one by one (never recursively). Ok(false): the folder is not
/// such a leftover and nothing was removed; an error listing it stops too.
fn remove_journal_leftover(dir: &Path) -> std::io::Result<bool> {
    let Some(files) = journal_leftover_files(dir)? else { return Ok(false) };
    for f in files {
        std::fs::remove_file(f)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(true)
}

fn unique_stamp() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Read a file seogo wrote itself (a backup or a journal) without following
/// a link: it must be a plain file with no second hard link.
fn read_regular(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let not_plain = || std::io::Error::other("not a plain file (a link or a folder); seogo does not follow it");
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(not_plain());
    }
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never its target
        o.custom_flags(0x0020_0000);
    }
    let mut f = o.open(path)?;
    let m = f.metadata()?;
    if !m.file_type().is_file() || !util::one_name(&f) {
        return Err(not_plain());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let l = std::fs::symlink_metadata(path)?;
        if l.ino() != m.ino() || l.dev() != m.dev() {
            return Err(not_plain());
        }
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(buf)
}

/// What a journal folder stops. Memory entries are not in this list: they
/// use their own per-owner lock and no journal (docs/write-guarantees.md).
pub const BLOCKED: &str = "file writes are blocked (node, resource and wiki writes, event-log changes and `seogo commit`; memory entries are not)";

/// What a folder in `.seogo/local/txn/` means for the next write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leftover {
    /// A write that finished; only its folder is left. The next write (or
    /// server start) removes it; nothing is blocked.
    CleanupPending,
    /// An interrupted write with a journal seogo can act on: the next write
    /// (or server start) drops or rolls it back by itself, once no other
    /// program has its files open.
    Recoverable,
    /// Somebody changed a file after the interrupted write, or seogo will not
    /// act on the journal: file writes stay blocked until a person resolves
    /// it. The text says why.
    NeedsPerson(String),
}

/// Each folder in `.seogo/local/txn/` with what it means ([`Leftover`]),
/// judged by the same checks recovery uses (`protected` as in [`recover`]).
/// Nothing is changed.
pub fn leftover_status(root: &Path, protected: &[String]) -> Vec<(String, Leftover)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(txn_root(root)) else { return out };
    for e in rd.filter_map(|e| e.ok()) {
        let dir = e.path();
        let status = (|| {
            let text = match read_regular(&dir.join("journal.json")) {
                Ok(t) => t,
                // only journal save files: recovery removes the folder by itself
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && matches!(journal_leftover_files(&dir), Ok(Some(_))) => {
                    return Ok(Leftover::CleanupPending);
                }
                Err(e) => return Err(format!("journal: {e}")),
            };
            let j: Journal = serde_json::from_slice(&text).map_err(|e| format!("journal: {e}"))?;
            validate(root, &dir, &j, protected)?;
            Ok(match j.state.as_str() {
                "committed" => Leftover::CleanupPending,
                "staging" => Leftover::Recoverable,
                state => {
                    let stops = j.files.iter().find_map(|f| match undo_of(root, &dir, f) {
                        Ok(Undo::Changed) => Some(format!("{} was changed after it", f.path)),
                        Err(e) if !open_elsewhere(&root.join(&f.path), &e) => Some(format!("{}: {e}", f.path)),
                        Ok(Undo::Restore(_)) => f.stuck.as_ref().map(|e| format!("{} could not be put back: {e}; the next write tries again", f.path)),
                        _ => None,
                    });
                    let what = if state == "rollback_failed" { "an earlier rollback did not finish" } else { "an interrupted write cannot be rolled back" };
                    stops.map_or(Leftover::Recoverable, |why| Leftover::NeedsPerson(format!("{what}: {why}")))
                }
            })
        })()
        .unwrap_or_else(Leftover::NeedsPerson);
        out.push((util::display_path(&dir), status));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Transactions left by a crash or a failed rollback (`.seogo/local/txn/*`).
/// `seogo check` reports them; the backups inside hold the old contents.
pub fn leftovers(root: &Path) -> Vec<String> {
    let mut out: Vec<String> =
        std::fs::read_dir(txn_root(root)).map(|rd| rd.filter_map(|e| e.ok()).map(|e| util::display_path(&e.path())).collect()).unwrap_or_default();
    out.sort();
    out
}

/// Append one entry. The entry of a numbered request names the number
/// ([`crate::requests`]).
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
    if let Some((id, hash)) = crate::requests::current()
        && entry["rolled_back"] != true
    {
        entry["request_id"] = json!(id);
        entry["request_hash"] = json!(hash);
    }
    let mut f = OpenOptions::new().create(true).read(true).append(true).open(&path).map_err(|e| format!("audit: {e}"))?;
    // never append through a second name of a file elsewhere
    if !f.metadata().is_ok_and(|m| m.is_file()) || !util::one_name(&f) {
        return Err(format!("audit: {} is not a plain file with one name (a hard link?); seogo does not append to it", util::display_path(&path)));
    }
    // a last line that was cut (the disk was full, the power failed) must not
    // swallow this entry
    let mut whole = || -> std::io::Result<bool> {
        let mut last = *b"\n";
        if f.seek(SeekFrom::End(0))? > 0 {
            f.seek(SeekFrom::End(-1))?;
            f.read_exact(&mut last)?;
        }
        Ok(last == *b"\n")
    };
    let start = if whole().map_err(|e| format!("audit: {e}"))? { "" } else { "\n" };
    // in one piece: other processes append too
    f.write_all(format!("{start}{entry}\n").as_bytes()).map_err(|e| format!("audit: {e}"))
}

/// How two texts differ, line by line.
pub struct LineDiff {
    /// Lines of the whole change, also when `text` is cut short.
    pub added: usize,
    pub removed: usize,
    /// Removed (-) and added (+) lines with up to 2 lines of context, one
    /// `@@ line N @@` header per place that changes. Cut after 20000 bytes.
    pub text: String,
}

/// Longest time spent looking for the smallest diff; after it (large files
/// with little in common) the diff is still correct but may be larger.
const DIFF_TIME: std::time::Duration = std::time::Duration::from_secs(1);

pub fn line_diff(before: Option<&[u8]>, after: Option<&[u8]>) -> LineDiff {
    let a = String::from_utf8_lossy(before.unwrap_or_default());
    let b = String::from_utf8_lossy(after.unwrap_or_default());
    let al: Vec<&str> = a.lines().collect();
    let bl: Vec<&str> = b.lines().collect();
    let until = std::time::Instant::now() + DIFF_TIME;
    let ops = similar::capture_diff_slices_deadline(similar::Algorithm::Myers, &al, &bl, Some(until));
    let (mut added, mut removed, mut text) = (0, 0, String::new());
    for hunk in similar::group_diff_ops(ops, 2) {
        // the first line that changes, after the context lines
        if let Some(op) = hunk.iter().find(|op| op.tag() != similar::DiffTag::Equal) {
            text.push_str(&format!("@@ line {} @@\n", op.old_range().start + 1));
        }
        for op in hunk {
            let (old, new) = (&al[op.old_range()], &bl[op.new_range()]);
            if op.tag() == similar::DiffTag::Equal {
                old.iter().for_each(|l| text.push_str(&format!(" {l}\n")));
                continue;
            }
            removed += old.len();
            added += new.len();
            old.iter().for_each(|l| text.push_str(&format!("-{l}\n")));
            new.iter().for_each(|l| text.push_str(&format!("+{l}\n")));
        }
    }
    if text.len() > 20000 {
        text.truncate(crate::util::floor_boundary(&text, 20000));
        text.push_str("\n…(diff truncated)\n");
    }
    LineDiff { added, removed, text }
}
