//! The writes seogo has answered but not yet put into the workspace files.
//!
//! One folder per workspace on this PC, outside the workspace and best on an
//! SSD. A write is one line, on disk before its caller gets an answer
//! ([`Log::append`]), so a killed process loses nothing it answered.
//! [`crate::saver`] puts them into the files.
//!
//! The lines are in numbered files (*segments*) that are only appended to:
//!
//! ```text
//! <version> <checksum> <Entry as JSON>\n
//! ```
//!
//! - **A line without its line break at the end of a segment** was never
//!   answered: it is left out. No process appends to a segment of an earlier
//!   one, so this holds for every segment, not only for the last.
//! - **Any other line with a wrong checksum** may have been answered. The
//!   other lines are used and a copy of the segment is kept in `damaged/`.
//! - **A good line this version does not understand** comes from a newer
//!   seogo: nothing is read, so nothing can be done without it.
//!
//! Segments go away oldest first, each only when every write in it and before
//! it is finished ([`Log::sweep`]). A finish is noted in the same or a later
//! segment than its write, so a finished write never looks unfinished again.
//!
//! `meta.json` names the workspace and the segments that have to be there. While
//! the workspace has a mark ([`crate::accept_place`]), a log without it or
//! without one of them is not empty but lost, or on a drive that is not there
//! ([`Contents::missing`]): nothing goes on without it.

use crate::txn::{fault, sync_folder, sync_folders};
use crate::{txn, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Version of the lines and of the folder.
const VERSION: u64 = 1;

/// A segment of this size is not appended to any more.
const SEGMENT: u64 = 16 << 20;

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Entry {
    /// A write, before it is answered.
    Accept(Box<Accept>),
    /// These writes are in the files, in the audit log and in the memory of
    /// request numbers, and all of that is on disk.
    Saved { at: String, ops: Vec<String> },
    /// These writes could not be merged with what someone else wrote; their
    /// content is on disk in `archive`.
    Conflict { at: String, ops: Vec<String>, archive: String },
}

/// One accepted write: all that is needed to save it, to answer it again and
/// to name it in the audit log. It never holds a room token or a confirm code.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accept {
    /// Number seogo gives every write ([`util::ulid`]).
    pub op: String,
    /// It is about nodes or resources, whatever its tool is called.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub records: bool,
    pub at: String,
    /// The day the write counts for.
    pub date: String,
    pub request: Option<Request>,
    pub tool: String,
    pub room: String,
    pub actor: String,
    pub targets: Vec<String>,
    /// Hash of the confirm code this write used up.
    pub confirm: Option<String>,
    pub files: Vec<FileOp>,
    pub answer: Value,
}

/// The caller's number ([`crate::requests`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub hash: String,
}

/// What a write does to one file (`path` relative to the workspace, `/`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileOp {
    /// The whole file. `before` is what the write started from (None = no
    /// file), whole too: a merge with an outside change needs it.
    Put {
        path: String,
        before: Option<String>,
        after: String,
    },
    Remove {
        path: String,
        before: String,
    },
    /// One more line, without its line break, at the end of the file as it is
    /// then. Lines that are there and say the first of a `replace` pair get the
    /// second first (a page that moved has a new link in the wiki log).
    Line {
        path: String,
        line: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replace: Vec<(String, String)>,
    },
    /// A file seogo makes from others when it saves (the wiki index).
    Derive {
        path: String,
    },
}

impl FileOp {
    pub fn path(&self) -> &str {
        match self {
            FileOp::Put { path, .. } | FileOp::Remove { path, .. } | FileOp::Line { path, .. } | FileOp::Derive { path } => path,
        }
    }
}

/// How a write ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub at: String,
    /// The archive folder when it was not saved but kept there.
    pub archive: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    pub write: Accept,
    /// None: it still waits to be saved.
    pub done: Option<Done>,
}

/// What the log holds.
#[derive(Debug, Default)]
pub struct Contents {
    /// Oldest first.
    pub writes: Vec<Logged>,
    /// Segments with damaged lines, and how many.
    pub damaged: Vec<(PathBuf, usize)>,
    /// What should be there and is not.
    pub missing: Option<String>,
}

impl Contents {
    /// The contents of a log that has to be there, whole.
    fn whole(self, dir: &Path) -> Result<Contents, String> {
        match &self.missing {
            None => Ok(self),
            Some(what) => Err(format!(
                "{LOST}: {what} is not in {}. If that is on a drive that is not there now, connect it and try again; nothing was changed. If it is gone for good, `seogo flush --accept-loss` saves what is still there and goes on without the rest",
                util::display_path(dir)
            )),
        }
    }
}

/// How the error about a log that is not there begins.
pub(crate) const LOST: &str = "answered writes are missing";

/// Why nothing was appended.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// No trace is left: the writes may be answered with `not_accepted`.
    Clean(String),
    /// The lines may be on disk and may come back after a restart: the
    /// outcome is unknown. The log takes no more writes.
    Unknown(String),
}

/// The log of a workspace, open for writing by this process alone.
pub struct Log {
    dir: PathBuf,
    /// Its resolved root, for `meta.json`.
    workspace: String,
    segments: Segments,
    /// The segment being appended to, and its length.
    current: Option<(File, PathBuf, u64)>,
    next: u64,
    /// Segments up to this one were finished at the last sweep.
    finished: u64,
    closed: Option<String>,
    /// The lock goes last.
    owner: Arc<txn::Locked>,
}

fn segment_path(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{n:010}.log"))
}

fn err(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", util::display_path(path))
}

fn segments(dir: &Path) -> Result<Vec<u64>, String> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(out),
        r => r.map_err(|e| err(dir, e))?,
    };
    for e in rd {
        let name = e.map_err(|e| err(dir, e))?.file_name();
        if let Some(n) = name.to_str().and_then(|n| n.strip_suffix(".log")) {
            out.push(n.parse().map_err(|_| err(&dir.join(&name), "not a file of this log"))?);
        }
    }
    out.sort_unstable();
    Ok(out)
}

fn checksum(json: &str) -> String {
    txn::sha256(format!("{VERSION} {json}").as_bytes())[..16].to_string()
}

fn line(e: &Entry) -> String {
    let json = serde_json::to_string(e).expect("an entry is plain JSON");
    format!("{VERSION} {} {json}\n", checksum(&json))
}

/// Ok(None): the line is damaged.
fn parse(line: &[u8]) -> Result<Option<Entry>, String> {
    let mut parts = std::str::from_utf8(line).unwrap_or_default().splitn(3, ' ');
    let (Some(v), Some(sum), Some(json)) = (parts.next(), parts.next(), parts.next()) else { return Ok(None) };
    if txn::sha256(format!("{v} {json}").as_bytes())[..16] != *sum {
        return Ok(None);
    }
    if v != VERSION.to_string() {
        return Err(format!("version {v}"));
    }
    serde_json::from_str(json).map(Some).map_err(|e| e.to_string())
}

fn newer(path: &Path, what: &str) -> String {
    err(path, format!("holds answered writes this seogo does not understand ({what}); use the newer version that wrote them. Nothing was changed"))
}

/// The entries of one segment and how many lines are damaged.
fn read_segment(path: &Path, bytes: &[u8]) -> Result<(Vec<Entry>, usize), String> {
    let (mut entries, mut bad) = (Vec::new(), 0);
    // what follows the last line break is an append that never finished
    let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else { return Ok((entries, bad)) };
    for l in bytes[..end].split(|b| *b == b'\n') {
        match parse(l).map_err(|e| newer(path, &e))? {
            Some(e) => entries.push(e),
            None => bad += 1,
        }
    }
    Ok((entries, bad))
}

/// Null when it is not there, or is there and says nothing.
fn check_meta(dir: &Path) -> Result<Value, String> {
    let p = dir.join("meta.json");
    let meta: Value = match std::fs::read(&p) {
        Err(e) if e.kind() == ErrorKind::NotFound => Value::Null,
        r => serde_json::from_slice(&r.map_err(|e| err(&p, e))?).unwrap_or_default(),
    };
    if meta.is_null() {
        return Ok(meta);
    }
    if meta["v"] != VERSION { Err(newer(&p, &format!("version {}", meta["v"]))) } else { Ok(meta) }
}

/// The segments that are there, with their unfinished writes.
type Segments = BTreeMap<u64, HashSet<String>>;

fn finish(segments: &mut Segments, ops: &[String]) {
    for s in segments.values_mut() {
        ops.iter().for_each(|op| _ = s.remove(op));
    }
}

/// The outer error: a file could not be read (it may have been removed).
fn read_all(dir: &Path) -> std::io::Result<Result<(Contents, Segments), String>> {
    let (mut out, mut open) = (Contents::default(), Segments::new());
    let mut at = HashMap::new();
    let (meta, found) = match check_meta(dir).and_then(|m| Ok((m, segments(dir)?))) {
        Ok(f) => f,
        Err(e) => return Ok(Err(e)),
    };
    out.missing = match meta["segments"].as_array() {
        _ if meta.is_null() => Some("a readable meta.json".to_string()),
        Some(all) => all.iter().filter_map(Value::as_u64).find(|n| !found.contains(n)).map(|n| format!("{n:010}.log")),
        None => None,
    };
    for n in found {
        let path = segment_path(dir, n);
        let (entries, bad) = match read_segment(&path, &std::fs::read(&path)?) {
            Ok(r) => r,
            Err(e) => return Ok(Err(e)),
        };
        if bad > 0 {
            out.damaged.push((path, bad));
        }
        open.entry(n).or_default();
        for e in entries {
            let (when, ops, archive) = match e {
                Entry::Accept(write) => {
                    open.entry(n).or_default().insert(write.op.clone());
                    if at.contains_key(&write.op) {
                        // put in the log once more ([`Log::again`])
                        continue;
                    }
                    at.insert(write.op.clone(), out.writes.len());
                    out.writes.push(Logged { write: *write, done: None });
                    continue;
                }
                Entry::Saved { at, ops } => (at, ops, None),
                Entry::Conflict { at, ops, archive } => (at, ops, Some(archive)),
            };
            finish(&mut open, &ops);
            for op in ops {
                // the write itself may be in a segment that is gone
                if let Some(i) = at.get(&op) {
                    out.writes[*i].done = Some(Done { at: when.clone(), archive: archive.clone() });
                }
            }
        }
    }
    Ok(Ok((out, open)))
}

/// Read the log of a workspace with a mark without taking it, also while another
/// process writes to it. Changes nothing.
pub fn read(dir: &Path) -> Result<Contents, String> {
    let mut tries = 0;
    loop {
        match read_all(dir) {
            // or its owner is in between the two
            Ok(Ok((c, _))) if c.missing.is_some() && tries < 10 && dir.exists() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(r) => return r.and_then(|(c, _)| c.whole(dir)),
            // its owner has just removed a finished segment: look again
            Err(e) if e.kind() == ErrorKind::NotFound && tries < 10 => tries += 1,
            Err(e) => return Err(err(dir, e)),
        }
    }
}

/// How long it takes in this folder until a line is on disk, in milliseconds:
/// (median, longest) of 20.
pub fn time_appends(dir: &Path) -> Result<(f64, f64), String> {
    let path = dir.join(format!("probe-{}", std::process::id()));
    let run = || {
        let mut f = File::create(&path)?;
        let mut t = Vec::new();
        for _ in 0..20 {
            let from = std::time::Instant::now();
            f.write_all(&[b'x'; 500])?;
            f.sync_data()?;
            t.push(from.elapsed().as_secs_f64() * 1000.0);
        }
        t.sort_by(f64::total_cmp);
        Ok((t[10], t[19]))
    };
    private_folder(dir)?;
    let r: std::io::Result<_> = run();
    let _ = std::fs::remove_file(&path);
    r.map_err(|e| err(dir, e))
}

/// Make a folder (and those above it) that only this user can look into.
/// On Windows it has the rights of the folder it is in, for the default place
/// those of the user's profile.
fn private_folder(dir: &Path) -> Result<(), String> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir).map_err(|e| err(dir, e))
}

/// The workspace the log was last opened for.
pub(crate) fn workspace_of(dir: &Path) -> Result<Option<String>, String> {
    Ok(check_meta(dir)?["workspace"].as_str().map(String::from))
}

/// Copies of damaged segments: until a person removes them, somebody has to look.
pub fn damaged(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("damaged")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// What a person gave up with [`accept_loss`].
pub(crate) enum Loss {
    Nothing,
    /// Only `meta.json`: it is made again from the segments that are there.
    Meta(String),
    /// Answered writes; what is still there can be saved.
    Some(String),
    /// Nothing is left of the log.
    All(String),
}

/// Go on without what is missing in this log of `workspace`.
pub(crate) fn accept_loss(dir: &Path, workspace: &Path) -> Result<Loss, String> {
    let at = util::display_path(dir);
    if check_meta(dir)?.is_null() && segments(dir)?.is_empty() {
        return Ok(Loss::All(format!("the accept log in {at}")));
    }
    let _owner = txn::lock_file(&dir.join("owner.lock"), Duration::ZERO)?;
    let (contents, segments) = read_all(dir).map_err(|e| err(dir, e))??;
    let Some(what) = contents.missing else { return Ok(Loss::Nothing) };
    let loss = if check_meta(dir)?.is_null() {
        // finished segments go from the front, so the others have no gap
        let mut all = segments.keys().zip(segments.keys().skip(1));
        match all.find(|(a, b)| *a + 1 != **b) {
            Some((a, _)) => Loss::Some(format!("{:010}.log and whatever else was not in {at}", a + 1)),
            None => Loss::Meta(format!(
                "meta.json in {at} was made again from the {} part(s) of the log that are there; it cannot be told whether an earlier or a later part is gone; answered writes in such a part are lost",
                segments.len()
            )),
        }
    } else {
        Loss::Some(format!("{what} and whatever else was not in {at}"))
    };
    put_meta(dir, &workspace.to_string_lossy(), segments.keys())?;
    Ok(loss)
}

/// Say, on disk when this returns, which segments have to be there.
fn put_meta<'a>(dir: &Path, workspace: &str, segments: impl Iterator<Item = &'a u64>) -> Result<(), String> {
    let path = dir.join("meta.json");
    let text = json!({"v": VERSION, "workspace": workspace, "segments": segments.collect::<Vec<_>>()}).to_string();
    let mut tries = 0;
    // a scanner that looks at the file lets it go in a moment
    while let Err(e) = util::replace_file(&path, text.as_bytes()) {
        tries += 1;
        if tries > 10 {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    txn::sync_name(&path)
}

impl Log {
    /// Take the log and read what an earlier process left. `workspace` (its
    /// resolved root) is noted: people who find the folder see whose it is,
    /// and a second copy of the workspace does not take it. `marked`: the
    /// workspace says that writes may wait in it, so it has to be there.
    pub fn open(dir: &Path, workspace: &Path, marked: bool, wait: Duration) -> Result<(Log, Contents), String> {
        Log::open_as(dir, workspace, marked, || txn::lock_file(&dir.join("owner.lock"), wait).map(Arc::new).map_err(String::from))
    }

    /// The lock of this log: whoever keeps it has the log, also while it is read again.
    pub(crate) fn owner(&self) -> Arc<txn::Locked> {
        self.owner.clone()
    }

    /// [`Log::open`] for whoever has the lock already.
    pub(crate) fn open_again(dir: &Path, workspace: &Path, owner: &Arc<txn::Locked>) -> Result<(Log, Contents), String> {
        Log::open_as(dir, workspace, true, || Ok(owner.clone()))
    }

    fn open_as(dir: &Path, workspace: &Path, marked: bool, lock: impl FnOnce() -> Result<Arc<txn::Locked>, String>) -> Result<(Log, Contents), String> {
        if marked && !dir.join("meta.json").exists() {
            // no new one in its place
            Contents { missing: Some("a readable meta.json".into()), ..Default::default() }.whole(dir)?;
        }
        private_folder(dir)?;
        let owner = lock()?;
        let (mut contents, segments) = read_all(dir).map_err(|e| err(dir, e))??;
        if marked {
            contents = contents.whole(dir)?;
        }
        // a process that was killed may not have come to flush what is read here
        for (n, _) in segments.iter().filter(|(_, open)| !open.is_empty()) {
            txn::sync_file(&segment_path(dir, *n))?;
        }
        for (path, _) in &contents.damaged {
            let bytes = std::fs::read(path).map_err(|e| err(path, e))?;
            let copies = dir.join("damaged");
            private_folder(&copies)?;
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let copy = copies.join(format!("{name}-{}.log", &txn::sha256(&bytes)[..16]));
            // the name holds the content: replacing it changes nothing
            util::replace_file(&copy, &bytes)?;
        }
        let workspace = workspace.to_string_lossy().to_string();
        put_meta(dir, &workspace, segments.keys())?;
        sync_folder(dir).map_err(|e| err(dir, e))?;
        // the folders above may be new too, or were when a process was killed here
        dir.parent().map_or(Ok(()), |d| sync_folders(d, 3)).map_err(|e| err(dir, e))?;
        let next = segments.keys().last().map_or(1, |n| n + 1);
        Ok((Log { dir: dir.into(), workspace, segments, current: None, next, finished: 0, closed: None, owner }, contents))
    }

    /// Put lines on disk, all or none; one flush for all of them.
    pub fn append(&mut self, entries: &[Entry]) -> Result<(), Refused> {
        if let Some(e) = &self.closed {
            return Err(Refused::Clean(format!("the log of accepted writes is closed: {e}")));
        }
        let text: String = entries.iter().map(line).collect();
        let n = self.segment().map_err(Refused::Clean)?;
        let (file, path, len) = self.current.as_mut().expect("segment() opened one");
        if let Err(e) = write(file, path, text.as_bytes()) {
            let e = err(path, e);
            let undone = undo(file, path, *len);
            // never append behind a failure
            self.current = None;
            return Err(match undone {
                Ok(()) => Refused::Clean(e),
                Err(u) => {
                    let e = format!("{e}; it could not be taken back either ({u})");
                    self.closed = Some(e.clone());
                    Refused::Unknown(e)
                }
            });
        }
        *len += text.len() as u64;
        for e in entries {
            match e {
                Entry::Accept(a) => _ = self.segments.entry(n).or_default().insert(a.op.clone()),
                Entry::Saved { ops, .. } | Entry::Conflict { ops, .. } => finish(&mut self.segments, ops),
            }
        }
        Ok(())
    }

    /// These writes of the log are not finished after all: keep their lines.
    pub(crate) fn unfinished(&mut self, ops: &HashSet<String>) {
        if let Some(s) = self.segments.values_mut().next() {
            s.extend(ops.iter().cloned());
        }
    }

    /// Append writes that were read from this log, but by a process that had seen
    /// a flush of them fail: they may be nowhere but in memory.
    pub(crate) fn again(&mut self, writes: &[Accept]) -> Result<(), Refused> {
        if writes.is_empty() { Ok(()) } else { self.append(&writes.iter().map(|w| Entry::Accept(Box::new(w.clone()))).collect::<Vec<_>>()) }
    }

    /// The segment to append to; a new one when there is none or it is full.
    fn segment(&mut self) -> Result<u64, String> {
        if self.current.as_ref().is_none_or(|(_, _, len)| *len >= SEGMENT) {
            self.current = None;
            let (n, path) = (self.next, segment_path(&self.dir, self.next));
            let mut o = std::fs::OpenOptions::new();
            // not `append`: on Windows such a file cannot be cut (`undo`)
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            // a number is used once, also when this fails half way
            self.next += 1;
            let file = o.open(&path).map_err(|e| err(&path, e))?;
            // the name must be on disk before a line in it counts
            file.sync_all().and_then(|_| sync_folder(&self.dir)).map_err(|e| err(&path, e))?;
            self.segments.insert(n, HashSet::new());
            put_meta(&self.dir, &self.workspace, self.segments.keys())?;
            self.current = Some((file, path, 0));
        }
        Ok(self.next - 1)
    }

    /// Remove the segments that were finished at the last call already, and
    /// remember which are finished now. Call it after each round of saving.
    ///
    /// The delay of one round keeps the writes at hand in case a power failure
    /// undoes a rename the system said was on disk.
    pub fn sweep(&mut self) -> Result<(), String> {
        self.current = None;
        let gone: Vec<u64> = self.segments.iter().take_while(|(n, s)| **n <= self.finished && s.is_empty()).map(|(n, _)| *n).collect();
        if !gone.is_empty() {
            // nobody misses them from now on
            put_meta(&self.dir, &self.workspace, self.segments.keys().filter(|n| !gone.contains(n)))?;
        }
        for n in gone {
            let path = segment_path(&self.dir, n);
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(err(&path, e)),
                _ => self.segments.remove(&n),
            };
            sync_folder(&self.dir).map_err(|e| err(&self.dir, e))?;
        }
        self.finished = self.segments.iter().take_while(|(_, s)| s.is_empty()).last().map_or(0, |(n, _)| *n);
        Ok(())
    }
}

fn write(file: &mut File, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let injected = || std::io::Error::other("injected failure");
    if fault::hit_at("log_write", path) || fault::dies_at("log_half") {
        file.write_all(&bytes[..bytes.len() / 2])?;
        fault::run("log_half");
        return Err(injected());
    }
    fault::write_all(file, path, bytes)?;
    if fault::hit_at("log_sync", path) { Err(injected()) } else { file.sync_data() }
}

/// Take back an append that failed.
fn undo(file: &File, path: &Path, len: u64) -> std::io::Result<()> {
    if fault::hit_at("log_undo", path) {
        return Err(std::io::Error::other("injected failure"));
    }
    file.set_len(len)?;
    file.sync_all()
}
