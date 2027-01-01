//! One write per request number (`request_id`).
//!
//! A caller that did not get an answer sends the same request again with the
//! same number and gets the first answer; the write is not done twice, also
//! after a restart and whether the request comes through a server or from the
//! command line. This module is the only place that knows how numbers are
//! remembered: callers use [`once`].
//!
//! Each number has one small file on this PC, outside the workspace:
//! `<state dir>/requests/<workspace>/<hash of the number>.jsonl`. The file is
//! locked while the request runs. Its first line is written before the write
//! begins, its second line holds the answer. A request that failed wrote
//! nothing, so its file is emptied and the number can be used again.
//!
//! A first line without a second one means that the process stopped in
//! between. Then the audit log, which names the number, says whether the
//! write happened ([`audited`]). A memory entry in a database is not in that
//! log; it is added again with the date of the first try, which the store
//! recognises as a duplicate.

use crate::fail::{Fail, Kind};
use crate::store::Workspace;
use crate::{accept, txn, util};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a number is remembered unless the local config says otherwise.
pub const KEEP_DAYS: u64 = 7;

/// How the error of a number used for something else starts.
pub const REUSED: &str = "request_id was already used for a different request";

thread_local! {
    /// The number and content hash of the write running on this thread, for
    /// the audit log.
    static CURRENT: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

/// The number and content hash of the write running on this thread.
pub(crate) fn current() -> Option<(String, String)> {
    CURRENT.with(|c| c.borrow().clone())
}

/// The number of a write that came without one, for the answer, the audit log
/// and [`crate::undo`]. The caller cannot repeat the request with it before it
/// has the answer, so nothing is remembered here (that takes two flushes to
/// disk) and the content hash is empty.
pub(crate) struct Own(pub String);

impl Own {
    pub fn new() -> Own {
        let id = new_id();
        CURRENT.with(|c| *c.borrow_mut() = Some((id.clone(), String::new())));
        Own(id)
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = None);
    }
}

/// A new number.
pub fn new_id() -> String {
    util::ulid()
}

/// One numbered write request.
#[derive(Debug, Clone)]
pub struct Request {
    pub id: String,
    pub tool: String,
    /// Hash of the tool and its arguments (without the number and the token).
    pub hash: String,
    /// The day the entry gets when the request names none.
    pub date: Option<String>,
}

impl Request {
    /// The number must be 8 to 128 letters, digits, `-`, `_`, `.` or `:`.
    pub fn new(id: &str, tool: &str, args: &Map<String, Value>) -> Result<Request, String> {
        Self::with_hash(id, tool, content_hash(tool, args))
    }

    /// A request whose hash was taken earlier (the queue of memory entries).
    pub fn with_hash(id: &str, tool: &str, hash: String) -> Result<Request, String> {
        if !(8..=128).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) {
            return Err("request_id must be 8 to 128 letters, digits, `-`, `_`, `.` or `:`".into());
        }
        Ok(Request { id: id.into(), tool: tool.into(), hash, date: None })
    }
}

/// What makes two requests the same: the tool and every argument, whatever
/// their order. `null` and `dry_run: false` are the same as not given.
fn content_hash(tool: &str, args: &Map<String, Value>) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&o[k]))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            _ => v.clone(),
        }
    }
    let mut args = args.clone();
    args.retain(|k, v| !v.is_null() && !matches!(k.as_str(), "request_id" | "room_token") && !(k == "dry_run" && *v == false));
    txn::sha256(sorted(&json!([tool, args])).to_string().as_bytes())
}

fn file_name(id: &str) -> String {
    format!("{}.jsonl", &txn::sha256(id.as_bytes())[..32])
}

/// Remember the answers of accepted writes, on disk when this returns. Until
/// their lines in the accept log go, those lines answer for them.
pub(crate) fn remember(ws: &Workspace, writes: &[std::sync::Arc<crate::accept_log::Accept>]) -> Result<(), String> {
    if !writes.iter().any(|w| numbered(w)) {
        return Ok(());
    }
    let d = folder(&ws.root)?;
    writes.iter().try_for_each(|w| remember_one(&d, w))?;
    // the names of all of them at once; the folders above may be new too
    txn::sync_folders(&d, 3).map_err(|e| format!("{}: {e}", util::display_path(&d)))
}

/// The caller gave the number: it is not an [`Own`] one.
fn numbered(w: &crate::accept_log::Accept) -> bool {
    w.request.as_ref().is_some_and(|r| !r.hash.is_empty())
}

fn remember_one(folder: &Path, w: &crate::accept_log::Accept) -> Result<(), String> {
    let Some(r) = w.request.as_ref().filter(|_| numbered(w)) else { return Ok(()) };
    let path = folder.join(file_name(&r.id));
    let mut f = lock(&path)?;
    let first = json!({"at": util::rfc3339_secs(&w.at).unwrap_or_else(util::now_secs), "tool": w.tool, "hash": r.hash, "date": w.date});
    let both = format!("{first}\n{}\n", json!({"answer": w.answer.to_string()}));
    clear(&mut f)
        .and_then(|()| txn::fault::write_all(&mut f, &path, both.as_bytes()))
        .and_then(|()| crate::calllog::disk_sync(|| f.sync_all()))
        .map_err(|e| format!("{}: {e}", util::display_path(&path)))
}

/// What to do with a request.
pub enum Start {
    /// It was done before: the answer.
    Done(String),
    /// Do it now, then call [`Ticket::finish`].
    Run(Ticket),
}

/// The right to do one numbered write. Dropped without [`Ticket::finish`] (a
/// panic) it leaves the request open, as a stopped process does.
pub struct Ticket {
    file: txn::Locked,
    id: String,
    /// The day of the first try, for an entry without a date.
    pub date: String,
    /// An earlier try with this number stopped before it answered.
    unfinished: bool,
}

/// Look a request up and, when it is new, remember that it runs from now on.
/// Waits while the same number runs somewhere else.
pub fn start(ws: &Workspace, r: &Request) -> Result<Start, Fail> {
    // a server that is gone may have answered this number: its log says so, not
    // the record here. Before the record is locked, because saving writes it
    accept::settled(ws, accept::look_until(0.5).map_or(crate::saver::PATIENCE, |u| u.saturating_duration_since(Instant::now())))
        .map_err(|e| Kind::NotAccepted.with(accept::not_started(&e)))?;
    let keep = keep(ws);
    let dir = folder(&ws.root)?;
    prune(&dir, keep);
    let path = dir.join(file_name(&r.id));
    let mut file = lock(&path)?;
    // answered, and not in the files yet: its record here is made when it is
    if let Some(w) = ws.saver().and_then(|s| s.answered(&r.id)) {
        if w.request.as_ref().is_some_and(|q| q.hash != r.hash) {
            return Err(Kind::Reused.with(format!("{REUSED}; nothing was written")));
        }
        return Ok(Start::Done(repeated(&w.answer.to_string(), None)));
    }
    let cannot = |e| not_recorded(&path, e);
    let looked = || audited(ws, &r.id).map_err(|e| if e.is(Kind::NotAccepted) { Kind::NotAccepted.with(accept::not_started(&e.text)) } else { e });
    let mut bytes = Vec::new();
    let read = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines().map_while(|l| serde_json::from_str::<Value>(l).ok());
    let first = lines.next().filter(|f| f["at"].is_i64() && f["hash"].is_string());
    if bytes.is_empty() && crate::undo::is_own_number(&ws.root, &r.id) {
        return Err(
            Kind::Reused.with(format!("{REUSED}: seogo gave it to a write that came without a number, and that write was answered; nothing was written"))
        );
    }
    // a file cut short by a power failure may hold anything: the audit log says
    // whether this number was written
    if first.is_none()
        && (read.is_err() || !bytes.is_empty())
        && let Some(entry) = looked()?
    {
        if !is_of(&entry, r) {
            return Err(Kind::Reused.with(format!("{REUSED}; nothing was written")));
        }
        return Ok(Start::Done(repeated(&from_audit(&entry, &r.id), Some("the record of this number is damaged; this answer is from the audit log"))));
    }
    let first = first.filter(|f| f["at"].as_i64().is_some_and(|t| util::now_secs() - t < keep.as_secs() as i64));
    let mut date = r.date.clone();
    let unfinished = first.is_some();
    if let Some(f) = first {
        if f["hash"] != r.hash.as_str() {
            return Err(Kind::Reused.with(format!("{REUSED}; nothing was written")));
        }
        if let Some(answer) = lines.next().and_then(|l| l["answer"].as_str().map(String::from)) {
            return Ok(Start::Done(repeated(&answer, None)));
        }
        // an entry of another request: this number was forgotten and used again
        if let Some(entry) = looked()?.filter(|e| is_of(e, r)) {
            let answer = from_audit(&entry, &r.id);
            let _ = append(&mut file, &json!({"answer": answer}));
            return Ok(Start::Done(repeated(&answer, Some("the first answer was lost; this one is from the audit log"))));
        }
        date = f["date"].as_str().map(String::from).or(date);
    }
    let date = match date {
        Some(d) => d,
        None => util::today(ws.config()?.settings.utc_offset_hours),
    };
    if !unfinished {
        clear(&mut file).map_err(cannot)?;
        append(&mut file, &json!({"at": util::now_secs(), "tool": r.tool, "hash": r.hash, "date": date})).map_err(cannot)?;
    }
    if let Some(g) = accept::gate().filter(|_| !unfinished) {
        g.may_repeat(false);
    }
    CURRENT.with(|c| *c.borrow_mut() = Some((r.id.clone(), r.hash.clone())));
    Ok(Start::Run(Ticket { file, id: r.id.clone(), date, unfinished }))
}

/// What came of [`once`].
pub enum Once {
    /// It was done before: the answer.
    Before(String),
    /// It ran now: what the write said, and the same as the caller gets it, with the number.
    Now { said: Result<String, String>, text: String },
}

/// Do a numbered write at most once. `write` gets the day of the first try. Whatever is
/// written under a number goes through here.
pub fn once(ws: &Workspace, r: &Request, write: impl FnOnce(&str) -> Result<String, String>) -> Result<Once, Fail> {
    let ticket = match start(ws, r)? {
        Start::Done(answer) => return Ok(Once::Before(answer)),
        Start::Run(t) => t,
    };
    let said = write(&ticket.date);
    let (Ok(text) | Err(text)) = &said;
    let text = ticket.finish(said.is_err(), text);
    Ok(Once::Now { said, text })
}

impl Ticket {
    /// Remember the answer (or, after an error, that nothing was written) and
    /// return it with the request number added. When a number cannot be made free
    /// again, the answer says so: the next request with it would be refused as another.
    pub fn finish(mut self, is_error: bool, text: &str) -> String {
        let mut v = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
        if is_error {
            if !self.unfinished {
                if let Err(e) = clear(&mut self.file) {
                    let note = kept(&e);
                    if !v["error"].is_object() {
                        return if text.is_empty() { String::new() } else { format!("{text}\n{note}") };
                    }
                    v["error"]["request_id_note"] = json!(note);
                    return v.to_string();
                }
            } else if v["error"].is_object() {
                v["error"]["note"] =
                    json!("an earlier try with this request_id stopped before it answered and may have been written; read the target before you try again");
                return v.to_string();
            }
            return text.to_string();
        }
        if v.is_object() {
            v["request_id"] = json!(self.id);
        }
        // still waiting for an approval: nothing was written
        let waits = v.get("confirmation_required").is_some();
        if waits && let Err(e) = clear(&mut self.file) {
            v["request_id_note"] = json!(kept(&e));
        }
        let text = if v.is_object() { v.to_string() } else { text.to_string() };
        if waits {
            // free again, or said above
        } else {
            // if this fails the request stays open and the audit log answers for it
            let _ = append(&mut self.file, &json!({"answer": text}));
        }
        text
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = None);
    }
}

fn not_recorded(path: &Path, e: std::io::Error) -> Fail {
    Kind::NotAccepted.with(format!("{}the request number could not be recorded ({}: {e}); nothing was written", accept::NOT_ACCEPTED, util::display_path(path)))
}

fn from_audit(entry: &Value, id: &str) -> String {
    json!({"ok": true, "targets": entry["targets"], "changed": entry["files"], "request_id": id}).to_string()
}

fn repeated(answer: &str, note: Option<&str>) -> String {
    let Ok(Value::Object(mut o)) = serde_json::from_str::<Value>(answer) else { return answer.to_string() };
    o.insert("repeated".into(), json!(true));
    if let Some(n) = note {
        o.insert("note".into(), json!(n));
    }
    Value::Object(o).to_string()
}

fn kept(e: &std::io::Error) -> String {
    format!("nothing was written, but this request_id could not be made free again ({e}): use a new one for the next try")
}

fn clear(f: &mut std::fs::File) -> std::io::Result<()> {
    if txn::fault::hit("request_clear") {
        return Err(std::io::Error::other("fault: request_clear"));
    }
    f.set_len(0)?;
    f.rewind()
}

fn append(f: &mut std::fs::File, v: &Value) -> std::io::Result<()> {
    f.seek(std::io::SeekFrom::End(0))?;
    f.write_all(format!("{v}\n").as_bytes())?;
    crate::calllog::disk_sync(|| f.sync_data())
}

/// The audit entry is of this request. Entries of 0.2.1 and earlier have no
/// hash.
fn is_of(entry: &Value, r: &Request) -> bool {
    entry["tool"] == r.tool.as_str() && entry["request_hash"].as_str().is_none_or(|h| h == r.hash)
}

/// The audit entry of the write with this number, if the write is in place. A
/// write that a stopped process left half done is rolled back first.
fn audited(ws: &Workspace, id: &str) -> Result<Option<Value>, Fail> {
    let cfg = ws.config()?;
    if !txn::leftovers(&ws.root).is_empty() {
        let _lock = accept::writer(ws, false)?;
        txn::recover_locked(&ws.root, &cfg.write.audit_log, &crate::write::protected_paths(ws, &cfg))?;
    }
    let text = crate::audit::text(&txn::safe_path(&ws.root, &cfg.write.audit_log)?)?;
    let mut found: Option<Value> = None;
    for l in text.lines().filter(|l| l.contains(id) || l.contains("rolled_back")) {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if v["rolled_back"] == true {
            if found.as_ref().is_some_and(|f| f["txn"].is_string() && f["txn"] == v["txn"]) {
                found = None;
            }
        } else if v["request_id"] == id {
            found = Some(v);
        }
    }
    Ok(found)
}

/// What became of a write whose caller is gone: its answer. None: nothing was written, and the number
/// is free again, also for a request that is not the same. It waits while that write still runs. Only for
/// numbers that one kind of write alone uses.
pub(crate) fn came_of(ws: &Workspace, id: &str) -> Result<Option<Value>, String> {
    accept::settled(ws, crate::saver::PATIENCE)?;
    let path = folder(&ws.root)?.join(file_name(id));
    let mut file = lock(&path)?;
    let mut bytes = Vec::new();
    // (what cannot be read here is in the audit log)
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut answers = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|l| serde_json::from_str(l["answer"].as_str()?).ok());
    if let Some(answer) = answers.next_back() {
        return Ok(Some(answer));
    }
    if let Some(entry) = audited(ws, id)? {
        return serde_json::from_str(&from_audit(&entry, id)).map_err(|e| e.to_string());
    }
    clear(&mut file).map_err(|e| format!("{}: {e}", util::display_path(&path)))?;
    Ok(None)
}

fn keep(ws: &Workspace) -> Duration {
    let days = crate::local::load(&ws.root).ok().and_then(|c| c.requests).and_then(|r| r.keep_days).unwrap_or(KEEP_DAYS);
    Duration::from_secs(days.clamp(1, 3650) * 86_400)
}

/// The folder of this workspace's numbers. Answers name people and files, so
/// only this user may read it.
fn folder(root: &Path) -> Result<PathBuf, Fail> {
    let d = crate::server::state_dir().join("requests").join(crate::server::instance_key(root));
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&d).map_err(|e| not_recorded(&d, e))?;
    Ok(d)
}

/// Open and lock one number's file. A server's request gives up before its
/// time limit; other commands wait as long as they do for any lock.
fn lock(path: &Path) -> Result<txn::Locked, Fail> {
    let until = accept::look_until(0.8).unwrap_or_else(|| Instant::now() + txn::LOCK_TIMEOUT);
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path).map_err(|e| not_recorded(path, e))?;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(txn::Locked::of(f)),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("timed out: the first request with this request_id is still running; send it again with the same number to get its answer".into());
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: {e}", util::display_path(path)).into()),
        }
    }
}

/// These memory entries were deleted for good. An answer with one of them says only
/// that from now on; the number stays, or a client that sends it again would have the
/// entry added again. Gives the files that could not be changed.
pub(crate) fn forget(root: &Path, ids: &[String]) -> Vec<String> {
    let Ok(dir) = folder(root) else { return Vec::new() };
    // the request that deletes them is still being answered
    let own = current().map(|(id, _)| file_name(&id));
    let mut left = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".jsonl") || own.as_ref() == Some(&name) {
            continue;
        }
        let path = e.path();
        let change = || -> Result<(), String> {
            let mut f = lock(&path)?;
            let mut text = String::new();
            f.read_to_string(&mut text).map_err(|e| e.to_string())?;
            if !ids.iter().any(|i| text.contains(i.as_str())) {
                return Ok(());
            }
            let first = text.lines().next().unwrap_or_default();
            let answer = json!({"answer": json!({"ok": true, "purged": true, "note": "this request was carried out; what it wrote was deleted for good since"}).to_string()});
            clear(&mut f).and_then(|()| f.write_all(format!("{first}\n{answer}\n").as_bytes())).and_then(|()| f.sync_data()).map_err(|e| e.to_string())
        };
        if change().is_err() {
            left.push(util::display_path(&path));
        }
    }
    left
}

/// Whether a write of a tool that `counts` was answered here. Old numbers go after a while.
pub(crate) fn answered(root: &Path, counts: &dyn Fn(&str) -> bool) -> Result<bool, String> {
    let dir = crate::server::state_dir().join("requests").join(crate::server::instance_key(root));
    let failed = |e: std::io::Error| format!("{}: {e}", util::display_path(&dir));
    let all = match std::fs::read_dir(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r.map_err(failed)?,
    };
    for e in all {
        let path = e.map_err(failed)?.path();
        if path.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            // (it was old, and has gone meanwhile)
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            r => r.map_err(failed)?,
        };
        let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if lines.iter().any(|l| l["tool"].as_str().is_some_and(counts)) && lines.iter().any(|l| !l["answer"].is_null()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Delete old numbers, at most once a day.
fn prune(dir: &Path, keep: Duration) {
    let age = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    let mark = dir.join("pruned");
    if mark.exists() && age(&mark).is_none_or(|a| a < Duration::from_secs(86_400)) {
        return;
    }
    let _ = std::fs::write(&mark, b"");
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "jsonl")
            && age(&p).is_some_and(|a| a > keep)
            && let Ok(f) = std::fs::OpenOptions::new().write(true).open(&p)
            && f.try_lock().is_ok()
        {
            let _mine = txn::Locked::of(f);
            let _ = std::fs::remove_file(&p);
        }
    }
}
