//! What a power failure leaves, without one. `strace` records every system call
//! with which a real server changes files or brings them to disk, while clients
//! write. From that this test makes the disk as it could be after a failure at
//! any moment: what was not flushed is gone, in whole or in part. seogo then
//! starts on it, and what the clients had been told by that moment is compared
//! with the files ([`ledger::check`]).
//!
//! Linux only, as root in a container (`strace`, `chroot`), and not in `cargo
//! test`:
//!
//! ```text
//! cargo test --test power -- --ignored --nocapture
//! SEOGO_POWER_STATES=2000 SEOGO_POWER_SEED=1 SEOGO_POWER_DIR=/work
//! SEOGO_POWER_ONE_DISK=1 SEOGO_POWER_ONLY=1 SEOGO_POWER_KEEP=<folder for the disks that came out wrong>
//! ```
//!
//! This is a model. A real disk may do worse (say that it flushed and not do
//! it), and no real power failure was tried. The rules of the models:
//!
//! - **posix**: the text of a file is safe after `fsync` of the file, a name
//!   (new, renamed, removed) after `fsync` of its folder, nothing else is.
//! - **ntfs**: names are safe after a flush of any file of the disk, in order,
//!   because they are in one log. This is how NTFS is described; it was not
//!   checked. A flush of a folder does nothing, as Windows has none. The server
//!   that is recorded for it flushes as it does on Windows (`SEOGO_TEST_BY_FILE`).
#![cfg(target_os = "linux")]

mod common;
#[path = "common/ledger.rs"]
mod ledger;
#[path = "common/running.rs"]
mod running;
#[path = "common/writers.rs"]
mod writers;

use ledger::{Before, Ledger, Said};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};
use writers::{Got, Rng, World, client};

// ------------------------------------------------------------------ the record

/// One system call that is over.
struct Call {
    time: f64,
    name: String,
    args: String,
    /// What it returned; negative: it failed.
    ret: i64,
}

fn calls(trace: &str) -> Vec<Call> {
    let mut open: HashMap<&str, (f64, String)> = HashMap::new();
    let mut out = Vec::new();
    for l in trace.lines() {
        let Some((pid, rest)) = l.split_once(' ') else { continue };
        let Some((time, rest)) = rest.trim_start().split_once(' ') else { continue };
        let time: f64 = time.parse().unwrap();
        if let Some(start) = rest.strip_suffix("<unfinished ...>") {
            if let Some(args) = start.strip_prefix("close(") {
                // over at once: another thread may get the number before this returns
                out.push(Call { time, name: "close".into(), args: args.to_string(), ret: 0 });
                continue;
            }
            open.insert(pid, (time, start.to_string()));
            continue;
        }
        let whole = match rest.strip_prefix("<... ").and_then(|r| r.split_once(" resumed>")) {
            Some((_, end)) => match open.remove(pid) {
                Some((_, start)) => start + end,
                None => continue,
            },
            None => rest.to_string(),
        };
        let (Some((name, args)), Some(at)) = (whole.split_once('('), whole.rfind(") = ").or_else(|| whole.rfind(")  = ")).or_else(|| whole.rfind(") "))) else {
            continue;
        };
        let end = &whole[at + 1..];
        let ret = end.trim_start().strip_prefix('=').unwrap_or(end).trim();
        let ret: String = ret.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        let Ok(ret) = ret.parse() else { continue };
        out.push(Call { time, name: name.to_string(), args: args[..at - name.len() - 1].to_string(), ret });
    }
    out
}

/// The strings in the arguments, as bytes.
fn strings(args: &str) -> Vec<Vec<u8>> {
    let b = args.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    let mut depth = 0;
    while i < b.len() {
        match b[i] {
            // a path that strace adds to a number
            b'<' if i > 0 && (b[i - 1].is_ascii_digit() || b[i - 1] == b'D') => depth += 1,
            b'>' if depth > 0 => depth -= 1,
            b'"' if depth == 0 => {
                let mut s = Vec::new();
                i += 1;
                while b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                        match b[i] {
                            b'n' => s.push(b'\n'),
                            b't' => s.push(b'\t'),
                            b'r' => s.push(b'\r'),
                            b'v' => s.push(0x0b),
                            b'f' => s.push(0x0c),
                            b'0'..=b'7' => {
                                let mut v = 0u32;
                                let mut k = 0;
                                while k < 3 && matches!(b[i], b'0'..=b'7') {
                                    v = v * 8 + u32::from(b[i] - b'0');
                                    i += 1;
                                    k += 1;
                                }
                                i -= 1;
                                s.push(v as u8);
                            }
                            c => s.push(c),
                        }
                    } else {
                        s.push(b[i]);
                    }
                    i += 1;
                }
                out.push(s);
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The numbers at the start of each argument that is one: `3</a/b>, "x", 2`.
fn first_fd(args: &str) -> Option<i64> {
    let n: String = args.chars().take_while(char::is_ascii_digit).collect();
    n.parse().ok()
}

/// The paths of a call on names, whole.
fn paths(args: &str) -> Vec<String> {
    // the folder a relative path starts from, in front of each
    let mut out = Vec::new();
    let mut base = String::new();
    let mut rest = args;
    while !rest.is_empty() {
        let part = rest.trim_start_matches([',', ' ']);
        if let Some(text) = part.strip_prefix('"') {
            let s = String::from_utf8_lossy(&strings(part).remove(0)).into_owned();
            out.push(if s.starts_with('/') || base.is_empty() { s } else { format!("{base}/{s}") });
            // over the closing quote
            let mut esc = false;
            let end = text.char_indices().find(|(_, c)| {
                let hit = *c == '"' && !esc;
                esc = *c == '\\' && !esc;
                hit
            });
            rest = &part[1 + end.unwrap().0 + 1..];
        } else {
            let end = part.find(", ").unwrap_or(part.len());
            if let Some((_, p)) = part[..end].split_once('<') {
                base = p.trim_end_matches('>').to_string();
            }
            rest = &part[end..];
        }
    }
    out
}

// ------------------------------------------------------------------- the disk

#[derive(Clone, Copy, PartialEq, Debug)]
enum Model {
    Posix,
    Ntfs,
}

/// Flushes that are taken for nothing, to see that the test finds it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Without {
    Nothing,
    Log,
    Audit,
    Texts,
    Names,
    Answers,
}

#[derive(Clone, Debug)]
enum Change {
    Write { at: usize, data: Vec<u8> },
    Cut(usize),
}

#[derive(Clone, Default)]
struct Text {
    safe: Vec<u8>,
    /// Since the last flush.
    open: Vec<Change>,
    time: f64,
}

impl Text {
    /// The text with the first `n` changes; `torn`: only a part of the last one.
    fn with(&self, n: usize, torn: Option<usize>) -> Vec<u8> {
        let mut t = self.safe.clone();
        for (i, c) in self.open.iter().take(n).enumerate() {
            match c {
                Change::Cut(l) => t.resize(*l, 0),
                Change::Write { at, data } => {
                    let data = match torn {
                        Some(part) if i + 1 == n => &data[..part % (data.len() + 1)],
                        _ => &data[..],
                    };
                    if t.len() < at + data.len() {
                        t.resize(at + data.len(), 0);
                    }
                    t[*at..at + data.len()].copy_from_slice(data);
                }
            }
        }
        t
    }
}

#[derive(Clone, Debug)]
enum Name {
    New(String, usize),
    Folder(String),
    Renamed(String, String),
    Gone(String),
}

#[derive(Clone)]
struct NameChange {
    name: Name,
    safe: bool,
    time: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Node {
    File(usize),
    Folder,
}

type Names = BTreeMap<String, Node>;

fn folder_of(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

fn apply(names: &mut Names, n: &Name) {
    let there = |names: &Names, p: &str| names.get(folder_of(p)) == Some(&Node::Folder);
    match n {
        Name::New(p, i) if there(names, p) => drop(names.insert(p.clone(), Node::File(*i))),
        Name::Folder(p) if there(names, p) => drop(names.insert(p.clone(), Node::Folder)),
        Name::Gone(p) => {
            // a folder that is gone was empty, whatever is known of its files
            if names.remove(p) == Some(Node::Folder) {
                let inside = format!("{p}/");
                names.retain(|k, _| !k.starts_with(&inside));
            }
        }
        Name::Renamed(a, b) if there(names, b) => {
            if let Some(n) = names.remove(a) {
                names.insert(b.clone(), n);
                let inside = format!("{a}/");
                let moved: Vec<_> = names.keys().filter(|k| k.starts_with(&inside)).cloned().collect();
                for k in moved {
                    let n = names.remove(&k).unwrap();
                    names.insert(format!("{b}/{}", &k[inside.len()..]), n);
                }
            }
        }
        _ => {}
    }
}

/// The disk a path is on: the workspace and the state of the PC (the accept log)
/// are on two, which knows less of what is safe, or on one (`SEOGO_POWER_ONE_DISK`).
fn volume(root: &str, path: &str) -> bool {
    std::env::var_os("SEOGO_POWER_ONE_DISK").is_none() && path.starts_with(&format!("{root}/ws"))
}

struct Disk {
    model: Model,
    without: Without,
    root: String,
    texts: Vec<Text>,
    first: Names,
    changes: Vec<NameChange>,
    now: Names,
    fds: HashMap<i64, usize>,
    /// Open files: what it is, where it stands, whether it only adds.
    open: Vec<(Option<Node>, String, usize, bool)>,
}

/// What happened at a call.
#[derive(PartialEq)]
enum Did {
    Nothing,
    Changed,
    /// The disk or what somebody was told is another now: a moment to look at.
    Moment,
}

impl Disk {
    fn new(root: &Path, model: Model, without: Without) -> Disk {
        let mut d = Disk {
            model,
            without,
            root: root.to_string_lossy().into(),
            texts: Vec::new(),
            first: Names::new(),
            changes: Vec::new(),
            now: Names::new(),
            fds: HashMap::new(),
            open: Vec::new(),
        };
        d.first.insert(d.root.clone(), Node::Folder);
        d.take_in(root);
        d.now = d.first.clone();
        d
    }

    /// Everything that is there before is on disk.
    fn take_in(&mut self, dir: &Path) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path().to_string_lossy().into_owned();
            if e.file_type().unwrap().is_dir() {
                if e.file_name() == "inbox" {
                    // many, and only read
                    continue;
                }
                self.first.insert(p, Node::Folder);
                self.take_in(&e.path());
            } else {
                self.first.insert(p, Node::File(self.texts.len()));
                self.texts.push(Text { safe: std::fs::read(e.path()).unwrap(), ..Default::default() });
            }
        }
    }

    fn name(&mut self, name: Name, time: f64) -> Did {
        apply(&mut self.now, &name);
        self.changes.push(NameChange { name, safe: false, time });
        Did::Moment
    }

    fn change(&mut self, fd: i64, time: f64, f: impl FnOnce(&mut usize, bool, usize) -> Change) -> Did {
        let Some(o) = self.fds.get(&fd).map(|i| &mut self.open[*i]) else { return Did::Nothing };
        let Some(Node::File(i)) = o.0 else { return Did::Nothing };
        let text = &mut self.texts[i];
        let len = text.with(text.open.len(), None).len();
        text.open.push(f(&mut o.2, o.3, len));
        text.time = time;
        Did::Changed
    }

    fn flushed(&mut self, fd: i64) -> Did {
        let Some((node, path, ..)) = self.fds.get(&fd).map(|i| self.open[*i].clone()) else { return Did::Nothing };
        let rel = path.strip_prefix(&self.root).unwrap_or_default();
        let ignored = match self.without {
            Without::Nothing => false,
            Without::Log => rel.starts_with("/state/accepted") && node != Some(Node::Folder),
            Without::Answers => rel.starts_with("/state/requests"),
            Without::Audit => rel.ends_with("audit.jsonl"),
            Without::Texts => rel.starts_with("/ws/") && !rel.starts_with("/ws/.seogo/") && node != Some(Node::Folder),
            Without::Names => node == Some(Node::Folder),
        };
        if ignored {
            return Did::Nothing;
        }
        match node {
            Some(Node::File(i)) => {
                let t = &mut self.texts[i];
                t.safe = t.with(t.open.len(), None);
                t.open.clear();
                if self.model == Model::Ntfs {
                    let root = self.root.clone();
                    let mine = volume(&root, &path);
                    for c in &mut self.changes {
                        let (Name::New(p, _) | Name::Folder(p) | Name::Gone(p) | Name::Renamed(p, _)) = &c.name;
                        c.safe |= volume(&root, p) == mine;
                    }
                }
            }
            Some(Node::Folder) if self.model == Model::Posix => {
                for c in &mut self.changes {
                    let hit = match &c.name {
                        Name::New(p, _) | Name::Folder(p) | Name::Gone(p) => folder_of(p) == path,
                        Name::Renamed(a, b) => folder_of(a) == path || folder_of(b) == path,
                    };
                    c.safe |= hit;
                }
            }
            _ => return Did::Nothing,
        }
        Did::Moment
    }

    fn take(&mut self, c: &Call) -> Did {
        let fd = first_fd(&c.args);
        let ours = |p: &str| p.starts_with(&self.root);
        if c.ret < 0 {
            return Did::Nothing;
        }
        match c.name.as_str() {
            "openat" | "open" | "creat" => {
                let p = paths(&c.args).remove(0);
                self.fds.remove(&c.ret);
                if !ours(&p) {
                    return Did::Nothing;
                }
                let mut did = Did::Nothing;
                if !self.now.contains_key(&p) && c.args.contains("O_CREAT") {
                    self.texts.push(Text { time: c.time, ..Default::default() });
                    did = self.name(Name::New(p.clone(), self.texts.len() - 1), c.time);
                }
                self.open.push((self.now.get(&p).copied(), p, 0, c.args.contains("O_APPEND")));
                self.fds.insert(c.ret, self.open.len() - 1);
                if c.args.contains("O_TRUNC") {
                    self.change(c.ret, c.time, |_, _, _| Change::Cut(0));
                }
                did
            }
            "close" => {
                self.fds.remove(&fd.unwrap_or(-1));
                Did::Nothing
            }
            "fcntl" if c.args.contains("F_DUPFD") => {
                if let Some(i) = self.fds.get(&fd.unwrap()).copied() {
                    self.fds.insert(c.ret, i);
                }
                Did::Nothing
            }
            "read" => {
                if let Some(i) = fd.and_then(|f| self.fds.get(&f)) {
                    self.open[*i].2 += c.ret as usize;
                }
                Did::Nothing
            }
            "lseek" => {
                if let Some(i) = fd.and_then(|f| self.fds.get(&f)) {
                    self.open[*i].2 = c.ret as usize;
                }
                Did::Nothing
            }
            "write" | "writev" => {
                let mut data = strings(&c.args).concat();
                data.truncate(c.ret as usize);
                self.change(fd.unwrap(), c.time, |at, adds, len| {
                    if adds {
                        *at = len;
                    }
                    *at += data.len();
                    Change::Write { at: *at - data.len(), data }
                })
            }
            "ftruncate" => {
                let len = c.args.rsplit(", ").next().unwrap().trim().parse().unwrap();
                self.change(fd.unwrap(), c.time, |_, _, _| Change::Cut(len))
            }
            "fsync" | "fdatasync" => self.flushed(fd.unwrap()),
            "rename" | "renameat" | "renameat2" => {
                let p = paths(&c.args);
                if ours(&p[0]) { self.name(Name::Renamed(p[0].clone(), p[1].clone()), c.time) } else { Did::Nothing }
            }
            "unlink" | "unlinkat" | "rmdir" => {
                let p = paths(&c.args).remove(0);
                if ours(&p) { self.name(Name::Gone(p), c.time) } else { Did::Nothing }
            }
            "mkdir" | "mkdirat" => {
                let p = paths(&c.args).remove(0);
                if ours(&p) { self.name(Name::Folder(p), c.time) } else { Did::Nothing }
            }
            "pwrite64" | "pwritev" | "copy_file_range" | "sendfile" | "link" | "linkat" | "symlink" | "symlinkat" | "truncate" => {
                assert!(!c.args.contains(&self.root), "{} is not in the model: {}", c.name, &c.args[..c.args.len().min(300)]);
                Did::Nothing
            }
            _ => Did::Nothing,
        }
    }

    /// The disk after a failure now. 0: only what was flushed. 1: all names,
    /// and of the texts what was flushed. 2: all texts, and of the names what
    /// was flushed. 3 and more: some of both.
    fn left(&self, kind: usize, rng: &mut Rng) -> Vec<(String, Option<Vec<u8>>, f64)> {
        let mut names = self.first.clone();
        let mut times: HashMap<&str, f64> = HashMap::new();
        // in one folder (NTFS: on one disk) the first ones of those that are open
        let mut keep: HashMap<String, usize> = HashMap::new();
        for c in &self.changes {
            let (Name::New(p, _) | Name::Folder(p) | Name::Gone(p) | Name::Renamed(p, _)) = &c.name;
            let group = match self.model {
                Model::Posix => folder_of(p).to_string(),
                Model::Ntfs => volume(&self.root, p).to_string(),
            };
            let left = keep.entry(group).or_insert_with(|| if rng.chance(30) { usize::MAX } else { rng.below(6) as usize });
            let in_time = c.safe
                || match kind {
                    0 | 2 => false,
                    1 => true,
                    _ if *left == 0 => false,
                    _ => {
                        *left -= 1;
                        true
                    }
                };
            if in_time {
                apply(&mut names, &c.name);
                times.insert(folder_of(p), c.time);
            }
        }
        names
            .iter()
            .map(|(p, n)| match n {
                Node::Folder => (p.clone(), None, times.get(p.as_str()).copied().unwrap_or(1.0)),
                Node::File(i) => {
                    let t = &self.texts[*i];
                    let data = match kind {
                        0 | 1 => t.safe.clone(),
                        2 => t.with(t.open.len(), None),
                        _ => t.with(rng.below(t.open.len() as u64 + 1) as usize, rng.chance(50).then(|| rng.next() as usize)),
                    };
                    (p.clone(), Some(data), if t.time == 0.0 { 1.0 } else { t.time })
                }
            })
            .collect()
    }
}

// --------------------------------------------------------------------- the test

struct Record {
    w: World,
    before: Before,
    /// The folder as it was before.
    first: PathBuf,
    calls: Vec<Call>,
    ledger: Ledger,
}

/// A server that clients write to for a while, with all its calls.
fn record(seed: u64, dir: &Path, model: Model) -> Record {
    let dir = &dir.join(format!("{model:?}"));
    std::fs::create_dir(dir).unwrap();
    let w = World::new(None);
    let root = w.fx.dir.path().to_path_buf();
    let before = Before { people: w.fx.read("people.jsonl").lines().count(), ..Default::default() };
    // what clients bring with them is not seogo's to flush
    for n in 0..4000 {
        w.fx.write(&format!("inbox/mk{n:05}z.txt"), &format!("mk{n:05}z"));
    }
    let first = dir.join("first");
    let r = Command::new("cp").arg("-a").arg(&root).arg(&first).status().unwrap();
    assert!(r.success());
    let trace = dir.join("trace");
    let what = "trace=openat,open,creat,close,read,write,writev,pwrite64,pwritev,ftruncate,truncate,lseek,fcntl,fsync,fdatasync,rename,renameat,renameat2,\
                unlink,unlinkat,rmdir,mkdir,mkdirat,link,linkat,symlink,symlinkat,copy_file_range,sendfile,recvfrom,sendto";
    let mut rng = Rng(seed);
    // without it the server flushes as on Linux: a variable that nobody reads
    let how = if model == Model::Ntfs { "SEOGO_TEST_BY_FILE=1" } else { "SEOGO_TEST_NONE=1" };
    let (mut s, port) =
        w.start(&mut rng, None, &["strace", "-E", how, "-f", "-y", "-ttt", "-s", "4000000", "-e", what, "-e", "signal=none", "-o", trace.to_str().unwrap()]);
    assert!(w.ready(&mut s.0, port), "strace is needed: apt-get install strace");
    let health = seogo::client::get(port, &format!("/health/{}", w.token), Duration::from_secs(2), Duration::from_secs(5)).unwrap().1;
    w.port.store(port.into(), Ordering::SeqCst);
    let secs = number("SEOGO_POWER_SECONDS", 12) as u64;
    std::thread::scope(|t| {
        for n in 0..3 {
            let w = &w;
            // (the first one speaks MCP, which this record cannot read)
            t.spawn(move || client(w, n + 1, seed));
        }
        std::thread::sleep(Duration::from_secs(secs));
        w.over.store(true, Ordering::SeqCst);
    });
    let f = w.by_call(port.into(), "workspace_flush", &json!({}));
    assert!(matches!(&f, Got::Answer(v) if v["ok"] == true));
    std::thread::sleep(Duration::from_millis(500));
    let pid = serde_json::from_str::<Value>(&health).unwrap()["pid"].to_string();
    assert!(Command::new("kill").args(["-9", &pid]).status().unwrap().success());
    let _ = s.0.wait();
    let ledger = w.ledger.lock().unwrap().clone();
    let trace = String::from_utf8_lossy(&std::fs::read(&trace).unwrap()).into_owned();
    Record { w, before, first, calls: calls(&trace), ledger }
}

/// A disk after a failure, and what everybody had been told.
struct State {
    files: Vec<(String, Option<Vec<u8>>, f64)>,
    ledger: Ledger,
    time: f64,
    what: String,
    /// Names of seogo's own files that a failure could take.
    open: Vec<String>,
}

fn states(r: &Record, model: Model, without: Without, most: usize, seed: u64) -> Vec<State> {
    let root = r.w.fx.dir.path();
    // the paths of the record are those of the folder, the text is that of the copy
    let mut disk = Disk::new(&r.first, model, without);
    let (from, to) = (r.first.to_string_lossy().into_owned(), root.to_string_lossy().into_owned());
    let renamed = |n: &Names| n.iter().map(|(p, v)| (p.replacen(&from, &to, 1), *v)).collect::<Names>();
    (disk.first, disk.now, disk.root) = (renamed(&disk.first), renamed(&disk.now), to);
    let by_request: HashMap<&str, usize> = r.ledger.entries.iter().enumerate().map(|(i, e)| (e.request.as_str(), i)).collect();
    let (mut begun, mut told) = (HashSet::new(), HashSet::new());
    let find = |data: &[u8], set: &mut HashSet<usize>| {
        let text = String::from_utf8_lossy(data);
        let mut new = false;
        for (at, _) in text.match_indices("req-") {
            let id: String = text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            if let Some(i) = by_request.get(id.as_str()) {
                new |= set.insert(*i);
            }
        }
        new
    };
    // which moments: all of them are counted first
    let mut moments = Vec::new();
    for (i, c) in r.calls.iter().enumerate() {
        if matches!(
            c.name.as_str(),
            "fsync" | "fdatasync" | "rename" | "renameat" | "renameat2" | "unlink" | "unlinkat" | "mkdir" | "mkdirat" | "sendto" | "write" | "writev"
        ) && c.ret >= 0
        {
            moments.push(i);
        }
    }
    let mut rng = Rng(seed);
    let share = (most as f64 * 1.5 / 4.0 / moments.len() as f64).min(1.0);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (i, c) in r.calls.iter().enumerate() {
        let socket = c.args.contains("<socket:") || c.args.contains("<TCP");
        let did = match c.name.as_str() {
            "recvfrom" if c.ret > 0 => {
                find(&strings(&c.args).concat(), &mut begun);
                Did::Nothing
            }
            "read" if socket && c.ret > 0 => {
                find(&strings(&c.args).concat(), &mut begun);
                Did::Nothing
            }
            "sendto" | "write" | "writev" if socket => {
                if find(&strings(&c.args).concat(), &mut told) {
                    Did::Moment
                } else {
                    Did::Nothing
                }
            }
            _ => disk.take(c),
        };
        if did != Did::Moment || rng.next() as f64 / u64::MAX as f64 > share {
            continue;
        }
        for kind in 0..4 {
            let files = disk.left(kind, &mut rng);
            use std::hash::{Hash as _, Hasher as _};
            let mut h = std::hash::DefaultHasher::new();
            files.iter().for_each(|(p, d, _)| (p, d).hash(&mut h));
            told.len().hash(&mut h);
            if !seen.insert(h.finish()) {
                continue;
            }
            let entries = r.ledger.entries.iter().enumerate().filter(|(i, _)| begun.contains(i)).map(|(i, e)| {
                let mut e = e.clone();
                if !told.contains(&i) && e.said == Said::Yes {
                    e.said = Said::Unknown;
                }
                e
            });
            let ledger = Ledger { entries: entries.collect(), edits: Vec::new() };
            let what = format!("call {i}, after {} {}, kind {kind}", c.name, c.args.chars().take(160).collect::<String>());
            let open = disk.changes.iter().filter(|c| !c.safe).map(|c| format!("{:?}", c.name).replace(&disk.root, ""));
            let open = open.filter(|n| !n.contains("/requests/") && !n.contains(".tmp-")).take(12).collect();
            out.push(State { files, ledger, time: c.time, what, open });
        }
    }
    out
}

/// A root folder of its own for seogo, so that every disk has the same paths.
fn jail(dir: &Path, n: usize) -> PathBuf {
    let jail = dir.join(format!("jail-{n}"));
    let libs = Command::new("ldd").arg(running::EXE).output().unwrap();
    let libs = String::from_utf8_lossy(&libs.stdout).into_owned();
    let libs = libs.split_whitespace().filter(|w| w.starts_with('/')).map(|l| (PathBuf::from(l), l.trim_start_matches('/').to_string()));
    for (from, to) in libs.chain([(PathBuf::from(running::EXE), "seogo".to_string())]) {
        let to = jail.join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from, to).unwrap();
    }
    jail
}

/// seogo in the jail: (exit code, all it says).
fn inside(w: &World, jail: &Path, booted: Option<f64>, args: &[&str], stdin: &str) -> (Option<i32>, String) {
    let c = w.command();
    let mut o = Command::new("chroot");
    o.arg(jail).arg("/seogo").args(c.get_args()).args(args).envs(c.get_envs().filter_map(|(k, v)| Some((k, v?))));
    if let Some(b) = booted {
        o.env("SEOGO_TEST_BOOTED", format!("{:.0}", b));
    }
    let mut p = o.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = std::io::Write::write_all(&mut p.stdin.take().unwrap(), stdin.as_bytes());
    let o = p.wait_with_output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// Make the disk of this state in the jail.
fn lay(r: &Record, jail: &Path, s: &State) {
    let root = r.w.fx.dir.path();
    let at = |p: &str| jail.join(p.trim_start_matches('/'));
    let _ = std::fs::remove_dir_all(at(&root.to_string_lossy()));
    let time = |t: f64| SystemTime::UNIX_EPOCH + Duration::from_secs_f64(t);
    std::fs::create_dir_all(at(&root.to_string_lossy())).unwrap();
    for (p, data, t) in &s.files {
        match data {
            None => std::fs::create_dir_all(at(p)).unwrap(),
            Some(d) => {
                std::fs::write(at(p), d).unwrap();
                std::fs::File::options().write(true).open(at(p)).unwrap().set_modified(time(*t)).unwrap();
            }
        }
    }
    for (p, ..) in s.files.iter().rev().filter(|f| f.1.is_none()) {
        let t = s.files.iter().find(|f| f.0 == *p).unwrap().2;
        std::fs::File::open(at(p)).unwrap().set_modified(time(t)).unwrap();
    }
}

/// Start seogo on this disk; what is wrong afterwards, and how many files that
/// belong to nobody are left.
fn look(r: &Record, jail: &Path, s: &State, model: Model, again: bool) -> (Vec<String>, usize) {
    lay(r, jail, s);
    let at = |p: &str| jail.join(p.trim_start_matches('/'));
    let booted = (model == Model::Ntfs).then_some(s.time + 5.0);
    let mut bad = Vec::new();
    let (c, f) = inside(&r.w, jail, booted, &["flush"], "");
    if c != Some(0) {
        bad.push(format!("flush: {f}"));
    }
    let said = f;
    let ws = at(&r.w.fx.root().to_string_lossy());
    let (_, found) = ledger::check(&ws, r.before, &s.ledger);
    let (left, found): (Vec<_>, Vec<_>) = found.into_iter().partition(|b| b.starts_with("LEFT"));
    if !found.is_empty() {
        bad.push(format!("the flush said {}", said.split_whitespace().collect::<Vec<_>>().join(" ")));
        bad.push(format!("not safe were {:?}", s.open));
    }
    bad.extend(found);
    if again && let Some(e) = s.ledger.entries.iter().rfind(|e| e.said == Said::Yes && e.tool == "memory_add") {
        let before = ledger::files(&ws);
        let mut args = r.w.with_room(json!({"id": "0001", "text": e.marker}));
        args["request_id"] = json!(e.request);
        let (_, t) = inside(&r.w, jail, booted, &["call", "memory_add", "--json", "-"], &args.to_string());
        if !t.contains("\"repeated\":true") {
            bad.push(format!("the request {} again: {t}", e.request));
        }
        if ledger::files(&ws) != before {
            bad.push(format!("TWICE the request {} again wrote", e.request));
        }
    }
    (bad, left.len())
}

fn number(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// (states, those that are wrong, files left over)
fn try_all(r: &Record, jails: &[PathBuf], model: Model, without: Without, most: usize, seed: u64) -> (usize, Vec<String>, usize) {
    let states = states(r, model, without, most, seed);
    let (next, left, bad) = (AtomicUsize::new(0), AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|t| {
        for jail in jails {
            let (states, next, left, bad) = (&states, &next, &left, &bad);
            t.spawn(move || {
                loop {
                    let n = next.fetch_add(1, Ordering::SeqCst);
                    // a few are enough where some have to be wrong
                    if n >= states.len() || (without != Without::Nothing && bad.lock().unwrap().len() >= 20) {
                        return;
                    }
                    let (b, l) = look(r, jail, &states[n], model, n % 4 == 0);
                    left.fetch_add(l, Ordering::SeqCst);
                    if !b.is_empty() {
                        if without == Without::Nothing
                            && let Some(to) = std::env::var_os("SEOGO_POWER_KEEP")
                        {
                            lay(r, jail, &states[n]);
                            let tar = Path::new(&to).join(format!("{model:?}-{n}.tar"));
                            let _ = Command::new("tar").arg("-cf").arg(tar).arg("-C").arg(jail).arg("work").status();
                        }
                        bad.lock().unwrap().push(format!("{}\n    {}", states[n].what, b.join("\n    ")));
                    }
                }
            });
        }
    });
    let n = next.load(Ordering::SeqCst).min(states.len());
    (n, bad.into_inner().unwrap(), left.into_inner())
}

#[test]
#[ignore = "needs strace and chroot, takes minutes"]
fn a_power_failure_at_any_moment_loses_nothing() {
    common::isolate_state();
    let dir = PathBuf::from(std::env::var("SEOGO_POWER_DIR").unwrap_or("/tmp/seogo-power".into()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = tempfile::tempdir_in(dir).unwrap();
    let (seed, most) = (number("SEOGO_POWER_SEED", 1) as u64, number("SEOGO_POWER_STATES", 1500));
    let start = Instant::now();
    let [posix, ntfs] = [Model::Posix, Model::Ntfs].map(|model| {
        let r = record(seed, dir.path(), model);
        let yes = r.ledger.entries.iter().filter(|e| e.said == Said::Yes).count();
        let flushes = r.calls.iter().filter(|c| matches!(&*c.name, "fsync" | "fdatasync")).count();
        println!("seed {seed}, {model:?}: {yes} answered writes, {} calls, {flushes} flushes, {:.0?}", r.calls.len(), start.elapsed());
        r
    });
    let jails: Vec<PathBuf> = (0..number("SEOGO_POWER_PARALLEL", 6)).map(|n| jail(dir.path(), n)).collect();
    let mut wrong = Vec::new();
    let mut run = |model, without, most| {
        let r = if model == Model::Posix { &posix } else { &ntfs };
        let (n, bad, left) = try_all(r, &jails, model, without, most, seed);
        println!("{model:?}, without {without:?}: {n} disks, {} wrong, {left} files left over, {:.0?}", bad.len(), start.elapsed());
        for b in bad.iter().take(if without == Without::Nothing { 5 } else { 1 }) {
            println!("  {}", b.chars().take(1500).collect::<String>());
        }
        if (without == Without::Nothing) != bad.is_empty() && !matches!(without, Without::Answers | Without::Audit) {
            wrong.push(format!("{model:?} without {without:?}: {} of {n} wrong", bad.len()));
        }
    };
    for model in [Model::Posix, Model::Ntfs] {
        run(model, Without::Nothing, most);
    }
    // the test sees it when something is not flushed
    let without_flushes = std::env::var_os("SEOGO_POWER_ONLY").is_none();
    for (model, without) in [
        (Model::Posix, Without::Log),
        (Model::Posix, Without::Texts),
        (Model::Posix, Without::Names),
        (Model::Posix, Without::Audit),
        (Model::Posix, Without::Answers),
        (Model::Ntfs, Without::Log),
        (Model::Ntfs, Without::Texts),
    ]
    .into_iter()
    .filter(|_| without_flushes)
    {
        run(model, without, most / 2);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
