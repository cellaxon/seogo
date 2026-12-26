//! Markdown memory backend: one file per entry.
//!
//! ```text
//! memories/<owner>/<id>.md
//!
//! ---
//! format: seogo-memory/1
//! id: 01JFZ3V7Q8M6W2X9K4T5R1N0BC
//! owner: person:0001
//! date: 2026-01-02
//! tags: ["history"]
//! status: active
//! created: 2026-01-02T10:00:00.000Z
//! updated: 2026-01-02T10:00:00.000Z
//! source: "mcp:HR:tester"
//! reason: ""
//! ---
//! The fact. Several lines are kept verbatim.
//! ```
//!
//! One file per entry means two PCs that add or archive different entries
//! never touch the same file, so git merges them without conflicts. A file
//! that does not parse is reported (`problems`) and skipped; the others load.
//!
//! The earlier layout (one `<owner>.md` per owner with `## Active` and
//! `## Archived` sections and a metadata comment per entry) is still read, and
//! entries in it can still be archived. `upgrade` converts it to one file per
//! entry; new entries are always written in the new layout.

use super::{ACTIVE, ARCHIVED, Backend, Change, MemoryItem, apply_changes, safe_owner};
use crate::accept_log::FileOp;
use crate::fail::{Fail, Kind};
use crate::private::Fence;
use crate::util;
use crate::waiting::{Shared, Waiting};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

type Hook = Box<dyn Fn(&Path) + Send + Sync>;

/// Current file format.
pub const FORMAT: &str = "seogo-memory/1";

pub struct MarkdownStore {
    dir: PathBuf,
    active: String,
    archived: String,
    /// Type of the owners, written as `owner: <type>:<id>` when known.
    owner_type: Option<String>,
    /// Test hook run after the new file is staged and before it replaces the
    /// old one (used to simulate a concurrent edit).
    #[doc(hidden)]
    pub before_commit: Mutex<Option<Hook>>,
    problems: Mutex<Vec<String>>,
    /// The workspace and its answered writes that are not in the files yet.
    over: Option<(PathBuf, Shared)>,
    fence: Option<Fence>,
    /// The entries as they were last read, by owner and file name.
    read: Mutex<HashMap<String, HashMap<String, Read>>>,
}

/// An entry file as it was read (None: not an entry), with its time and size.
type Read = (Stamp, Option<MemoryItem>);

/// A file changed this recently may change again without a new time.
const TOO_NEW: Duration = Duration::from_secs(3);

type Stamp = (SystemTime, u64);

fn stamp(m: &std::fs::Metadata) -> Option<Stamp> {
    m.modified().ok().map(|t| (t, m.len()))
}

/// The same stamp later will mean the same content.
fn settled(s: &Stamp) -> bool {
    s.0.elapsed().is_ok_and(|age| age > TOO_NEW)
}

/// The files of the store with the waiting writes on top, as they are at one
/// moment: taken before the first file is read, because a write leaves the
/// layer only when it is in its file.
struct View {
    root: PathBuf,
    waiting: Arc<Waiting>,
}

impl View {
    fn rel(&self, path: &Path) -> String {
        util::rel(&self.root, path)
    }

    /// A file as it will be. None: nothing waits for it.
    fn waits(&self, path: &Path) -> Option<Option<Vec<u8>>> {
        let rel = self.rel(path);
        self.waiting.has(&rel).then(|| self.waiting.content(&rel, || Ok::<_, ()>(std::fs::read(path).ok())).ok().flatten())
    }

    fn bytes(&self, path: &Path) -> Option<Vec<u8>> {
        self.waits(path).unwrap_or_else(|| std::fs::read(path).ok())
    }

    fn text(&self, path: &Path) -> Result<String, String> {
        match self.waits(path) {
            None => util::read_text(path),
            Some(b) => b.ok_or_else(|| format!("{}: no such file", path.display())).and_then(|b| strict_text(&b, path)),
        }
    }
}

impl MarkdownStore {
    pub fn open(dir: &Path, active: &str, archived: &str) -> Result<Self, String> {
        Self::open_typed(dir, active, archived, None)
    }

    pub fn open_typed(dir: &Path, active: &str, archived: &str, owner_type: Option<String>) -> Result<Self, String> {
        if dir.exists() && std::fs::symlink_metadata(dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("{}: memory folder must not be a symlink", dir.display()));
        }
        // the folder is created on the first write, so reads and dry runs leave no trace
        Ok(MarkdownStore {
            dir: dir.to_path_buf(),
            active: active.into(),
            archived: archived.into(),
            owner_type,
            before_commit: Mutex::new(None),
            problems: Mutex::new(Vec::new()),
            over: None,
            fence: None,
            read: Default::default(),
        })
    }

    /// The store of a workspace whose writes may be answered before they are in
    /// the files.
    pub(crate) fn over(self, root: &Path, waiting: Shared, fence: Option<Fence>) -> Self {
        MarkdownStore { over: Some((root.to_path_buf(), waiting)), fence, ..self }
    }

    fn fenced<'a>(&self, owner: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), String> {
        self.fence.as_ref().map_or(Ok(()), |f| f.before_write(owner, ids))
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashMap<String, Read>>> {
        self.read.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn view(&self) -> View {
        let (root, waiting) = match &self.over {
            Some((r, w)) => (r.clone(), w.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            None => Default::default(),
        };
        View { root, waiting }
    }

    fn no_symlink(p: &Path) -> Result<(), String> {
        if std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("{}: symlinks are refused", p.display()));
        }
        Ok(())
    }

    /// `<dir>/<owner>.md` (earlier layout).
    fn legacy_file(&self, owner: &str) -> Result<PathBuf, String> {
        safe_owner(owner)?;
        let p = self.dir.join(format!("{owner}.md"));
        Self::no_symlink(&p)?;
        Ok(p)
    }

    /// `<dir>/<owner>/<id>.md`.
    fn item_file(&self, owner: &str, id: &str) -> Result<PathBuf, String> {
        safe_owner(owner)?;
        safe_owner(id).map_err(|_| format!("invalid memory id {id:?}"))?;
        let d = self.dir.join(owner);
        Self::no_symlink(&d)?;
        let p = d.join(format!("{id}.md"));
        Self::no_symlink(&p)?;
        Ok(p)
    }

    fn lock_path(&self, owner: &str) -> Result<PathBuf, String> {
        let d = self.dir.join(".locks");
        super::lock_dir(&d)?;
        Ok(d.join(format!("{owner}.lock")))
    }

    /// One entry file, by the rules of [`MarkdownStore::scan`].
    fn read_item(&self, view: &View, owner: &str, id: &str) -> Option<MemoryItem> {
        let path = self.item_file(owner, id).ok()?;
        // a link is never read, and the name must be spelled like this
        if view.waits(&path).is_none() && !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            return None;
        }
        view.text(&path).and_then(|t| parse_item(&t)).ok().filter(|m| m.owner == owner && m.id == id)
    }

    /// Every legacy owner file and entry file, with every folder or entry
    /// that could not be listed, from one walk (a listing error must never
    /// look like an empty folder, and a second walk could see something else).
    fn listing(&self, view: &View) -> Listing {
        let mut l = self.on_disk();
        let paths: Vec<PathBuf> = view.waiting.paths().map(|p| view.root.join(p)).collect();
        for path in paths {
            let Ok(rel) = path.strip_prefix(&self.dir) else { continue };
            let names: Vec<String> = rel.iter().map(|n| n.to_string_lossy().to_string()).collect();
            let (list, owner) = match &names[..] {
                [file] if file.ends_with(".md") => (&mut l.legacy, file.trim_end_matches(".md").to_string()),
                [owner, file] if file.ends_with(".md") => (&mut l.items, owner.clone()),
                _ => continue,
            };
            list.retain(|(_, p, _)| *p != path);
            if view.bytes(&path).is_some() {
                list.push((owner, path, None));
            }
        }
        l.items.sort();
        l.legacy.sort();
        l
    }

    fn on_disk(&self) -> Listing {
        let mut l = Listing::default();
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return l,
            Err(e) => {
                l.errors.push(format!("{}: {e}", self.dir.display()));
                return l;
            }
        };
        for e in rd {
            let e = match e {
                Ok(e) => e,
                Err(err) => {
                    l.errors.push(format!("{}: {err}", self.dir.display()));
                    continue;
                }
            };
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            // file_type() does not follow symlinks: a link is never read
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(err) => {
                    l.errors.push(format!("{name}: {err}"));
                    continue;
                }
            };
            if ft.is_file() {
                if name.ends_with(".md") {
                    l.legacy.push((name.trim_end_matches(".md").to_string(), e.path(), None));
                }
                continue;
            }
            if !ft.is_dir() {
                continue;
            }
            let inner = if crate::txn::fault::hit("memory_list_owner") { Err(std::io::Error::other("injected failure")) } else { std::fs::read_dir(e.path()) };
            let inner = match inner {
                Ok(rd) => rd,
                Err(err) => {
                    l.errors.push(format!("{name}: {err}"));
                    continue;
                }
            };
            for f in inner {
                let f = match f {
                    Ok(f) => f,
                    Err(err) => {
                        l.errors.push(format!("{name}: {err}"));
                        continue;
                    }
                };
                let fname = f.file_name().to_string_lossy().to_string();
                if fname.starts_with('.') || !fname.ends_with(".md") {
                    continue;
                }
                match f.file_type() {
                    Ok(t) if t.is_file() => l.items.push((name.clone(), f.path(), f.metadata().ok().as_ref().and_then(stamp))),
                    Ok(_) => {}
                    Err(err) => l.errors.push(format!("{name}/{fname}: {err}")),
                }
            }
        }
        l
    }

    /// Every entry, and a description of each file that could not be read.
    pub fn scan(&self) -> (Vec<MemoryItem>, Vec<String>) {
        let mut items: Vec<MemoryItem> = Vec::new();
        let mut problems = Vec::new();
        let rel = |p: &Path| p.strip_prefix(&self.dir).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.display().to_string());
        let view = self.view();
        let listing = self.listing(&view);
        problems.extend(listing.errors);
        // what was read stays for the first write to each owner, and for the
        // next look at a store of which one file changed
        let was = std::mem::take(&mut *self.kept());
        let mut now: HashMap<String, HashMap<String, Read>> = HashMap::new();
        for (owner, path, stamp) in listing.items {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let kept = was.get(&owner).and_then(|f| f.get(&name)).filter(|(s, _)| Some(*s) == stamp).and_then(|(_, m)| m.clone());
            let read = kept.map_or_else(|| view.text(&path).and_then(|t| parse_item(&t)), Ok);
            match read {
                Ok(m) if m.owner != owner => problems.push(format!("{}: owner {} does not match its folder", rel(&path), m.owner)),
                Ok(m) if path.file_stem().is_none_or(|s| s.to_string_lossy() != m.id) => {
                    problems.push(format!("{}: id {} does not match the file name", rel(&path), m.id))
                }
                Ok(m) => {
                    if let Some(s) = stamp.filter(settled) {
                        now.entry(owner).or_default().insert(name, (s, Some(m.clone())));
                    }
                    items.push(m)
                }
                Err(e) => problems.push(format!("{}: {e}", rel(&path))),
            }
        }
        *self.kept() = now;
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut dup = Vec::new();
        for m in &items {
            if !seen.insert(m.id.clone()) {
                dup.push(format!("{}/{}.md: id {} is used by more than one entry", m.owner, m.id, m.id));
            }
        }
        problems.extend(dup);
        for (owner, path, _) in listing.legacy {
            match view.text(&path).and_then(|t| self.parse(&owner, &t)) {
                Ok(list) => {
                    for m in list {
                        if seen.insert(m.id.clone()) {
                            items.push(m);
                        } else {
                            problems.push(format!("{}: entry {} also exists as its own file; the file wins (run `seogo memory upgrade`)", rel(&path), m.id));
                        }
                    }
                }
                Err(e) => problems.push(format!("{}: {e}", rel(&path))),
            }
        }
        (items, problems)
    }

    /// Files that could not be read at the last scan.
    pub fn problems(&self) -> Vec<String> {
        let (_, p) = self.scan();
        p
    }

    pub fn render_item(&self, m: &MemoryItem) -> String {
        render_item(m, self.owner_type.as_deref())
    }

    /// Render the earlier one-file-per-owner layout.
    pub fn render(&self, owner: &str, items: &[MemoryItem]) -> String {
        let mut items: Vec<&MemoryItem> = items.iter().collect();
        items.sort_by_key(|m| m.sort_key());
        let mut out = format!("# {owner}\n");
        for (heading, status) in [(&self.active, ACTIVE), (&self.archived, ARCHIVED)] {
            out.push_str(&format!("\n## {heading}\n\n"));
            for m in items.iter().filter(|m| m.status == status) {
                out.push_str(&render_legacy_entry(m));
            }
        }
        out
    }

    /// Parse the earlier one-file-per-owner layout.
    pub fn parse(&self, owner: &str, text: &str) -> Result<Vec<MemoryItem>, String> {
        let text = util::normalize_newlines(text);
        let mut items = Vec::new();
        let mut section: Option<&str> = None;
        let mut entry: Option<Vec<String>> = None;
        let header = format!("# {owner}");
        for (i, line) in text.lines().enumerate() {
            let at = || format!("{owner}.md:{}", i + 1);
            if let Some(cur) = &mut entry {
                if let Some(rest) = line.strip_prefix("  ") {
                    if let Some(meta) = rest.trim_end().strip_prefix("<!-- seogo ").and_then(|r| r.strip_suffix(" -->")) {
                        let lines_of = entry.take().unwrap();
                        let status = section.ok_or_else(|| format!("{}: entry outside a section", at()))?;
                        items.push(parse_legacy_entry(owner, &lines_of, meta, status).map_err(|e| format!("{}: {e}", at()))?);
                    } else {
                        cur.push(rest.to_string());
                    }
                    continue;
                }
                return Err(format!("{}: entry without metadata comment", at()));
            }
            let line = line.trim_end();
            if line.is_empty() || (i == 0 && line == header) {
                continue;
            }
            if let Some(h) = line.strip_prefix("## ") {
                section = Some(if h == self.active {
                    ACTIVE
                } else if h == self.archived {
                    ARCHIVED
                } else {
                    return Err(format!("{}: unknown section {h:?}", at()));
                });
                continue;
            }
            if let Some(first) = line.strip_prefix("- ") {
                entry = Some(vec![first.to_string()]);
                continue;
            }
            return Err(format!("{}: unexpected content (seogo memory files are machine-maintained)", at()));
        }
        if entry.is_some() {
            return Err(format!("{owner}.md: last entry has no metadata comment"));
        }
        Ok(items)
    }

    /// Apply several file changes as one: every new content is staged
    /// first, nothing is switched if any file changed since it was read, and
    /// if a switch fails the files already switched get their old content
    /// back. Each file is replaced by an atomic rename.
    fn write_all(&self, ops: &[Op]) -> Result<(), Fail> {
        let mut tmps: Vec<Option<PathBuf>> = Vec::new();
        let drop_tmps = |tmps: &[Option<PathBuf>]| {
            for t in tmps.iter().flatten() {
                let _ = std::fs::remove_file(t);
            }
        };
        for op in ops {
            match &op.after {
                Some(text) => match stage(&op.path, text.as_bytes(), "tmp") {
                    Ok(t) => tmps.push(Some(t)),
                    Err(e) => {
                        drop_tmps(&tmps);
                        return Err(e.into());
                    }
                },
                None => tmps.push(None),
            }
        }
        if let Some(h) = self.before_commit.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            for op in ops {
                h(&op.path);
            }
        }
        for op in ops {
            if std::fs::read(&op.path).ok() != op.before {
                drop_tmps(&tmps);
                return Err(Kind::Conflict.with(format!("conflict: {} was changed by someone else; nothing written", op.path.display())));
            }
        }
        for (k, op) in ops.iter().enumerate() {
            let r = match &tmps[k] {
                Some(t) => std::fs::rename(t, &op.path),
                None => std::fs::remove_file(&op.path),
            };
            if let Err(e) = r {
                drop_tmps(&tmps[k..]);
                let mut kept = Vec::new();
                for done in ops[..k].iter().rev() {
                    let undo = match &done.before {
                        Some(b) => stage(&done.path, b, "undo").and_then(|t| std::fs::rename(&t, &done.path).map_err(|e| e.to_string())),
                        None => std::fs::remove_file(&done.path).map_err(|e| e.to_string()),
                    };
                    if let Err(u) = undo {
                        kept.push(format!("{}: {u}", done.path.display()));
                    }
                }
                let undo = if kept.is_empty() { "earlier files restored".to_string() } else { format!("could not restore {}", kept.join("; ")) };
                return Err(format!("{}: {e} ({undo})", op.path.display()).into());
            }
        }
        Ok(())
    }

    /// Write these entry files, all or none (every new content is on disk
    /// before the first file is switched, so a full disk changes nothing).
    /// Each entry comes with what its file said when it was read (None = no
    /// file): one that says something else by now stops the write.
    pub(super) fn put(&self, items: &[(MemoryItem, Option<MemoryItem>)]) -> Result<(), Fail> {
        let mut ops = Vec::new();
        for (m, was) in items {
            let path = self.item_file(&m.owner, &m.id)?;
            let before = std::fs::read(&path).ok();
            let now = before.as_ref().map(|b| strict_text(b, &path).and_then(|t| parse_item(&t)));
            if now.map(|r| r.ok()) != was.clone().map(Some) {
                return Err(Kind::Conflict.with(format!("conflict: {} was changed by someone else; nothing written", path.display())));
            }
            let text = self.render_item(m);
            if before.as_deref() != Some(text.as_bytes()) {
                ops.push(Op { path, before, after: Some(text) });
            }
        }
        self.write_all(&ops)
    }

    /// Remove staged files a crash in the middle of a write left behind. Only
    /// for a folder nobody else is writing to.
    pub(super) fn sweep_staged(&self) {
        for d in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter(|d| d.file_type().is_ok_and(|t| t.is_dir())) {
            for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                let n = f.file_name().to_string_lossy().to_string();
                if n.starts_with('.') && (n.contains(".md.tmp") || n.contains(".md.undo")) && f.file_type().is_ok_and(|t| t.is_file()) {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }

    /// The new content of a legacy owner file after `changes` (None = remove it).
    fn legacy_op(&self, view: &View, owner: &str, changes: &[Change]) -> Result<Op, Fail> {
        let path = self.legacy_file(owner)?;
        let before = view.bytes(&path);
        let mut items = match &before {
            Some(b) => self.parse(owner, &crate::inputs::decode(&path, b.clone())?)?,
            None => Vec::new(),
        };
        apply_changes(&mut items, owner, changes)?;
        let after = (!items.is_empty()).then(|| self.render(owner, &items));
        Ok(Op { path, before, after })
    }

    /// The file changes that make these changes.
    fn ops(&self, owner: &str, changes: &[Change]) -> Result<Vec<Op>, Fail> {
        safe_owner(owner)?;
        let view = self.view();
        let legacy = self.legacy_ids(&view, owner);
        let mut ops: Vec<Op> = Vec::new();
        let mut legacy_changes: Vec<Change> = Vec::new();
        for c in changes {
            match c {
                Change::Insert(m) => {
                    if m.owner != owner {
                        return Err("owner mismatch".into());
                    }
                    let p = self.item_file(owner, &m.id)?;
                    if view.waits(&p).map_or_else(|| p.exists(), |w| w.is_some()) || legacy.contains(&m.id) || ops.iter().any(|o| o.path == p) {
                        return Err(Kind::Exists.with(format!("memory {} already exists", m.id)));
                    }
                    ops.push(Op { path: p, before: None, after: Some(self.render_item(m)) });
                }
                Change::Replace { item, old } => {
                    let p = self.item_file(owner, &item.id)?;
                    if ops.iter().any(|o| o.path == p) {
                        return Err(format!("memory {} is changed twice in one write", item.id).into());
                    }
                    if view.waits(&p).map_or_else(|| p.exists(), |w| w.is_some()) {
                        let before = match view.waits(&p).flatten() {
                            Some(b) => b,
                            None => std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?,
                        };
                        // also an edit by hand that left `updated` as it was
                        if parse_item(&crate::inputs::decode(&p, before.clone())?)? != **old {
                            return Err(Kind::Conflict.with(format!("conflict: memory {} was changed concurrently", item.id)));
                        }
                        ops.push(Op { path: p, before: Some(before), after: Some(self.render_item(item)) });
                    } else if legacy.contains(&item.id) {
                        legacy_changes.push(c.clone());
                    } else {
                        return Err(format!("memory {} not found", item.id).into());
                    }
                }
            }
        }
        if !legacy_changes.is_empty() {
            ops.push(self.legacy_op(&view, owner, &legacy_changes)?);
        }
        Ok(ops)
    }

    fn legacy_ids(&self, view: &View, owner: &str) -> Vec<String> {
        let Ok(p) = self.legacy_file(owner) else { return Vec::new() };
        view.text(&p).ok().and_then(|t| self.parse(owner, &t).ok()).map(|v| v.into_iter().map(|m| m.id).collect()).unwrap_or_default()
    }

    /// Convert legacy owner files to one file per entry. Returns a report.
    pub fn upgrade(&self, dry_run: bool) -> Result<Value, String> {
        let mut owners = Vec::new();
        let mut entries = 0;
        let listing = self.on_disk();
        let mut problems = listing.errors;
        for (owner, path, _) in listing.legacy {
            // read once: what is converted is what the file has to say when it goes
            let read = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
            let (before, items) = match read.and_then(|b| Ok((b.clone(), self.parse(&owner, &crate::inputs::decode(&path, b)?)?))) {
                Ok(v) => v,
                Err(e) => {
                    problems.push(format!("{owner}.md: {e} (left as it is)"));
                    continue;
                }
            };
            crate::txn::fault::run("memory_upgrade");
            entries += items.len();
            owners.push(owner.clone());
            if dry_run {
                continue;
            }
            let _lock = crate::txn::lock_file(&self.lock_path(&owner)?, crate::txn::LOCK_TIMEOUT)?;
            // one owner at a time, all or nothing
            let mut ops = Vec::new();
            for m in &items {
                let p = self.item_file(&owner, &m.id)?;
                let text = self.render_item(m);
                match std::fs::read(&p).ok() {
                    Some(b) if b == text.as_bytes() => {}
                    Some(_) => return Err(format!("{}: exists with other content; not converting {owner}.md", p.display())),
                    None => ops.push(Op { path: p, before: None, after: Some(text) }),
                }
            }
            ops.push(Op { path: path.clone(), before: Some(before), after: None });
            self.fenced(&owner, items.iter().map(|m| m.id.as_str()))?;
            self.write_all(&ops)?;
        }
        Ok(serde_json::json!({"dry_run": dry_run, "owners": owners, "entries": entries, "problems": problems}))
    }
}

/// Put a written entry where [`MarkdownStore::scan`] would list it.
pub(crate) fn put_in_order(items: &mut Vec<MemoryItem>, m: &MemoryItem) {
    if let Some(x) = items.iter_mut().find(|x| x.id == m.id) {
        // a reload may have read a later change already
        if x.updated <= m.updated {
            *x = m.clone();
        }
        return;
    }
    let key = |m: &MemoryItem| (m.owner.clone(), m.id.clone());
    // entry files in order, then entries of legacy owner files
    let files = 1 + items.windows(2).take_while(|w| key(&w[0]) < key(&w[1])).count();
    let at = items[..files.min(items.len())].partition_point(|x| key(x) < key(m));
    items.insert(at, m.clone());
}

/// What one walk of the memory folder found.
#[derive(Default)]
struct Listing {
    /// (owner, path, time and size) of every entry file; None: a write waits
    /// for it.
    items: Vec<(String, PathBuf, Option<Stamp>)>,
    /// The same of every legacy owner file.
    legacy: Vec<(String, PathBuf, Option<Stamp>)>,
    /// Folders or entries that could not be listed.
    errors: Vec<String>,
}

/// One file change of a [`MarkdownStore::write_all`].
struct Op {
    path: PathBuf,
    /// Content when it was read (None = did not exist).
    before: Option<Vec<u8>>,
    /// New content (None = remove).
    after: Option<String>,
}

/// Write `data` next to `path` (flushed to disk) and return the staged file.
fn stage(path: &Path, data: &[u8], tag: &str) -> Result<PathBuf, String> {
    let dir = path.parent().ok_or_else(|| format!("{}: no folder", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // a new file under a random name: an existing file (or a hard link to
    // one elsewhere) is never opened
    let tmp = dir.join(format!(".{name}.{tag}{}-{}", std::process::id(), crate::util::random_hex()));
    if crate::txn::fault::hit("memory_stage") {
        return Err(format!("{}: injected failure", tmp.display()));
    }
    crate::util::write_new_file(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    Ok(tmp)
}

/// File content as text: UTF-8 only (never guessed), without a BOM.
fn strict_text(bytes: &[u8], path: &Path) -> Result<String, String> {
    let t = std::str::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    Ok(t.strip_prefix('\u{feff}').unwrap_or(t).to_string())
}

/// A frontmatter value: JSON for strings that need quoting, plain otherwise.
fn plain_or_json(s: &str) -> String {
    let plain = !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.' | '+'));
    if plain { s.to_string() } else { serde_json::to_string(s).unwrap() }
}

pub fn render_item(m: &MemoryItem, owner_type: Option<&str>) -> String {
    let owner = match owner_type {
        Some(t) => format!("{t}:{}", m.owner),
        None => m.owner.clone(),
    };
    let mut s = String::from("---\n");
    s.push_str(&format!("format: {FORMAT}\n"));
    s.push_str(&format!("id: {}\n", plain_or_json(&m.id)));
    s.push_str(&format!("owner: {}\n", plain_or_json(&owner)));
    s.push_str(&format!("date: {}\n", plain_or_json(&m.date)));
    s.push_str(&format!("tags: {}\n", serde_json::to_string(&m.tags).unwrap()));
    s.push_str(&format!("status: {}\n", plain_or_json(&m.status)));
    s.push_str(&format!("created: {}\n", plain_or_json(&m.created)));
    s.push_str(&format!("updated: {}\n", plain_or_json(&m.updated)));
    s.push_str(&format!("source: {}\n", serde_json::to_string(&m.source).unwrap()));
    s.push_str(&format!("reason: {}\n", serde_json::to_string(&m.reason).unwrap()));
    if !m.expires.is_empty() {
        s.push_str(&format!("expires: {}\n", plain_or_json(&m.expires)));
    }
    s.push_str("---\n");
    s.push_str(m.text.trim_end_matches('\n'));
    s.push('\n');
    s
}

/// Parse one entry file. Tolerant of a BOM, CRLF, trailing spaces, blank or
/// comment lines in the frontmatter and unknown keys; strict about the
/// format version, the id and the status.
pub fn parse_item(text: &str) -> Result<MemoryItem, String> {
    let text = util::normalize_newlines(text.trim_start_matches('\u{feff}'));
    let rest = text.strip_prefix("---\n").ok_or("does not start with a --- frontmatter line")?;
    let (front, body) = match rest.find("\n---\n") {
        Some(i) => (&rest[..i], &rest[i + 5..]),
        None => match rest.strip_suffix("\n---").or_else(|| rest.strip_suffix("\n---\n")) {
            Some(f) => (f, ""),
            None => {
                // a closing line with trailing spaces
                let mut found = None;
                let mut pos = 0;
                for line in rest.split_inclusive('\n') {
                    if line.trim_end() == "---" {
                        found = Some((pos, pos + line.len()));
                        break;
                    }
                    pos += line.len();
                }
                let (a, b) = found.ok_or("frontmatter is not closed with ---")?;
                (rest[..a].trim_end_matches('\n'), &rest[b..])
            }
        },
    };
    let mut f: Map<String, Value> = Map::new();
    for line in front.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once(':').ok_or_else(|| format!("frontmatter line {line:?} has no key"))?;
        let v = v.trim();
        let val = if v.starts_with('"') || v.starts_with('[') {
            serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.trim_matches('"').to_string()))
        } else {
            Value::String(v.to_string())
        };
        f.insert(k.trim().to_string(), val);
    }
    let get = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let format = get("format");
    if !format.is_empty() && format != FORMAT {
        return Err(format!("format {format:?} is newer than this seogo knows ({FORMAT}); upgrade seogo"));
    }
    let id = get("id");
    if id.is_empty() {
        return Err("no id".into());
    }
    let owner_full = get("owner");
    let owner = owner_full.rsplit_once(':').map(|(_, id)| id.to_string()).unwrap_or(owner_full);
    if owner.is_empty() {
        return Err("no owner".into());
    }
    let status = match get("status").as_str() {
        "" | ACTIVE => ACTIVE.to_string(),
        ARCHIVED => ARCHIVED.to_string(),
        s => return Err(format!("unknown status {s:?}")),
    };
    let date = get("date");
    if !date.is_empty() && !util::is_date(&date) {
        return Err(format!("date {date:?} is not YYYY-MM-DD"));
    }
    let tags = match f.get("tags") {
        Some(Value::Array(a)) => a.iter().filter_map(|t| t.as_str().map(String::from)).collect(),
        Some(Value::String(s)) => s.trim_matches(['[', ']']).split(',').map(|t| t.trim().trim_matches('"').to_string()).filter(|t| !t.is_empty()).collect(),
        _ => Vec::new(),
    };
    Ok(MemoryItem {
        id,
        owner,
        text: body.trim_end_matches(['\n', ' ', '\t']).to_string(),
        tags,
        date,
        created: get("created"),
        updated: get("updated"),
        status,
        source: get("source"),
        reason: get("reason"),
        expires: get("expires"),
    })
}

fn render_legacy_entry(m: &MemoryItem) -> String {
    let mut lines = m.text.split('\n');
    let first = lines.next().unwrap_or("");
    let mut s = if m.date.is_empty() { format!("- {first}\n") } else { format!("- {} {first}\n", m.date) };
    for l in lines {
        s.push_str(&format!("  {l}\n"));
    }
    let mut meta = Map::new();
    meta.insert("id".into(), Value::String(m.id.clone()));
    meta.insert("tags".into(), Value::Array(m.tags.iter().cloned().map(Value::String).collect()));
    meta.insert("date".into(), Value::String(m.date.clone()));
    meta.insert("created".into(), Value::String(m.created.clone()));
    meta.insert("updated".into(), Value::String(m.updated.clone()));
    meta.insert("source".into(), Value::String(m.source.clone()));
    meta.insert("reason".into(), Value::String(m.reason.clone()));
    if !m.expires.is_empty() {
        meta.insert("expires".into(), Value::String(m.expires.clone()));
    }
    let json = serde_json::to_string(&Value::Object(meta)).unwrap().replace("-->", "--\\u003e");
    s.push_str(&format!("  <!-- seogo {json} -->\n"));
    s
}

fn parse_legacy_entry(owner: &str, lines: &[String], meta: &str, status: &str) -> Result<MemoryItem, String> {
    let v: Map<String, Value> = serde_json::from_str(meta).map_err(|e| format!("metadata: {e}"))?;
    let get = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let date = get("date");
    let mut text_lines: Vec<String> = lines.iter().map(|l| l.trim_end().to_string()).collect();
    if !date.is_empty() {
        let first = text_lines[0].strip_prefix(&format!("{date} ")).ok_or("line does not start with its date")?.to_string();
        text_lines[0] = first;
    }
    let tags = v.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
    let id = get("id");
    if id.is_empty() {
        return Err("metadata without id".into());
    }
    Ok(MemoryItem {
        id,
        owner: owner.to_string(),
        text: text_lines.join("\n"),
        tags,
        date,
        created: get("created"),
        updated: get("updated"),
        status: status.to_string(),
        source: get("source"),
        reason: get("reason"),
        expires: get("expires"),
    })
}

impl Backend for MarkdownStore {
    fn kind(&self) -> &'static str {
        "markdown"
    }
    fn location(&self) -> &Path {
        &self.dir
    }
    fn all(&self) -> Result<Vec<MemoryItem>, String> {
        let (items, problems) = self.scan();
        *self.problems.lock().unwrap_or_else(|e| e.into_inner()) = problems;
        Ok(items)
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        // the entry's own file first: a write must not wait for all the others
        let mut owners: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|rd| rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        let view = self.view();
        owners.extend(view.waiting.paths().filter_map(|p| view.root.join(p).strip_prefix(&self.dir).ok()?.parent()?.to_str().map(String::from)));
        owners.retain(|o| !o.starts_with('.') && !o.is_empty());
        owners.sort();
        owners.dedup();
        match owners.iter().find_map(|o| self.read_item(&view, o, id)) {
            Some(m) => Ok(Some(m)),
            None => Ok(self.all()?.into_iter().find(|m| m.id == id)),
        }
    }
    fn of_owner(&self, owner: &str) -> Result<Vec<MemoryItem>, String> {
        safe_owner(owner)?;
        let view = self.view();
        let folder = self.dir.join(owner);
        let entry = |n: &str| n.ends_with(".md") && !n.starts_with('.');
        let read = |n: &str| self.read_item(&view, owner, n.trim_end_matches(".md"));
        // a write must not open every file of its owner again
        let mut was = self.kept().remove(owner).unwrap_or_default();
        let (mut now, mut found) = (HashMap::new(), BTreeMap::new());
        let files = Self::no_symlink(&folder).ok().and_then(|()| std::fs::read_dir(&folder).ok());
        for e in files.into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            // (time, size) as the folder tells them: a link is never followed
            let Some(m) = e.metadata().ok().filter(|m| m.is_file() && entry(&name)) else { continue };
            let stamp = stamp(&m);
            let item = match was.remove(&name) {
                Some((s, item)) if Some(s) == stamp => item,
                _ => read(&name),
            };
            let waits = view.waiting.has(&view.rel(&e.path()));
            if let Some(s) = stamp.filter(|s| !waits && settled(s)) {
                now.insert(name.clone(), (s, item.clone()));
            }
            found.insert(name, item);
        }
        self.kept().insert(owner.to_string(), now);
        for p in view.waiting.paths() {
            let path = view.root.join(p);
            if let Some(name) = path.strip_prefix(&folder).ok().and_then(|n| n.to_str()).filter(|n| entry(n)) {
                found.insert(name.to_string(), read(name));
            }
        }
        let mut items: Vec<MemoryItem> = found.into_values().flatten().collect();
        if let Some(old) = view.text(&self.legacy_file(owner)?).ok().and_then(|t| self.parse(owner, &t).ok()) {
            old.into_iter().for_each(|m| {
                if !items.iter().any(|x| x.id == m.id) {
                    items.push(m);
                }
            });
        }
        Ok(items)
    }
    fn upgrade(&self, dry_run: bool) -> Result<Value, String> {
        MarkdownStore::upgrade(self, dry_run)
    }
    fn problems(&self) -> Vec<String> {
        MarkdownStore::problems(self)
    }
    fn all_checked(&self) -> Result<(Vec<MemoryItem>, Vec<String>), String> {
        let (items, problems) = self.scan();
        *self.problems.lock().unwrap_or_else(|e| e.into_inner()) = problems.clone();
        Ok((items, problems))
    }
    fn plan(&self, owner: &str, changes: &[Change]) -> Result<Option<Vec<FileOp>>, String> {
        let Some((root, _)) = &self.over else { return Ok(None) };
        let text = |b: Vec<u8>, p: &Path| String::from_utf8(b).map_err(|_| format!("{}: not UTF-8", p.display()));
        self.ops(owner, changes)?
            .into_iter()
            .map(|op| {
                let path = util::rel(root, &op.path);
                let before = op.before.map(|b| text(b, &op.path)).transpose()?;
                Ok(match (before, op.after) {
                    (before, Some(after)) => FileOp::Put { path, before, after },
                    (before, None) => FileOp::Remove { path, before: before.unwrap_or_default() },
                })
            })
            .collect::<Result<Vec<_>, String>>()
            .map(Some)
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), Fail> {
        safe_owner(owner)?;
        let _lock = crate::accept::lock_file(&self.lock_path(owner)?)?;
        let ops = self.ops(owner, changes)?;
        self.fenced(owner, changes.iter().map(Change::id))?;
        crate::accept::begin()?;
        self.write_all(&ops)
    }
    fn purge(&self, owner: &str, ids: &[String]) -> Result<Vec<String>, String> {
        safe_owner(owner)?;
        let _lock = crate::accept::lock_file(&self.lock_path(owner)?)?;
        let mut ops = Vec::new();
        for id in ids {
            let path = self.item_file(owner, id)?;
            if let Ok(b) = std::fs::read(&path) {
                ops.push(Op { path, before: Some(b), after: None });
            }
        }
        let legacy = self.legacy_file(owner)?;
        if let Ok(b) = std::fs::read(&legacy) {
            let mut items = self.parse(owner, &crate::inputs::decode(&legacy, b.clone())?)?;
            let all = items.len();
            items.retain(|m| !ids.contains(&m.id));
            if items.len() < all {
                let after = (!items.is_empty()).then(|| self.render(owner, &items));
                ops.push(Op { path: legacy, before: Some(b), after });
            }
        }
        self.write_all(&ops)?;
        // what a process that was killed while it wrote one of them left
        let half = |n: &str| ids.iter().any(|i| n.starts_with(&format!(".{i}.md."))) || n.starts_with(&format!(".{owner}.md."));
        let mut left = Vec::new();
        for d in [self.dir.join(owner), self.dir.clone()] {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten().filter(|f| half(&f.file_name().to_string_lossy())) {
                if let Err(e) = std::fs::remove_file(f.path()) {
                    left.push(format!("{}: {e}", util::display_path(&f.path())));
                }
            }
        }
        self.kept().remove(owner);
        Ok(left)
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        // the whole store as one change: staged first, switched together
        let keep: std::collections::HashSet<(String, String)> = items.iter().map(|m| (m.owner.clone(), m.id.clone())).collect();
        let mut ops = Vec::new();
        for m in items {
            let p = self.item_file(&m.owner, &m.id)?;
            let text = self.render_item(m);
            let before = std::fs::read(&p).ok();
            if before.as_deref() != Some(text.as_bytes()) {
                ops.push(Op { path: p, before, after: Some(text) });
            }
        }
        // the deletions come from a complete listing only
        let listing = self.on_disk();
        if !listing.errors.is_empty() {
            return Err(format!("the memory folder could not be listed completely ({}); nothing changed", listing.errors.join("; ")));
        }
        for (owner, path, _) in listing.items {
            let id = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if !keep.contains(&(owner, id)) {
                let before = std::fs::read(&path).ok();
                ops.push(Op { path, before, after: None });
            }
        }
        for (_, path, _) in listing.legacy {
            let before = std::fs::read(&path).ok();
            ops.push(Op { path, before, after: None });
        }
        Ok(self.write_all(&ops)?)
    }
    fn signature(&self) -> String {
        let mut s = String::new();
        let view = self.view();
        let l = self.listing(&view);
        for w in view.waiting.writes() {
            s.push_str(&w.op);
        }
        for (o, p, _) in l.legacy.into_iter().chain(l.items) {
            let (t, l) = util::stamp(&p);
            s.push_str(&format!("{o}/{}:{t}:{l};", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        }
        s
    }
}
