//! "Keep this photo": one call puts a copy of a picture where the pictures of its
//! kind go, registers it and writes down what it shows. For kinds with
//! `mode = "link"` and a `store`; the original is neither moved nor changed.
//!
//! The pictures are read and converted before the write and without a lock
//! ([`crate::convert`]). What comes out lies in seogo's own folder until the write
//! only has to give it its name ([`crate::txn::Plan::place`]).

use crate::config::{ResourceKind, ResourcesConfig};
use crate::convert::{self, Made};
use crate::graph::Node;
use crate::resources::{self, File};
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::write::{self, Opts};
use crate::{accept, bundle, pictures, txn};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Most pictures of one call.
pub const MOST: usize = 20;

/// Longest name of a file without its date, in characters.
const MOST_NAME: usize = 60;

/// How old a file in seogo's own folder is when nobody works on it any more.
const LEFT_BEHIND: Duration = Duration::from_secs(3600);

/// The file a registered one was made from: its hash, and `of` which file that is
/// said. A program that changes the file without knowing this leaves it there.
pub(crate) const FROM: &str = "_from";

pub struct Picture<'a> {
    pub owner: &'a str,
    pub source: &'a str,
    /// For the name of the file; else that of the original.
    pub name: Option<&'a str>,
    pub description: &'a str,
    /// The writer looked at the picture and the description is of what it shows.
    pub checked: bool,
    pub fields: &'a Map<String, Value>,
}

/// Whether files are kept in this way for a kind.
pub(crate) fn takes(kind: &ResourceKind) -> bool {
    kind.mode == "link" && kind.store.is_some()
}

/// A file in seogo's own folder. What is still there in the end goes.
struct Ready {
    rel: String,
    abs: PathBuf,
    made: Made,
    /// Type and id.
    owner: (String, String),
    /// Where it goes.
    to: String,
    /// Of the original.
    was: u64,
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

enum Outcome {
    Ready(Box<Ready>, #[allow(dead_code)] Temp),
    /// There is one already, in use or taken out: what the answer says.
    Known(Value),
    Failed(String),
    /// There was no time for it.
    Left,
}

fn of_kind<'c>(s: &'c Snapshot, name: &str) -> Result<(&'c ResourcesConfig, &'c ResourceKind), String> {
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let kind = rc.kinds.iter().find(|k| k.name == name).ok_or_else(|| format!("unknown resource kind {name}"))?;
    if kind.mode != "link" {
        return Err(format!("{name} copies its files as they are; register them one at a time (source)"));
    }
    let store = kind.store.as_deref().ok_or_else(|| {
        format!("{name} has no place for new files: give the path of one that is in the workspace, or set `store` of the kind in seogo.toml, e.g. \"photos/{{_name}}/{{file}}\"")
    })?;
    if !store.contains("{file}") {
        return Err(format!("the `store` of {name} needs {{file}}, so that every picture has a file of its own"));
    }
    Ok((rc, kind))
}

/// Where a kind keeps a file of this owner, and the pattern of all such places.
fn place(kind: &ResourceKind, owner: &Node, file: &str) -> Result<(String, String), String> {
    let store = kind.store.as_deref().unwrap_or_default();
    let missing = std::cell::RefCell::new(None);
    let value = |k: &str| {
        let v = owner.get(k).map(|v| value_str(&v)).filter(|v| !v.trim().is_empty());
        if v.is_none() {
            missing.borrow_mut().get_or_insert_with(|| k.to_string());
        }
        v
    };
    let to = util::render_template(store, |k| if k == "file" { Some(file.into()) } else { value(k) });
    let any = |v: String| v.rsplit_once('/').map_or("*".to_string(), |(up, _)| format!("{up}/*"));
    let pattern = util::render_template(store, |k| if k == "file" { Some("*".into()) } else { value(k).map(any) });
    if let Some(k) = missing.take() {
        // blank, it would be one folder for the pictures of everybody
        return Err(format!("the `store` of {} is {store:?}, and {} {} has no {k:?}; nothing was kept", kind.name, owner.ty, owner.id));
    }
    txn::plain_path(&to)?;
    Ok((to, pattern))
}

/// `<date>-<name>-<hash>.<ending>`: always a new one.
fn file_name(date: &str, name: &str, kind: &str, made: &Made) -> String {
    let plain = |name: &str| {
        let mut out = String::new();
        for c in util::nfc(name).chars() {
            let fine = c.is_alphanumeric()
                || "-_.+()".contains(c)
                || !(c.is_ascii() || c.is_whitespace() || c.is_control() || txn::alias_name(&c.to_string()).is_some());
            match fine {
                true => out.push(c),
                false if out.ends_with('-') => {}
                false => out.push('-'),
            }
        }
        let out: String = out.trim_matches(['-', '.']).chars().take(MOST_NAME).collect();
        out.trim_matches(['-', '.']).to_string()
    };
    let name = Some(plain(name)).filter(|n| !n.is_empty()).unwrap_or_else(|| plain(kind));
    format!("{date}-{name}-{}.{}", &made.sha256[..8], made.ext)
}

/// A picture of this owner and kind that is, or was made from, one of these files.
fn known<'s>(s: &'s Snapshot, rc: &'s ResourcesConfig, kind: &ResourceKind, (ty, id): &(String, String), files: &[&str]) -> Option<&'s Node> {
    let is = |hash: &str| files.contains(&hash);
    let from = |n: &Node| resources::of_now(n, FROM).and_then(|f| f.get("sha256")).is_some_and(|h| is(&value_str(h)));
    let same = |n: &Node| {
        n.get_str("kind") == kind.name
            && n.get_str("owner") == *id
            && n.get_str("owner_type") == *ty
            && n.get_str("status") != "purged"
            && (is(&n.get_str("sha256")) || from(n))
    };
    let all = || s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| same(n));
    all().find(|n| n.get_str("status") == "active").or_else(|| all().next())
}

fn say_known(ws: &Workspace, n: &Node) -> Value {
    let path = n.get_str("path");
    let abs = ws.root.join(&path);
    let mut one = json!({"id": n.id, "path": path, "absolute_path": util::slash_path(&abs), "exists": abs.is_file()});
    if n.get_str("status") == "active" {
        return json!({"already": one, "note": "this picture is kept already; nothing was written, and its description is the one from before"});
    }
    one["reason"] = json!(n.get_str("reason"));
    let note = format!(
        "this picture was kept before and then taken out; nothing was written. Tell the user the reason. resource_update with id = \"{}\" and status = \"active\" brings it back",
        n.id
    );
    json!({"removed_before": one, "note": note})
}

/// Remove what a stopped seogo left in its folder.
pub(crate) fn sweep(root: &Path) {
    let Ok(dir) = txn::local_folder(root, &[txn::INCOMING], false) else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > LEFT_BEHIND)));
        let ours = e.file_name().to_str().is_some_and(txn::is_incoming_name);
        if old && ours {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// What git says of a place that a kind keeps out of it, once for each folder and ending.
type Asked = HashMap<(String, String), Result<(), String>>;

struct Work<'a> {
    ws: &'a Workspace,
    s: &'a Snapshot,
    rc: &'a ResourcesConfig,
    kind: &'a ResourceKind,
    date: String,
    asked: Asked,
}

impl Work<'_> {
    fn stays_out(&mut self, to: &str, pattern: &str) -> Result<(), String> {
        if self.kind.local_only != Some(true) {
            return Ok(());
        }
        let key = (to.rsplit_once('/').map_or("", |(d, _)| d).to_string(), to.rsplit_once('.').map_or("", |(_, e)| e).to_string());
        self.asked.entry(key).or_insert_with(|| crate::ingit::stays_out(self.ws, self.kind, to, pattern)).clone()
    }

    fn one(&mut self, p: &Picture) -> Result<Outcome, String> {
        let (ws, s, rc, kind) = (self.ws, self.s, self.rc, self.kind);
        resources::check_fields(kind, p.fields)?;
        if p.checked && p.description.trim().is_empty() {
            return Err(NO_TEXT.into());
        }
        let owner = &s.graph.nodes[bundle::resolve_exact(&s.graph, p.owner, &kind.owner_types)?];
        let who = (owner.ty.clone(), owner.id.clone());
        let source = write::import_path(ws, rc, p.source)?;
        if let Some(rel) = source.strip_prefix(&ws.root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
            && crate::files::waits(&ws.unsaved(), &rel).is_some()
        {
            return Err("an answered write that is not in the file yet changes it; call workspace_flush, then again".into());
        }
        let (from, was, _) = resources::read(&source, rc.max_bytes)?;
        if let Some(n) = known(s, rc, kind, &who, &[&from]) {
            return Ok(Outcome::Known(say_known(ws, n)));
        }
        let name = p.name.map(String::from).unwrap_or_else(|| Path::new(p.source).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        // before the work: whether there is a place for it at all
        let guess = Made { from: String::new(), sha256: "0".repeat(64), bytes: 0, ext: "webp".into(), converted: true, kept_metadata: false };
        let (to, pattern) = place(kind, owner, &file_name(&self.date, &name, &kind.name, &guess))?;
        if let Some(p) = txn::protected(&to, &write::protected_paths(ws, &s.cfg)) {
            return Err(format!("{to} is inside protected path {p}"));
        }
        self.stays_out(&to, &pattern)?;
        let rel = txn::incoming_name();
        txn::local_folder(&ws.root, &[txn::INCOMING], true)?;
        let abs = ws.root.join(&rel);
        let temp = Temp(abs.clone());
        let made = convert::run(&source, &abs, kind.local_only != Some(true), rc.max_bytes)?;
        if made.from != from {
            return Err(resources::CHANGED.into());
        }
        if let Some(n) = known(s, rc, kind, &who, &[&made.sha256]) {
            return Ok(Outcome::Known(say_known(ws, n)));
        }
        let (to, pattern) = place(kind, owner, &file_name(&self.date, &name, &kind.name, &made))?;
        self.stays_out(&to, &pattern)?;
        Ok(Outcome::Ready(Box::new(Ready { rel, abs, made, owner: who, to, was }), temp))
    }
}

pub(crate) const NO_TEXT: &str = "checked says that the description is of what the picture shows: give that as text";

/// Keep these pictures. `many`: the answer tells of each one, and one that fails
/// does not stop the others.
pub fn keep(ws: &Workspace, kind: &str, all: &[Picture], many: bool, o: &Opts, most: Duration) -> Result<Value, String> {
    if all.is_empty() || all.len() > MOST {
        return Err(format!("give 1 to {MOST} pictures"));
    }
    sweep(&ws.root);
    // the last one may begin right before the end
    let outcomes = accept::reading(most + convert::LIMIT, |stop| -> Result<Vec<Outcome>, String> {
        let s = ws.snapshot()?;
        write::writable(&s.cfg)?;
        let (rc, kind) = of_kind(&s, kind)?;
        let mut w = Work { ws, s: &s, rc, kind, date: write::today(&s.cfg), asked: Asked::new() };
        let stop = stop.map(|_| Instant::now() + most);
        let mut out = Vec::new();
        for p in all {
            let over = !out.is_empty() && stop.is_some_and(|stop| Instant::now() >= stop);
            out.push(if over { Outcome::Left } else { w.one(p).unwrap_or_else(Outcome::Failed) });
        }
        Ok(out)
    })?;
    if let ([Outcome::Failed(e)], false) = (&outcomes[..], many) {
        return Err(e.clone());
    }
    let places: Vec<&str> = outcomes.iter().filter_map(|o| if let Outcome::Ready(r, _) = o { Some(r.to.as_str()) } else { None }).collect();
    let git = crate::ingit::note(ws, kind, &places);
    accept::op_on_all(ws, || write_down(ws, kind, all, &outcomes, many, git.as_deref(), o))
}

fn write_down(ws: &Workspace, kind: &str, all: &[Picture], outcomes: &[Outcome], many: bool, git: Option<&str>, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let (rc, kind) = of_kind(&s, kind)?;
    let mut plan = write::records_plan();
    let mut told: Vec<Value> = Vec::new();
    let (mut ids, mut lines, mut same) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen: HashSet<(&(String, String), &str)> = HashSet::new();
    let mut chosen: HashSet<&(String, String)> = HashSet::new();
    let mut archived: Vec<String> = Vec::new();
    let mut silent = false;
    for (p, outcome) in all.iter().zip(outcomes) {
        let failed = |why: &str| json!({"source": p.source, "ok": false, "error": why});
        let r = match outcome {
            Outcome::Ready(r, _) => r,
            Outcome::Known(v) => {
                let mut v = v.clone();
                (v["source"], v["ok"]) = (json!(p.source), json!(true));
                told.push(v);
                continue;
            }
            Outcome::Failed(e) => {
                told.push(failed(e));
                continue;
            }
            Outcome::Left => {
                told.push(json!({"source": p.source, "ok": false, "left": true}));
                continue;
            }
        };
        // it may have come in since, and the owner may have another name
        if let Some(n) = known(&s, rc, kind, &r.owner, &[&r.made.from, &r.made.sha256]) {
            let mut v = say_known(ws, n);
            (v["source"], v["ok"]) = (json!(p.source), json!(true));
            told.push(v);
            continue;
        }
        if !seen.insert((&r.owner, &r.made.sha256)) {
            told.push(failed("the same picture is in this call twice"));
            continue;
        }
        if kind.single && !chosen.insert(&r.owner) {
            told.push(failed(&format!("an owner has one {}, and this call gives another one before it", kind.name)));
            continue;
        }
        let (ty, id) = &r.owner;
        let owner = &s.graph.nodes[s.graph.node(ty, id).ok_or_else(|| format!("{ty} {id} is not there any more"))?];
        let file = r.to.rsplit('/').next().unwrap_or_default();
        if place(kind, owner, file)?.0 != r.to {
            told.push(failed("where it goes was changed meanwhile; call again"));
            continue;
        }
        let there = txn::safe_path(&ws.root, &r.to)?;
        if std::fs::symlink_metadata(&there).is_ok() {
            // left there by a registration that is gone: the same file, or it stays
            if resources::read(&there, u64::MAX).map(|(h, ..)| h).as_ref() != Ok(&r.made.sha256) {
                told.push(failed(&format!("{} is there already and is another file", r.to)));
                continue;
            }
        } else {
            if !r.abs.is_file() {
                return Err(format!("the copy of {} is gone; call again", p.source));
            }
            plan.place(&r.rel, &r.to, &r.made.sha256);
        }
        let new = format!("r-{}", util::ulid());
        let old = resources::archive_others(&s, rc, kind, owner, std::slice::from_ref(&new));
        let (date, recorded) = resources::after(&s, &old);
        let checked = p.checked.then(|| json!({"on": write::today(cfg), "by": o.caller.actor, "sha256": r.made.sha256, "bytes": r.made.bytes}));
        let from = r.made.converted.then(|| json!({"sha256": r.made.from, "of": r.made.sha256}));
        let file = File { rel: &r.to, hash: &r.made.sha256, bytes: r.made.bytes };
        let more: Vec<(&str, &Value)> = checked.iter().map(|c| (pictures::CHECKED, c)).chain(from.iter().map(|f| (FROM, f))).collect();
        let line = |id: &str, recorded: &str| resources::register_event(kind, owner, &file, p.description, (p.fields, &more), id, (&date, recorded));
        lines.push(line(&new, &recorded));
        same.push(line("", ""));
        for id in &old {
            let ev = |recorded: &str, new: &str| {
                write::event_line(
                    json!({"date": date, "recorded": recorded, "op": "archive", "id": id, "reason": format!("{new} was chosen")})
                        .as_object()
                        .expect("an object"),
                )
            };
            lines.push(ev(&recorded, &new));
            same.push(ev("", ""));
        }
        archived.extend(old);
        let v = json!({
            "source": p.source, "ok": true, "id": new, "owner": bundle::target_json(owner), "path": r.to, "absolute_path": util::slash_path(&there),
            "converted": r.made.converted, "metadata": if r.made.kept_metadata { "kept" } else { "removed" },
            "size": util::size_text(r.made.bytes), "size_of_original": util::size_text(r.was),
        });
        silent |= p.description.trim().is_empty();
        told.push(v);
        ids.push(new);
    }
    let left = told.iter().filter(|v| v["left"] == true).count();
    let kept = ids.len();
    let mut says = Map::new();
    if many {
        says.insert("kept".into(), json!(kept));
        says.insert("pictures".into(), json!(told));
        if left > 0 {
            says.insert("left".into(), json!(left));
            says.insert("next".into(), json!("there was no time for all of them: call again with those that say left"));
        }
    } else {
        let one = told.remove(0);
        if one["ok"] != true {
            return Err(value_str(&one["error"]));
        }
        says.extend(one.as_object().expect("an object").iter().filter(|(k, _)| !["ok", "source"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())));
    }
    if kept > 0 {
        says.insert(
            "originals".into(),
            json!("the original is where it was and unchanged; what is kept is a copy, smaller and with a little less detail where converted is true"),
        );
    }
    if silent && left == 0 {
        says.insert(
            "next".into(),
            json!("without a description nobody finds it again: open it and write what it shows (resource_update with text and checked=true)"),
        );
    }
    if !archived.is_empty() {
        says.insert("archived".into(), json!(archived));
    }
    if let Some(note) = git.filter(|_| kept > 0) {
        says.insert("git".into(), json!(note));
    }
    if kept == 0 {
        let mut v = json!({"ok": true, "changed": []});
        v.as_object_mut().expect("an object").extend(says);
        return Ok(v);
    }
    write::add_timed_events(ws, &mut plan, &rc.registry, &lines, &same.join("\n"))?;
    plan.says.extend(says);
    write::finish(ws, cfg, plan, o, "resource_register", ids, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_a_name_that_every_system_takes() {
        let made = Made { from: String::new(), sha256: "0123456789abcdef".repeat(4), bytes: 1, ext: "webp".into(), converted: true, kept_metadata: false };
        let of = |name: &str| file_name("2026-01-02", name, "photo", &made);
        assert_eq!(of("cafe"), "2026-01-02-cafe-01234567.webp");
        assert_eq!(of("At the  cafe: 1/2 ~1?"), "2026-01-02-At-the-cafe-1-2-1-01234567.webp");
        assert_eq!(of("\u{ce74}\u{d398} \u{1112}\u{1161}"), "2026-01-02-\u{ce74}\u{d398}-\u{d558}-01234567.webp");
        for none in ["", "...", " / ", "\u{200b}"] {
            assert_eq!(of(none), "2026-01-02-photo-01234567.webp", "{none:?}");
        }
        let long = of(&"\u{ce74}".repeat(300));
        assert!(long.len() < 255 && txn::plain_path(&long).is_ok(), "{long}");
    }
}
