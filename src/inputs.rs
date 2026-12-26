//! What a load of the graph read: file texts, folder listings and which files
//! were there.
//!
//! Every load runs inside [`record`], and [`crate::util::read_text`],
//! [`crate::util::walk_glob`] and [`is_file`] answer through it on that
//! thread. Two uses:
//!
//! - **A reload reads only the files that changed.** A file with the mtime and
//!   size it had when it was read comes from the last load: the same test the
//!   workspace signature uses to decide whether to reload at all. Reading
//!   every source file is cheap while the operating system has the files
//!   cached, but takes seconds to minutes on a busy hard disk.
//! - **A write is checked before it is written.** The graph is built again
//!   from what the last load read plus the new contents ([`Changes`]), by the
//!   same code and without looking at the other files on disk
//!   ([`From::Memory`]).
//!
//! One check of the workspace, with the reload it may lead to, runs inside
//! [`look_once`]: each file and folder is looked at once, however many
//! sources, wiki globs and bundles name it. When a watcher said which paths
//! changed ([`Touched`]), a reload looks only at those.

use crate::page::Page;
use crate::touched::Touched;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A file changed this recently is read again next time: a second change
/// within the file system's time resolution would keep mtime and size.
const SETTLED: Duration = Duration::from_secs(2);

/// New file contents by full path (None = the file is removed).
pub(crate) type Changes = HashMap<PathBuf, Option<Vec<u8>>>;

#[derive(Clone)]
struct Text {
    stamp: (u128, u64),
    /// The same stamp later means the same text (see [`SETTLED`]).
    settled: bool,
    /// A symbolic link: a change of the file it leads to may be reported
    /// under another name, or not at all.
    link: bool,
    text: Result<Arc<Page>, String>,
}

/// (folder, glob, excluded names, folders instead of files)
type ListKey = (PathBuf, String, String, bool);

/// How a path looked on disk.
#[derive(Clone, Copy)]
struct Look {
    stamp: (u128, u64),
    /// See [`Text::settled`].
    settled: bool,
    file: bool,
}

/// What was looked at so far inside [`look_once`].
#[derive(Default)]
struct Looks {
    paths: HashMap<PathBuf, Look>,
    lists: HashMap<ListKey, Vec<PathBuf>>,
    /// How many paths were looked at on disk.
    count: usize,
}

/// Everything one load read.
#[derive(Default)]
pub struct Inputs {
    files: HashMap<PathBuf, Text>,
    lists: HashMap<ListKey, Vec<PathBuf>>,
    present: HashMap<PathBuf, bool>,
    /// Paths whose content came from the changes on top of the disk, and the
    /// listings as they are on disk where such a path was put in or left out.
    laid: HashSet<PathBuf>,
    raw: HashMap<ListKey, Vec<PathBuf>>,
    /// A file that was found went away before it was read: git puts away files
    /// for a moment during a rebase.
    pub(crate) vanished: bool,
    /// Files read from disk (the others came from the load before).
    pub(crate) read: usize,
}

/// Where a load reads from.
pub(crate) enum From {
    /// The files as they are now, with these changes on top; unchanged ones
    /// from this earlier load. With [`Touched`], what it trusts is taken from
    /// that load without looking.
    Disk(Arc<Inputs>, Changes, Option<Touched>),
    /// What this load read, with these changes on top. Only something it
    /// never looked at is read from disk.
    Memory(Arc<Inputs>, Changes),
}

struct Load {
    from: From,
    /// Files the load makes from the others instead of reading them.
    derived: HashSet<PathBuf>,
    new: Inputs,
}

thread_local! {
    static LOAD: RefCell<Option<Load>> = const { RefCell::new(None) };
    static UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
    static LOOKS: RefCell<Option<Looks>> = const { RefCell::new(None) };
}

/// Run `f`, looking at each file and folder on disk only once. What it finds
/// belongs to one moment: a change after a look is found by the next check,
/// because the noted time and size are the ones from before it.
///
/// Returns also how many paths it looked at.
pub(crate) fn look_once<T>(f: impl FnOnce() -> T) -> (T, usize) {
    struct Back(Option<Looks>);
    impl Drop for Back {
        fn drop(&mut self) {
            LOOKS.with(|l| *l.borrow_mut() = self.0.take());
        }
    }
    let _back = Back(LOOKS.with(|l| l.borrow_mut().replace(Looks::default())));
    let r = f();
    (r, LOOKS.with(|l| l.borrow().as_ref().map_or(0, |l| l.count)))
}

/// Inside [`look_once`]: look at everything again from here on.
pub(crate) fn look_again() {
    LOOKS.with(|l| {
        if let Some(l) = l.borrow_mut().as_mut() {
            *l = Looks { count: l.count, ..Default::default() };
        }
    });
}

fn look(path: &Path) -> Look {
    if let Some(l) = LOOKS.with(|l| l.borrow().as_ref().and_then(|l| l.paths.get(path).copied())) {
        return l;
    }
    let (stamp, file) = crate::util::stamp_now(path);
    let l = Look { stamp, settled: settled(stamp.0), file };
    LOOKS.with(|l| {
        if let Some(l) = l.borrow_mut().as_mut() {
            l.count += 1;
        }
    });
    note(path, l);
    l
}

fn note(path: &Path, look: Look) {
    LOOKS.with(|l| {
        if let Some(l) = l.borrow_mut().as_mut() {
            l.paths.insert(path.to_path_buf(), look);
        }
    });
}

/// [`crate::util::stamp`], from the running check when it looked already.
pub(crate) fn stamp(path: &Path) -> (u128, u64) {
    look(path).stamp
}

/// A listing as it is on disk.
fn list(key: &ListKey, exclude: &[String]) -> Result<Vec<PathBuf>, String> {
    if let Some(l) = LOOKS.with(|l| l.borrow().as_ref().and_then(|l| l.lists.get(key).cloned())) {
        return Ok(l);
    }
    if expired() {
        return Err(EXPIRED.into());
    }
    let l = crate::util::walk_glob_now(&key.0, &key.1, exclude, key.3)?;
    note_list(key, &l);
    Ok(l)
}

fn note_list(key: &ListKey, list: &[PathBuf]) {
    LOOKS.with(|l| {
        if let Some(l) = l.borrow_mut().as_mut() {
            l.lists.insert(key.clone(), list.to_vec());
        }
    });
}

fn list_key(root: &Path, glob: &str, exclude: &[String], dirs: bool) -> ListKey {
    (root.to_path_buf(), glob.to_string(), exclude.join("\0"), dirs)
}

/// Run a load and return what it read. `derived`: see [`put`].
pub(crate) fn record<T>(from: From, derived: HashSet<PathBuf>, f: impl FnOnce() -> T) -> (T, Inputs) {
    /// Ends the load also when `f` panics.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            LOAD.with(|l| *l.borrow_mut() = None);
        }
    }
    let (From::Disk(_, changes, _) | From::Memory(_, changes)) = &from;
    let new = Inputs { laid: changes.keys().cloned().collect(), ..Default::default() };
    LOAD.with(|l| *l.borrow_mut() = Some(Load { from, derived, new }));
    let end = End;
    let r = f();
    let new = LOAD.with(|l| l.borrow_mut().take()).map(|l| l.new).unwrap_or_default();
    drop(end);
    (r, new)
}

/// Run `f` with a time limit on looking at files: once it has passed, reads
/// fail at once and `f` must throw its result away ([`expired`]).
pub(crate) fn until<T>(limit: Option<Instant>, f: impl FnOnce() -> T) -> T {
    struct Back(Option<Instant>);
    impl Drop for Back {
        fn drop(&mut self) {
            UNTIL.with(|u| u.set(self.0));
        }
    }
    let _back = Back(UNTIL.with(|u| u.replace(limit)));
    f()
}

/// The limit of [`until`] has passed.
pub(crate) fn expired() -> bool {
    UNTIL.with(|u| u.get()).is_some_and(|t| Instant::now() >= t)
}

const EXPIRED: &str = "reading the workspace took too long";

/// A UTF-8 file with universal newlines and without a BOM.
pub(crate) fn decode(path: &Path, bytes: Vec<u8>) -> Result<String, String> {
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    Ok(crate::util::normalize_newlines(text.strip_prefix('\u{feff}').unwrap_or(&text)))
}

fn read_now(path: &Path) -> Result<String, String> {
    if expired() {
        return Err(EXPIRED.into());
    }
    decode(path, std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
}

/// The mtime (nanoseconds since 1970) is known and [`SETTLED`] ago or more.
fn settled(mtime: u128) -> bool {
    mtime > 0 && mtime + SETTLED.as_nanos() <= now_nanos()
}

fn now_nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

impl Load {
    /// The last load, when nothing changed at `path` since.
    fn trusted(&self, path: &Path) -> Option<&Arc<Inputs>> {
        match &self.from {
            From::Disk(last, _, Some(t)) if last.trusts(t, path) => Some(last),
            _ => None,
        }
    }

    fn read(&mut self, path: &Path) -> Result<Arc<Page>, String> {
        // made by this load: whatever was known of it before is older
        if self.derived.contains(path)
            && let Some(t) = self.new.files.get(path)
        {
            return t.text.clone();
        }
        let (From::Disk(_, changes, _) | From::Memory(_, changes)) = &self.from;
        match changes.get(path) {
            Some(Some(b)) => {
                let text = decode(path, b.clone()).map(|t| Page::new(t).keep());
                self.new.files.insert(path.to_path_buf(), Text { stamp: (now_nanos(), b.len() as u64), settled: false, link: false, text: text.clone() });
                return text;
            }
            Some(None) => return Err(self.missing(path)),
            None => {}
        }
        if let From::Memory(base, _) = &self.from {
            if let Some(t) = base.files.get(path).cloned() {
                self.new.files.insert(path.to_path_buf(), t.clone());
                return t.text;
            }
            if base.present.get(path) == Some(&false) {
                return Err(self.missing(path));
            }
        }
        if let Some(t) = self.trusted(path).and_then(|last| last.files.get(path)).filter(|t| t.settled && !t.link).cloned() {
            // for the signature: what the text belongs to, not what is there now
            note(path, Look { stamp: t.stamp, settled: true, file: true });
            self.new.files.insert(path.to_path_buf(), t.clone());
            return t.text;
        }
        // the stamp before the read: a change in between is seen next time
        let Look { stamp, settled, .. } = look(path);
        if let From::Disk(last, ..) = &self.from
            && let Some(t) = last.files.get(path).filter(|t| t.settled && t.stamp == stamp)
        {
            self.new.files.insert(path.to_path_buf(), t.clone());
            return t.text.clone();
        }
        self.new.read += 1;
        let r = read_now(path).map(Page::new);
        let found = |i: &Inputs| i.present.get(path) == Some(&true) || i.lists.values().any(|l| l.iter().any(|p| p == path));
        self.new.vanished |= r.is_err() && !path.exists() && found(&self.new);
        if stamp.1 == u64::MAX {
            self.new.present.insert(path.to_path_buf(), false);
        } else {
            let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            // (an error may pass without a change of the file: another program held it)
            self.new.files.insert(path.to_path_buf(), Text { stamp, settled: settled && r.is_ok(), link, text: r.clone() });
        }
        r
    }

    /// The error reading a file that is not there gives.
    fn missing(&mut self, path: &Path) -> String {
        self.new.present.insert(path.to_path_buf(), false);
        format!("{}: {}", path.display(), std::io::Error::from_raw_os_error(2))
    }

    fn is_file(&mut self, path: &Path) -> bool {
        let (From::Disk(_, changes, _) | From::Memory(_, changes)) = &self.from;
        let known = match (changes.get(path), &self.from) {
            (Some(c), _) => Some(c.is_some()),
            (None, From::Disk(..)) => {
                let known = self.trusted(path).and_then(|last| last.known_file(path));
                if known == Some(false) {
                    note(path, Look { stamp: (0, u64::MAX), settled: false, file: false });
                }
                known
            }
            (None, From::Memory(base, _)) => base.files.contains_key(path).then_some(true).or_else(|| base.present.get(path).copied()),
        };
        let r = known.unwrap_or_else(|| look(path).file);
        self.new.present.insert(path.to_path_buf(), r);
        r
    }

    fn walk(&mut self, root: &Path, glob: &str, exclude: &[String], dirs: bool) -> Result<Vec<PathBuf>, String> {
        let key = list_key(root, glob, exclude, dirs);
        let known = match &self.from {
            From::Disk(last, _, Some(t)) => last.trusted_list(t, &key).cloned().inspect(|l| note_list(&key, l)),
            From::Disk(..) => None,
            From::Memory(base, _) => base.lists.get(&key).cloned(),
        };
        let mut all = match known {
            Some(l) => l,
            None => list(&key, exclude)?,
        };
        let (From::Disk(_, changes, _) | From::Memory(_, changes)) = &self.from;
        let raw = (!changes.is_empty()).then(|| all.clone());
        overlay(&mut all, changes, root, glob, exclude, dirs)?;
        if let Some(raw) = raw.filter(|r| *r != all) {
            self.new.raw.insert(key.clone(), raw);
        }
        self.new.lists.insert(key, all.clone());
        if !all.is_empty() {
            crate::txn::fault::run("load_listed");
        }
        Ok(all)
    }
}

/// Bring a listing up to date with changed files, by the rules of
/// [`crate::util::walk_glob`]. Folders stay when their last file goes, unless the
/// folder is among the changes itself.
fn overlay(list: &mut Vec<PathBuf>, changes: &Changes, root: &Path, glob: &str, exclude: &[String], dirs: bool) -> Result<(), String> {
    let start = root.join(crate::util::glob_base(glob));
    // what goes first: a folder may go under one name and come under the same again
    let mut near: Vec<(&PathBuf, bool)> = changes.iter().filter(|(p, _)| p.starts_with(&start)).map(|(p, c)| (p, c.is_some())).collect();
    if near.is_empty() {
        return Ok(());
    }
    near.sort_by_key(|(_, there)| *there);
    let re = crate::util::glob(glob)?;
    for (path, there) in near {
        // the folders from the start of the walk down to the file
        let mut parents: Vec<&Path> = path.ancestors().skip(1).take_while(|d| *d != start && d.starts_with(&start)).collect();
        parents.reverse();
        let open = parents.iter().take_while(|d| !d.file_name().is_some_and(|n| exclude.iter().any(|x| n.to_string_lossy() == x.as_str()))).count();
        let add = |p: &Path, list: &mut Vec<PathBuf>| {
            if re.is_match(&crate::util::rel(root, p)) && !list.iter().any(|x| x == p) {
                list.push(p.to_path_buf());
            }
        };
        if dirs && there {
            parents[..open].iter().for_each(|d| add(d, list));
        } else if !dirs && there && open == parents.len() {
            add(path, list);
        } else if !there {
            // (a folder only when it is named itself: [`crate::rename`])
            list.retain(|x| x != path);
        }
    }
    list.sort();
    Ok(())
}

impl Inputs {
    /// The text this load had of a file.
    pub(crate) fn text(&self, path: &Path) -> Option<Arc<str>> {
        self.files.get(path).and_then(|t| t.text.as_ref().ok()).map(|p| p.text())
    }

    /// Drop the texts that are not used, see [`Page::let_go`].
    pub(crate) fn let_go(&self, idle: Duration) -> usize {
        self.files.values().filter_map(|t| t.text.as_ref().ok()).map(|p| p.let_go(idle)).sum()
    }

    fn trusts(&self, t: &Touched, path: &Path) -> bool {
        t.trusts(path) && !self.laid.contains(path)
    }

    /// Whether a file was there, as far as it can be told without looking.
    fn known_file(&self, path: &Path) -> Option<bool> {
        match self.files.get(path) {
            Some(t) => (!t.link).then_some(true),
            // one that was there but not read may be a link
            None => self.present.get(path).copied().filter(|there| !there),
        }
    }

    fn on_disk(&self, key: &ListKey) -> Option<&Vec<PathBuf>> {
        self.raw.get(key).or_else(|| self.lists.get(key))
    }

    /// A listing, as it was on disk, that nothing changed since.
    fn trusted_list(&self, t: &Touched, key: &ListKey) -> Option<&Vec<PathBuf>> {
        self.on_disk(key).filter(|l| t.trusts_list(&key.0, &key.1, key.3, l))
    }

    /// The files this load read from disk, as [`crate::touched::name`] writes them.
    pub(crate) fn names(&self) -> HashSet<String> {
        self.files.keys().filter(|p| !self.laid.contains(*p)).map(|p| crate::touched::name(p)).collect()
    }

    /// Something this load read is not on disk as it was: looks at what `t`
    /// does not trust.
    pub(crate) fn differs(&self, t: &Touched) -> bool {
        self.files.iter().any(|(p, f)| (f.link || !self.trusts(t, p)) && !(self.laid.contains(p) && t.trusts(p)) && look(p).stamp != f.stamp)
            || self.present.iter().any(|(p, there)| {
                !self.files.contains_key(p) && !(self.laid.contains(p) && t.trusts(p)) && (*there || !self.trusts(t, p)) && look(p).file != *there
            })
            || self.lists.keys().any(|k| {
                self.trusted_list(t, k).is_none() && {
                    let exclude: Vec<String> = k.2.split('\0').map(String::from).collect();
                    list(k, &exclude).ok().as_ref() != self.on_disk(k)
                }
            })
    }

    /// Every text under a folder can be used again without looking.
    fn all_settled(&self, dir: &Path) -> bool {
        self.files.iter().all(|(p, t)| t.settled || !p.starts_with(dir))
    }

    /// `now` (the bytes on disk, None = no file) is what this load saw. A file
    /// the load never looked at counts as seen: the graph does not use it.
    pub(crate) fn same(&self, path: &Path, now: Option<&[u8]>) -> bool {
        match (self.files.get(path), now) {
            (Some(t), Some(b)) => match (&t.text, decode(path, b.to_vec())) {
                (Ok(a), Ok(b)) => a.is(&b),
                (a, b) => a.is_err() && b.is_err(),
            },
            (Some(_), None) => false,
            (None, now) => self.present.get(path).is_none_or(|p| *p == now.is_some()),
        }
    }

    /// Like [`Inputs::same`], but a file the load never looked at is only had
    /// when it does not exist: it may be new.
    pub(crate) fn has(&self, path: &Path, now: Option<&[u8]>) -> bool {
        self.same(path, now) && (now.is_none() || self.files.contains_key(path) || self.present.contains_key(path))
    }
}

fn with<T>(f: impl FnOnce(&mut Load) -> T) -> Option<T> {
    LOAD.with(|l| l.borrow_mut().as_mut().map(f))
}

pub(crate) fn read_text(path: &Path) -> Result<String, String> {
    read_page(path).map(|p| p.text().to_string())
}

/// [`read_text`], shared with the load that read the same text before.
pub(crate) fn read_page(path: &Path) -> Result<Arc<Page>, String> {
    page(path).map(Page::keep)
}

/// A page of the wiki: its text does not stay in memory.
pub(crate) fn read_wiki_page(path: &Path) -> Result<Arc<Page>, String> {
    page(path).inspect(|p| p.only_index(path))
}

fn page(path: &Path) -> Result<Arc<Page>, String> {
    with(|l| l.read(path)).unwrap_or_else(|| read_now(path).map(Page::new))
}

pub(crate) fn walk_glob(root: &Path, glob: &str, exclude: &[String], dirs: bool) -> Result<Vec<PathBuf>, String> {
    match with(|l| l.walk(root, glob, exclude, dirs)) {
        Some(r) => r,
        None => list(&list_key(root, glob, exclude, dirs), exclude),
    }
}

/// Whether the running load has to make this file from the others: writes that
/// change what it says are answered, and it is only written when they are saved.
pub(crate) fn is_derived(path: &Path) -> bool {
    with(|l| l.derived.contains(path)).unwrap_or(false)
}

/// What such a file will say.
pub(crate) fn put(path: &Path, page: &Arc<Page>) {
    let text = Text { stamp: (now_nanos(), page.bytes() as u64), settled: false, link: false, text: Ok(page.clone()) };
    with(|l| l.new.files.insert(path.to_path_buf(), text));
}

/// Take over what the last load read under `dir`, in place of reading it.
/// False when some of it has to be read again.
pub(crate) fn keep(dir: &Path) -> bool {
    with(|l| {
        let From::Disk(last, ..) = &l.from else { return false };
        if !last.all_settled(dir) {
            return false;
        }
        for (p, t) in last.files.iter().filter(|(p, _)| p.starts_with(dir)) {
            l.new.files.insert(p.clone(), t.clone());
        }
        true
    })
    .unwrap_or(false)
}

/// [`Path::is_file`], as the running load sees it.
pub(crate) fn is_file(path: &Path) -> bool {
    with(|l| l.is_file(path)).unwrap_or_else(|| path.is_file())
}

/// When a file this load read was last changed (seconds since 1970).
pub(crate) fn mtime(path: &Path) -> Option<i64> {
    let nanos = with(|l| l.new.files.get(path).map(|t| t.stamp.0)).flatten().unwrap_or_else(|| crate::util::stamp(path).0);
    (nanos > 0).then_some((nanos / 1_000_000_000) as i64)
}
