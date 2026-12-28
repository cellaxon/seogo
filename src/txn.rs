//! Atomic multi-file write transactions with conflict detection, rollback,
//! dry-run diffs and an append-only audit log.

use crate::fail::{Fail, Kind};
use crate::{util, writer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom};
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

/// The folder of files that are written before the plan that puts them in their
/// place ([`Moving`]): seogo's own, on the same drive, and never in git.
pub(crate) const INCOMING: &str = "incoming";

/// A new name in that folder, workspace-relative.
pub(crate) fn incoming_name() -> String {
    format!(".seogo/local/{INCOMING}/{}", util::random_hex())
}

/// Whether [`incoming_name`] made it. Nobody else may name a file there.
pub(crate) fn is_incoming(rel: &str) -> bool {
    let name = rel.strip_prefix(".seogo/local/").and_then(|r| r.strip_prefix(INCOMING)).and_then(|r| r.strip_prefix('/'));
    name.is_some_and(is_incoming_name)
}

pub(crate) fn is_incoming_name(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A file that gets another path and keeps its content.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Move {
    pub from: String,
    pub to: String,
}

/// What a plan does besides new texts ([`crate::rename`]).
#[derive(Debug, Default, Clone)]
pub(crate) struct Moving {
    /// All of them at once: two files may take each other's place.
    pub files: Vec<Move>,
    /// Their hashes, for the audit log and `seogo commit`. Files that git ignores
    /// have none.
    pub hashes: std::collections::HashMap<String, String>,
    /// Folders that have nothing in them and are there all the same.
    pub new_dirs: Vec<String>,
    /// Folders that go once they are empty.
    pub old_dirs: Vec<String>,
    /// What is still to be done once the files are in place ([`aside`]).
    pub aside: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Plan {
    pub files: Vec<FileChange>,
    pub(crate) moving: Moving,
    /// Not in the files, and in the confirmation code all the same.
    pub(crate) also: String,
    /// What a dry run says in place of the files and their differences.
    pub(crate) shown: Option<Value>,
    /// Values that differ on every call (record times, event ids, new
    /// resource ids). They are left out of the confirmation code so that the
    /// approved dry run and the real call agree.
    pub volatile: Vec<String>,
    /// Files whose new content seogo derives from the current one (a line
    /// appended to a log, the wiki index). When such a file changes before the
    /// write, the write is planned again; for any other it is a conflict.
    pub derived: std::collections::BTreeSet<String>,
    /// How the derived files change when the write is answered first and saved
    /// later ([`crate::saver`]). None: it is only made at once.
    pub(crate) later: Option<Later>,
    /// What the tool adds to the answer.
    pub(crate) says: serde_json::Map<String, Value>,
    /// Lines with the time of the call in them that were appended last: file ->
    /// (the end of the file, what of it is in the confirmation code). `volatile`
    /// would also leave out other text of the same minute, and only until that
    /// minute is over.
    pub(crate) timed: std::collections::BTreeMap<String, (Vec<u8>, String)>,
    /// (type, id) of everybody who leaves with this write: somebody else must
    /// keep the workspace by the time it is written.
    pub(crate) leaving: Vec<(String, String)>,
}

/// See [`Plan::later`].
#[derive(Debug, Default, Clone)]
pub(crate) struct Later {
    /// The changes of the derived files.
    pub files: Vec<crate::accept_log::FileOp>,
    /// The plan depends on what every wiki page and the log say.
    pub all: bool,
    /// It depends on what the event logs and the resource registry say.
    pub records: bool,
}

/// Where a plan reads what a file says: the folder itself, or a workspace, whose
/// answered writes may not be in the files yet.
pub trait Files {
    fn now(&self, rel: &str) -> Result<Option<Vec<u8>>, String>;
}

impl Files for Path {
    fn now(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        Plan::read(self, rel)
    }
}

impl Files for PathBuf {
    fn now(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        Plan::read(self, rel)
    }
}

impl Files for crate::store::Workspace {
    fn now(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        crate::accept::read(self, rel)
    }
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

/// Why Windows cannot have a file or folder of this name, beside what [`portable_name`]
/// says. On the other systems such files are there, and are left alone.
pub(crate) fn not_on_windows(name: &str) -> Option<String> {
    if let Some(c) = name.chars().find(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | ':' | '\\') || (*c as u32) < 32) {
        return Some(format!("{c:?} is in its name"));
    }
    // it takes the small digits for 1, 2 and 3
    let stem = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    port.is_some_and(|n| matches!(n, "\u{B9}" | "\u{B2}" | "\u{B3}")).then(|| "that is the name of a device".into())
}

/// Whether every system can have this new file. Folders that are there already keep their names, and
/// so does what is only moved (`moved`: the parts of the paths that it had).
pub(crate) fn new_name(root: &Path, rel: &str, moved: &std::collections::HashSet<&str>) -> Result<(), String> {
    let mut there = root.to_path_buf();
    for part in rel.split('/') {
        there.push(part);
        if let Some(why) = not_on_windows(part).filter(|_| !moved.contains(part) && std::fs::symlink_metadata(&there).is_err()) {
            return Err(format!("path {rel:?} is not allowed: Windows cannot have {part:?} ({why})"));
        }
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

/// An entry of `files` in the audit log. `before_lf` is there when the text had
/// CRLF: the hash of what git stores of it where it turns them into LF. A file
/// with both kinds of line end is neither what HEAD has nor what a checkout
/// writes, and only this says that it was committed ([`crate::git::matches_head`]).
pub(crate) fn audit_file(rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> Value {
    let mut v = json!({"path": rel, "before": before.map(sha256), "after": after.map(sha256)});
    if let Some(lf) = before.and_then(with_lf) {
        v["before_lf"] = json!(sha256(&lf));
    }
    v
}

/// The text with LF for its CRLFs. None when it has none, or when git takes it
/// for no text and changes nothing: a NUL or a CR alone.
fn with_lf(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    for (i, b) in text.iter().enumerate() {
        match b {
            0 => return None,
            b'\r' if text.get(i + 1) == Some(&b'\n') => {}
            b'\r' => return None,
            b => out.push(*b),
        }
    }
    (out.len() < text.len()).then_some(out)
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

/// Whether two contents are the same, or the same text with other line ends:
/// `git checkout` may have written it with those.
pub(crate) fn same_text(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    let text = |t: Option<&[u8]>| t.and_then(|t| std::str::from_utf8(t).ok()).map(|t| t.replace("\r\n", "\n"));
    a == b || text(a).is_some_and(|a| text(b).is_some_and(|b| a == b))
}

/// What to write for a whole `text` into a file that says `now`; see [`Plan::put_text`].
pub(crate) fn as_text(now: Option<Vec<u8>>, text: &str) -> Vec<u8> {
    let Some(now) = now else { return text.as_bytes().to_vec() };
    let text = text.replace("\r\n", "\n");
    if std::str::from_utf8(&now).is_ok_and(|n| n.replace("\r\n", "\n") == text) { now } else { text.replace('\n', line_end(&now)).into_bytes() }
}

impl Plan {
    pub fn read(root: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
        let p = safe_path(root, rel)?;
        match std::fs::read(&p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            // (Windows does not even look for a name that it cannot have)
            Err(e) => Err(new_name(root, rel, &Default::default()).err().unwrap_or_else(|| format!("{rel}: {e}"))),
        }
    }

    /// Set the new content of a file (reads its current content once).
    pub fn put<F: Files + ?Sized>(&mut self, files: &F, rel: &str, after: Option<Vec<u8>>) -> Result<(), String> {
        if let Some(p) = protected(rel, &[]) {
            return Err(format!("{rel} is inside protected path {p}"));
        }
        if let Some(f) = self.files.iter_mut().find(|f| f.rel == rel) {
            f.after = after;
            return Ok(());
        }
        let before = files.now(rel)?;
        self.files.push(FileChange { rel: rel.to_string(), before, after });
        Ok(())
    }

    /// [`Plan::put`] for a text that seogo writes as a whole. The file keeps the
    /// line ends it has (`git checkout` may have written it with CRLF), and a
    /// text that differs only in them changes nothing: git would name the file
    /// as changed and have nothing to commit.
    pub fn put_text<F: Files + ?Sized>(&mut self, files: &F, rel: &str, text: &str) -> Result<(), String> {
        let after = as_text(self.content(files, rel)?, text);
        self.put(files, rel, Some(after))
    }

    /// Current planned content of a file.
    pub fn content<F: Files + ?Sized>(&self, files: &F, rel: &str) -> Result<Option<Vec<u8>>, String> {
        match self.files.iter().find(|f| f.rel == rel) {
            Some(f) => Ok(f.after.clone()),
            None => files.now(rel),
        }
    }

    /// The line ends as the last one of the file does: `git checkout` may have
    /// written it with CRLF, and a file with both is like nothing git writes.
    pub fn append_line<F: Files + ?Sized>(&mut self, files: &F, rel: &str, line: &str) -> Result<(), String> {
        self.append_lines(files, rel, &[line.to_string()]).map(|_| ())
    }

    /// [`Plan::append_line`] for many lines at once. Returns what was added.
    fn append_lines<F: Files + ?Sized>(&mut self, files: &F, rel: &str, lines: &[String]) -> Result<Vec<u8>, String> {
        let mut cur = self.content(files, rel)?.unwrap_or_default();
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
        self.put(files, rel, Some(cur))?;
        Ok(added)
    }

    /// [`Plan::append_line`] for a line that has the time in it: of this line only
    /// `known` is in the confirmation code.
    pub fn append_timed_line<F: Files + ?Sized>(&mut self, files: &F, rel: &str, line: &str, known: &str) -> Result<(), String> {
        self.append_timed_lines(files, rel, &[line.to_string()], known)
    }

    /// [`Plan::append_timed_line`] for many lines at once. One call for each file.
    pub fn append_timed_lines<F: Files + ?Sized>(&mut self, files: &F, rel: &str, lines: &[String], known: &str) -> Result<(), String> {
        let added = self.append_lines(files, rel, lines)?;
        self.timed.insert(rel.to_string(), (added, known.to_string()));
        Ok(())
    }

    pub fn changed(&self) -> Vec<&FileChange> {
        self.files.iter().filter(|f| f.before != f.after).collect()
    }

    /// Nothing is to be done, also not after the files (facts of a pack, for example).
    pub fn is_empty(&self) -> bool {
        self.changed().is_empty() && self.moving.files.is_empty() && self.moving.aside.is_none()
    }

    /// It is not answered before it is in the files.
    pub(crate) fn at_once(&self) -> bool {
        self.moving.aside.is_some() || !self.moving.files.is_empty()
    }

    /// Every path that is there before or after it, and not both ways the same.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        let moved = self.moving.files.iter().flat_map(|m| [m.from.as_str(), m.to.as_str()]);
        self.files.iter().filter(|f| f.before != f.after).map(|f| f.rel.as_str()).chain(moved)
    }

    /// [`Plan::paths`] without where seogo itself wrote a file first: what a plan
    /// may be refused for.
    pub(crate) fn named_paths(&self) -> impl Iterator<Item = &str> {
        let own: std::collections::HashSet<&str> = self.moving.files.iter().map(|m| m.from.as_str()).filter(|f| is_incoming(f)).collect();
        self.paths().filter(move |p| !own.contains(p))
    }

    /// The names that copies which are here already get.
    pub(crate) fn moved_in(&self) -> impl Iterator<Item = &str> {
        self.moving.files.iter().filter(|m| is_incoming(&m.from)).map(|m| m.to.as_str())
    }

    /// Put a file that is written already ([`incoming_name`]) in its place. The place
    /// is free, or the plan is refused.
    pub(crate) fn place(&mut self, incoming: &str, to: &str, sha256: &str) {
        self.moving.hashes.insert(incoming.into(), sha256.into());
        self.moving.files.push(Move { from: incoming.into(), to: to.into() });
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
                Some((text, known)) => sha256(&[&self.masked(text)[..], b"\x01", &self.masked(known.as_bytes())].concat()),
                None => sha256(&self.masked(a)),
            });
            s.push_str(&after.unwrap_or_default());
            s.push('\n');
        }
        for m in &self.moving.files {
            // one that was written for this plan has another name each time
            let from = self.moving.hashes.get(&m.from).filter(|_| is_incoming(&m.from)).unwrap_or(&m.from);
            s.push_str(&format!("{from}\0{}\0moved\n", m.to));
        }
        s.push_str(&self.also);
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
        let files = json!([audit_file(rel, Some(before), Some(after))]);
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
        if let Some(v) = &self.shown {
            let mut v = v.clone();
            (v["dry_run"], v["confirm"]) = (json!(true), json!(self.confirm_token()));
            return v;
        }
        let mut files: Vec<Value> = self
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
        files.extend(self.moving.files.iter().filter(|m| is_incoming(&m.from)).map(|m| json!({"path": m.to, "action": "create"})));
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
        if self.is_empty() {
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
        let entry = |stamp: &str, files: &[Value]| {
            vec![
                json!({"time": util::now_rfc3339(), "txn": stamp, "actor": ctx.actor, "room": ctx.room, "tool": ctx.tool, "targets": ctx.targets, "files": files}),
            ]
        };
        self.apply_noted(ctx, false, entry, verify)
    }

    /// [`Plan::apply_locked`] with audit entries of the caller's own (each with
    /// the transaction's id, which it gets with the changed files): one
    /// transaction may be several answered writes ([`crate::saver`]). With
    /// `lasting` every step is on disk before the next one: the journal and the
    /// audit entries before the first file changes, the files before this returns.
    pub(crate) fn apply_noted(
        &self,
        ctx: &Context,
        lasting: bool,
        entries: impl FnOnce(&str, &[Value]) -> Vec<Value>,
        verify: impl FnOnce() -> Result<(), String>,
    ) -> Result<Value, String> {
        let changed = self.changed();
        let moves = &self.moving.files;
        for f in self.named_paths() {
            if let Some(p) = protected(f, ctx.protected) {
                return Err(format!("{f} is inside protected path {p}"));
            }
        }
        // an earlier write whose files are not back yet must not be built on
        for rel in not_undone(ctx.root) {
            if self.paths().any(|f| f.to_lowercase() == rel.to_lowercase()) {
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
        self.free_places(ctx.root)?;
        // folders this transaction creates (removed again on failure)
        let mut new_dirs: Vec<PathBuf> = Vec::new();
        let (made, moved_in) = (changed.iter().filter(|f| f.after.is_some() || moves.is_empty()).map(|f| &f.rel), moves.iter().map(|m| &m.to));
        for rel in made.chain(moved_in).cloned().chain(self.moving.new_dirs.iter().map(|d| format!("{d}/."))) {
            let mut d = safe_path(ctx.root, rel.trim_end_matches("/."))?;
            if !rel.ends_with("/.") {
                d.pop();
            }
            let mut d = Some(d);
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
            moves: moves.clone(),
            step: 0,
            old_dirs: self.moving.old_dirs.clone(),
        };
        let abort = |j: &Journal, err: String| -> Result<Value, String> {
            discard(ctx.root, &dir, j, false);
            Err(err)
        };
        let names = |dir: &Path| [dir, &txn_root(ctx.root)].into_iter().try_for_each(sync_folder).map_err(|e| format!("{}: {e}", util::display_path(dir)));
        journal.save(&dir)?;
        // what a power failure leaves of the staged files or the audit entries has its journal
        if lasting && let Err(e) = names(&dir) {
            return abort(&journal, e);
        }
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
                fault::run("txn_staging");
            }
            if let (Some(before), Some(b)) = (&f.before, &jf.backup)
                && let Err(e) = util::write_new_file(&dir.join(b), before)
            {
                return abort(&journal, format!("backup of {}: {e}", f.rel));
            }
        }
        for d in &new_dirs {
            if let Err(e) = std::fs::create_dir_all(d) {
                return abort(&journal, format!("{}: {e}", util::display_path(d)));
            }
        }
        if let Some(text) = &self.moving.aside
            && let Err(e) = util::write_new_file(&aside(ctx.root, &stamp), text.as_bytes())
        {
            return abort(&journal, e.to_string());
        }
        fault::run("txn_staged");
        // opened by another program since [`lock_when_free`] looked? Rare, and the
        // last moment to stop with nothing to take back. A write that is answered
        // already is tried again anyway
        let busy = if lasting { BUSY_LOCKED } else { BUSY };
        if let Err(e) = wait_free(ctx.root, self, busy, "txn_waits_locked") {
            return abort(&journal, e);
        }
        // audit first: if the log cannot be written nothing changes
        let mut files: Vec<Value> = changed.iter().map(|f| audit_file(&f.rel, f.before.as_deref(), f.after.as_deref())).collect();
        for (m, h) in moves.iter().filter_map(|m| Some((m, self.moving.hashes.get(&m.from)?))) {
            if !is_incoming(&m.from) {
                files.push(json!({"path": m.from, "before": h, "after": null}));
            }
            files.push(json!({"path": m.to, "before": null, "after": h}));
        }
        if let Err(e) = append_audits(ctx.root, ctx.audit_log, &entries(&stamp, &files), lasting) {
            // some of several entries may be there, also after a failed flush
            return match lasting.then(|| unaudit(ctx.root, ctx.audit_log, &stamp, &never(&stamp))) {
                None | Some(Ok(())) => abort(&journal, e),
                Some(Err(u)) => Err(format!("{e}; {u}")),
            };
        }
        fault::run("txn_audited");
        journal.state = journal.under_way().into();
        let named = || if lasting { sync_name(&dir.join("journal.json")) } else { Ok(()) };
        if let Err(e) = journal.save(&dir).and_then(|()| named()) {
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
        let until = std::time::Instant::now() + busy;
        if !moves.is_empty()
            && let Err(e) = move_files(ctx.root, &dir, &mut journal, until, lasting)
        {
            failure = Some(e);
            journal.files.iter_mut().for_each(|f| f.settled = true);
        }
        for (n, f) in changed.iter().enumerate().filter(|_| failure.is_none()) {
            fault::run("txn_replace");
            if let Err(e) = replace(ctx.root, f, journal.files[n].tmp.as_deref(), until) {
                failure = Some(e);
                // this one and the rest are as they were, or as someone else left them
                journal.files[n..].iter_mut().for_each(|f| f.settled = true);
                break;
            }
            fault::run("txn_renaming");
        }
        if lasting
            && failure.is_none()
            && let Err(e) = keep_names(ctx.root, self.paths(), &new_dirs, true)
        {
            failure = Some(format!("the new files could not be brought to disk, rolled back: {e}"));
        }
        // (an empty folder of somebody would be found as theirs)
        if failure.is_none() {
            remove_empty(ctx.root, &journal.old_dirs);
            fault::run("txn_folders");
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
        // on disk before anybody hears of it: what a power failure leaves as
        // `committing` is rolled back
        let file = dir.join("journal.json");
        let flush = || if lasting { sync_name(&file) } else { Ok(()) };
        let failed = |point: &str| if fault::hit_at(point, &file) { Err("injected failure".to_string()) } else { Ok(()) };
        let says_so = marked.is_ok();
        if let Err(e) = marked.and_then(|()| failed("flush_committed")).and_then(|()| flush()) {
            journal.state = journal.under_way().into();
            // the journal says `committed`: a kill while the old files are put back
            // would leave them for the new ones. First it has to say otherwise
            if says_so && let Err(j) = failed("mark_taken_back").and_then(|()| journal.save(&dir)).and_then(|()| flush()) {
                return Err(format!(
                    "could not record the commit ({e}), nor that it is taken back ({j}); the new files are left in place, and the next write finishes this one or takes it back"
                ));
            }
            let err = format!("could not record the commit ({e}); rolled back");
            return Err(match roll_back(ctx.root, ctx.audit_log, &dir, &mut journal, false, BUSY) {
                Ok(()) => err,
                Err(kept) => format!("{err}; {}", kept.why),
            });
        }
        fault::run("txn_committed");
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

impl Plan {
    /// Whether every file that is moved is a plain one with a free place to go to.
    fn free_places(&self, root: &Path) -> Result<(), String> {
        let leaves: std::collections::HashSet<&str> = self.moving.files.iter().map(|m| m.from.as_str()).collect();
        let mut taken = std::collections::HashSet::new();
        for Move { from, to } in &self.moving.files {
            let is = |rel: &str| safe_path(root, rel).map(|p| std::fs::symlink_metadata(p).ok());
            if !is(from)?.is_some_and(|m| m.is_file()) {
                return Err(format!("conflict: {from} is no file any more; nothing written"));
            }
            // (where the case of the letters says nothing, the file itself is there)
            let same = || from != to && from.to_lowercase() == to.to_lowercase() && one_place(&root.join(from), &root.join(to));
            if !taken.insert(to.to_lowercase()) || (is(to)?.is_some() && !leaves.contains(to.as_str()) && !same()) {
                return Err(format!("{to} is there already, and {from} would take its place; nothing was written"));
            }
        }
        Ok(())
    }
}

/// Whether two names lead to one file.
fn one_place(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Where the rest of a transaction is written down: what is done, and never taken
/// back, once its files are in place. It counts when the transaction does
/// ([`counts`]).
pub(crate) fn aside(root: &Path, stamp: &str) -> PathBuf {
    local_dir(root).join(format!("{ASIDE}{stamp}.json"))
}

/// How the names of these files begin.
pub(crate) const ASIDE: &str = "rename-";

/// Whether the transaction with this number is in place for good: its journal is
/// gone or says so.
pub(crate) fn counts(root: &Path, stamp: &str) -> bool {
    let dir = txn_root(root).join(stamp);
    match read_regular(&dir.join("journal.json")) {
        Ok(j) => serde_json::from_slice::<Journal>(&j).is_ok_and(|j| j.state == "committed"),
        Err(_) => !dir.exists(),
    }
}

/// The name a file has while it is moved.
fn on_the_way(to: &str, stamp: &str, n: usize) -> String {
    let dir = to.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    format!("{dir}.seogo-move-{stamp}-{n}")
}

/// Give a file another name; nothing is ever put in the place of another file.
fn rename_free(root: &Path, from: &str, to: &str, until: std::time::Instant) -> Result<(), std::io::Error> {
    let (a, b) = (safe_path(root, from).map_err(std::io::Error::other)?, safe_path(root, to).map_err(std::io::Error::other)?);
    fault::run("txn_move");
    while_busy(&a, until, || match put_new(&a, &b)? || one_file(&a, &b) && std::fs::remove_file(&a).is_ok() {
        true => Ok(()),
        false => Err(std::io::Error::other(format!("{to} is there already"))),
    })
}

/// Move the files, in two steps that the journal knows: first each to a name of its
/// own next to its new place, then all of them in. So two can take each other's
/// place, and from what is there it can always be told how far it came.
fn move_files(root: &Path, dir: &Path, j: &mut Journal, until: std::time::Instant, lasting: bool) -> Result<(), String> {
    let names: Vec<String> = j.moves.iter().enumerate().map(|(n, m)| on_the_way(&m.to, &j.txn, n)).collect();
    let step = |j: &mut Journal, step: u8| -> Result<(), String> {
        j.step = step;
        j.save(dir)?;
        if lasting { sync_name(&dir.join("journal.json")) } else { Ok(()) }
    };
    step(j, 1)?;
    for (m, name) in j.moves.iter().zip(&names) {
        rename_free(root, &m.from, name, until).map_err(|e| not_replaced(&m.from, &root.join(&m.from), &e))?;
    }
    if lasting {
        keep_names(root, names.iter().map(String::as_str), &[], true)?;
    }
    step(j, 2)?;
    for (m, name) in j.moves.iter().zip(&names) {
        rename_free(root, name, &m.to, until).map_err(|e| not_replaced(&m.to, &root.join(name), &e))?;
    }
    Ok(())
}

/// Move the files back, from wherever they are. Returns those that cannot be yet,
/// each with whether only another program is in the way.
fn move_back(root: &Path, dir: &Path, j: &mut Journal, until: std::time::Instant) -> Vec<(String, bool)> {
    let there = |rel: &str| safe_path(root, rel).is_ok_and(|p| std::fs::symlink_metadata(p).is_ok());
    let names: Vec<String> = j.moves.iter().enumerate().map(|(n, m)| on_the_way(&m.to, &j.txn, n)).collect();
    let mut failed = Vec::new();
    let go = |from: &str, to: &str, failed: &mut Vec<(String, bool)>| {
        if let Err(e) = rename_free(root, from, to, until) {
            let held = open_elsewhere(&root.join(from), &e);
            failed.push((if held { format!("{from} {HELD}") } else { format!("{from}: {e}") }, held));
        }
    };
    if j.step == 2 {
        // (it ended while a file had both names, [`link_new`])
        for (m, name) in j.moves.iter().zip(&names).filter(|(m, name)| there(name) && there(&m.to)) {
            if one_file(&root.join(name), &root.join(&m.to)) {
                let _ = std::fs::remove_file(root.join(&m.to));
            }
        }
        // (one that is nowhere was deleted by somebody)
        for (m, name) in j.moves.iter().zip(&names).filter(|(m, name)| !there(name) && there(&m.to)) {
            go(&m.to, name, &mut failed);
        }
        if !failed.is_empty() {
            return failed;
        }
        j.step = 1;
        if let Err(e) = j.save(dir) {
            return vec![(e, false)];
        }
    }
    for (m, name) in j.moves.iter().zip(&names).filter(|(_, name)| there(name)) {
        go(name, &m.from, &mut failed);
    }
    failed
}

/// Files that wait under a name of seogo's own for their old place, which is taken. No
/// backup has them, so it is said where they are.
fn still_moving(root: &Path, j: &Journal) -> Option<String> {
    let there = |rel: &str| safe_path(root, rel).is_ok_and(|p| std::fs::symlink_metadata(p).is_ok());
    let on = j.moves.iter().enumerate().map(|(n, m)| (on_the_way(&m.to, &j.txn, n), &m.from)).filter(|(name, _)| there(name));
    let all: Vec<String> = on.map(|(name, from)| format!("{name} is {from}")).collect();
    let more = if all.len() > 10 { format!(", and {} more in the same folders", all.len() - 10) } else { String::new() };
    (!all.is_empty()).then(|| {
        format!(
            "these files were on their way and are in NO backup: {}{more}. Move away what took the place of each, and the next write puts them back; do not delete the journal folder before that",
            all[..all.len().min(10)].join(", ")
        )
    })
}

/// Remove folders that have nothing in them, the inner ones first.
pub(crate) fn remove_empty(root: &Path, dirs: &[String]) {
    let mut dirs: Vec<PathBuf> = dirs.iter().filter_map(|d| safe_path(root, d).ok()).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let _ = std::fs::remove_dir(d);
    }
}

/// Bring new, renamed and removed names in a folder to disk. Windows has no
/// such call for a folder; there it is done by flushing the renamed file.
pub(crate) fn sync_folder(_dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    crate::calllog::disk_sync(|| std::fs::File::open(_dir)?.sync_all())?;
    Ok(())
}

/// [`sync_folder`] for a folder and those above it, `levels` in all, which may be new
/// too: without their names a power failure takes everything in them. One that
/// may not be looked into is not seogo's and was there before, like those above it.
pub(crate) fn sync_folders(dir: &Path, levels: usize) -> std::io::Result<()> {
    for d in dir.ancestors().take(levels) {
        match sync_folder(d) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => break,
            r => r?,
        }
    }
    Ok(())
}

/// Flush a file that has its content already, with its name. A scanner that looks
/// at the new file lets it go in a moment.
pub(crate) fn sync_file(path: &Path) -> Result<(), String> {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
    let flush = || {
        // Windows flushes only what is open for writing
        let f = OpenOptions::new().read(true).write(cfg!(windows)).open(path)?;
        crate::calllog::disk_sync(|| f.sync_all())?;
        path.parent().map_or(Ok(()), sync_folder)
    };
    while_busy(path, until, flush).map_err(|e| format!("{}: {e}", util::display_path(path)))
}

/// Whether a name gets to disk only with a flush of its file: Windows has no other way.
fn by_file() -> bool {
    cfg!(windows) || fault::by_file()
}

/// Bring the new name of a file to disk whose content was flushed before it was
/// renamed, here and now. Not for one that another process left: its content may
/// be in memory alone ([`sync_file`]).
pub(crate) fn sync_name(path: &Path) -> Result<(), String> {
    if by_file() {
        return sync_file(path);
    }
    path.parent().map_or(Ok(()), sync_folder).map_err(|e| format!("{}: {e}", util::display_path(path)))
}

/// [`sync_name`] of many files. Where each file is flushed by itself, some at a
/// time: the disk then writes down the names of all of them at once.
pub(crate) fn sync_names(paths: &[PathBuf]) -> Result<(), String> {
    if !by_file() {
        let folders: std::collections::BTreeSet<&Path> = paths.iter().filter_map(|p| p.parent()).collect();
        return folders.into_iter().try_for_each(|d| sync_folder(d).map_err(|e| format!("{}: {e}", util::display_path(d))));
    }
    at_once(paths, 2, |p| sync_file(p)).into_iter().collect()
}

/// Do something with each of these, some at a time when there are `many`: a file is
/// mostly waited for. The answers are in the order of the items. (What a test does at
/// a fault point is done on the thread that asked for it alone.)
pub(crate) fn at_once<T: Sync, R: Send>(items: &[T], many: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < many {
        return items.iter().map(work).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let some = || {
        let mut done = Vec::new();
        loop {
            let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(n) else { return done };
            done.push((n, work(item)));
        }
    };
    let mut all = std::thread::scope(|s| {
        let others: Vec<_> = (1..items.len().min(16)).map(|_| s.spawn(some)).collect();
        let mine = some();
        let ended = |e| std::panic::resume_unwind(e);
        others.into_iter().map(|t| t.join().unwrap_or_else(ended)).fold(mine, |mut all, more| {
            all.extend(more);
            all
        })
    });
    all.sort_by_key(|(n, _)| *n);
    all.into_iter().map(|(_, r)| r).collect()
}

/// Bring what a transaction renamed, made and removed to disk: each folder once.
/// `flushed`: the contents were, here and now, before they got their names.
fn keep_names<'a>(root: &Path, changed: impl Iterator<Item = &'a str>, new_dirs: &[PathBuf], flushed: bool) -> Result<(), String> {
    if fault::hit("keep_names") {
        return Err("injected failure".into());
    }
    let mut folders: std::collections::BTreeSet<PathBuf> = new_dirs.iter().filter_map(|d| d.parent()).map(PathBuf::from).collect();
    for rel in changed {
        let path = safe_path(root, rel)?;
        if (by_file() || !flushed) && path.exists() {
            sync_file(&path)?;
        } else {
            folders.extend(path.parent().filter(|d| d.exists()).map(PathBuf::from));
        }
    }
    folders.iter().try_for_each(|d| sync_folder(d).map_err(|e| format!("{}: {e}", util::display_path(d))))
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
pub(crate) fn held(path: &Path) -> bool {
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
pub(crate) fn while_busy<T>(path: &Path, until: std::time::Instant, mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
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
    let changed = plan.changed();
    let there = changed.iter().filter(|f| f.before.is_some()).map(|f| &f.rel).chain(plan.moving.files.iter().map(|m| &m.from));
    for rel in there {
        let path = safe_path(root, rel)?;
        let free = || {
            if !held(&path) {
                return Ok(());
            }
            fault::run(point);
            Err(std::io::Error::from_raw_os_error(32))
        };
        while_busy(&path, until, free).map_err(|e| format!("{}; nothing was written", not_replaced(rel, &path, &e)))?;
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
pub(crate) struct Now {
    /// None: there is no such file.
    pub data: Option<Vec<u8>>,
    /// While this is open, other programs can read the file, but not write into
    /// it, nor replace it (except with a rename of the newer, POSIX kind).
    pub held: Option<std::fs::File>,
}

/// Read a file to compare and then replace it, on Windows holding it from before
/// the comparison on ([`Now::held`]). A program that has it open for writing
/// makes this busy (like a file that is [`held`]) until `until`; after that the
/// file is only read.
pub(crate) fn hold(path: &Path, until: std::time::Instant) -> std::io::Result<Now> {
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

/// Put `from` in the place of `path` (None: remove `path`), which was `now` when it
/// was compared. False: somebody saved it since, and theirs is there.
///
/// On Windows `now` holds the file until it is replaced. Elsewhere the two files
/// take each other's place in one step, and what came out is looked at. What is left:
/// a file system that cannot do that, a file that is removed, and a program that
/// still writes into the file it opened before.
pub(crate) fn swap(from: Option<&Path>, path: &Path, now: Now) -> std::io::Result<bool> {
    fault::run("txn_swap");
    let Now { data, held } = now;
    match (from, &data) {
        (Some(new), None) => return put_new(new, path),
        (Some(new), Some(was)) if held.is_none() => {
            if let Some(done) = exchange(new, path, was) {
                return done;
            }
        }
        _ => {}
    }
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
    .map(|()| true)
}

/// Give `new` the name `path` that no file has. False: one has it by now.
pub(crate) fn put_new(new: &Path, path: &Path) -> std::io::Result<bool> {
    let done = match rename_new(new, path) {
        Some(r) => r,
        // a file system that cannot do it in one step
        None => link_new(new, path),
    };
    fault::run("txn_put");
    match done {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// The same in two steps, of which none can replace a file. One that ends between
/// them leaves a file with both names ([`one_file`]).
fn link_new(new: &Path, path: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(new, path) {
        Ok(()) => {
            fault::run("txn_linked");
            // (a scanner may look at it; one that stays is removed with the rest)
            let _ = while_busy(new, std::time::Instant::now() + BUSY_LOCKED, || std::fs::remove_file(new));
            Ok(())
        }
        // or one without a second name for a file
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists && std::fs::symlink_metadata(path).is_err() => std::fs::rename(new, path),
        Err(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
    }
}

/// Whether these are two names of one file.
fn one_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let id = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()));
        id(a).is_some_and(|x| Some(x) == id(b))
    }
    // ([`link_new`] is never needed on Windows)
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// Give a folder a name that nobody has.
pub(crate) fn rename_new_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_new(from, to).unwrap_or_else(|| match std::fs::symlink_metadata(to) {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    })
}

/// Rename a file, but not over another one, in one step. None: that cannot be done here.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_new(from: &Path, to: &Path) -> Option<std::io::Result<()>> {
    use rustix::{
        fs::{CWD, RenameFlags, renameat_with},
        io::Errno,
    };
    if fault::hit("no_rename_new") {
        return None;
    }
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => None,
        r => Some(r.map_err(Into::into)),
    }
}

#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> Option<std::io::Result<()>> {
    use std::os::windows::ffi::OsStrExt as _;
    // as std does it: a long path needs its full form
    let wide = |p: &Path| -> std::io::Result<Vec<u16>> {
        let p = std::path::absolute(p)?;
        let text = p.as_os_str().to_string_lossy();
        let full = if text.starts_with(r"\\?\") {
            p.clone()
        } else if let Some(share) = text.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{share}"))
        } else {
            let mut full = std::ffi::OsString::from(r"\\?\");
            full.push(&p);
            full.into()
        };
        Ok(full.as_os_str().encode_wide().chain([0]).collect())
    };
    let (from, to) = match (wide(from), wide(to)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Some(Err(e)),
    };
    // SAFETY: both end with a zero and live until the call is over. Without
    // MOVEFILE_REPLACE_EXISTING a name that is taken is an error.
    let done = unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
    Some(if done != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rename_new(_from: &Path, _to: &Path) -> Option<std::io::Result<()>> {
    None
}

/// Let `new` and `path` take each other's place, and back again when what was at
/// `path` is not `was`. None: this file system cannot do that.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exchange(new: &Path, path: &Path, was: &[u8]) -> Option<std::io::Result<bool>> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let turn = || renameat_with(CWD, new, CWD, path, RenameFlags::EXCHANGE);
    let mut placed = std::fs::read(new).ok()?;
    match turn() {
        Ok(()) => {}
        // deleted just now
        Err(rustix::io::Errno::NOENT) => return Some(Ok(false)),
        Err(_) => return None,
    }
    if std::fs::read(new).is_ok_and(|d| d == was) {
        return Some(std::fs::remove_file(new).map(|()| true));
    }
    fault::run("txn_exchanged");
    // What came out goes back. When that brings out what was put there last, nobody saved
    // in between; else it is a newer one, and goes back in its turn
    for _ in 0..100 {
        let back = match std::fs::read(new) {
            Ok(d) => d,
            Err(e) => return Some(Err(e)),
        };
        if let Err(e) = turn() {
            return Some(Err(e.into()));
        }
        if std::fs::read(new).is_ok_and(|d| d == placed) {
            break;
        }
        placed = back;
    }
    Some(Ok(false))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exchange(_new: &Path, _path: &Path, _was: &[u8]) -> Option<std::io::Result<bool>> {
    None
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
        swap(tmp.map(|t| root.join(t)).as_deref(), &path, now)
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
pub fn lock_file(path: &Path, timeout: std::time::Duration) -> Result<Locked, Fail> {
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
                return Err(Kind::Locked.with(format!(
                    "timed out after {}s waiting for lock {} (another seogo write or commit is running)",
                    timeout.as_secs(),
                    util::display_path(path)
                )));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: {e}", util::display_path(path)).into()),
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
    let held = writer::hold(root, command_wait()).map_err(|e| format!("{e}; nothing was written"))?;
    crate::accept_place::nobody_left(root)?;
    Ok(held)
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
/// workspace. `local` has a `.gitignore` of its own: some of what is there is
/// private, and the one of the workspace may be without the rule. With `create`, missing folders are made (and checked again);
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
        if create && *seg == "local" {
            let file = cur.join(".gitignore");
            if std::fs::symlink_metadata(&file).is_err() {
                // (without it the rule of the workspace is still there)
                let _ = std::fs::write(&file, "*\n");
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
    static DIES: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    static PLACES: std::sync::Mutex<Vec<(&str, std::path::PathBuf)>> = std::sync::Mutex::new(Vec::new());
    /// [`set`] for whichever thread gets there with a file in `dir`.
    pub fn set_in(point: &'static str, dir: &std::path::Path) {
        PLACES.lock().unwrap().push((point, dir.into()));
    }
    pub(crate) fn hit_at(point: &str, path: &std::path::Path) -> bool {
        let mut v = PLACES.lock().unwrap();
        let found = v.iter().position(|(p, dir)| *p == point && path.starts_with(dir));
        found.map(|i| v.remove(i)).is_some() || hit(point)
    }
    /// End the process, as a kill does, when any thread reaches the named step.
    pub fn die_at(point: &str) {
        *DIES.lock().unwrap() = Some(point.into());
    }
    /// End this process as a kill does. On Windows `abort` is no such end: the
    /// error reporting of the system may hold the process, with its locks, for as
    /// long as it looks at it.
    pub fn end_now() -> ! {
        #[cfg(windows)]
        // SAFETY: plain Win32 calls with a pseudo handle
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
            TerminateProcess(GetCurrentProcess(), 3);
        }
        std::process::abort()
    }
    /// [`die_at`] for a seogo program: `SEOGO_TEST_DIE` is `<step>@<milliseconds>`;
    /// it dies at the first such step after that time.
    pub fn die_as_told() {
        let Ok(told) = std::env::var("SEOGO_TEST_DIE") else { return };
        let Some((point, ms)) = told.split_once('@').and_then(|(p, ms)| Some((p.to_string(), ms.parse().ok()?))) else { return };
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            die_at(&point);
        });
    }
    /// `SEOGO_TEST_HOLD` is `<step>@<file>`: a disk that stands still. Whoever gets to the
    /// step waits there as long as the file is there; `<file>.at` says that it does.
    fn hold(point: &str) {
        static TOLD: std::sync::OnceLock<Option<(String, std::path::PathBuf)>> = std::sync::OnceLock::new();
        let told = TOLD.get_or_init(|| std::env::var("SEOGO_TEST_HOLD").ok()?.split_once('@').map(|(p, f)| (p.into(), f.into())));
        let Some((_, file)) = told.as_ref().filter(|(p, f)| p == point && f.exists()) else { return };
        let _ = std::fs::write(file.with_extension("at"), "");
        while file.exists() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    /// `SEOGO_TEST_FULL` is a file: a disk without room. As long as it is there, only half of what
    /// is written below the folder it names gets there (without a name: of whatever is written).
    pub(crate) fn write_all(f: &mut std::fs::File, path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        static TOLD: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        let told = TOLD.get_or_init(|| std::env::var_os("SEOGO_TEST_FULL").map(Into::into));
        let folder = told.as_ref().and_then(|t| std::fs::read_to_string(t).ok());
        if folder.is_some_and(|d| d.is_empty() || path.components().any(|c| c.as_os_str() == d.as_str())) {
            f.write_all(&data[..data.len() / 2])?;
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        f.write_all(data)
    }
    /// `SEOGO_TEST_SLOW`: every flush to disk takes this many milliseconds longer.
    pub(crate) fn slow() {
        static BY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let ms = *BY.get_or_init(|| std::env::var("SEOGO_TEST_SLOW").ok().and_then(|s| s.parse().ok()).unwrap_or(0));
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
    /// `SEOGO_TEST_BY_FILE`: names get to disk as on Windows (`tests/power.rs`).
    pub(crate) fn by_file() -> bool {
        std::env::var_os("SEOGO_TEST_BY_FILE").is_some()
    }
    /// What a test wrote behind the end of this program (`tests/update.rs`), so
    /// that copies of one build stand for several versions: `version`, and how it
    /// misbehaves. The first call has to come before the file can be replaced.
    pub fn program() -> &'static serde_json::Value {
        static TOLD: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
        TOLD.get_or_init(|| {
            use std::io::{Read as _, Seek as _, SeekFrom};
            let read = || {
                let mut f = std::fs::File::open(std::env::current_exe().ok()?).ok()?;
                f.seek(SeekFrom::End(-1024)).ok()?;
                let mut end = Vec::new();
                f.read_to_end(&mut end).ok()?;
                let end = String::from_utf8_lossy(&end).into_owned();
                serde_json::from_str(end.rsplit_once(PROGRAM)?.1).ok()
            };
            read().unwrap_or_default()
        })
    }
    /// Comes before the JSON of [`program`].
    pub const PROGRAM: &str = "\nSEOGO-TEST:";
    /// The number in the environment variable `name`, e.g. a shorter wait.
    pub(crate) fn number(name: &str) -> Option<u64> {
        std::env::var(name).ok()?.parse().ok()
    }
    /// Whether this is asked more often than the number in the variable `name` says.
    pub(crate) fn after(name: &'static str) -> bool {
        static ASKED: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
        let Some(n) = number(name) else { return false };
        let mut v = ASKED.lock().unwrap();
        v.push(name);
        v.iter().filter(|a| **a == name).count() as u64 > n
    }
    pub(crate) fn dies_at(point: &str) -> bool {
        static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let told = DIES.lock().unwrap().clone();
        // `<step>#<n>`: only the n-th time it comes there
        match told.as_deref().map(|t| t.split_once('#').unwrap_or((t, "1"))) {
            Some((p, n)) if p == point => SEEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 >= n.parse().unwrap_or(1),
            _ => false,
        }
    }
    /// Run `f` once when the named step is reached on this thread.
    pub fn on(point: &'static str, f: impl FnOnce() + 'static) {
        HOOKS.with(|h| h.borrow_mut().push((point, Box::new(f))));
    }
    pub(crate) fn run(point: &str) {
        if dies_at(point) {
            end_now();
        }
        hold(point);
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
    pub(crate) fn slow() {}
    #[inline(always)]
    pub(crate) fn write_all(f: &mut std::fs::File, _path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
        std::io::Write::write_all(f, data)
    }
    #[inline(always)]
    pub(crate) fn number(_name: &str) -> Option<u64> {
        None
    }
    #[inline(always)]
    pub(crate) fn by_file() -> bool {
        false
    }
    #[inline(always)]
    pub(crate) fn run(_point: &str) {}
    #[inline(always)]
    pub(crate) fn hit(_point: &str) -> bool {
        false
    }
    #[inline(always)]
    pub(crate) fn hit_at(_point: &str, _path: &std::path::Path) -> bool {
        false
    }
    #[inline(always)]
    pub(crate) fn dies_at(_point: &str) -> bool {
        false
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    txn: String,
    /// staging | committing | committed | rollback_failed; with files that are
    /// moved `moving` and `moving_back` in place of the second and the last: seogo
    /// before 0.5.0 does not know these two, and so does not act on half of it
    state: String,
    files: Vec<JournalFile>,
    new_dirs: Vec<String>,
    /// Files that get another path ([`move_files`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moves: Vec<Move>,
    /// How far that is: 1, they are on their way; 2, they go in.
    #[serde(default)]
    step: u8,
    /// Folders that go when they are empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    old_dirs: Vec<String>,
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
    /// The state while files change.
    fn under_way(&self) -> &'static str {
        if self.moves.is_empty() { "committing" } else { "moving" }
    }

    /// The state when they could not all be put back.
    fn not_back(&self) -> &'static str {
        if self.moves.is_empty() { "rollback_failed" } else { "moving_back" }
    }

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

/// Drop a transaction that changed nothing yet. `recovered`: another process
/// made it and was stopped at any point.
fn discard(root: &Path, dir: &Path, j: &Journal, recovered: bool) {
    if recovered {
        remove_staged(root, j);
    } else {
        for p in j.files.iter().filter_map(|f| safe_path(root, f.tmp.as_ref()?).ok()) {
            let _ = std::fs::remove_file(p);
        }
    }
    remove_new_dirs(root, j);
    remove_aside(root, j);
    let _ = remove_txn_dir(dir);
}

fn remove_aside(root: &Path, j: &Journal) {
    let _ = std::fs::remove_file(aside(root, &j.txn));
}

/// Remove what a stopped transaction left next to its files: staged ones and
/// copies on their way back, complete or not. Its number is in their names; what
/// is a link, or has another name too, is not seogo's.
fn remove_staged(root: &Path, j: &Journal) {
    let ours = format!(".seogo-tmp-{}-", j.txn);
    let folders: std::collections::BTreeSet<PathBuf> = j.files.iter().filter_map(|f| Some(safe_path(root, &f.path).ok()?.parent()?.to_path_buf())).collect();
    for e in folders.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(&ours) && read_regular(&e.path()).is_ok() {
            let _ = std::fs::remove_file(e.path());
        }
    }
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
    let moving = matches!(j.state.as_str(), "moving" | "moving_back") && !j.moves.is_empty();
    if !moving && !matches!(j.state.as_str(), "staging" | "committing" | "committed" | "rollback_failed") {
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
    for path in j.moves.iter().flat_map(|m| [&m.from, &m.to]).chain(&j.old_dirs) {
        if let Some(p) = protected(path, extra).filter(|_| !j.moves.iter().any(|m| m.from == *path && is_incoming(path))) {
            return Err(format!("{path} is inside protected path {p}"));
        }
        safe_path(root, path)?;
    }
    for d in &j.new_dirs {
        safe_path(root, d)?;
        let prefix = format!("{d}/");
        // (an empty one goes along with files that are moved)
        let parent = !j.moves.is_empty() || j.files.iter().any(|f| f.path.starts_with(&prefix));
        if protected(d, extra).is_some() || !parent {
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

/// The same with the file read by `read`, and what that gave.
fn undo_read(root: &Path, dir: &Path, f: &JournalFile, read: impl Fn(&Path) -> std::io::Result<Now>) -> std::io::Result<(Undo, Now)> {
    const NOT_READ: Now = Now { data: None, held: None };
    let path = safe_path(root, &f.path).map_err(std::io::Error::other)?;
    // the staged file is still there: it never took the place of this one
    let staged = |t: &String| safe_path(root, t).is_ok_and(|p| !one_file(&p, &path) && std::fs::read(p).is_ok_and(|d| Some(sha256(&d)) == f.after));
    if f.settled || f.tmp.as_ref().is_some_and(staged) {
        return Ok((Undo::Nothing, NOT_READ));
    }
    // the backup must be a plain file in the journal folder, not a link
    let old = match &f.backup {
        Some(b) => Some(read_regular(&dir.join(b)).map_err(|e| std::io::Error::other(format!("backup {b}: {e}")))?),
        None => None,
    };
    if path.is_dir() {
        return Ok((Undo::Changed, NOT_READ));
    }
    // It ended while the two files took each other's place ([`swap`]), and what came out is
    // no text of seogo: somebody saved it at that moment, and it goes back
    let theirs = |t: &String| safe_path(root, t).ok().and_then(|p| read_regular(&p).ok()).filter(|d| old.as_ref() != Some(d));
    let saved = old.as_ref().and(f.tmp.as_ref()).and_then(theirs);
    let now = read(&path)?;
    let undo = match &now.data {
        data if *data == old || saved.is_some() && *data == saved => Undo::Nothing,
        data if saved.is_some() && data.as_ref().map(|d| sha256(d)) == f.after => Undo::Restore(saved),
        data if data.as_ref().map(|d| sha256(d)) == f.after => Undo::Restore(old),
        _ => Undo::Changed,
    };
    Ok((undo, now))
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
    let again = j.state == j.not_back();
    let until = std::time::Instant::now() + wait;
    let (mut failed, mut held_only) = (Vec::new(), true);
    let txn = j.txn.clone();
    for d in j.old_dirs.iter().filter_map(|d| safe_path(root, d).ok()) {
        let _ = std::fs::create_dir_all(d);
    }
    for f in j.files.iter_mut().rev() {
        let path = root.join(&f.path);
        let writers = (std::time::Instant::now() + BUSY_LOCKED).min(until);
        // looked at again before each try: a person's edit is kept
        let done = while_busy(&path, until, || {
            match undo_of(root, dir, f)? {
                Undo::Nothing => {}
                Undo::Changed => return Ok(false),
                Undo::Restore(None) => match undo_read(root, dir, f, |p| hold(p, writers))? {
                    (Undo::Restore(_), now) => return swap(None, &path, now),
                    (undo, _) => return Ok(matches!(undo, Undo::Nothing)),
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
                        Ok((Undo::Restore(_), now)) => swap(Some(&t), &path, now),
                        Ok((undo, _)) => Ok(matches!(undo, Undo::Nothing)),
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
    let stuck = move_back(root, dir, j, until);
    held_only &= stuck.iter().all(|(_, held)| *held);
    failed.extend(stuck.into_iter().map(|(why, _)| why));
    let done = failed.is_empty();
    // first what is settled, then the staged files that say so too
    j.state = if done { j.under_way() } else { j.not_back() }.into();
    let _ = j.save(dir);
    for t in j.files.iter().filter(|f| f.settled).filter_map(|f| f.tmp.as_ref()) {
        if let Ok(p) = safe_path(root, t) {
            let _ = std::fs::remove_file(p);
        }
    }
    // a staged file tells the next try that its target was never replaced
    if recovered && done {
        remove_staged(root, j);
    }
    let note = json!({"time": util::now_rfc3339(), "txn": j.txn, "rolled_back": true, "complete": done, "recovered": recovered});
    let noted = if fault::hit("rollback_note") {
        Err("injected failure".to_string())
    } else if done {
        // the old files are on disk before the note says so; some may be what
        // another process or a person put back
        let back = j.files.iter().map(|f| f.path.as_str()).chain(j.moves.iter().map(|m| m.from.as_str()));
        keep_names(root, back, &[], false).and_then(|()| append_audit(root, audit_log, &note))
    } else if again {
        // the note may have failed the first time, or a kill came before it
        unaudit(root, audit_log, &j.txn, &note)
    } else {
        append_audit(root, audit_log, &note)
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
        remove_aside(root, j);
        let _ = remove_txn_dir(dir);
        return Ok(());
    }
    if let Err(e) = noted {
        held_only = false;
        failed.push(e);
    }
    failed.extend(still_moving(root, j));
    let what = if again { "an earlier rollback did not finish" } else { "rollback incomplete" };
    // the only copy of the old content is never deleted
    Err(Unfinished { why: format!("{what} ({}), backup kept in {}; the next write tries again", failed.join("; "), util::display_path(dir)), held: held_only })
}

/// The files of earlier writes that could not be put back yet, because another
/// program has them open.
pub(crate) fn not_undone(root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(txn_root(root)) else { return Vec::new() };
    let journals = rd.flatten().filter_map(|e| serde_json::from_slice::<Journal>(&read_regular(&e.path().join("journal.json")).ok()?).ok());
    let open = journals.filter(|j| matches!(j.state.as_str(), "committing" | "rollback_failed" | "moving" | "moving_back"));
    open.flat_map(|j| {
        let files = j.files.into_iter().filter(|f| !f.settled).map(|f| f.path);
        files.chain(j.moves.into_iter().flat_map(|m| [m.from, m.to])).collect::<Vec<_>>()
    })
    .collect()
}

/// Transactions that are not over, of whatever process, by number: the hash of what each
/// file says once it is in place (None: it is gone).
pub(crate) fn under_way(root: &Path) -> std::collections::HashMap<String, Vec<(String, Option<String>)>> {
    let dirs = std::fs::read_dir(txn_root(root)).into_iter().flatten().flatten().filter(|e| !is_mark(e));
    dirs.filter_map(|e| {
        let file = e.path().join("journal.json");
        // it may be replaced just now
        let until = std::time::Instant::now() + BUSY_LOCKED;
        let text = match while_busy(&file, until, || read_regular(&file)) {
            Ok(t) => t,
            // begun, or over: the audit log says which
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => Vec::new(),
        };
        let name = e.file_name().to_string_lossy().into_owned();
        match serde_json::from_slice::<Journal>(&text) {
            Ok(j) if j.state == "committed" => None,
            Ok(j) => Some((name, j.files.into_iter().map(|f| (f.path, f.after)).collect())),
            Err(_) => Some((name, Vec::new())),
        }
    })
    .collect()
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
    if !unfinished(root) {
        // files that were just being replaced, by a seogo that is at it or was ended
        if let Some(why) = crate::swap::go_on(root, std::time::Duration::from_secs(10)) {
            eprintln!("seogo: {why}");
        }
        return Ok(Vec::new());
    }
    // also while answered writes wait: they start from what was there before
    let _lock = writer::hold(root, command_wait())?;
    recover_locked(root, audit_log, protected)
}

/// Whether there is a journal: of a write under way, or of one that was ended.
pub(crate) fn unfinished(root: &Path) -> bool {
    let d = txn_root(root);
    d.exists() && !std::fs::read_dir(d).is_ok_and(|d| d.flatten().all(|e| is_mark(&e)))
}

/// The mark that answered writes wait ([`crate::accept_place`]) is no journal.
fn is_mark(e: &std::fs::DirEntry) -> bool {
    e.file_name() == crate::accept_place::MARK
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
        if is_mark(&e) {
            continue;
        }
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
                if let Err(e) = unaudit(root, audit_log, &j.txn, &never(&j.txn)) {
                    bad.push(format!("{}: {e}", j.txn));
                    continue;
                }
                discard(root, &dir, &j, true);
                out.push(format!("{}: dropped (nothing was written)", j.txn));
            }
            "committing" | "rollback_failed" | "moving" | "moving_back" => match roll_back(root, audit_log, &dir, &mut j, true, BUSY_LOCKED) {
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
        return Err(format!("{BLOCKED}: an interrupted write left a journal seogo will not act on by itself ({}); {done}{UNBLOCK}", bad.join("; ")));
    }
    Ok(out)
}

/// What is noted of a transaction that never happened.
fn never(txn: &str) -> Value {
    json!({"time": util::now_rfc3339(), "txn": txn, "rolled_back": true, "complete": true, "recovered": true})
}

/// Add this note to the audit log if the transaction is there without one.
fn unaudit(root: &Path, audit_log: &str, txn: &str, note: &Value) -> Result<(), String> {
    let text = crate::audit::text(&safe_path(root, audit_log)?)?;
    let entries: Vec<Value> =
        text.lines().filter(|l| l.contains(txn)).filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["txn"] == txn).collect();
    if entries.is_empty() || entries.iter().any(|v| v["rolled_back"] == true) {
        return Ok(());
    }
    append_audit(root, audit_log, note)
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

/// How a person puts that right.
pub(crate) const UNBLOCK: &str = ". If a file was changed: compare the backup in that folder with it, put into the file what you want to keep, then delete the folder; reads and memory entries go on meanwhile (`seogo check` lists it; see docs/write-guarantees.md)";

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
    for e in rd.filter_map(|e| e.ok()).filter(|e| !is_mark(e)) {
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
                    let what = if state == j.not_back() { "an earlier rollback did not finish" } else { "an interrupted write cannot be rolled back" };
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
    let mut out: Vec<String> = std::fs::read_dir(txn_root(root))
        .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| !is_mark(e)).map(|e| util::display_path(&e.path())).collect())
        .unwrap_or_default();
    out.sort();
    out
}

/// Append one entry. The entry of a numbered request names the number
/// ([`crate::requests`]).
pub fn append_audit(root: &Path, audit_log: &str, entry: &Value) -> Result<(), String> {
    // without this note a write that was taken back counts as saved
    append_audits(root, audit_log, std::slice::from_ref(entry), entry["rolled_back"] == true)
}

/// [`append_audit`] for several entries at once; with `lasting` they are on
/// disk when this returns.
fn append_audits(root: &Path, audit_log: &str, entries: &[Value], lasting: bool) -> Result<(), String> {
    let path = safe_path(root, audit_log)?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("audit: {e}"))?;
    }
    let mut text = String::new();
    for entry in entries {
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
            if !hash.is_empty() {
                entry["request_hash"] = json!(hash);
            }
        }
        text.push_str(&format!("{entry}\n"));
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
    fault::write_all(&mut f, &path, format!("{start}{text}").as_bytes()).map_err(|e| format!("audit: {e}"))?;
    if lasting {
        crate::calllog::disk_sync(|| f.sync_all()).and_then(|()| path.parent().map_or(Ok(()), sync_folder)).map_err(|e| format!("audit: {e}"))?;
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Also where the path is longer than Windows takes without its full form.
    #[test]
    fn a_new_name_never_takes_the_place_of_a_file() {
        let d = tempfile::tempdir().unwrap();
        let deep = d.path().join("a".repeat(120)).join("b".repeat(120));
        std::fs::create_dir_all(&deep).unwrap();
        for dir in [d.path(), &deep] {
            let (new, path) = (dir.join("new \u{e9}.md"), dir.join("page.md"));
            std::fs::write(&new, "one").unwrap();
            assert!(put_new(&new, &path).unwrap() && !new.exists());
            std::fs::write(&new, "two").unwrap();
            assert!(!put_new(&new, &path).unwrap());
            assert!(!put_new(&new, dir).unwrap(), "a folder");
            assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&new).unwrap()), (b"one".to_vec(), b"two".to_vec()));
            assert!(put_new(&dir.join("nowhere"), &dir.join("x")).is_err());
        }
    }
}
