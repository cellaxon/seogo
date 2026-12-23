//! Workspace files by path, for agents that look something up: `file_read`.
//!
//! Every call reads the disk; nothing is kept, and nothing here writes. Only
//! the folders in `[files] roots` are open ([`Open`]): not what is outside
//! them, not `.git` or `.seogo`, not a link, and not a file whose name says
//! that it holds keys or passwords. A line that looks like a secret is
//! replaced by a note ([`crate::tools::hide_secrets`]).

use crate::config::{Config, FilesConfig, in_folder};
use crate::store::Workspace;
use crate::util;
use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Most files one `file_read` takes.
pub const MAX_PATHS: usize = 20;

/// Largest text file that is read. Of a larger one nobody wants everything.
const MAX_READ: u64 = 16 * 1024 * 1024;

/// Most bytes of text or headings in one answer, also with `max_bytes` 0: the
/// answer is made in memory, and nobody can use more at once.
pub const MAX_ANSWER: usize = 1024 * 1024;

/// How many files are read at the same time: a hard disk orders the requests
/// it has, and reading one after another is many times slower.
const READERS: usize = 8;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReadReq {
    /// Files (1 to 20), relative to the workspace, e.g. "docs/setup.md".
    pub paths: Vec<String>,
    /// Only these lines of one file: "120-180", "120-" or "120".
    #[serde(default)]
    pub lines: Option<String>,
    /// Only this section of one Markdown file: its heading or its {#id}.
    #[serde(default)]
    pub section: Option<String>,
    /// The headings with lines and sizes instead of the text.
    #[serde(default)]
    pub toc: bool,
    /// Read on in the first file (from the previous answer's `next`).
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

/// Why a request is not answered, in the shape of every other tool error.
#[derive(Debug)]
pub struct Refused(Value);

impl Refused {
    fn new(code: &str, message: String, hint: &str) -> Refused {
        Refused(json!({"code": code, "message": message, "hint": hint}))
    }

    fn argument(message: impl Into<String>) -> Refused {
        Refused::new("invalid_argument", message.into(), "see the tool's input schema and description")
    }

    pub fn code(&self) -> &str {
        self.0["code"].as_str().unwrap_or("")
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", json!({"error": self.0}))
    }
}

impl From<String> for Refused {
    fn from(message: String) -> Refused {
        Refused::argument(message)
    }
}

// ------------------------------------------------------------------ which files

/// Names compare as the usual file system of this system does, and accents and
/// Korean letters are the same in both ways to write them: a Mac may have
/// written the name on disk in the one, a person the settings in the other.
fn fold(s: &str) -> String {
    let s = util::nfc(s);
    if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s.into_owned() }
}

/// Folders and files that are never read, whatever the settings say.
pub(crate) fn private(rel: &str) -> bool {
    let rel = rel.to_lowercase();
    let mut parts: Vec<&str> = rel.split('/').collect();
    let mut file = parts.pop().unwrap_or("");
    let folder = |p: &str| matches!(p, ".git" | ".seogo" | ".ssh" | ".gnupg" | ".aws" | ".kube" | "secrets" | ".secrets" | "credentials");
    if parts.iter().any(|p| folder(p)) || folder(file) {
        return true;
    }
    // a copy holds what the file holds
    while let Some((name, "bak" | "backup" | "old" | "orig" | "save" | "tmp")) = file.rsplit_once('.') {
        file = name;
    }
    file = file.trim_end_matches('~');
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
    if matches!(ext, "pem" | "key" | "pfx" | "p12" | "p8" | "ppk" | "jks" | "keystore" | "kdbx" | "asc" | "env" | "tfstate") {
        return true;
    }
    let keys = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".env", ".git-credentials", ".htpasswd"];
    if keys.iter().any(|k| file.starts_with(k)) || matches!(file, "rooms.toml" | ".npmrc" | ".pypirc" | ".netrc" | "_netrc" | ".pgpass" | "pgpass.conf") {
        return true;
    }
    if file == "config.json" && parts.last() == Some(&".docker") {
        return true;
    }
    // a document may be about tokens; a data file with that name holds them
    let document = matches!(ext, "md" | "markdown" | "rst" | "adoc" | "html" | "htm");
    !document && ["token", "credential", "secret", "password", "service-account", "service_account"].iter().any(|w| file.contains(w))
}

/// The files that are open to agents.
pub(crate) struct Open {
    root: PathBuf,
    files: FilesConfig,
    /// `[settings] exclude`: folder names. A root may lie below such a folder.
    names: Vec<String>,
}

/// A file that may be read.
pub(crate) struct Found {
    /// As it is named on disk.
    pub rel: String,
    pub path: PathBuf,
    pub meta: std::fs::Metadata,
}

impl Open {
    pub fn of(ws: &Workspace, cfg: &Arc<Config>) -> Result<Open, Refused> {
        let files = cfg.files.clone().filter(|f| !f.roots.is_empty()).ok_or_else(|| {
            Refused::new(
                "unavailable",
                "no folder is open: [files] roots is empty".into(),
                "read files with your own tools; `[files] roots` in seogo.toml opens folders",
            )
        })?;
        Ok(Open { root: ws.root.clone(), files, names: cfg.settings.exclude.iter().map(|n| fold(n)).collect() })
    }

    /// Whether the settings open this path (a file or a folder).
    pub fn has(&self, rel: &str) -> bool {
        let rel = fold(rel);
        let below = |root: &String| {
            let root = fold(root);
            in_folder(&rel, &root) && !rel[root.len()..].split('/').any(|p| self.names.iter().any(|n| n == p))
        };
        self.files.roots.iter().any(below) && !self.files.exclude.iter().any(|x| in_folder(&rel, &fold(x))) && !private(&rel)
    }

    fn closed(&self, rel: &str) -> Refused {
        Refused::new(
            "forbidden_path",
            format!("{rel:?} is not open here"),
            &format!("open folders: {}; read other files with your own tools", self.files.roots.join(", ")),
        )
    }

    pub fn file(&self, rel: &str) -> Result<Found, Refused> {
        let hint = "give the path of the file itself, relative to the workspace, or read it with your own tool";
        // before anything is looked at: what is in a closed place is not said
        let plain = if rel.split('/').any(|p| matches!(p, "" | ".")) { Err(format!("path {rel:?} is not allowed")) } else { crate::txn::plain_path(rel) };
        plain.map_err(|e| Refused::new("invalid_argument", e, hint))?;
        if !self.has(rel) {
            return Err(self.closed(rel));
        }
        let path = crate::txn::safe_path(&self.root, rel).map_err(|e| Refused::new("forbidden_path", e, hint))?;
        let missing = || Refused::new("not_found", format!("no file {rel:?}"), "check the path; it is relative to the workspace");
        // a name found on a Mac's disk is often written back with composed characters
        let path = match path.exists() || rel.is_ascii() {
            true => path,
            false => match on_disk(&self.root, rel) {
                Some(name) => crate::txn::safe_path(&self.root, &name).map_err(|e| Refused::new("forbidden_path", e, hint))?,
                None => path,
            },
        };
        let real = path.canonicalize().map_err(|_| missing())?;
        // another spelling of the name, or a link that came meanwhile
        let name = real.strip_prefix(&self.root).map(|p| p.to_string_lossy().replace('\\', "/")).map_err(|_| self.closed(rel))?;
        if !self.has(&name) {
            return Err(self.closed(rel));
        }
        let meta = std::fs::metadata(&real).map_err(|_| missing())?;
        if !meta.is_file() {
            return Err(Refused::argument(format!("{rel:?} is a folder, not a file")));
        }
        Ok(Found { rel: name, path: real, meta })
    }
}

// ------------------------------------------------------------------ what a file holds

/// Files that are no text, by name: what they are.
pub(crate) fn media(rel: &str) -> Option<&'static str> {
    let ext = rel.rsplit('/').next()?.rsplit_once('.')?.1.to_lowercase();
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "heic" | "avif" | "tif" | "tiff" | "psd" => "image",
        "mp4" | "mov" | "webm" | "m4v" | "mkv" | "avi" => "video",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => "audio",
        "pdf" => "pdf",
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "hwp" | "hwpx" => "office",
        "zip" | "7z" | "gz" | "tar" | "xz" | "rar" => "archive",
        _ => return None,
    })
}

/// The text of a file: UTF-8, or UTF-16 with its mark, with `\n` newlines.
/// The error says what it is instead.
pub(crate) fn text_of(bytes: Vec<u8>) -> Result<String, &'static str> {
    let wide = |from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|b| from(*b)).collect();
        String::from_utf16(&units).map_err(|_| "not UTF-16 text")
    };
    let text = match bytes.get(..2) {
        Some([0xff, 0xfe]) => wide(u16::from_le_bytes)?,
        Some([0xfe, 0xff]) => wide(u16::from_be_bytes)?,
        _ => String::from_utf8(bytes).map_err(|_| "not UTF-8 text")?,
    };
    if text.contains('\0') {
        return Err("not text");
    }
    Ok(util::normalize_newlines(text.strip_prefix('\u{feff}').unwrap_or(&text)))
}

/// Do `f` with every item, a few at a time, and return the answers in order.
pub(crate) fn together<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut out = Vec::new();
        while let Some((i, x)) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
            out.push((i, f(x)));
        }
        out
    };
    let mut all = std::thread::scope(|s| {
        let others: Vec<_> = (1..READERS.min(items.len())).map(|_| s.spawn(work)).collect();
        let mut all = work();
        for t in others {
            all.extend(t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        }
        all
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

// ------------------------------------------------------------------ parts of a text

/// A heading of a Markdown text.
struct Heading<'a> {
    level: usize,
    /// From 1.
    line: usize,
    /// Byte range of its section: up to the next heading of its level or above.
    start: usize,
    end: usize,
    title: &'a str,
    /// The `{#id}` at its end.
    id: Option<&'a str>,
}

/// The `#` headings, without those in code blocks and front matter.
fn headings(text: &str) -> Vec<Heading<'_>> {
    let mut out: Vec<Heading> = Vec::new();
    // the end line of what is skipped: front matter, or a fence (its sign and length)
    let mut matter = text.starts_with("---\n") && text[4..].lines().any(|l| l == "---");
    let mut fence: Option<(char, usize)> = None;
    let mut start = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let at = start;
        start += line.len();
        let line = line.trim_end();
        if matter {
            matter = n == 0 || line != "---";
            continue;
        }
        let body = line.trim_start_matches(' ');
        if line.len() - body.len() > 3 {
            continue;
        }
        let sign = body.chars().next().unwrap_or(' ');
        let run = body.chars().take_while(|c| *c == sign).count();
        if matches!(sign, '`' | '~') && run >= 3 {
            match fence {
                None => fence = Some((sign, run)),
                Some((s, r)) if s == sign && run >= r && body.len() == run => fence = None,
                Some(_) => {}
            }
            continue;
        }
        let rest = &body[if sign == '#' { run } else { 0 }..];
        if fence.is_some() || sign != '#' || run > 6 || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
            continue;
        }
        let title = rest.trim();
        let title = title.strip_suffix(|c| c == '#').map(|t| t.trim_end_matches('#')).filter(|t| t.is_empty() || t.ends_with(' ')).unwrap_or(title).trim();
        let (title, id) = match title.strip_suffix('}').and_then(|t| t.rsplit_once("{#")) {
            Some((t, id)) => (t.trim_end(), Some(id)),
            None => (title, None),
        };
        for h in out.iter_mut().filter(|h| h.end == usize::MAX && h.level >= run) {
            h.end = at;
        }
        out.push(Heading { level: run, line: n + 1, start: at, end: usize::MAX, title, id });
    }
    for h in &mut out {
        h.end = h.end.min(text.len());
    }
    out
}

/// The section somebody means: its id, its heading, or a part of only one heading.
fn section<'a>(text: &'a str, wanted: &str) -> Result<Heading<'a>, Refused> {
    let mut all = headings(text);
    let name = wanted.trim().trim_start_matches('#').trim();
    let (exact, n) = (name.trim_start_matches("{#").trim_end_matches('}'), util::norm(name));
    if n.is_empty() {
        return Err(Refused::argument("section is empty"));
    }
    let ways: [&dyn Fn(&Heading) -> bool; 4] =
        [&|h| h.id == Some(exact), &|h| h.title == name, &|h| util::norm(h.title) == n, &|h| util::norm(h.title).contains(&n)];
    for way in ways {
        let mut hits: Vec<usize> = all.iter().enumerate().filter(|(_, h)| way(h)).map(|(i, _)| i).collect();
        match hits.len() {
            0 => continue,
            1 => return Ok(all.swap_remove(hits[0])),
            _ => {
                hits.truncate(20);
                let mut e = Refused::new("ambiguous", format!("several headings match {wanted:?}"), "use the whole heading, or `lines`");
                e.0["candidates"] = hits.iter().map(|i| entry(&all[*i])).collect();
                return Err(e);
            }
        }
    }
    Err(Refused::new("not_found", format!("no section {wanted:?}"), "toc=true lists the headings"))
}

fn entry(h: &Heading) -> Value {
    let mut v = json!({"line": h.line, "level": h.level, "heading": h.title, "bytes": h.end - h.start});
    if let Some(id) = h.id {
        v["id"] = json!(id);
    }
    v
}

/// "a-b", "a-" or "a" as (first, last line).
fn range(s: &str) -> Option<(usize, usize)> {
    let number = |s: &str| s.trim().parse::<usize>().ok();
    let (from, to) = match s.split_once('-') {
        None => (number(s)?, number(s)?),
        Some((a, b)) if b.trim().is_empty() => (number(a)?, usize::MAX),
        Some((a, b)) => (number(a)?, number(b)?),
    };
    (from >= 1 && to >= from).then_some((from, to))
}

/// The byte range of these lines.
fn line_range(text: &str, wanted: &str) -> Result<(usize, usize), Refused> {
    let (from, to) = range(wanted).ok_or_else(|| Refused::argument(format!("lines {wanted:?}: use \"120-180\", \"120-\" or \"120\"")))?;
    let mut ends = text.split_inclusive('\n').scan(0, |at, l| {
        *at += l.len();
        Some(*at)
    });
    let start = if from == 1 { Some(0) } else { ends.nth(from - 2) }.filter(|s| *s < text.len());
    let start = start.ok_or_else(|| Refused::argument(format!("line {from} is after the end (the file has {} lines)", text.lines().count())))?;
    Ok((start, ends.nth(to - from).unwrap_or(text.len())))
}

// ------------------------------------------------------------------ file_read

/// The answer of `file_read`.
pub fn read(ws: &Workspace, r: &FileReadReq, default_bytes: usize) -> Result<Value, Refused> {
    let cfg = ws.config()?;
    let open = Open::of(ws, &cfg)?;
    let (offset, max) = (r.offset.unwrap_or(0), r.max_bytes.unwrap_or(default_bytes));
    let max = if max == 0 { MAX_ANSWER } else { max.min(MAX_ANSWER) };
    if r.paths.is_empty() || r.paths.len() > MAX_PATHS {
        return Err(Refused::argument(format!("give 1 to {MAX_PATHS} paths")));
    }
    let chosen = usize::from(r.lines.is_some()) + usize::from(r.section.is_some()) + usize::from(r.toc);
    if chosen > 1 {
        return Err(Refused::argument("give only one of lines, section and toc"));
    }
    if r.paths.len() > 1 && (r.lines.is_some() || r.section.is_some()) {
        return Err(Refused::argument("lines and section need a single path"));
    }
    let found: Vec<_> = r.paths.iter().map(|p| open.file(p)).collect();
    // what cannot be in this answer is not read; of headings the text is read
    let room = if r.toc { MAX_READ } else { max as u64 };
    let mut size = 0;
    let fits = found
        .iter()
        .take_while(|f| {
            let fits = size < room || size == 0;
            size += f.as_ref().map_or(0, |f| if media(&f.rel).is_some() { 0 } else { f.meta.len() });
            fits
        })
        .count();
    let texts = together(&found[..fits], |f| f.as_ref().ok().map(contents));
    let (mut files, mut left, mut next) = (Vec::new(), max, None);
    let rest = |i: usize, offset: usize| Some(json!({"paths": r.paths[i..], "offset": offset}));
    for (i, (f, text)) in found.into_iter().zip(texts).enumerate() {
        let one = f.and_then(|f| part(&cfg, &f, text.expect("read"), r, if i == 0 { offset } else { 0 }, (i, left)));
        match one {
            Err(e) if r.paths.len() == 1 => return Err(e),
            Err(e) => files.push(json!({"path": r.paths[i], "error": e.0})),
            Ok(Part::Later) => {
                next = rest(i, 0);
                break;
            }
            Ok(Part::Now(v, used, more)) => {
                left = left.saturating_sub(used);
                files.push(v);
                if let Some(at) = more {
                    next = rest(i, at);
                    break;
                }
            }
        }
    }
    if next.is_none() && files.len() < r.paths.len() {
        next = rest(files.len(), 0);
    }
    let mut out = json!({"files": files});
    if let Some(mut n) = next {
        n["hint"] = json!(
            "call file_read again with these paths and this offset (and the same lines, section or toc); if `modified` of a file is not the same then, read it from offset 0"
        );
        out["truncated"] = json!(true);
        out["next"] = n;
    }
    Ok(out)
}

enum Part {
    /// The entry of a file, the bytes of its text or headings, and where to read on in it.
    Now(Value, usize, Option<usize>),
    /// It does not fit any more.
    Later,
}

/// What is in the file, or why it is not shown.
fn contents(f: &Found) -> Result<String, String> {
    if let Some(kind) = media(&f.rel) {
        return Err(kind.into());
    }
    if f.meta.len() > MAX_READ {
        return Err(format!("over {} MiB", MAX_READ >> 20));
    }
    std::fs::read(&f.path).map_err(|e| format!("cannot be read: {e}")).and_then(|b| text_of(b).map_err(String::from))
}

fn about(f: &Found) -> Value {
    json!({"path": f.rel, "bytes": f.meta.len(), "modified": f.meta.modified().ok().map(util::rfc3339_of)})
}

/// One file of the answer. `place`: which file it is and the bytes that are left.
fn part(cfg: &Config, f: &Found, text: Result<String, String>, r: &FileReadReq, offset: usize, place: (usize, usize)) -> Result<Part, Refused> {
    let mut v = about(f);
    let text = match text {
        Ok(t) => t,
        Err(why) if r.lines.is_some() || r.section.is_some() => return Err(Refused::argument(format!("{}: no text to read ({why})", f.rel))),
        Err(why) => {
            v["no_text"] = json!(why);
            v["absolute_path"] = json!(util::display_path(&f.path).replace('\\', "/"));
            return Ok(Part::Now(v, 0, None));
        }
    };
    let (i, left) = place;
    let (text, hidden) = crate::tools::hide_secrets(text, &cfg.settings);
    v["lines"] = json!(text.lines().count());
    if hidden > 0 {
        v["hidden_lines"] = json!(hidden);
    }
    if r.toc {
        // `offset` counts headings here
        let all: Vec<Value> = headings(&text).iter().skip(offset).map(entry).collect();
        let (mut used, mut n) = (0, 0);
        for h in &all {
            let size = h.to_string().len() + 1;
            if n > 0 && used + size > left {
                break;
            }
            (used, n) = (used + size, n + 1);
        }
        if i > 0 && (n < all.len() || used > left) {
            return Ok(Part::Later);
        }
        let more = (n < all.len()).then_some(offset + n);
        v["toc"] = all.into_iter().take(n).collect();
        return Ok(Part::Now(v, used, more));
    }
    let (start, end) = match (&r.lines, &r.section) {
        (Some(l), _) => line_range(&text, l)?,
        (_, Some(s)) => section(&text, s).map(|h| (h.start, h.end))?,
        _ => (0, text.len()),
    };
    if i > 0 && end - start > left {
        return Ok(Part::Later);
    }
    if offset > 0 && offset >= end - start {
        return Err(Refused::argument(format!("offset {offset} is after the end ({} bytes)", end - start)));
    }
    let (shown, more) = crate::server::text_part(&text[start..end], offset, left);
    let at = start + util::floor_boundary(&text[start..end], offset);
    v["first_line"] = json!(text[..at].matches('\n').count() + 1);
    v["text"] = json!(shown);
    Ok(Part::Now(v, shown.len(), more))
}

/// The path as the disk has it, by names that count as the same ([`fold`]).
/// Behind a link nothing is looked at; the path then goes through that link.
fn on_disk(root: &Path, rel: &str) -> Option<String> {
    let (mut at, mut link) = (String::new(), false);
    for name in rel.split('/') {
        let dir = root.join(&at);
        link = link || dir.is_symlink();
        let real = if link || dir.join(name).exists() {
            name.to_string()
        } else {
            let mut all = std::fs::read_dir(&dir).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok());
            all.find(|n| fold(n) == fold(name))?
        };
        at = if at.is_empty() { real } else { format!("{at}/{real}") };
    }
    Some(at)
}

/// Folder settings that do not do what they seem to: for `seogo check`.
pub(crate) fn problems(root: &Path, f: &FilesConfig) -> Vec<String> {
    let mut out = Vec::new();
    for r in &f.roots {
        if let Err(e) = crate::txn::safe_path(root, r) {
            out.push(format!("files.roots {r:?} opens nothing: {e}"));
        } else if !root.join(r).is_dir() {
            out.push(format!("files.roots {r:?} opens nothing: there is no such folder; correct the setting, or create the folder"));
        }
    }
    for x in &f.exclude {
        let closed: Vec<&str> = f.roots.iter().filter(|r| in_folder(&fold(r), &fold(x))).map(String::as_str).collect();
        if !closed.is_empty() {
            out.push(format!(
                "files.exclude {x:?} closes all of files.roots {}: nothing there can be read; take out the one that is not meant",
                closed.join(", ")
            ));
        } else if !f.roots.iter().any(|r| in_folder(&fold(x), &fold(r))) {
            out.push(format!("files.exclude {x:?} closes nothing: it is in none of files.roots"));
        } else if !on_disk(root, x).is_some_and(|d| root.join(d).is_dir()) {
            out.push(format!("files.exclude {x:?} closes nothing: there is no such folder; is its name written correctly?"));
        }
    }
    out
}

/// The folder settings must name plain folders that may be opened.
pub(crate) fn validate(f: &FilesConfig) -> Result<(), String> {
    for (key, dirs) in [("roots", &f.roots), ("exclude", &f.exclude)] {
        for d in dirs {
            crate::config::check_rel_dir(&format!("files.{key} {d:?}"), d)?;
        }
    }
    match f.roots.iter().find(|r| private(r) || Path::new(r).is_absolute()) {
        Some(r) => Err(format!("files.roots {r:?}: this folder is never opened")),
        None => Ok(()),
    }
}
