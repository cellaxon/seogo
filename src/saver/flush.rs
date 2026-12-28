//! Saving now, for those outside of the saver: whoever holds the answered writes is asked, and
//! what waits or was kept aside is said.

use super::saving::open_file;
use super::{PATIENCE, SAID_AFTER, Saver, Settings, TELL, UNLOCK};
use crate::accept_log::{self, Loss};
use crate::client::{self, Reach};
use crate::store::Workspace;
use crate::{accept_place, txn, util, writer};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The folder of writes that could not be merged with someone else's.
pub fn conflicts_dir(root: &Path) -> PathBuf {
    txn::local_dir(root).join("conflicts")
}

/// The kept writes nobody has dealt with yet.
pub fn conflicts(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(conflicts_dir(root))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("info.json").is_file() && !p.join(crate::resolve::DONE).exists())
        .collect();
    v.sort();
    v
}

/// What the writes that were kept aside changed, settled ones too.
pub(crate) fn kept_targets(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for d in std::fs::read_dir(conflicts_dir(root)).into_iter().flatten().flatten() {
        let info = std::fs::read_to_string(d.path().join("info.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_default();
        let writes = info["writes"].as_array().into_iter().flatten();
        out.extend(writes.flat_map(|w| w["targets"].as_array().into_iter().flatten()).map(util::value_str));
    }
    out
}

/// Whether what a flush left keeps `seogo sync` from pushing. A write that
/// could not be saved does. One that was kept aside in a conflict does not: the
/// files are whole, and the push is the backup of all the others.
pub fn holds_back_push(flushed: &Value) -> bool {
    flushed["ok"] == false
}

/// The tool that saves what waits, also for commands (`POST /call`).
pub const FLUSH: &str = "workspace_flush";

/// How long to wait for one part of a flush by a server ([`in_parts`]); one of an
/// earlier version answers when all is saved or nothing moves for [`PATIENCE`].
const FLUSH_WAIT: Duration = Duration::from_secs(1800);

/// How long one part of a flush takes.
pub(super) fn part() -> Duration {
    #[cfg(feature = "fault-injection")]
    if let Some(ms) = std::env::var("SEOGO_TEST_PART_MS").ok().and_then(|s| s.parse().ok()) {
        return Duration::from_millis(ms);
    }
    SAID_AFTER
}

/// [`Further::upto`] while it is not known which writes the log has, or may soon not be: all of them.
pub(super) const UNSURE: u64 = u64::MAX;

/// A flush that goes on after its first part, which does not begin to count again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Further {
    /// The last write it is about.
    pub(super) upto: u64,
    /// How long ago it began.
    pub(super) begun: Duration,
    /// How long ago one of its writes was done, or it began.
    pub(super) wrote: Duration,
    /// How many writes were kept aside until then, by whoever saves.
    pub(super) aside: usize,
}

impl Further {
    /// After a part that ended with `going`.
    fn after(part: &Value, begun: Instant) -> Option<Further> {
        let wrote = Duration::from_millis(part["wrote_ms"].as_u64().unwrap_or(0));
        Some(Further { upto: part["upto"].as_u64()?, begun: begun.elapsed(), wrote, aside: part["aside"].as_u64()? as usize })
    }

    /// In a request to the server.
    pub(super) fn put(self, args: &mut serde_json::Map<String, Value>) {
        let ms = |d: Duration| json!(d.as_millis() as u64);
        args.extend([
            ("upto".into(), json!(self.upto)),
            ("begun_ms".into(), ms(self.begun)),
            ("wrote_ms".into(), ms(self.wrote)),
            ("aside".into(), json!(self.aside)),
        ]);
    }

    pub fn of(args: &serde_json::Map<String, Value>) -> Option<Further> {
        let n = |k: &str| args.get(k).and_then(Value::as_u64);
        let ms = |k: &str| Duration::from_millis(n(k).unwrap_or(0));
        Some(Further { upto: n("upto")?, begun: ms("begun_ms"), wrote: ms("wrote_ms"), aside: n("aside")? as usize })
    }
}

/// A flush has no limit as long as it gets on. `one` does a part of it, up to the
/// write that the part before says (None: the first); in between it is said how
/// much is left, so that nobody takes it for stuck.
pub(super) fn in_parts<E>(mut one: impl FnMut(Option<Further>) -> Result<Value, E>) -> Result<Value, E> {
    let begun = Instant::now();
    let (mut further, mut saved, mut aside, mut left) = (None, 0, 0, None);
    loop {
        let mut r = one(further)?;
        let n = |k: &str| r[k].as_u64();
        let kept = n("set_aside").unwrap_or(0);
        aside += kept;
        saved += match (left, n("left")) {
            // also what was saved between the two parts, when nobody counted
            (Some(before), Some(now)) => u64::saturating_sub(before, now).saturating_sub(kept),
            _ => n("saved").unwrap_or(0),
        };
        left = n("left");
        if r["going"] != true {
            if further.is_some() {
                r["saved"] = json!(saved);
                if aside > 0 {
                    r["set_aside"] = json!(aside);
                }
            }
            return Ok(r);
        }
        further = Further::after(&r, begun);
        eprintln!("seogo: {} answered write(s) are not in the files yet; saving goes on", r["left"]);
    }
}

/// Have the server that runs save everything.
fn ask(ws: &Workspace, args: &serde_json::Map<String, Value>, wait: Duration) -> Result<Reach, String> {
    if wait < FLUSH_WAIT {
        return client::call(ws, FLUSH, args, client::Caller::Command, wait);
    }
    let mut by = String::new();
    let r = in_parts(|further| {
        let mut args = args.clone();
        args.insert("part".into(), json!(true));
        if let Some(f) = further {
            f.put(&mut args);
        }
        match client::call(ws, FLUSH, &args, client::Caller::Command, wait) {
            Ok(Reach::Answer { is_error: false, text, version }) => match serde_json::from_str(&text) {
                Ok(v) => {
                    by = version;
                    Ok(v)
                }
                Err(_) => Err(Ok(Reach::Answer { is_error: false, text, version })),
            },
            r => Err(r),
        }
    });
    r.map_or_else(|r| r, |v| Ok(Reach::Answer { is_error: false, text: v.to_string(), version: by }))
}

/// Have every answered write saved, by whoever has it: this process, the server
/// that runs, or this process for one that is gone. None: nothing waited.
/// Goes on as long as something is saved within `patience`. Not for a thread
/// that has the writer lock: saving takes it.
pub fn settle(ws: &Workspace, patience: Duration) -> Result<Option<Value>, String> {
    settle_with(ws, patience, false)
}

fn settle_with(ws: &Workspace, patience: Duration, stop: bool) -> Result<Option<Value>, String> {
    if let Some(s) = ws.saver() {
        let waits = |s: &super::State| s.unsure || !s.queue.is_empty();
        return Ok((stop || waits(&s.state())).then(|| flush_here(ws, patience, stop, None)));
    }
    let args = if stop { serde_json::Map::from_iter([("stop".to_string(), json!(true))]) } else { Default::default() };
    let wait = if patience < PATIENCE { patience } else { FLUSH_WAIT };
    if stop {
        // also a server that does not have the log yet has to hear it, or it would
        // take it when this is over
        let deaf =
            |why: &str| format!("the server cannot be told to stop answering writes before they are saved ({why}). Stop the server, then run this again");
        let until = Instant::now() + txn::command_wait();
        let reach = loop {
            match ask(ws, &args, wait)? {
                // one that starts does not listen yet, and has to hear it too
                Reach::NoServer if !matches!(crate::server::running(ws), crate::server::Running::No) => {
                    if Instant::now() >= until {
                        return Err(deaf("it is starting or stopping"));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                r => break r,
            }
        };
        match reach {
            Reach::NoServer => {}
            Reach::Answer { is_error: false, text, .. } => match serde_json::from_str::<Value>(&text).map_err(|e| deaf(&e.to_string()))? {
                v if v["elsewhere"] == true => {}
                v => return Ok(Some(v)),
            },
            Reach::Answer { text: why, .. } | Reach::Refused { why, .. } | Reach::Silent { why, .. } => return Err(deaf(&why)),
        }
    }
    let until = Instant::now() + patience;
    loop {
        if ws.saver().is_some() {
            // this server took them over meanwhile
            return settle_with(ws, until.saturating_duration_since(Instant::now()), stop);
        }
        let Some(mark) = accept_place::mark(&ws.root)? else { return Ok(None) };
        if !accept_place::owned(&mark) {
            // a log that is not there does not come back by waiting
            accept_log::read(&mark.log)?;
        }
        let waits = |why: &str| format!("answered writes may wait in {} ({why})", util::display_path(&mark.log));
        let why = if accept_place::owned(&mark) {
            match ask(ws, &args, wait)? {
                Reach::Answer { is_error: false, text, .. } => match serde_json::from_str::<Value>(&text).map_err(|e| waits(&e.to_string()))? {
                    // a command has them, and that server waits for it too
                    v if v["elsewhere"] == true => util::value_str(&v["error"]),
                    v => return Ok(Some(v)),
                },
                Reach::Answer { text, .. } => return Err(waits(&text)),
                Reach::Refused { why, .. } | Reach::Silent { why, .. } => return Err(waits(&why)),
                // it starts or stops, or a command saves them right now
                Reach::NoServer => "another seogo has them and does not answer".to_string(),
            }
        } else {
            match Saver::absorb(ws, patience) {
                Ok(r) => return Ok(r),
                Err(e) => e,
            }
        };
        if Instant::now() >= until {
            return Err(waits(&why));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Save what waits in this process. `part_of`: at most one part ([`in_parts`]) of it.
pub(crate) fn flush_here(ws: &Workspace, patience: Duration, stop: bool, part_of: Option<Option<Further>>) -> Value {
    if stop && ws.saver().is_none() && ws.starts_later().is_some() {
        // with the lock no try is on its way
        match writer::hold(&ws.root, txn::command_wait()) {
            Ok(_held) => ws.set_starts_later(None),
            Err(e) => return json!({"ok": false, "saved": 0, "error": e.text}),
        }
    }
    let Some(s) = ws.saver() else {
        // whoever asks has to look for itself: nothing is left only without the mark
        let marked = || !matches!(accept_place::mark(&ws.root), Ok(None));
        if let Some(why) = ws.starts_later().or_else(|| marked().then(|| "answered writes may wait in it".into())) {
            return json!({"ok": false, "elsewhere": true, "saved": 0, "error": format!("this server does not have the log of answered writes: {why}")});
        }
        return json!({"ok": true, "saved": 0, "left": 0, "conflicts": conflicts(&ws.root).len()});
    };
    if stop {
        s.close();
    }
    let mut r = match part_of {
        None => s.flush(ws, patience),
        Some(upto) => s.flush_part(ws, patience, None, Some(part()), upto),
    };
    if r["going"] == true {
        return r;
    }
    // a sqlite store answers from its own log
    if let Err(e) = ws.memory().and_then(|m| m.map_or(Ok(()), |m| m.backend.flush())) {
        (r["ok"], r["error"]) = (json!(false), json!(e));
    }
    if stop
        && r["ok"] == true
        && let Err(e) = s.unmark(ws).and_then(|gone| if gone { Ok(()) } else { Err("the log of answered writes is still in use; run this again".into()) })
    {
        (r["ok"], r["error"]) = (json!(false), json!(e));
    }
    r
}

/// An answer for an agent: what is in the way, but not how to remove it, which it
/// might do while a person's git is at work.
pub(crate) fn for_agent(mut v: Value) -> Value {
    fn plain(v: &mut Value) {
        match v {
            Value::String(s) if s.contains(UNLOCK) || s.contains(txn::UNBLOCK) => {
                *s = [UNLOCK, txn::UNBLOCK].iter().fold(s.clone(), |s, long| s.replace(long, &format!("; {TELL}")));
            }
            Value::Array(a) => a.iter_mut().for_each(plain),
            Value::Object(o) => o.values_mut().for_each(plain),
            _ => {}
        }
    }
    plain(&mut v);
    v
}

/// The state of answered writes for `/health`: of this process, or of what an
/// earlier one left and this one could not take.
pub(crate) fn health(ws: &Workspace) -> Option<Value> {
    if let Some(s) = ws.saver() {
        return Some(s.status(&ws.root));
    }
    let error = match accept_place::mark(&ws.root) {
        Ok(None) => None,
        Ok(Some(m)) if accept_place::owned(&m) => None,
        Ok(Some(m)) => accept_log::read(&m.log).err(),
        Err(e) => Some(e),
    };
    if let Some(error) = error.or_else(|| damaged_note(&ws.root)) {
        return Some(json!({"state": "damaged", "accepting": false, "last_error": error}));
    }
    Some(json!({"state": "starting", "accepting": false, "last_error": ws.starts_later()?}))
}

/// Where the settings of this workspace put the log of answered writes, when they say it.
pub(crate) fn log_folder(root: &Path) -> Result<Option<std::path::PathBuf>, String> {
    Ok(Settings::for_workspace(root)?.and_then(|s| s.dir))
}

/// Damaged lines of the accept log that nobody has looked at yet.
pub(crate) fn damaged_note(root: &Path) -> Option<String> {
    let dir = Settings::for_workspace(root).ok().flatten().and_then(|s| s.dir);
    let found = accept_log::damaged(&accept_place::log_of(root, dir.as_deref())?);
    let first = found.first()?;
    Some(format!(
        "{} file(s) of the accept log had damaged lines, which may have been answered writes that were not saved. Look at the copies in {} and remove them: until then seogo goes on saying this",
        found.len(),
        util::display_path(first.parent()?)
    ))
}

/// After so many seconds an answered write should be in the files.
pub(crate) fn late_after(root: &Path) -> i64 {
    Settings::for_workspace(root).ok().flatten().unwrap_or_default().max_delay.as_secs() as i64 + 300
}

/// What `seogo doctor` says: (status, detail). Nothing where writes are
/// answered when they are in the files and none is left from another time.
pub fn doctor_items(root: &Path) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let settings = Settings::for_workspace(root).unwrap_or_else(|e| {
        out.push(("error", e));
        None
    });
    let mark = accept_place::mark(root).unwrap_or_else(|e| {
        out.push(("error", e));
        None
    });
    if let Some(m) = &mark {
        let place = util::display_path(&m.log);
        match accept_log::read(&m.log) {
            Ok(c) => {
                let mut left: Vec<&str> = c.writes.iter().filter(|w| w.done.is_none()).map(|w| w.write.at.as_str()).collect();
                left.sort();
                let owner = accept_place::owned(m);
                out.push(match left.first() {
                    None => ("ok", format!("no answered write waits (log: {place})")),
                    Some(at) => {
                        let old = util::rfc3339_secs(at).is_some_and(|t| util::now_secs() - t > late_after(root));
                        let what = format!("{} answered write(s) wait in {place}, the oldest since {at}", left.len());
                        match owner {
                            true if !old => ("ok", what),
                            true => ("warn", format!("{what}; they should be in the files by now: `seogo flush` shows why not")),
                            false => ("warn", format!("{what}; no server has them: `seogo flush` or the next server start saves them")),
                        }
                    }
                });
                let mut open: BTreeMap<String, usize> = BTreeMap::new();
                for w in c.writes.iter().filter(|w| w.done.is_none()) {
                    if let Some(p) = open_file(root, w.write.files.iter()) {
                        *open.entry(p).or_default() += 1;
                    }
                }
                out.extend(open.iter().map(|(p, n)| ("warn", format!("{n} answered write(s) wait for {p}: it {}. Close it there", txn::HELD))));
                if let Some((p, n)) = c.damaged.first() {
                    out.push(("error", format!("{n} damaged line(s) in {}, in the log of answered writes", util::display_path(p))));
                }
            }
            Err(e) => out.push(("error", format!("the log of answered writes cannot be read: {e}"))),
        }
    }
    out.extend(damaged_note(root).map(|n| ("error", n)));
    match conflicts(root).len() {
        0 => {}
        n => out.push((
            "error",
            format!("{n} conflict(s) of answered writes with someone else's changes in .seogo/local/conflicts/: `seogo call write_resolve` lists, shows and settles them"),
        )),
    }
    if let Some(s) = settings {
        let lost = out.iter().any(|(_, t)| t.contains(accept_log::LOST));
        if lost {
            // nothing is made where the log should be
            return out;
        }
        let dir = mark.map(|m| m.log).or(s.dir).unwrap_or_else(|| crate::server::state_dir().join("accepted"));
        out.push(match accept_log::time_appends(&dir) {
            Ok((middle, most)) => {
                let t = format!("a line is on disk after {middle:.1} ms (median of 20, at most {most:.1} ms) in {}", util::display_path(&dir));
                match middle {
                    50.0.. => ("warn", format!("{t}: a write cannot be answered within 50 ms; put [accept] dir on an SSD")),
                    20.0.. => ("warn", format!("{t}: slow; an SSD needs about 2 ms")),
                    _ => ("ok", t),
                }
            }
            Err(e) => ("error", format!("nothing can be written to the log of answered writes: {e}")),
        });
    }
    out
}

/// `seogo flush`. `accept_loss`: a person says that what is missing of the log is
/// gone for good.
pub fn flush_command(ws: &Workspace, stop: bool, accept_loss: bool) -> Result<Value, String> {
    let mut said = None;
    if accept_loss && let Some(m) = accept_place::mark(&ws.root)?.filter(|m| !accept_place::owned(m)) {
        let held = writer::hold(&ws.root, txn::command_wait())?;
        said = match accept_log::accept_loss(&m.log, &ws.root)? {
            Loss::Nothing => None,
            Loss::Meta(what) => Some(("note", what)),
            Loss::Some(what) => Some(("accepted_loss", what)),
            Loss::All(what) => {
                accept_place::clear_mark(&ws.root, &held)?;
                Some(("accepted_loss", what))
            }
        };
    }
    let mut r = settle_with(ws, PATIENCE, stop)?.unwrap_or_else(|| flush_here(ws, PATIENCE, false, None));
    if let Some((name, what)) = said {
        r[name] = json!(what);
    }
    Ok(r)
}
