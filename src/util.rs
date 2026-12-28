//! Small helpers: globbing, newline normalisation, dates, hashing, templates.

use regex::Regex;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

/// Universal newlines, like Python's text mode: CRLF and lone CR become LF.
pub fn normalize_newlines(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// A UTF-8 file with universal newlines and without a BOM. During a graph
/// load an unchanged file comes from memory ([`crate::inputs`]).
pub fn read_text(path: &Path) -> Result<String, String> {
    crate::inputs::read_text(path)
}

/// Workspace-relative path with forward slashes.
pub fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Whether a path of the settings (or a pattern) stays below the folder, on every system and as it is
/// written: no root, no drive, no other PC and no `..`.
pub(crate) fn stays_inside(p: &str) -> bool {
    let p = p.replace('\\', "/");
    !p.starts_with('/') && !p.contains(':') && !p.split('/').any(|x| x == "..")
}

/// Most patterns [`regex`] keeps. A workspace has far fewer; filters of tool
/// calls can bring any number.
const KEPT_REGEXES: usize = 512;

/// `Regex::new`, made once per pattern in this process: compiling takes much
/// longer than most matches, and a snapshot is built for every write. The
/// pattern itself is the key, so a changed setting gets its own regex.
pub fn regex(pattern: &str) -> Result<Arc<Regex>, regex::Error> {
    static KEPT: LazyLock<RwLock<HashMap<String, Arc<Regex>>>> = LazyLock::new(Default::default);
    if let Some(re) = KEPT.read().unwrap_or_else(|e| e.into_inner()).get(pattern) {
        return Ok(re.clone());
    }
    let re = Arc::new(Regex::new(pattern)?);
    let mut kept = KEPT.write().unwrap_or_else(|e| e.into_inner());
    if kept.len() >= KEPT_REGEXES {
        kept.clear();
    }
    kept.insert(pattern.to_string(), re.clone());
    Ok(re)
}

/// [`glob`] as a regex of its own.
pub fn glob_regex(pattern: &str) -> Result<Regex, String> {
    glob(pattern).map(|re| Regex::clone(&re))
}

/// Translate a glob (`*`, `**`, `?`, `[...]`) into an anchored regex.
pub fn glob(glob: &str) -> Result<Arc<Regex>, String> {
    let mut re = String::from("^");
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                i += 1;
                if i + 1 < chars.len() && chars[i + 1] == '/' {
                    i += 1;
                    re.push_str("(?:[^/]+/)*");
                } else {
                    re.push_str(".*");
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            '[' => {
                let end = chars[i..].iter().position(|&x| x == ']').map(|p| p + i);
                match end {
                    Some(e) => {
                        let inner: String = chars[i + 1..e].iter().collect();
                        let inner = inner.strip_prefix('!').map(|r| format!("^{r}")).unwrap_or(inner);
                        re.push('[');
                        re.push_str(&inner.replace('\\', "\\\\"));
                        re.push(']');
                        i = e;
                    }
                    None => re.push_str("\\["),
                }
            }
            _ => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    regex(&re).map_err(|e| format!("glob {glob}: {e}"))
}

/// Static directory prefix of a glob ("teams/0*.md" -> "teams").
pub fn glob_base(glob: &str) -> String {
    let mut parts = Vec::new();
    for seg in glob.split('/') {
        if seg.contains(['*', '?', '[']) {
            break;
        }
        parts.push(seg);
    }
    if parts.len() == glob.split('/').count() {
        parts.pop();
    }
    parts.join("/")
}

/// Files (or folders, with `want_dirs`) under `root` that match `glob`, sorted.
pub fn walk_glob(root: &Path, glob: &str, exclude: &[String], want_dirs: bool) -> Result<Vec<PathBuf>, String> {
    crate::inputs::walk_glob(root, glob, exclude, want_dirs)
}

/// [`walk_glob`] on the disk.
pub(crate) fn walk_glob_now(root: &Path, glob: &str, exclude: &[String], want_dirs: bool) -> Result<Vec<PathBuf>, String> {
    let re = self::glob(glob)?;
    let base = glob_base(glob);
    let deep = glob.contains("**");
    let depth = glob.split('/').count();
    let mut out = Vec::new();
    let start = if base.is_empty() { root.to_path_buf() } else { root.join(&base) };
    if !start.is_dir() {
        return Ok(out);
    }
    let mut stack = vec![start];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let is_dir = ft.is_dir();
            if is_dir && exclude.iter().any(|x| x == &name) {
                continue;
            }
            let r = rel(root, &path);
            if is_dir == want_dirs && re.is_match(&r) {
                out.push(path.clone());
            }
            if is_dir && (deep || r.split('/').count() < depth) {
                stack.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// (mtime nanos, len) of a path, or (0, u64::MAX) when missing.
pub fn stamp(path: &Path) -> (u128, u64) {
    crate::inputs::stamp(path)
}

/// [`stamp`] on the disk, and whether the path is a file.
pub(crate) fn stamp_now(path: &Path) -> ((u128, u64), bool) {
    match std::fs::metadata(path) {
        Ok(m) => {
            let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            ((t, m.len()), m.is_file())
        }
        Err(_) => ((0, u64::MAX), false),
    }
}

/// Standard base64 (RFC 4648, with padding).
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// FNV-1a 64-bit hash (stable across runs and platforms).
pub fn fnv64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's algorithm.
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The autostart task name for a workspace: `seogo-<folder>-<hash>`. The hash of
/// the full path keeps two workspaces with the same folder name apart.
pub fn task_name(root: &Path) -> String {
    let folder: String = root
        .file_name()
        .map(|f| f.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect())
        .unwrap_or_default();
    format!("seogo-{folder}-{:06x}", fnv64(display_path(root).to_lowercase().as_bytes()) & 0xff_ffff)
}

/// (year, month, day) -> days since 1970-01-01; the inverse of [`civil`].
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// A new ULID: 48-bit millisecond time + 80 random bits, 26 Crockford base32
/// characters. Sorts by creation time; unique across PCs.
pub fn ulid() -> String {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) & 0xFFFF_FFFF_FFFF;
    let mut r = [0u8; 10];
    getrandom::fill(&mut r).expect("random source");
    let mut v: u128 = (ms as u128) << 80;
    for (i, b) in r.iter().enumerate() {
        v |= (*b as u128) << (8 * (9 - i));
    }
    const A: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    (0..26).rev().map(|i| A[((v >> (5 * i)) & 31) as usize] as char).collect()
}

/// True for a 26-character ULID.
pub fn is_ulid(s: &str) -> bool {
    s.len() == 26 && s.bytes().all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b)) && s.as_bytes()[0] <= b'7'
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// When this PC started, in seconds since 1970, where a rename that was on
/// disk can be gone after a power failure (None: not here).
pub(crate) fn booted() -> Option<i64> {
    // a test that says when it was, also where names are safe (tests/power.rs)
    #[cfg(feature = "fault-injection")]
    if let Some(s) = std::env::var("SEOGO_TEST_BOOTED").ok().and_then(|s| s.parse().ok()) {
        return Some(s);
    }
    #[cfg(windows)]
    {
        // SAFETY: a call without arguments that reads a counter
        let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
        Some(now_secs() - (up / 1000) as i64)
    }
    #[cfg(not(windows))]
    None
}

/// Today as YYYY-MM-DD at the given UTC offset.
pub fn today(offset_hours: i32) -> String {
    this_minute(offset_hours)[..10].to_string()
}

/// The date and the time of day: `2026-01-02 08:19`.
pub fn this_minute(offset_hours: i32) -> String {
    let secs = now_secs() + offset_hours as i64 * 3600;
    let (y, m, d) = civil(secs.div_euclid(86400));
    let s = secs.rem_euclid(86400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", s / 3600, s / 60 % 60)
}

/// Current UTC time as RFC 3339 with millisecond precision.
pub fn now_rfc3339() -> String {
    rfc3339(now_millis())
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

/// A file time, as [`now_rfc3339`] writes it.
pub fn rfc3339_of(t: SystemTime) -> String {
    rfc3339(t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64)
}

pub(crate) fn rfc3339(millis: i64) -> String {
    let secs = millis.div_euclid(1000);
    let (y, m, d) = civil(secs.div_euclid(86400));
    let s = secs.rem_euclid(86400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", s / 3600, s / 60 % 60, s % 60, millis.rem_euclid(1000))
}

/// The time `days` ago, as [`now_rfc3339`] writes it.
pub fn rfc3339_days_ago(days: i64) -> String {
    rfc3339(now_millis() - days * 86_400_000)
}

/// One millisecond after a time written by [`now_rfc3339`]; None for any
/// other form.
pub fn just_after(t: &str) -> Option<String> {
    rfc3339_millis(t).map(|m| rfc3339(m + 1))
}

/// A time written by [`now_rfc3339`] in seconds since 1970; None for any other form.
pub fn rfc3339_secs(t: &str) -> Option<i64> {
    rfc3339_millis(t).map(|m| m.div_euclid(1000))
}

fn rfc3339_millis(t: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| t.get(r).and_then(|x| x.parse::<i64>().ok());
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    let millis = ((days * 24 + n(11..13)?) * 60 + n(14..16)?) * 60_000 + n(17..19)? * 1000 + n(20..23)?;
    (rfc3339(millis) == t).then_some(millis)
}

pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) && {
        let y = s[0..4].parse::<u32>().unwrap_or(0);
        let m = s[5..7].parse::<u32>().unwrap_or(0);
        let d = s[8..10].parse::<u32>().unwrap_or(0);
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days = match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        (1..=days).contains(&d)
    }
}

/// String form of a field value (strings unquoted).
pub fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Put the items in a random order.
pub(crate) fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let mut b = [0; 8];
        // without random numbers the order stays; nothing depends on it
        if getrandom::fill(&mut b).is_ok() {
            items.swap(i, (u64::from_le_bytes(b) % (i as u64 + 1)) as usize);
        }
    }
}

/// Render "{field}" placeholders from a lookup function.
pub fn render_template(tpl: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        match rest[start + 1..].find('}') {
            Some(end) => {
                let key = &rest[start + 1..start + 1 + end];
                out.push_str(&get(key).unwrap_or_default());
                rest = &rest[start + 2 + end..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Composed characters: the same Korean or accented text can be written in two ways.
pub(crate) fn nfc(s: &str) -> Cow<'_, str> {
    if s.is_ascii() || is_nfc_quick(s.chars()) == IsNormalized::Yes { Cow::Borrowed(s) } else { Cow::Owned(s.nfc().collect()) }
}

/// Lowercase and drop whitespace, for alias lookup.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(|c| c.to_lowercase()).collect()
}

/// Python-style `str.strip()` check.
pub fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Where a whole path is below `root`, as the disk has it: links are followed, and short names and
/// other capitals are the same place. What is not there (or is a pattern) counts by the folder above it.
pub(crate) fn below(root: &Path, path: &Path) -> Option<String> {
    let (there, rest) = path.ancestors().find_map(|a| Some((a.canonicalize().ok()?, path.strip_prefix(a).ok()?)))?;
    let inside = there.strip_prefix(root.canonicalize().ok()?).ok()?.join(rest);
    let plain = inside.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    plain.then(|| inside.to_string_lossy().trim_end_matches(['/', '\\']).replace('\\', "/"))
}

/// Whether `path` (absolute, or relative to the current folder) lies inside
/// `root`, after resolving `.`, `..` and, where they exist, links. Case is
/// ignored on Windows.
pub fn is_inside(root: &Path, path: &Path) -> bool {
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf()) };
    // resolve the longest part that exists, then add the rest lexically
    let mut existing = abs.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(n), Some(p)) => {
                rest.push(n);
                existing = p.to_path_buf();
            }
            _ => break,
        }
    }
    let mut full = existing.canonicalize().unwrap_or(existing);
    for n in rest.into_iter().rev() {
        if n == ".." {
            full.pop();
        } else if n != "." {
            full.push(n);
        }
    }
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let norm = |p: &Path| {
        let s = display_path(p).replace('\\', "/");
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let (r, f) = (norm(&root), norm(&full));
    f == r || f.starts_with(&format!("{}/", r.trim_end_matches('/')))
}

/// Path for messages: without the Windows verbatim prefix.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

/// A path as answers have it: with `/`, and in the form every program opens
/// (Windows itself writes long ones with `\\?\` before them).
pub fn slash_path(p: &Path) -> String {
    let s = display_path(p).replace('\\', "/");
    match s.strip_prefix("UNC/") {
        Some(share) if p.is_absolute() => format!("//{share}"),
        _ => s,
    }
}

/// Largest char boundary at or below `i` (str::floor_char_boundary, which
/// needs a newer Rust than the MSRV).
pub fn floor_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Run a command with a time limit ([`crate::child::run`]).
pub fn run_command(cmd: std::process::Command, timeout: std::time::Duration) -> std::io::Result<crate::child::CmdOutput> {
    crate::child::run(cmd, timeout, None)
}

/// The version of this seogo.
pub fn version() -> &'static str {
    #[cfg(feature = "fault-injection")]
    if let Some(v) = crate::txn::fault::program()["version"].as_str() {
        return v;
    }
    env!("CARGO_PKG_VERSION")
}

/// 16 random hex digits, for temporary names nobody can place in advance.
pub fn random_hex() -> String {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("the operating system random number generator failed");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Create a new file (it must not exist yet: an existing file, link or hard
/// link at `path` is never opened), write it through that handle and flush
/// it to disk. On failure the new file is removed again.
pub fn write_new_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    let r = crate::txn::fault::write_all(&mut f, path, data).and_then(|_| crate::calllog::disk_sync(|| f.sync_all()));
    if r.is_err() {
        drop(f);
        let _ = std::fs::remove_file(path);
    }
    r
}

/// Write `data` to the new file `tmp` ([`write_new_file`]) and rename it
/// over `target`; `tmp` is removed again if the rename fails.
pub fn replace_via(tmp: &Path, target: &Path, data: &[u8]) -> std::io::Result<()> {
    write_new_file(tmp, data)?;
    std::fs::rename(tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(tmp);
    })
}

/// "512 B", "48 KB", "3.4 MB", "1.2 GB"
pub(crate) fn size_text(bytes: u64) -> String {
    let n = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", n / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n / 1_048_576.0),
        _ => format!("{:.1} GB", n / 1_073_741_824.0),
    }
}

/// Replace `path` with `data` through a new file with a random name next to
/// it. Whatever is at `path` (a file, a link, a hard link to a file
/// elsewhere) is replaced, never written through.
pub fn replace_file(path: &Path, data: &[u8]) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", random_hex()));
    replace_via(&tmp, path, data).map_err(|e| format!("{}: {e}", display_path(path)))
}

/// How many names (hard links) an open file has; None where it cannot be
/// told. seogo refuses to read its own backups and journals, or to append
/// to its audit log, through a file that also has another name.
pub fn link_count(f: &std::fs::File) -> Option<u64> {
    if crate::txn::fault::hit("link_count") {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        f.metadata().ok().map(|m| m.nlink())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION (plain integers) is
        // valid; the handle stays open for the whole call because `f` is
        // borrowed, and the call only fills in `info`.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) };
        (ok != 0).then_some(u64::from(info.nNumberOfLinks))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = f;
        None
    }
}

/// Whether an open file has exactly one name (no second hard link). On Unix
/// and Windows a count that cannot be read counts as "no", so a failed
/// lookup never lets a hard link through; elsewhere, where the count cannot
/// be told at all, it is "yes".
pub fn one_name(f: &std::fs::File) -> bool {
    #[cfg(any(unix, windows))]
    {
        link_count(f) == Some(1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        link_count(f).is_none_or(|n| n == 1)
    }
}
