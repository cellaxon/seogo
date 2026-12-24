//! Per-PC log of MCP tool calls: one JSON line per call with the time, tool,
//! duration, outcome, answer size, a summary of the arguments and the time
//! spent in named steps inside the server (loading, checks, git, ...).
//!
//! The log never holds argument values: strings and lists are logged by
//! length only, numbers and booleans by value. Error messages are not kept
//! either (they name nodes, people and files): an error is its code, the
//! length of its message and a short hash of it ([`error_entry`]).
//!
//! Location (outside every workspace, never committed): `$SEOGO_LOG_DIR`,
//! else `<config dir>/logs` on Windows (`%APPDATA%/seogo/logs`) and when
//! `$SEOGO_CONFIG_DIR` is set, else `~/Library/Logs/seogo` on macOS, else
//! `$XDG_STATE_HOME/seogo/logs` (`~/.local/state/seogo/logs`).
//! `SEOGO_LOG=off` turns the log off.
//!
//! Files are `calls-<UTC date>.jsonl`; a day file that reaches
//! [`MAX_FILE_BYTES`] continues in `calls-<date>.1.jsonl`, `.2`, ... Files
//! older than [`KEEP_DAYS`] days are deleted, then the oldest files until the
//! folder holds at most [`MAX_TOTAL_BYTES`].

use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A day file is continued in a new part at this size.
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// All log files together stay under this size.
pub const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
/// Files older than this many days are deleted.
pub const KEEP_DAYS: i64 = 14;
/// Longest error message kept (characters).
const MAX_MESSAGE: usize = 300;
/// Most distinct step names kept per call.
const MAX_PHASES: usize = 64;

/// Argument names whose values are secret or private (besides every string,
/// which is logged by length only, these are also scrubbed from messages).
const SECRET_KEYS: &[&str] = &["room_token", "confirm", "text", "token", "password", "secret"];

/// Where call logs go, or None when logging is off.
pub fn default_dir() -> Option<PathBuf> {
    if let Some(d) = crate::local::state_override() {
        return Some(d.join("logs"));
    }
    if std::env::var("SEOGO_LOG").is_ok_and(|v| v.eq_ignore_ascii_case("off") || v == "0") {
        return None;
    }
    if let Ok(d) = std::env::var("SEOGO_LOG_DIR")
        && !d.is_empty()
    {
        return Some(PathBuf::from(d));
    }
    if cfg!(windows) || std::env::var_os("SEOGO_CONFIG_DIR").is_some() {
        return Some(crate::local::config_dir().join("logs"));
    }
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    if cfg!(target_os = "macos")
        && let Some(h) = &home
    {
        return Some(Path::new(h).join("Library/Logs/seogo"));
    }
    match std::env::var("XDG_STATE_HOME").ok().filter(|x| !x.is_empty()) {
        Some(x) => Some(Path::new(&x).join("seogo/logs")),
        None => home.map(|h| Path::new(&h).join(".local/state/seogo/logs")),
    }
}

// ------------------------------------------------------------------ steps

/// A named step: (name, total ms, count).
type Step = (&'static str, f64, u32);

thread_local! {
    /// Steps of the call running on this thread.
    static PHASES: RefCell<Option<Vec<Step>>> = const { RefCell::new(None) };
    static SYNCED: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Run `f` as a named step of the current call (a no-op wrapper when no call
/// is being logged on this thread). Steps with the same name add up.
pub fn phase<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    if !PHASES.with(|p| p.borrow().is_some()) {
        return f();
    }
    let t = Instant::now();
    let r = f();
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    PHASES.with(|p| {
        if let Some(v) = p.borrow_mut().as_mut() {
            if let Some(e) = v.iter_mut().find(|(n, _, _)| *n == name) {
                e.1 += ms;
                e.2 += 1;
            } else if v.len() < MAX_PHASES {
                v.push((name, ms, 1));
            }
        }
    });
    r
}

/// [`phase`] for a flush to disk: a write that was slow only because the disk
/// was busy shows in this step.
pub fn disk_sync<T, E>(f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let r = phase("disk.sync", || {
        crate::txn::fault::slow();
        f()
    });
    if r.is_ok() {
        SYNCED.with(|s| s.borrow().iter().for_each(|f| f()));
    }
    r
}

/// Call `f` after each flush to disk that went well on this thread, from now on.
pub(crate) fn after_sync(f: impl Fn() + 'static) {
    SYNCED.with(|s| *s.borrow_mut() = Some(Box::new(f)));
}

/// Start collecting steps on this thread.
pub fn begin() {
    PHASES.with(|p| *p.borrow_mut() = Some(Vec::new()));
}

/// Stop collecting and return the steps as `{name: {ms, n}}`, in the order
/// they first ran.
pub fn finish() -> Value {
    let v = PHASES.with(|p| p.borrow_mut().take()).unwrap_or_default();
    let mut m = Map::new();
    for (n, ms, c) in v {
        m.insert(n.to_string(), json!({"ms": round1(ms), "n": c}));
    }
    Value::Object(m)
}

fn round1(ms: f64) -> f64 {
    (ms * 10.0).round() / 10.0
}

// ------------------------------------------------------------------ entries

/// Arguments as `{key: summary}`: `"str:<chars>"`, `"list:<items>"`,
/// `"obj:<keys>"`, `"null"`, and numbers and booleans as they are (limits,
/// offsets, dry_run: never secret, and useful when a call is slow).
pub fn summarize_args(args: Option<&Map<String, Value>>) -> Value {
    let mut out = Map::new();
    for (k, v) in args.into_iter().flatten() {
        let s = match v {
            Value::String(s) => json!(format!("str:{}", s.chars().count())),
            Value::Array(a) => json!(format!("list:{}", a.len())),
            Value::Object(o) => json!(format!("obj:{}", o.len())),
            Value::Null => json!("null"),
            Value::Bool(_) | Value::Number(_) => v.clone(),
        };
        out.insert(k.clone(), s);
    }
    Value::Object(out)
}

/// Every string under a secret key (`room_token`, `confirm`, `text`, or any
/// key naming a token, secret or password) at any depth of the arguments,
/// for scrubbing messages.
pub fn secrets_in(args: Option<&Map<String, Value>>) -> Vec<String> {
    fn all_strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|x| all_strings(x, out)),
            Value::Object(o) => o.values().for_each(|x| all_strings(x, out)),
            _ => {}
        }
    }
    fn walk(o: &Map<String, Value>, out: &mut Vec<String>) {
        for (k, v) in o {
            let k = k.to_ascii_lowercase();
            if SECRET_KEYS.iter().any(|s| k == *s) || ["token", "secret", "password"].iter().any(|s| k.contains(s)) {
                all_strings(v, out);
            } else {
                match v {
                    Value::Object(inner) => walk(inner, out),
                    Value::Array(a) => a.iter().filter_map(Value::as_object).for_each(|inner| walk(inner, out)),
                    _ => {}
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(o) = args {
        walk(o, &mut out);
    }
    out
}

/// A message safe to log: [`redact`]ed and cut to [`MAX_MESSAGE`] characters.
pub fn scrub(message: &str, secrets: &[String]) -> String {
    let out = redact(message, secrets);
    if out.chars().count() > MAX_MESSAGE { out.chars().take(MAX_MESSAGE).collect::<String>() + "..." } else { out }
}

/// A text with the given secrets and every run of 24 or more hex digits
/// (server and room tokens) replaced by `<redacted>`.
pub fn redact(message: &str, secrets: &[String]) -> String {
    let mut m = message.to_string();
    let mut secrets: Vec<&String> = secrets.iter().filter(|s| s.chars().count() >= 3).collect();
    // longer first, so a secret that contains another is replaced whole
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in secrets {
        m = m.replace(s.as_str(), "<redacted>");
    }
    let mut out = String::with_capacity(m.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.len() >= 24 {
            out.push_str("<redacted>");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in m.chars() {
        if c.is_ascii_hexdigit() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// What the log keeps of an error: its code, the length of its message in
/// characters and a short hash of the message (secrets scrubbed first), so
/// repeats of one error can be told apart without storing the text. Messages
/// name nodes, people and files, so the text itself is never logged.
pub fn error_entry(code: &str, message: &str, secrets: &[String]) -> Value {
    let h = crate::txn::sha256(scrub(message, secrets).as_bytes());
    json!({"code": code, "chars": message.chars().count(), "hash": &h[..12]})
}

/// The error code and message of a tool's JSON error text
/// (`{"error": {"code", "message"}}`), or ("error", text).
pub fn error_of(text: &str) -> (String, String) {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v["error"].is_object() => {
            (v["error"]["code"].as_str().unwrap_or("error").to_string(), v["error"]["message"].as_str().unwrap_or_default().to_string())
        }
        _ => ("error".into(), text.to_string()),
    }
}

/// Whether a write tool's successful answer says that something was written:
/// not a dry run, a repeated answer, a duplicate, an unchanged target or a
/// request for approval.
pub fn wrote(answer: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(answer) else { return false };
    let not = ["dry_run", "repeated", "duplicate", "unchanged"].iter().any(|k| v[k] == true) || v.get("confirmation_required").is_some();
    !not && (v["changed"].as_array().is_some_and(|c| !c.is_empty()) || v["item"].is_object() || v["archived"].is_object())
}

// ------------------------------------------------------------------ files

/// An open call log (a folder).
#[derive(Debug)]
pub struct CallLog {
    pub dir: PathBuf,
    /// Serialises writers in this process (other processes append whole
    /// lines in one write).
    lock: Mutex<Option<PathBuf>>,
    /// A day file is continued in a new part at this size.
    pub max_file_bytes: u64,
    /// Lines handed to [`CallLog::write_later`] that are not written yet.
    unwritten: Arc<Unwritten>,
}

#[derive(Debug, Default)]
struct Unwritten {
    lines: Mutex<usize>,
    done: Condvar,
}

/// One line of [`Unwritten`], counted until it is dropped: a line whose task
/// never runs or panics must not be waited for.
struct Line(Arc<Unwritten>);

impl Line {
    fn new(all: &Arc<Unwritten>) -> Line {
        *all.lines.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Line(all.clone())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        *self.0.lines.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.done.notify_all();
    }
}

/// Longest wait for the last lines when a process ends.
const SETTLE: Duration = Duration::from_secs(2);

impl CallLog {
    pub fn new(dir: PathBuf) -> CallLog {
        CallLog { dir, lock: Mutex::new(None), max_file_bytes: MAX_FILE_BYTES, unwritten: Default::default() }
    }

    /// The default folder ([`default_dir`]), or None when logging is off.
    pub fn open_default() -> Option<CallLog> {
        default_dir().map(CallLog::new)
    }

    /// Append one entry. Logging never fails a call: errors are dropped.
    pub fn write(&self, entry: &Value) {
        let _ = self.try_write(entry);
    }

    /// Append one entry off the async threads, without waiting for it. The
    /// runtime drops work it has not started when it ends, so the process
    /// calls [`CallLog::settle`] before that.
    pub fn write_later(self: &Arc<Self>, entry: Value) {
        let (log, line) = (self.clone(), Line::new(&self.unwritten));
        tokio::task::spawn_blocking(move || {
            let _line = line;
            log.write(&entry);
        });
    }

    /// Wait (2 seconds at most) until every line handed to
    /// [`CallLog::write_later`] is written. For the end of a process, not for
    /// a server that answers calls.
    pub fn settle(&self) {
        let lines = self.unwritten.lines.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.unwritten.done.wait_timeout_while(lines, SETTLE, |n| *n > 0);
    }

    /// Append one entry; errors are returned (for commands that report them).
    pub fn try_write(&self, entry: &Value) -> std::io::Result<()> {
        let mut last = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&self.dir)?;
        let day = crate::util::today(0);
        let path = current_file(&self.dir, &day, self.max_file_bytes);
        // prune when this process starts a file (first write, new day, new part)
        if last.as_ref() != Some(&path) {
            prune(&self.dir, &day);
            *last = Some(path.clone());
        }
        let mut line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
        line.push('\n');
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(line.as_bytes())
    }
}

/// The file to append to today: the last part that is still under the size limit.
fn current_file(dir: &Path, day: &str, max: u64) -> PathBuf {
    let mut part = 0u32;
    loop {
        let p = dir.join(part_name(day, part));
        match std::fs::metadata(&p) {
            Ok(m) if m.len() >= max && part < 999 => part += 1,
            _ => return p,
        }
    }
}

fn part_name(day: &str, part: u32) -> String {
    if part == 0 { format!("calls-{day}.jsonl") } else { format!("calls-{day}.{part}.jsonl") }
}

/// Log files in `dir` as (date, part, path, size), oldest first.
pub fn files(dir: &Path) -> Vec<(String, u32, PathBuf, u64)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(rest) = name.strip_prefix("calls-").and_then(|r| r.strip_suffix(".jsonl")) else { continue };
        let (day, part) = match rest.split_once('.') {
            Some((d, p)) => match p.parse::<u32>() {
                Ok(p) => (d, p),
                Err(_) => continue,
            },
            None => (rest, 0),
        };
        if day.len() != 10 || !day.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            continue;
        }
        if let Ok(m) = e.metadata()
            && m.is_file()
        {
            out.push((day.to_string(), part, e.path(), m.len()));
        }
    }
    out.sort();
    out
}

/// Delete files older than [`KEEP_DAYS`], then the oldest until the folder
/// is under [`MAX_TOTAL_BYTES`] (today's newest part is always kept).
pub fn prune(dir: &Path, today: &str) {
    prune_with(dir, today, KEEP_DAYS, MAX_TOTAL_BYTES)
}

/// [`prune`] with other limits.
pub fn prune_with(dir: &Path, today: &str, keep_days: i64, max_total: u64) {
    let cutoff = day_minus(today, keep_days);
    let mut fs = files(dir);
    fs.retain(|(day, _, p, _)| {
        if cutoff.as_deref().is_some_and(|c| day.as_str() < c) {
            let _ = std::fs::remove_file(p);
            false
        } else {
            true
        }
    });
    let mut total: u64 = fs.iter().map(|f| f.3).sum();
    let keep = fs.len().saturating_sub(1);
    for (_, _, p, size) in fs.iter().take(keep) {
        if total <= max_total {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total -= size;
        }
    }
}

/// `YYYY-MM-DD` minus `n` days.
fn day_minus(day: &str, n: i64) -> Option<String> {
    let days = ymd_days(day)?;
    let (y, m, d) = crate::util::civil(days - n);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Error codes that describe the caller's request, not a server problem.
const CALLER_CODES: &[&str] = &[
    "invalid_argument",
    "not_found",
    "ambiguous",
    "permission_denied",
    "approval_required",
    "unavailable",
    "conflict",
    "forbidden_path",
    "check_failed",
    "request_id_reused",
];

/// What the log says about the last hours (for `seogo doctor`).
#[derive(Debug, Default, PartialEq)]
pub struct Recent {
    /// Finished calls.
    pub calls: usize,
    /// Finished calls that returned an error.
    pub failed: usize,
    /// Failures that are not about the request (internal errors, timeouts, busy).
    pub server_failed: usize,
    /// Calls that took [`SLOW_MS`] or longer, or were still running then and
    /// never finished (a hang, or the server stopped).
    pub slow: usize,
    /// The newest failure or slow call: `tool code at time`.
    pub last: Option<String>,
    /// Background file reloads of the watcher (`"event": "apply"`) that took
    /// [`SLOW_MS`] or longer. They are not calls, so they do not count as
    /// slow calls (a reload after the PC wakes from sleep can take minutes).
    pub slow_applies: usize,
    /// Those that loaded changes and took [`LONG_RELOAD_MS`] or longer: reads
    /// answered from the old files all that time.
    pub long_reloads: usize,
    /// The newest slow reload: `reload took N s at time`.
    pub last_apply: Option<String>,
}

/// A call this long is reported as slow (clients often give up after 30 to 60 s).
pub const SLOW_MS: u64 = 10_000;

/// A reload this long is a problem, not a note: outside changes stay unseen
/// longer than the default `[idle] max_delay_ms`.
pub const LONG_RELOAD_MS: u64 = 30_000;

/// Summarise the calls logged in the last `hours`.
pub fn recent(dir: &Path, hours: u64) -> Recent {
    let since = crate::util::now_secs() - (hours as i64) * 3600;
    let since_day = day_minus(&crate::util::today(0), (hours as i64 + 23) / 24).unwrap_or_default();
    let mut r = Recent::default();
    let mut running: Vec<(String, String)> = Vec::new();
    let mut finished: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (day, _, p, _) in files(dir) {
        if day < since_day {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        for l in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let ts = v["ts"].as_str().unwrap_or("?");
            if ts_secs(ts).is_none_or(|t| t < since) {
                continue;
            }
            // a client-reported incident (`seogo log-incident`) is not a call
            if v["event"] == "incident" {
                continue;
            }
            // nor is a watcher reload: reported apart, never as a slow call
            if v["event"] == "apply" {
                if v["ms"].as_f64().is_some_and(|ms| ms >= SLOW_MS as f64) {
                    r.slow_applies += 1;
                    if v["reloaded"] == true && v["ms"].as_f64().is_some_and(|ms| ms >= LONG_RELOAD_MS as f64) {
                        r.long_reloads += 1;
                    }
                    r.last_apply = Some(format!("reload took {:.1} s at {ts}", v["ms"].as_f64().unwrap_or(0.0) / 1000.0));
                }
                continue;
            }
            // any other non-call line a later seogo adds is not a call either
            if v["tool"].is_null() {
                continue;
            }
            let tool = v["tool"].as_str().unwrap_or("?");
            let call = v["call"].as_str().unwrap_or_default().to_string();
            if v["event"] == "running" {
                running.push((call, format!("{tool} still running after {} s at {ts}", v["after_ms"].as_u64().unwrap_or(0) / 1000)));
                continue;
            }
            finished.insert(call);
            r.calls += 1;
            if v["ms"].as_f64().is_some_and(|ms| ms >= SLOW_MS as f64) {
                r.slow += 1;
                r.last = Some(format!("{tool} took {:.1} s at {ts}", v["ms"].as_f64().unwrap_or(0.0) / 1000.0));
            }
            if v["ok"] == false {
                let code = v["error"]["code"].as_str().unwrap_or("error");
                r.failed += 1;
                if !CALLER_CODES.contains(&code) {
                    r.server_failed += 1;
                }
                r.last = Some(format!("{tool} {code} at {ts}"));
            }
        }
    }
    for (call, what) in running {
        if !finished.contains(&call) {
            r.slow += 1;
            r.last = Some(what);
        }
    }
    r
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` prefix.
fn ymd_days(s: &str) -> Option<i64> {
    let p = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    if s.as_bytes().get(4) != Some(&b'-') || s.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    Some(crate::util::days_from_civil(p(0..4)?, p(5..7)?, p(8..10)?))
}

/// Seconds since 1970 of a `YYYY-MM-DDTHH:MM:SS...Z` time.
fn ts_secs(ts: &str) -> Option<i64> {
    let p = |r: std::ops::Range<usize>| ts.get(r).and_then(|x| x.parse::<i64>().ok());
    Some(ymd_days(ts)? * 86400 + p(11..13)? * 3600 + p(14..16)? * 60 + p(17..19)?)
}
