//! Write tools: persona (node) CRUD and resources.

use crate::accept;
use crate::bundle;
use crate::config::{Config, EventWrite, EventsDef, FieldKind, FieldSpec, SourceDef, TypeDef};
use crate::convert;
use crate::fail::{Fail, Kind};
use crate::graph::Node;
use crate::media;
use crate::parts;
use crate::perms::{self, Caller};
use crate::pictures;
use crate::resources;
use crate::store::{Prepared, Snapshot, Workspace, Written};
use crate::txn::{self, Context, Plan};
use crate::util::{self, value_str};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub use crate::commit::{commit, commit_skipped};
pub use crate::git::GIT_TIMEOUT;

pub struct Opts<'a> {
    pub caller: &'a Caller,
    pub tool: &'a str,
    pub dry_run: bool,
    pub confirm: Option<&'a str>,
    /// Effective date of an event-log change (YYYY-MM-DD; default today).
    pub date: Option<&'a str>,
}

/// Serialise an event like Python's json.dumps(ensure_ascii=False): `{"k": v, ...}`.
pub fn event_line(fields: &Map<String, Value>) -> String {
    let parts: Vec<String> = fields.iter().map(|(k, v)| format!("{}: {}", serde_json::to_string(k).unwrap(), serde_json::to_string(v).unwrap())).collect();
    format!("{{{}}}", parts.join(", "))
}

fn type_def<'a>(cfg: &'a Config, ty: &str) -> Result<&'a TypeDef, String> {
    cfg.types.iter().find(|t| t.name == ty).ok_or_else(|| format!("unknown type {ty}"))
}

pub(crate) fn events_of(t: &TypeDef) -> Option<&EventsDef> {
    t.sources.iter().find_map(|s| match s {
        SourceDef::Events(e) => Some(&**e),
        _ => None,
    })
}

pub(crate) fn writable(cfg: &Config) -> Result<(), String> {
    if cfg.write.enabled { Ok(()) } else { Err("writes are disabled ([write] enabled = false)".into()) }
}

/// Protected paths of this workspace: `[write] protected` plus the config file.
pub fn protected_paths(ws: &Workspace, cfg: &Config) -> Vec<String> {
    let mut extra = protected_in(cfg);
    if let Ok(r) = ws.config_path.strip_prefix(&ws.root) {
        extra.push(r.to_string_lossy().replace('\\', "/"));
    }
    extra
}

/// The same without the config file.
pub(crate) fn protected_in(cfg: &Config) -> Vec<String> {
    let mut extra = cfg.write.protected.clone();
    // the exported memory files change only through the memory store
    extra.extend(cfg.memory.as_ref().and_then(|m| m.export_dir()));
    extra
}

/// The check a plan must pass before it is written: the workspace with the
/// plan in place still loads, and every line of the event logs and the resource
/// registry that could be applied before still can. It runs in memory on
/// `base`, so it needs no lock and changes nothing. Returns the workspace as
/// it is after the write.
pub(crate) fn check_plan(ws: &Workspace, base: &std::sync::Arc<Snapshot>, plan: &Plan) -> Result<std::sync::Arc<Snapshot>, String> {
    let after = ws.with_files(base, laid(ws, plan)?)?;
    no_new_errors(&base.graph.load_errors, &after)?;
    Ok(after)
}

/// What the files are after a plan: those it writes and those it moves. A folder
/// that goes is there as one that is no file.
#[allow(clippy::type_complexity)]
fn laid(ws: &Workspace, plan: &Plan) -> Result<Vec<(String, Option<Vec<u8>>)>, String> {
    let mut out: Vec<(String, Option<Vec<u8>>)> = plan.moving.files.iter().map(|m| (m.from.clone(), None)).collect();
    out.extend(plan.moving.old_dirs.iter().filter(|d| !plan.moving.new_dirs.contains(d)).map(|d| (d.clone(), None)));
    for m in &plan.moving.files {
        // a load asks of a photo only whether it is there
        let text = if crate::files::media(&m.to).is_some() { Some(Vec::new()) } else { Plan::read(&ws.root, &m.from)? };
        out.push((m.to.clone(), text));
    }
    out.extend(plan.files.iter().map(|f| (f.rel.clone(), f.after.clone())));
    // the last one of a path counts
    let last: HashMap<String, Option<Vec<u8>>> = out.into_iter().collect();
    Ok(last.into_iter().collect())
}

/// Lines that could not be applied before this write (`known`) are not its
/// fault; a new one is.
fn no_new_errors(known: &[String], after: &Snapshot) -> Result<(), String> {
    let new: Vec<&str> = after.graph.load_errors.iter().filter(|e| !known.contains(e)).map(String::as_str).collect();
    if new.is_empty() { Ok(()) } else { Err(new.join("; ")) }
}

/// Whether who leaves with this plan does not keep the workspace, as the config
/// file says it now.
fn may_leave(ws: &Workspace, plan: &Plan, base: &Snapshot) -> Result<(), String> {
    if !plan.leaving.is_empty()
        && let Some(keeper) = crate::keeper::on_disk(ws)
    {
        let mut cfg = (*base.cfg).clone();
        cfg.persona.keeper = keeper;
        for i in plan.leaving.iter().filter_map(|(ty, id)| base.graph.node(ty, id)) {
            not_the_keeper(&cfg, &base.graph, i)?;
        }
    }
    Ok(())
}

/// Get a plan ready to be written: take the write lock, make sure the plan was
/// made on the files as they are now, and check it.
fn prepare(ws: &Workspace, plan: &Plan, audit_log: &str, protected: &[String]) -> Result<Prepared, String> {
    let (Some(loaded), Some(base)) = (accept::loaded(), accept::base()) else { return Err("a write runs inside accept::op".into()) };
    let alone = accept::alone(ws);
    crate::txn::fault::run("planned");
    if let Some(s) = ws.saver() {
        // answered writes of the same files come first: they have to be in them
        let ahead = || ws.waiting().paths().any(|p| plan.files.iter().any(|f| f.rel == p) || plan.paths().any(|f| f == p));
        if ahead() {
            // saving takes the lock
            accept::release();
            let left = s.flush_until(ws, crate::saver::PATIENCE, accept::look_until(0.8));
            if ahead() {
                return Err(accept::not_accepted(&format!("answered writes of the same files have to be saved first ({})", value_str(&left["error"]))));
            }
            return Err(accept::newer());
        }
    }
    let first = !accept::has_lock();
    if first {
        accept::hold(crate::calllog::phase("write.lock", || accept::writer_for(ws, plan, alone))?);
        // a journal that cannot be finished blocks every write
        txn::recover_locked(&ws.root, audit_log, protected)?;
    }
    let mut moved = Vec::new();
    for f in plan.changed() {
        let now = Plan::read(&ws.root, &f.rel)?;
        if now != f.before {
            if !plan.derived.contains(&f.rel) {
                return Err(format!("conflict: {} changed since it was read; nothing written", f.rel));
            }
            moved.push((f.rel.clone(), now));
        }
    }
    // another write of this server came first: plan on its result
    if first && ws.loaded().and_then(Result::ok).is_some_and(|s| !std::sync::Arc::ptr_eq(&s, &loaded)) {
        return Err(accept::newer());
    }
    let others = accept::others(ws)?;
    moved.retain(|(p, _)| !others.iter().any(|(o, _)| o == p));
    moved.extend(others);
    if !moved.is_empty() {
        return Err(accept::changed(moved));
    }
    may_leave(ws, plan, &base)?;
    let after = crate::calllog::phase("write.check", || check_plan(ws, &base, plan))
        .map_err(|e| accept::or_catch_up(format!("verification failed, nothing written: {e}")))?;
    Ok((loaded, after))
}

/// What comes of the preview and the confirmation of a plan.
pub(crate) enum Go {
    /// Nothing is written: this is the answer.
    Answer(Value),
    /// Write it; `approval` is the code of the owner's approval it uses up.
    Write { approval: Option<String> },
}

/// Whether a plan may be written now: not on a dry run, and not before the
/// confirmation its gate needs.
pub(crate) fn confirmed(ws: &Workspace, cfg: &Config, plan: &Plan, o: &Opts, gate: &str, targets: &[String], notice: Option<&str>) -> Result<Go, String> {
    let mut preview = plan.preview();
    if [crate::pack::import::TOOL, crate::backup::people::TOOL].contains(&gate) {
        return crate::pack::import::confirmed(ws, gate, preview, targets, o);
    }
    if let Some(n) = notice {
        preview["notice"] = json!(n);
    }
    let code = preview["confirm"].as_str().unwrap_or("").to_string();
    let gated = perms::needs_confirm(cfg, gate);
    let terminal = cfg.permissions.approval != "code";
    if gated && terminal && (o.dry_run || o.confirm != Some(code.as_str())) {
        crate::approval::record(
            &ws.root,
            crate::approval::Pending {
                confirm: code.clone(),
                gate: gate.to_string(),
                targets: targets.to_vec(),
                room: o.caller.room.clone(),
                actor: o.caller.actor.clone(),
                created: util::now_rfc3339(),
                expires_at: util::now_secs() + crate::approval::TTL_SECS,
                preview: preview["files"].clone(),
                approved_at: None,
            },
        )?;
    }
    if o.dry_run {
        if gated && terminal {
            preview["approval"] = json!(format!("the owner runs `seogo approve {code}` in a terminal, then call again with confirm=\"{code}\""));
        } else if gated {
            preview["approval"] =
                json!(format!("show this dry run to the owner; call again with confirm=\"{code}\" only after the owner has approved this change"));
        }
        return Ok(Go::Answer(preview));
    }
    if !gated && gate == crate::rename::TOOL && o.confirm != Some(code.as_str()) {
        preview["confirmation_required"] = json!(format!("show this to the user and, once they have said yes, call again with confirm=\"{code}\""));
        return Ok(Go::Answer(preview));
    }
    if gated && o.confirm != Some(code.as_str()) {
        preview["confirmation_required"] = json!(if terminal {
            format!(
                "{gate} needs the owner's approval: show this dry run to the owner; the owner runs `seogo approve {code}` in a terminal; then call again with confirm=\"{code}\""
            )
        } else {
            format!("{gate} needs the owner's approval: show this dry run to the owner and, once approved, call again with confirm=\"{code}\"")
        });
        return Ok(Go::Answer(preview));
    }
    Ok(Go::Write { approval: (gated && terminal).then_some(code) })
}

/// Show a plan that is in the files now in memory, with what other processes
/// wrote before it.
fn show(ws: &Workspace, cfg: &Config, plan: Plan, prepared: Prepared) {
    if !plan.moving.files.is_empty() {
        // so much of the folder is another one that it is read again
        return ws.recheck();
    }
    let mut files = accept::others_found();
    files.retain(|(p, _)| !plan.files.iter().any(|f| f.rel == *p));
    files.extend(plan.files.into_iter().map(|f| (f.rel, f.after)));
    ws.wrote(Written { files, ..Default::default() }, Some(prepared));
    ws.seen_all(cfg);
}

/// Whether nothing but the wiki is made from the files of a plan. Whatever
/// their text is, the workspace loads: only event logs, registries and the
/// sources of the types can have an error ([`Graph::load_errors`]).
///
/// [`Graph::load_errors`]: crate::graph::Graph::load_errors
fn only_wiki(cfg: &Config, plan: &Plan) -> Result<bool, String> {
    let raw = cfg.wiki.as_ref().and_then(|w| w.raw_dir.as_deref()).map(|d| d.trim_end_matches('/'));
    let one = |pattern: &crate::config::Patterns, path: &str| -> Result<bool, String> {
        for p in pattern.list() {
            if util::glob(&p)?.is_match(path) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    for f in plan.changed() {
        let known = plan.derived.contains(&f.rel) || crate::wiki::is_page(cfg, &f.rel) || raw.is_some_and(|d| crate::config::in_folder(&f.rel, d));
        if !known || cfg.resources.as_ref().is_some_and(|r| r.registry == f.rel) {
            return Ok(false);
        }
        for s in cfg.types.iter().flat_map(|t| &t.sources) {
            let used = match s {
                SourceDef::Files { pattern, .. } => one(pattern, &f.rel)?,
                // a new file can make a new folder
                SourceDef::Dirs { pattern, .. } => {
                    let mut any = false;
                    for (i, _) in f.rel.match_indices('/') {
                        any |= one(pattern, &f.rel[..i])?;
                    }
                    any
                }
                SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => *path == f.rel,
                SourceDef::Events(e) => e.path == f.rel,
                SourceDef::Inline { .. } => false,
            };
            if used {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Longest text of a file in a write that is answered before it is saved.
const MOST_TEXT: usize = 1 << 20;

/// Have a plan accepted now and saved later, where the server does that and the
/// plan can be. None: it is to be made at once.
#[allow(clippy::too_many_arguments)]
fn accept_plan(
    ws: &Workspace,
    cfg: &Config,
    plan: &Plan,
    o: &Opts,
    gate: &str,
    targets: &[String],
    code: Option<&str>, // and `gate` is what it confirms
    notice: Option<&str>,
) -> Result<Option<Value>, String> {
    use crate::accept_log::FileOp;
    use crate::saver::No;
    let (Some(later), Some(saver)) = (plan.later.as_ref().filter(|_| !plan.at_once()), ws.saver().filter(|s| s.accepting())) else { return Ok(None) };
    let changed = plan.changed();
    let mut files = Vec::new();
    for f in changed.iter().filter(|f| !plan.derived.contains(&f.rel)) {
        let text = |t: &Option<Vec<u8>>| t.clone().map(String::from_utf8).transpose();
        // the log of answered writes takes only text, and no big files
        let (Ok(before), Ok(after)) = (text(&f.before), text(&f.after)) else { return Ok(None) };
        if [&before, &after].into_iter().flatten().any(|t| t.len() > MOST_TEXT) {
            return Ok(None);
        }
        let path = f.rel.clone();
        files.push(match (before, after) {
            (before, Some(after)) => FileOp::Put { path, before, after },
            (Some(before), None) => FileOp::Remove { path, before },
            (None, None) => continue,
        });
    }
    files.extend(later.files.iter().cloned());
    if changed.is_empty() || files.is_empty() {
        return Ok(None);
    }
    txn::fault::run("planned");
    let base = accept::base().ok_or("a write runs inside accept::op")?;
    let mut after = None;
    if !only_wiki(cfg, plan)? {
        let checked = crate::calllog::phase("write.check", || check_plan(ws, &base, plan))
            .map_err(|e| accept::unless_newer(ws, accept::or_catch_up(format!("verification failed, nothing written: {e}"))))?;
        after = Some(checked);
    }
    if let Some(c) = code {
        crate::approval::given(&ws.root, c, gate)?;
    }
    let hash = |t: &Option<Vec<u8>>| t.as_ref().map(|t| txn::sha256(t));
    // what the index and the log will say is known when they are saved
    let said = |f: &&txn::FileChange| match plan.derived.contains(&f.rel) {
        true => json!({"path": f.rel}),
        false => json!({"path": f.rel, "before": hash(&f.before), "after": hash(&f.after)}),
    };
    let mut answer = json!({"ok": true, "changed": changed.iter().map(said).collect::<Vec<_>>()});
    if let Some(n) = notice {
        answer["notice"] = json!(n);
    }
    add_all(&mut answer, &plan.says);
    if let Some(n) = crate::undo::keep(ws, cfg, plan, o, gate, targets, after.as_deref()) {
        answer["undo_note"] = json!(n);
    }
    let (all, records) = (later.all, later.records);
    let rest = (all || records).then(|| -> crate::saver::Rest {
        let cfg = cfg.clone();
        Box::new(move |p| {
            let wiki = || cfg.wiki.as_ref().is_some_and(|w| w.log.as_deref() == Some(p)) || crate::wiki::is_page(&cfg, p);
            all && wiki() || records && record_files(&cfg).any(|r| r == p)
        })
    });
    let w = crate::saver::Later { tool: o.tool, records, caller: Some(o.caller), targets: targets.to_vec(), files, date: today(cfg), confirm: code, answer };
    let from = accept::planned_after();
    accept::made();
    // until it is answered, nobody makes them the keeper
    let _keeper = (!plan.leaving.is_empty()).then(crate::keeper::change);
    may_leave(ws, plan, &base)?;
    crate::txn::fault::run("planned_later");
    match crate::saver::answer_first(saver, from, rest, w) {
        Ok(v) => {
            if let Some(c) = code {
                // the log says that it is used: a kill before this changes nothing
                let _ = crate::approval::take(&ws.root, c, gate);
            }
            Ok(Some(v))
        }
        Err(No::Again) => Err(accept::newer()),
        Err(No::Closed(_)) => Ok(None),
        Err(no) => Err(no.text()),
    }
}

fn add_all(v: &mut Value, more: &Map<String, Value>) {
    if let Some(o) = v.as_object_mut() {
        o.extend(more.clone());
    }
}

/// Run a plan: preview on dry run, confirmation gate, check, write to the
/// files ([`Plan::apply_locked`]), show it in memory ([`show`]).
pub fn finish(ws: &Workspace, cfg: &Config, plan: Plan, o: &Opts, gate: &str, targets: Vec<String>, notice: Option<String>) -> Result<Value, String> {
    let says = plan.says.clone();
    let mut r = make(ws, cfg, plan, o, gate, targets, notice).inspect_err(|e| crate::undo::failed(ws, e))?;
    if r["status"] != "accepted" {
        add_all(&mut r, &says);
        if r["ok"] == true {
            r = crate::tools::said(ws, r, false);
        }
    }
    Ok(r)
}

fn make(ws: &Workspace, cfg: &Config, plan: Plan, o: &Opts, gate: &str, targets: Vec<String>, notice: Option<String>) -> Result<Value, String> {
    let extra = protected_paths(ws, cfg);
    for f in plan.named_paths() {
        if let Some(p) = txn::protected(f, &extra) {
            return Err(format!("{f} is inside protected path {p}"));
        }
    }
    // (what was there before may come back under its name, and `node_rename` looks at each name itself)
    if o.tool != crate::undo::TOOL && gate != crate::rename::TOOL {
        let gone = plan.files.iter().filter(|f| f.before.is_some() && f.after.is_none());
        let moved = gone.flat_map(|f| f.rel.split('/')).collect();
        let new = plan.files.iter().filter(|f| f.before.is_none() && f.after.is_some()).map(|f| f.rel.as_str());
        new.chain(plan.moved_in()).try_for_each(|rel| txn::new_name(&ws.root, rel, &moved))?;
    }
    // the plan must not rest on an old copy of a file it changes
    // (where it is answered first, lines and the index are added to whatever
    // those files say when it is saved: other writes may come in between)
    let first = plan.later.is_some() && !plan.at_once() && ws.saver().is_some_and(|s| s.accepting());
    let rests = plan.files.iter().filter(|f| !first || !plan.derived.contains(&f.rel));
    accept::current_as(ws, rests.map(|f| (f.rel.clone(), f.before.clone())).collect())?;
    let code = match confirmed(ws, cfg, &plan, o, gate, &targets, notice.as_deref())? {
        Go::Answer(preview) => return Ok(preview),
        Go::Write { approval } => approval,
    };
    if let Some(answer) = accept_plan(ws, cfg, &plan, o, gate, &targets, code.as_deref(), notice.as_deref())? {
        return Ok(answer);
    }
    // tests compare the check before the write with the one it replaced
    let old_check = txn::fault::hit("check_after_write");
    let prepared = if plan.is_empty() || old_check { None } else { Some(prepare(ws, &plan, &cfg.write.audit_log, &extra)?) };
    let undo_note = crate::undo::keep(ws, cfg, &plan, o, gate, &targets, prepared.as_ref().map(|p| &*p.1));
    accept::begin()?;
    if let Some(code) = code {
        crate::approval::take(&ws.root, &code, gate)?;
    }
    let purged: Vec<String> = if gate.ends_with(":purge") { plan.changed().iter().map(|f| f.rel.clone()).collect() } else { Vec::new() };
    let ctx =
        Context { root: &ws.root, audit_log: &cfg.write.audit_log, actor: &o.caller.actor, room: &o.caller.room, tool: o.tool, targets, protected: &extra };
    let res = match prepared {
        Some(p) => {
            let r = crate::calllog::phase("write.files", || plan.apply_locked(&ctx, || Ok(())));
            match r {
                Ok(_) => show(ws, cfg, plan, p),
                Err(_) => ws.recheck(),
            }
            r?
        }
        None => {
            let known: Vec<String> = ws.snapshot().map(|s| s.graph.load_errors.clone()).unwrap_or_default();
            let r = plan.apply(&ctx, || {
                ws.recheck();
                no_new_errors(&known, &*ws.refresh()?.0.map_err(crate::store::plain)?)
            });
            ws.recheck();
            r?
        }
    };
    if !purged.is_empty() {
        crate::undo::purged(&ws.root, &purged);
        purged.iter().for_each(|rel| crate::faces::forget(&ws.root, rel));
    }
    let mut out = json!({"ok": true, "changed": res["changed"]});
    if let Some(n) = notice {
        out["notice"] = json!(n);
    }
    if let Some(n) = undo_note {
        out["undo_note"] = json!(n);
    }
    Ok(out)
}

pub(crate) fn today(cfg: &Config) -> String {
    util::today(cfg.settings.utc_offset_hours)
}

/// The effective date of a change: `date` when given (checked), else today.
fn effective_date(cfg: &Config, ev: &EventsDef, date: Option<&str>) -> Result<String, String> {
    let today = today(cfg);
    let Some(d) = date else { return Ok(today) };
    if ev.order.is_none() {
        return Err("this event log has no date field; date cannot be set".into());
    }
    if !util::is_date(d) {
        return Err(format!("date must be YYYY-MM-DD, got {d:?}"));
    }
    if ev.no_future && d > today.as_str() {
        return Err(format!("date {d} is in the future"));
    }
    Ok(d.to_string())
}

pub(crate) fn event(plan: &mut Plan, ev: &EventsDef, date: &str, op: &str, key: &str, fields: Map<String, Value>) -> Map<String, Value> {
    let mut e = Map::new();
    if let Some(o) = &ev.order {
        e.insert(o.clone(), json!(date));
    }
    e.insert(ev.op.clone(), json!(op));
    e.insert(ev.key.clone(), json!(key));
    for (k, v) in fields {
        e.insert(k, v);
    }
    if let Some(f) = &ev.recorded {
        let t = util::now_rfc3339();
        plan.volatile(t.clone());
        e.insert(f.clone(), json!(t));
    }
    if let Some(f) = &ev.event_id {
        let id = util::ulid();
        plan.volatile(id.clone());
        e.insert(f.clone(), json!(id));
    }
    e
}

/// Most items of a list in one field.
const MAX_ITEMS: usize = 200;

/// Check the fields a caller wants to write into an event.
/// The op, key, order (date), status and folder fields and `_`-prefixed
/// fields belong to seogo and are never taken from the caller; values are
/// one-line scalars, or lists of them where the schema has `list`; a
/// configured schema limits names and values.
pub fn check_event_fields(ev: &EventsDef, w: &EventWrite, fields: &Map<String, Value>) -> Result<(), String> {
    let mut reserved: Vec<&str> = vec![ev.op.as_str(), ev.key.as_str(), ev.status_field.as_str(), "id"];
    for f in [&ev.order, &ev.event_id, &ev.recorded].into_iter().flatten() {
        reserved.push(f);
    }
    if let Some(f) = &w.folder_field {
        reserved.push(f);
    }
    for (k, v) in fields {
        if reserved.contains(&k.as_str()) || k.starts_with('_') {
            return Err(format!("field {k} is set by seogo and cannot be written"));
        }
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("field name {k:?} must be ascii letters, digits and '_'"));
        }
        let spec = match w.fields.get(k) {
            Some(s) => Some(s),
            None if w.fields.is_empty() || k == "reason" => None,
            None => return Err(format!("field {k} is not writable (allowed: {})", w.fields.keys().cloned().collect::<Vec<_>>().join(", "))),
        };
        match (v, spec.filter(|s| s.list)) {
            (Value::Array(items), Some(s)) => {
                if items.len() > MAX_ITEMS {
                    return Err(format!("field {k} has more than {MAX_ITEMS} items"));
                }
                for (i, item) in items.iter().enumerate() {
                    if item.is_null() {
                        return Err(format!("field {k}: an item of a list cannot be null"));
                    }
                    if item.as_str().is_some_and(|x| x.trim().is_empty()) {
                        return Err(format!("field {k}: item {} of the list is empty", i + 1));
                    }
                    check_value(k, item, Some(s)).map_err(|e| format!("{e} (item {} of the list)", i + 1))?;
                    if items[..i].iter().any(|x| crate::filter::loose_eq(x, item)) {
                        return Err(format!("field {k} has {} twice", value_str(item)));
                    }
                }
            }
            (Value::Null, _) | (_, None) => check_value(k, v, spec)?,
            _ => return Err(format!("field {k} must be a list, e.g. [\"a\", \"b\"]")),
        }
    }
    Ok(())
}

/// Check one value, or one item of a list.
fn check_value(k: &str, v: &Value, spec: Option<&FieldSpec>) -> Result<(), String> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Bool(_) | Value::Number(_) | Value::Null => v.to_string(),
        _ => return Err(format!("field {k} must be a string, number, bool or null")),
    };
    if text.chars().any(|c| c.is_control()) || text.contains('|') {
        return Err(format!("field {k} must be one line without control characters or '|'"));
    }
    let max = spec.and_then(|s| s.max_len).unwrap_or(500);
    if text.chars().count() > max {
        return Err(format!("field {k} is longer than {max} characters"));
    }
    let Some(spec) = spec.filter(|_| !v.is_null()) else { return Ok(()) };
    let ok = match spec.kind {
        FieldKind::String => v.is_string(),
        FieldKind::Bool => v.is_boolean(),
        FieldKind::Integer => v.is_i64() || v.is_u64(),
        FieldKind::Date => v.as_str().is_some_and(util::is_date),
    };
    if !ok {
        return Err(format!("field {k} must be a {:?}", spec.kind).to_lowercase());
    }
    if !spec.values.is_empty() && !spec.values.contains(&value_str(v)) {
        return Err(format!("field {k} must be one of: {}", spec.values.join(", ")));
    }
    if let Some(p) = &spec.pattern {
        let re = util::regex(p).map_err(|e| format!("fields.{k}.pattern: {e}"))?;
        if !re.is_match(&text) {
            return Err(format!("field {k} does not match {p}"));
        }
    }
    Ok(())
}

fn folder_of(n: &Node) -> String {
    n.get_str("_path")
}

fn doc_plan(ws: &Workspace, cfg: &Config, plan: &mut Plan, ty: &str, folder: &str, docs: &Map<String, Value>, creating: bool) -> Result<(), String> {
    let mut allowed = cfg.write.docs.get(ty).cloned().unwrap_or_default();
    if creating {
        // on create, the type's templates may be written too
        allowed.extend(cfg.write.templates.get(ty).map(|t| t.keys().cloned().collect::<Vec<_>>()).unwrap_or_default());
    }
    for (name, text) in docs {
        if !allowed.contains(name) {
            return Err(format!("doc {name} of {ty} is not writable (allowed: {})", allowed.join(", ")));
        }
        let text = text.as_str().ok_or_else(|| format!("doc {name} must be a string"))?;
        if folder.is_empty() {
            return Err("node has no folder for docs".into());
        }
        plan.put_text(ws, &format!("{folder}/{name}"), text)?;
    }
    Ok(())
}

/// The event logs and the resource registry: which nodes there are and what
/// their fields say is decided on these files as they are now.
pub(crate) fn current_records(ws: &Workspace, cfg: &Config) -> Result<(), String> {
    accept::current(ws, record_files(cfg))
}

fn record_files(cfg: &Config) -> impl Iterator<Item = &str> {
    cfg.types.iter().filter_map(events_of).map(|e| e.path.as_str()).chain(cfg.resources.as_ref().map(|r| r.registry.as_str()))
}

/// The plan of a node or resource write: it may be answered before it is saved,
/// and rests on what the event logs and the registry say.
pub(crate) fn records_plan() -> Plan {
    Plan { later: Some(txn::Later { records: true, ..Default::default() }), ..Default::default() }
}

/// Add an event. A write that waits adds it to what the file says by then.
pub(crate) fn add_event(ws: &Workspace, plan: &mut Plan, rel: &str, line: &str) -> Result<(), String> {
    plan.append_line(ws, rel, line)?;
    add_later(plan, rel, line);
    Ok(())
}

/// [`add_event`] for all the events of a write that a caller confirms with a
/// code: of them only `known` is in it ([`Plan::append_timed_lines`]).
pub(crate) fn add_timed_events(ws: &Workspace, plan: &mut Plan, rel: &str, lines: &[String], known: &str) -> Result<(), String> {
    plan.append_timed_lines(ws, rel, lines, known)?;
    lines.iter().for_each(|l| add_later(plan, rel, l));
    Ok(())
}

fn add_later(plan: &mut Plan, rel: &str, line: &str) {
    if let Some(l) = &mut plan.later {
        l.files.push(crate::accept_log::FileOp::Line { path: rel.into(), line: line.into(), replace: Vec::new() });
    }
}

pub fn node_create(ws: &Workspace, ty: &str, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    accept::op_on_all(ws, || create(ws, ty, fields.clone(), docs.clone(), o, "node_create"))
}

/// Whether [`node_create`] would take this. Nothing is written, no request for an approval either.
pub(crate) fn can_create(ws: &Workspace, ty: &str, fields: &Map<String, Value>, docs: &Map<String, Value>) -> Result<(), String> {
    let caller = Caller { role: String::new(), room: String::new(), actor: String::new() };
    let o = Opts { caller: &caller, tool: "node_create", dry_run: true, confirm: None, date: None };
    // (no gate has an empty name)
    create(ws, ty, fields.clone(), docs.clone(), &o, "").map(|_| ())
}

fn create(ws: &Workspace, ty: &str, mut fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts, gate: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    txn::fault::run("looked");
    no_secrets(cfg, &fields, &docs)?;
    let t = type_def(cfg, ty)?;
    let ev = events_of(t).ok_or_else(|| format!("type {ty} has no event log; create is not supported"))?;
    let w = ev.write.as_ref().ok_or_else(|| format!("type {ty}: events.write is not configured"))?;
    for r in &w.required {
        if !fields.contains_key(r) {
            return Err(format!("missing field {r}"));
        }
    }
    let given = fields.contains_key("id") || fields.contains_key(&ev.key);
    let id = match fields.remove("id").or_else(|| fields.remove(&ev.key)) {
        Some(v) => value_str(&v),
        // numbered ids when id_width is set (two PCs can pick the same number
        // before a sync; check and sync report it), otherwise a ULID
        None => match w.id_width {
            Some(width) => format!("{:0width$}", highest(ws, &s, ty) + 1),
            None => util::ulid(),
        },
    };
    if s.graph.node(ty, &id).is_some() {
        return Err(format!("{ty} {id} already exists (ids are never reused; use node_restore)"));
    }
    let slug = fields.remove("slug").map(|v| value_str(&v)).unwrap_or_default();
    if !slug.is_empty() && !slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err("slug must be lowercase ascii letters, digits and '-'".into());
    }
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("id must be ascii letters, digits, '-' and '_'".into());
    }
    check_event_fields(ev, w, &fields)?;
    let mut folder = String::new();
    if let (Some(ff), Some(tpl)) = (&w.folder_field, &w.folder) {
        let name = util::render_template(tpl, |k| match k {
            "id" => Some(id.clone()),
            "slug" => Some(slug.clone()),
            _ => fields.get(k).map(value_str),
        });
        let mut ordered = Map::new();
        ordered.insert(ff.clone(), json!(name));
        ordered.extend(std::mem::take(&mut fields));
        fields = ordered;
        folder = match &w.folder_root {
            Some(r) => format!("{r}/{name}"),
            None => name,
        };
        if ws.exists(&folder) {
            return Err(accept::unless_newer(ws, format!("{folder} already exists")));
        }
    }
    let mut plan = records_plan();
    if !given && w.id_width.is_none() {
        // a new ULID on every call
        plan.volatile(id.clone());
    }
    let date = effective_date(cfg, ev, o.date)?;
    let line = event_line(&event(&mut plan, ev, &date, &w.create, &id, fields.clone()));
    add_event(ws, &mut plan, &ev.path, &line)?;
    if !folder.is_empty() {
        let mut all_docs = Map::new();
        for (doc, text) in from_templates(cfg, t, &id, &fields, &|p| ws.read_text(p))? {
            all_docs.insert(doc, json!(text));
        }
        for (k, v) in docs {
            all_docs.insert(k, v);
        }
        doc_plan(ws, cfg, &mut plan, ty, &folder, &all_docs, true)?;
    }
    plan.says.insert("id".into(), json!(id));
    plan.says.insert("target".into(), json!({"type": ty, "id": id}));
    finish(ws, cfg, plan, o, gate, vec![format!("{ty}:{id}")], cfg.write.notices.get(ty).cloned())
}

/// The highest number that a node of this type has or was told to have.
pub(crate) fn highest(ws: &Workspace, s: &Snapshot, ty: &str) -> u64 {
    // the number of a write that was kept aside has been answered too
    let aside = crate::saver::kept_targets(&ws.root);
    let aside = aside.iter().filter_map(|t| t.strip_prefix(ty)?.strip_prefix(':')?.parse::<u64>().ok());
    s.graph.of_type(ty).filter_map(|(_, n)| n.id.parse::<u64>().ok()).chain(aside).max().unwrap_or(0)
}

/// The documents that a new node begins with: (name, text).
pub(crate) fn from_templates(
    cfg: &Config,
    t: &TypeDef,
    id: &str,
    fields: &Map<String, Value>,
    read: &dyn Fn(&str) -> Result<String, String>,
) -> Result<Vec<(String, String)>, String> {
    // the values: the new fields plus the type's derived fields
    let mut vals = fields.clone();
    for d in &t.derive {
        let re = util::regex(&d.pattern).map_err(|e| format!("derive {}: {e}", d.field))?;
        if let Some(v) = vals.get(&d.from).map(value_str)
            && let Some(c) = re.captures(&v)
        {
            let mut out = String::new();
            c.expand(&d.replace, &mut out);
            vals.insert(d.field.clone(), json!(out));
        }
    }
    let mut out = Vec::new();
    for (doc, path) in cfg.write.templates.get(&t.name).into_iter().flatten() {
        let text = util::render_template(&read(path)?, |k| match k {
            "id" => Some(id.to_string()),
            "date" => Some(today(cfg)),
            _ => vals.get(k).map(value_str),
        });
        out.push((doc.clone(), text));
    }
    Ok(out)
}

fn existing<'a>(s: &'a crate::store::Snapshot, id: &str, ty: Option<&str>) -> Result<(usize, &'a Node), String> {
    let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
    let i = bundle::resolve_exact(&s.graph, id, &types)?;
    Ok((i, &s.graph.nodes[i]))
}

/// Change, end, reopen, suspend or resume through the event log.
fn lifecycle(
    ws: &Workspace,
    id: &str,
    ty: Option<&str>,
    which: &str,
    change: (Map<String, Value>, Map<String, Value>),
    o: &Opts,
    gate: &str,
) -> Result<Value, String> {
    accept::op_on_all(ws, || lifecycle_once(ws, id, ty, which, change.clone(), o, gate))
}

fn lifecycle_once(
    ws: &Workspace,
    id: &str,
    ty: Option<&str>,
    which: &str,
    (fields, docs): (Map<String, Value>, Map<String, Value>),
    o: &Opts,
    gate: &str,
) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    no_secrets(cfg, &fields, &docs)?;
    let (i, n) = existing(&s, id, ty)?;
    let t = type_def(cfg, &n.ty)?;
    let mut plan = records_plan();
    let mut lists = Map::new();
    match events_of(t) {
        Some(ev) => {
            let w = ev.write.as_ref().ok_or_else(|| format!("type {}: events.write is not configured", n.ty))?;
            let op = match which {
                "update" => Some(w.update.clone()),
                "end" => Some(w.end.clone()),
                "reopen" => Some(w.reopen.clone()),
                "suspend" => Some(w.suspend.clone().ok_or("this type has no suspend op")?),
                "resume" => Some(w.resume.clone().ok_or("this type has no resume op")?),
                _ => None,
            };
            if which == "end" {
                not_the_keeper(cfg, &s.graph, i)?;
                plan.leaving.push((n.ty.clone(), n.id.clone()));
            }
            check_event_fields(ev, w, &fields)?;
            lists = list_changes(w, n, &fields);
            let mut changed = Map::new();
            for (k, v) in fields {
                if k == "reason" || n.fields.get(&k) != Some(&v) {
                    changed.insert(k, v);
                }
            }
            let needs_event = which != "update" || changed.keys().any(|k| k != "reason");
            if let Some(op) = op
                && needs_event
            {
                let date = effective_date(cfg, ev, o.date)?;
                let line = event_line(&event(&mut plan, ev, &date, &op, &n.id, changed));
                add_event(ws, &mut plan, &ev.path, &line)?;
            }
        }
        None if o.date.is_some() => return Err(format!("type {} has no event log; date cannot be set", n.ty)),
        None if !fields.is_empty() || which != "update" => return Err(format!("type {} has no event log; only docs can be updated", n.ty)),
        None => {}
    }
    doc_plan(ws, cfg, &mut plan, &n.ty, &folder_of(n), &docs, false)?;
    if plan.changed().is_empty() {
        let r = json!({"ok": true, "changed": [], "note": "nothing to change", "target": bundle::target_json(n)});
        // what it says already may wait itself
        let waits = ws.waiting().paths().any(|p| record_files(cfg).any(|r| r == p) || n.docs.iter().any(|d| d.path == p));
        return Ok(crate::tools::said(ws, r, waits));
    }
    let resting = (which == "suspend" && crate::persona::keeps(cfg, &s.graph, i)).then(|| format!("{} keeps this workspace. {HAND_OVER}", n.label));
    let notice: Vec<String> = cfg.write.notices.get(&n.ty).cloned().into_iter().chain(resting).collect();
    let notice = (!notice.is_empty()).then(|| notice.join(" "));
    plan.says.insert("target".into(), bundle::target_json(n));
    if !lists.is_empty() {
        plan.says.insert("lists".into(), Value::Object(lists));
    }
    finish(ws, cfg, plan, o, gate, vec![format!("{}:{}", n.ty, n.id)], notice)
}

const HAND_OVER: &str = "Ask the user who takes over, then call workspace_keeper with that person's id.";

/// The keeper leaves only after somebody else took over: the workspace would
/// have nobody to change it for the user.
fn not_the_keeper(cfg: &Config, g: &crate::graph::Graph, i: usize) -> Result<(), String> {
    if !crate::persona::keeps(cfg, g, i) {
        return Ok(());
    }
    Err(format!("{} keeps this workspace, so they cannot leave yet. {HAND_OVER}", g.nodes[i].label))
}

/// Person fields and documents are refused like memories when they look
/// like a secret.
fn no_secrets(cfg: &Config, fields: &Map<String, Value>, docs: &Map<String, Value>) -> Result<(), String> {
    for v in fields.values().chain(docs.values()) {
        // a pattern may look at the whole value, so each item is looked at by itself
        let items = if let Value::Array(items) = v { items.as_slice() } else { std::slice::from_ref(v) };
        for v in items {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            crate::secrets::refuse_secrets(&text, &cfg.settings)?;
        }
    }
    Ok(())
}

/// What a write changes in the lists of a node: a list is given whole, so one
/// that was meant to add something may take something else away. `null` takes
/// all of it away.
fn list_changes(w: &EventWrite, n: &Node, fields: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in fields {
        let is_list = w.fields.get(k).is_some_and(|s| s.list);
        let new: &[Value] = match v {
            Value::Array(items) => items.as_slice(),
            Value::Null if is_list => &[],
            _ => continue,
        };
        let old = match n.fields.get(k) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Null) | None => vec![],
            Some(one) => vec![one.clone()],
        };
        if old == new {
            continue;
        }
        let without = |a: &[Value], b: &[Value]| a.iter().filter(|x| !b.contains(x)).cloned().collect::<Vec<_>>();
        out.insert(k.clone(), json!({"added": without(new, &old), "removed": without(&old, new), "before": old}));
    }
    out
}

pub fn node_update(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    lifecycle(ws, id, ty, "update", (fields, docs), o, "node_update")
}

pub fn node_replace(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    accept::op_on_all(ws, || replace(ws, id, ty, fields.clone(), docs.clone(), o))
}

fn replace(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    current_records(ws, &s.cfg)?;
    no_secrets(&s.cfg, &fields, &docs)?;
    let (_, n) = existing(&s, id, ty)?;
    let t = type_def(&s.cfg, &n.ty)?;
    if let Some(w) = events_of(t).and_then(|e| e.write.as_ref()) {
        for r in w.required.iter().filter(|r| r.as_str() != "slug") {
            if !fields.contains_key(r) {
                return Err(format!("replace needs every field; missing {r}"));
            }
        }
    }
    lifecycle(ws, id, ty, "update", (fields, docs), o, "node_update:replace")
}

pub fn node_delete(ws: &Workspace, id: &str, ty: Option<&str>, reason: &str, purge: bool, o: &Opts) -> Result<Value, String> {
    if reason.trim().is_empty() {
        return Err("reason is required".into());
    }
    if purge {
        return accept::op_on_all(ws, || {
            let s = ws.snapshot()?;
            let (i, n) = existing(&s, id, ty)?;
            not_the_keeper(&s.cfg, &s.graph, i)?;
            if !s.cfg.write.purge.contains(&n.ty) {
                return Err(format!("purging {} is not allowed by configuration; nodes are archived instead", n.ty));
            }
            if events_of(type_def(&s.cfg, &n.ty)?).is_some() {
                return Err(format!("{} nodes come from an event log and are never purged; archive them instead", n.ty));
            }
            // not answered first: what is purged would stay in the log of those
            let mut plan = Plan { leaving: vec![(n.ty.clone(), n.id.clone())], ..Default::default() };
            for d in &n.docs {
                if !d.path.is_empty() {
                    plan.put(ws, &d.path, None)?;
                }
            }
            finish(ws, &s.cfg, plan, o, "node_end:purge", vec![format!("{}:{}", n.ty, n.id)], None)
        });
    }
    let mut f = Map::new();
    f.insert("reason".into(), json!(reason));
    lifecycle(ws, id, ty, "end", (f, Map::new()), o, "node_end")
}

pub fn node_restore(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    lifecycle(ws, id, ty, "reopen", (fields, Map::new()), o, "node_restore")
}

pub fn node_suspend(ws: &Workspace, id: &str, ty: Option<&str>, reason: &str, resume: bool, o: &Opts) -> Result<Value, String> {
    let mut f = Map::new();
    if !reason.is_empty() {
        f.insert("reason".into(), json!(reason));
    }
    lifecycle(ws, id, ty, if resume { "resume" } else { "suspend" }, (f, Map::new()), o, if resume { "node_resume" } else { "node_suspend" })
}

// ------------------------------------------------------------------ undo

/// The texts of a write as they were before it ([`crate::undo`]); a file it
/// made goes.
pub(crate) fn put_back(ws: &Workspace, plan: &mut Plan, f: &crate::undo::FileRec, texts: &crate::undo::Texts) -> Result<(), String> {
    if !f.had {
        return plan.put(ws, &f.path, None);
    }
    let text = texts.get(&f.path).ok_or_else(|| format!("the text of {} before the write is not there", f.path))?;
    match accept::read(ws, &f.path)? {
        // with the line ends the file has now
        Some(_) => plan.put_text(ws, &f.path, text),
        None => plan.put(ws, &f.path, Some(text.clone().into_bytes())),
    }
}

/// What undoes a write of nodes or resources, and the gate of that.
pub(crate) fn undo_plan(
    ws: &Workspace,
    s: &Snapshot,
    r: &crate::undo::Record,
    texts: &crate::undo::Texts,
    caller: &Caller,
) -> Result<(Plan, Vec<&'static str>), Fail> {
    let cfg = &s.cfg;
    let mut plan = records_plan();
    let any_made = r.makes_node();
    if any_made {
        plan.says.insert("note".into(), json!("what the write made is archived, not deleted; its files stay"));
    }
    // the registry gets the hash back too, so the file is that one byte for byte
    let registered = |t: &str| {
        let hash = json!(txn::sha256(t.as_bytes()));
        r.group == "resource" && r.nodes.iter().filter_map(|n| n.before.as_ref()).any(|b| b.fields.get("sha256") == Some(&hash))
    };
    for f in r.files.iter().filter(|f| f.had || !any_made) {
        match texts.get(&f.path).filter(|t| f.had && registered(t)) {
            Some(t) => plan.put(ws, &f.path, Some(t.clone().into_bytes()))?,
            None => put_back(ws, &mut plan, f, texts)?,
        }
    }
    if let Some(m) = &r.moving {
        m.back(ws, s, &mut plan, caller)?;
    }
    let reason = format!("undo of {}", r.id);
    let mut gates = Vec::new();
    let mut wanted = Vec::new();
    // the lines of the registry, also without their times, are added at once
    let (mut lines, mut same, mut taken) = (Vec::new(), Vec::new(), None);
    for n in &r.nodes {
        let made = n.before.is_none();
        let mut gate = if r.group == "resource" { "resource_update" } else { "node_update" };
        // later than the line it undoes, whatever the clock says
        let mut last = n.recorded.clone();
        let mut recorded = || {
            let now = util::now_rfc3339();
            let t = last.take().filter(|l| *l >= now).and_then(|l| util::just_after(&l)).unwrap_or(now);
            last = Some(t.clone());
            t
        };
        let back: Map<String, Value> = match &n.before {
            Some(b) => b.fields.iter().filter(|(k, v)| n.after.fields.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect(),
            None => Map::new(),
        };
        let date = today(cfg).max(r.date.clone());
        let status;
        if let Some(rc) = cfg.resources.as_ref().filter(|rc| rc.node_type == n.ty) {
            status = n.before.as_ref().map_or("archived".to_string(), |b| b.status.clone());
            let (date, at) = resources::after(s, [&n.id]);
            let mut e = obj_of(json!({"date": date, "recorded": at, "op": if made { "archive" } else { "update" }, "id": n.id}));
            if made {
                gate = "resource_delete";
                e.insert("reason".into(), json!(reason));
            } else {
                if status == "active"
                    && (status != n.after.status || back.contains_key(EXPRESSION))
                    && let Some(i) = s.graph.node(&n.ty, &n.id)
                {
                    let mut values = s.graph.nodes[i].fields.clone();
                    values.extend(back.clone());
                    taken.get_or_insert_with(|| Taken::new(s, rc, r)).free(&s.graph.nodes[i], rc, &values)?;
                }
                if status != n.after.status {
                    // 0.3.1 and earlier read it the same way
                    e.insert("status".into(), json!(status));
                }
                e.extend(back.clone());
            }
            lines.push(event_line(&e));
            e.insert("recorded".into(), json!(""));
            same.push(event_line(&e));
        } else {
            let ev = events_of(type_def(cfg, &n.ty)?).ok_or_else(|| format!("type {} has no event log any more", n.ty))?;
            let w = ev.write.as_ref().ok_or_else(|| format!("type {}: events.write is not configured", n.ty))?;
            let (now, ended) = (&n.after.status, &ev.ended_value);
            status = n.before.as_ref().map_or_else(|| ended.clone(), |b| b.status.clone());
            let mut ops: Vec<(String, Map<String, Value>)> = Vec::new();
            let mut at = now.clone();
            if at == *ended && status != *ended {
                ops.push((w.reopen.clone(), back.clone()));
                at = ev.active_value.clone();
                gate = "node_restore";
            } else if !back.is_empty() {
                ops.push((w.update.clone(), back.clone()));
            }
            if at != status {
                let (op, its) = if status == *ended {
                    if let Some(i) = s.graph.node(&n.ty, &n.id) {
                        not_the_keeper(cfg, &s.graph, i)?;
                    }
                    plan.leaving.push((n.ty.clone(), n.id.clone()));
                    (w.end.clone(), "node_end")
                } else if status == ev.dormant_value {
                    (w.suspend.clone().ok_or("this type has no suspend op")?, "node_suspend")
                } else {
                    (w.resume.clone().ok_or("this type has no resume op")?, "node_resume")
                };
                ops.push((op, Map::new()));
                if gate != "node_restore" {
                    gate = its;
                }
            }
            for (op, mut fields) in ops {
                if let Some(old) = r.moving.as_ref().map(|m| m.former(&n.ty, &n.id)).filter(|o| !o.is_empty()) {
                    fields.insert(crate::graph::FORMER.into(), json!(old));
                }
                if ev.exclude_fields.iter().any(|f| f == "reason") {
                    fields.insert("reason".into(), json!(reason));
                }
                let mut e = event(&mut plan, ev, &date, &op, &n.id, fields);
                if let Some(f) = &ev.recorded {
                    let t = recorded();
                    plan.volatile(t.clone());
                    e.insert(f.clone(), json!(t));
                }
                add_event(ws, &mut plan, &ev.path, &event_line(&e))?;
            }
        }
        gates.push(gate);
        wanted.push((n, status, back));
    }
    if let Some(rc) = cfg.resources.as_ref().filter(|_| !lines.is_empty()) {
        add_timed_events(ws, &mut plan, &rc.registry, &lines, &same.join("\n"))?;
    }
    // the logs are read in the order of their dates and times, and another PC
    // may have added lines: look at what comes of it
    let base = accept::base().ok_or("a write runs inside accept::op")?;
    let after = check_plan(ws, &base, &plan).map_err(|e| accept::or_catch_up(format!("verification failed, nothing written: {e}")))?;
    for (n, status, back) in wanted {
        let is = crate::undo::state(&after, &n.ty, &n.id, &back.keys().cloned().collect::<Vec<_>>());
        if is.is_none_or(|is| is.status != status || is.fields != back) {
            return Err(Kind::NotBack.with(format!("{} {} would not be as it was, because of other lines in its log", n.ty, n.id)));
        }
    }
    if gates.is_empty() {
        // only documents
        gates.push("node_update");
    }
    Ok((plan, gates))
}

fn obj_of(v: Value) -> Map<String, Value> {
    if let Value::Object(o) = v { o } else { Map::new() }
}

/// What the active resources have: their paths, and where an owner has one at a time, whose it is
/// ([`crate::config::ResourceKind::place`]).
/// None of those that an undo archives: they make room.
struct Taken {
    paths: HashMap<String, String>,
    owners: HashMap<([String; 3], String), String>,
}

fn whose(n: &Node, place: String) -> ([String; 3], String) {
    (["kind", "owner_type", "owner"].map(|k| n.get_str(k)), place)
}

const EXPRESSION: &str = crate::config::ResourceKind::EXPRESSION;

/// Whether the write gave another name to an expression.
fn renames(before: &crate::undo::State, after: &crate::undo::State) -> bool {
    before.fields.get(EXPRESSION).is_some_and(|b| after.fields.get(EXPRESSION) != Some(b))
}

impl Taken {
    fn new(s: &Snapshot, rc: &crate::config::ResourcesConfig, r: &crate::undo::Record) -> Taken {
        let goes = |m: &&crate::undo::NodeRec| m.before.as_ref().is_none_or(|b| b.status != "active" || renames(b, &m.after));
        let go: HashSet<&str> = r.nodes.iter().filter(goes).map(|m| m.id.as_str()).collect();
        let mut t = Taken { paths: HashMap::new(), owners: HashMap::new() };
        for (_, n) in s.graph.of_type(&rc.node_type).filter(|(_, n)| n.get_str("status") == "active" && !go.contains(n.id.as_str())) {
            t.paths.insert(n.get_str("path"), n.id.clone());
            if let Some(place) = rc.kinds.iter().find(|k| k.name == n.get_str("kind")).and_then(|k| k.place(&n.fields)) {
                t.owners.insert(whose(n, place), n.id.clone());
            }
        }
        t
    }

    /// Whether this one can be active again. `values`: what it has then.
    fn free(&self, n: &Node, rc: &crate::config::ResourcesConfig, values: &Map<String, Value>) -> Result<(), Fail> {
        let path = n.get_str("path");
        if let Some(x) = self.paths.get(&path).filter(|x| **x != n.id) {
            return Err(Kind::NotBack.with(format!("{path} is registered again as {x}")));
        }
        let place = rc.kinds.iter().find(|k| k.name == n.get_str("kind")).and_then(|k| k.place(values));
        match place.and_then(|place| Some((self.owners.get(&whose(n, place.clone()))?, place))) {
            Some((x, place)) => {
                let which = format!("{} {place}", n.get_str("kind"));
                Err(Kind::NotBack.with(format!("{x} is the {} of {} by now", which.trim_end(), n.get_str("owner"))))
            }
            None => Ok(()),
        }
    }
}

// ------------------------------------------------------------------ resources

pub(crate) fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "webp" => "image/webp",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "md" => "text/markdown",
        "txt" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Read a file to import into the workspace. Relative sources are
/// workspace-relative (no `..`, no symlinks). Absolute sources must resolve
/// to a file inside the workspace or one of `[resources] import_roots`, and
/// must not be a symlink themselves. Files inside the workspace's protected
/// paths (`.git`, `.seogo`, the config file, `[write] protected`) are never
/// read. Only regular files up to `max_bytes`.
pub fn read_import(ws: &Workspace, rc: &crate::config::ResourcesConfig, src: &str) -> Result<Vec<u8>, String> {
    if let Some(data) = waiting_import(ws, rc, src)? {
        return Ok(data);
    }
    std::fs::read(import_path(ws, rc, src)?).map_err(|e| format!("{src}: {e}"))
}

/// The file of a source with its size. None: an answered write changes it, so its text
/// is in memory ([`waiting_import`]), or it may not be read, which [`read_import`] says.
pub(crate) fn import_file(ws: &Workspace, rc: &crate::config::ResourcesConfig, src: &str) -> Result<Option<(std::path::PathBuf, u64)>, String> {
    if waiting_import(ws, rc, src)?.is_some() {
        return Ok(None);
    }
    let Ok(p) = import_path(ws, rc, src) else { return Ok(None) };
    let len = std::fs::symlink_metadata(&p).map_err(|e| format!("{src}: {e}"))?.len();
    Ok(Some((p, len)))
}

/// Why a file is not copied.
pub(crate) fn too_big(bytes: u64, most: u64) -> String {
    format!(
        "the file is {bytes} bytes, over [resources] max_bytes = {most}. To have it copied, a person sets max_bytes = {bytes} or more in seogo.toml; a file that is registered where it lies (path) may have any size"
    )
}

/// The file that [`read_import`] reads, once it is clear that it may.
pub(crate) fn import_path(ws: &Workspace, rc: &crate::config::ResourcesConfig, src: &str) -> Result<std::path::PathBuf, String> {
    let p = Path::new(src);
    if std::fs::symlink_metadata(if p.is_absolute() { p.to_path_buf() } else { ws.root.join(src) }).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{src} is a symlink"));
    }
    let path = if p.is_absolute() || src.contains(':') {
        // the fully resolved path must stay inside an allowed folder, so a
        // symlink can never lead outside
        let canon = p.canonicalize().map_err(|e| format!("{src}: {e}"))?;
        let inside = |root: &Path| root.canonicalize().map(|r| canon.starts_with(&r)).unwrap_or(false);
        let mut ok = inside(&ws.root);
        for r in &rc.import_roots {
            let r = perms::expand(r);
            let rp = if Path::new(&r).is_absolute() { std::path::PathBuf::from(&r) } else { ws.root.join(&r) };
            ok |= inside(&rp);
        }
        if !ok {
            let folder = canon.parent().map(util::slash_path).unwrap_or_default();
            return Err(format!(
                "{src} is outside the workspace and every [resources] import_roots folder. To take files from there, a person adds the folder to seogo.toml: import_roots = [\"{folder}\"]"
            ));
        }
        canon
    } else {
        txn::safe_path(&ws.root, &src.replace('\\', "/"))?
    };
    // a file inside the workspace: never from a protected path
    let cfg = ws.config()?;
    if let Some(pp) = protected_on_disk(ws, &path, &protected_paths(ws, &cfg)).filter(|_| !crate::newface::is_taken(&ws.root, &path)) {
        return Err(format!("{src} is inside protected path {pp}"));
    }
    let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{src}: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{src} is a symlink"));
    }
    if !meta.is_file() {
        return Err(format!("{src} is not a regular file"));
    }
    if meta.len() > rc.max_bytes {
        return Err(format!("{src}: {}", too_big(meta.len(), rc.max_bytes)));
    }
    Ok(path)
}

/// The text of a source an answered write changes: its file may not say it yet.
/// None: it is read from there.
pub(crate) fn waiting_import(ws: &Workspace, rc: &crate::config::ResourcesConfig, src: &str) -> Result<Option<Vec<u8>>, String> {
    let p = Path::new(src);
    let rel = if p.is_absolute() { p.strip_prefix(&ws.root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default() } else { src.into() };
    let rel = rel.replace('\\', "/");
    if !ws.waiting().has(&rel) {
        return Ok(None);
    }
    if let Some(pp) = txn::protected(&rel, &protected_paths(ws, &*ws.config()?)) {
        return Err(format!("{src} is inside protected path {pp}"));
    }
    let data = accept::read(ws, &rel)?.ok_or_else(|| format!("{src}: no such file"))?;
    if data.len() as u64 > rc.max_bytes {
        return Err(format!("{src}: {}", too_big(data.len() as u64, rc.max_bytes)));
    }
    Ok(Some(data))
}

/// The protected path a file inside the workspace is in, checked on the
/// name as given and on its real name on disk (which resolves Windows short
/// names and case), or None.
pub(crate) fn protected_on_disk(ws: &Workspace, path: &Path, extra: &[String]) -> Option<String> {
    let mut rels = vec![path.strip_prefix(&ws.root).ok().map(Path::to_path_buf)];
    if let (Ok(r), Ok(c)) = (ws.root.canonicalize(), path.canonicalize()) {
        rels.push(c.strip_prefix(&r).ok().map(Path::to_path_buf));
    }
    rels.into_iter().flatten().find_map(|rel| txn::protected(&rel.to_string_lossy().replace('\\', "/"), extra))
}

pub struct RegisterArgs<'a> {
    pub owner: &'a str,
    pub kind: &'a str,
    pub path: Option<&'a str>,
    pub source: Option<&'a str>,
    pub description: &'a str,
}

pub fn resource_register(ws: &Workspace, a: &RegisterArgs, o: &Opts) -> Result<Value, String> {
    resource_register_with(ws, a, &Map::new(), o)
}

/// [`resource_register`] with values for the `fields` of the kind.
pub fn resource_register_with(ws: &Workspace, a: &RegisterArgs, fields: &Map<String, Value>, o: &Opts) -> Result<Value, String> {
    resource_register_as(ws, a, &Also { fields: Some(fields), ..Default::default() }, o)
}

/// What else there is to say of a new file.
#[derive(Default, Clone, Copy)]
pub struct Also<'a> {
    /// Values for the `fields` of the kind.
    pub fields: Option<&'a Map<String, Value>>,
    /// The writer looked at the picture and the description is of what it shows.
    pub checked: bool,
    /// Where the preview of the file is ([`parts`]).
    pub preview: Option<&'a str>,
    /// How the picture was made ([`pictures::MADE`]).
    pub made: Option<&'a str>,
    /// The square that shows the face ([`crate::faces::Square`]).
    pub face: Option<&'a [u32]>,
}

/// [`resource_register`] with all there is to say.
pub fn resource_register_as(ws: &Workspace, a: &RegisterArgs, also: &Also, o: &Opts) -> Result<Value, String> {
    if also.checked && a.description.trim().is_empty() {
        return Err(crate::keep::NO_TEXT.into());
    }
    pictures::made(also.made, false)?;
    let first = accept::reading(resources::READING, |_| read_first(ws, a, also))?;
    pictures::made(also.made, first.drawn.is_some())?;
    let media = if first.drawn.is_some() { Some("image") } else { crate::files::media(a.path.or(a.source).unwrap_or_default()) };
    if also.checked && !matches!(media, Some("image" | "video")) {
        return Err("this is no picture and no video; checked is for those".into());
    }
    if also.made.is_some() && !matches!(media, Some("image" | "video")) {
        return Err("this is no picture and no video; made is for those".into());
    }
    // without the lock, because git may be busy, and before the write: a request
    // that is repeated gets the same answer
    let place = crate::ingit::asked(ws, a.kind).then(|| place_of(ws, a, &first)).flatten();
    let git = place.and_then(|rel| {
        let source = first.drawn.as_ref().map(|_| parts::source_path(&rel));
        let files: Vec<&str> = [rel.as_str()].into_iter().chain(first.preview.as_ref().map(parts::Seen::rel)).chain(source.as_deref()).collect();
        crate::ingit::note(ws, a.kind, &files)
    });
    let mut v = accept::op_on_all(ws, || register(ws, a, also, &first, git.as_deref(), o))?;
    let plain = crate::faces::plain_of(ws, a.kind, a.owner);
    if first.drawn.is_some() || first.face.is_some() || plain.is_some() {
        let there = v["path"].as_str().filter(|p| ws.is_file(p)).or(a.path).or(a.source).unwrap_or_default().to_string();
        crate::faces::look_at(ws, &mut v, &there, first.drawn.as_ref().map(|d| &d.webp[..]), first.face, plain);
    }
    Ok(v)
}

/// A file that is copied goes from memory into its place up to this size. A bigger
/// one is copied before the write, so that the write only has to give it its name.
const BIG: u64 = 4 << 20;

/// What was found out before the write, so that no other write waits for it.
#[derive(Default)]
struct First {
    /// What the head of the file says, with the hash of the file.
    media: Option<Value>,
    preview: Option<parts::Seen>,
    /// The copy, its hash and size.
    copy: Option<(parts::Incoming, String, u64)>,
    /// What is kept in the place of an SVG.
    drawn: Option<crate::keep::Drawn>,
    face: Option<crate::faces::Square>,
}

/// Read the files before the write: a big one takes longer than a write may. The
/// write then only looks whether they are still the same ([`resources::read_before`]),
/// and says what is wrong with the file; what is wrong with its preview is said here.
fn read_first(ws: &Workspace, a: &RegisterArgs, also: &Also) -> Result<First, String> {
    let mut first = First::default();
    let s = ws.snapshot()?;
    let Some(rc) = &s.cfg.resources else { return Ok(first) };
    let Some(kind) = rc.kinds.iter().find(|k| k.name == a.kind) else { return Ok(first) };
    let (waiting, protected) = (ws.unsaved(), protected_paths(ws, &s.cfg));
    let slow = || {
        #[cfg(debug_assertions)]
        if let Some(ms) = std::env::var("SEOGO_TEST_READ_MS").ok().and_then(|s| s.parse().ok()) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    };
    let mut rel = None;
    if kind.mode == "link"
        && let Some(path) = a.path
    {
        let path = resources::settled(ws, path);
        if let Ok(p) = resources::allowed(ws, &waiting, &path, &protected) {
            if resources::read_before(&p).is_none() {
                slow();
                let _ = resources::read(&p, u64::MAX);
            }
            first.media = resources::read_before(&p).and_then(|(hash, ..)| media::note(&p, &hash));
        }
        rel = Some(path);
    }
    if kind.mode == "copy"
        && let Some(source) = a.source
        && crate::keep::draws(&s.cfg, kind)
    {
        first.drawn = crate::keep::drawn(ws, rc, source)?;
    }
    if let Some(d) = first.drawn.as_ref().filter(|_| also.preview.is_some()) {
        let owner = &s.graph.nodes[bundle::resolve_exact(&s.graph, a.owner, &kind.owner_types)?];
        rel = Some(copied_to(kind, owner, &d.name, || Ok(d.made.sha256.clone()))?);
    }
    if kind.mode == "copy"
        && first.drawn.is_none()
        && let Some(source) = a.source
        // (one that an answered write changes is a text)
        && let Some((p, len)) = import_file(ws, rc, source)?
    {
        let owner = &s.graph.nodes[bundle::resolve_exact(&s.graph, a.owner, &kind.owner_types)?];
        if len > BIG {
            slow();
            first.copy = Some(parts::copy_in(ws, &p, rc.max_bytes).map_err(|e| format!("{source}: {e}"))?);
        }
        let hash = || first.copy.as_ref().map_or_else(|| resources::read(&p, rc.max_bytes).map(|(h, ..)| h), |(_, h, _)| Ok(h.clone()));
        if matches!(crate::files::media(source), Some("video" | "audio")) {
            first.media = media::note(&p, &hash()?);
        }
        if also.preview.is_some() {
            rel = Some(copied_to(kind, owner, source, hash)?);
        }
    }
    if let (Some(preview), Some(rel)) = (also.preview.filter(|p| !p.is_empty()), rel) {
        first.preview = Some(parts::look(ws, rc, (&waiting, &protected), preview, &rel)?);
    }
    if let Some(face) = also.face {
        let shape = match (&first.drawn, a.path, a.source) {
            (Some(d), ..) => convert::shape(&d.webp),
            (None, Some(path), _) => resources::allowed(ws, &waiting, &resources::settled(ws, path), &protected).ok().and_then(|p| crate::faces::shape(&p)),
            (None, None, Some(source)) => import_path(ws, rc, source).ok().and_then(|p| crate::faces::shape(&p)),
            _ => None,
        };
        first.face = Some(crate::faces::square(face, Some(shape.ok_or(crate::faces::NO_SMALL)?))?);
    }
    Ok(first)
}

/// Where the file of a registration will be. None: it will be refused.
fn place_of(ws: &Workspace, a: &RegisterArgs, first: &First) -> Option<String> {
    let s = ws.before_write().ok()?;
    let rc = s.cfg.resources.as_ref()?;
    let kind = rc.kinds.iter().find(|k| k.name == a.kind)?;
    if kind.mode == "link" {
        return Some(resources::settled(ws, a.path?));
    }
    let owner = &s.graph.nodes[bundle::resolve_exact(&s.graph, a.owner, &kind.owner_types).ok()?];
    if let Some(d) = &first.drawn {
        return copied_to(kind, owner, &d.name, || Ok(d.made.sha256.clone())).ok();
    }
    let read = || Ok(txn::sha256(&read_import(ws, rc, a.source.unwrap_or_default())?));
    copied_to(kind, owner, a.source?, || first.copy.as_ref().map_or_else(read, |(_, hash, _)| Ok(hash.clone()))).ok()
}

/// Where a kind keeps the copy of a file.
fn copied_to(kind: &crate::config::ResourceKind, owner: &Node, source: &str, hash: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    let file = Path::new(source).file_name().map(|f| f.to_string_lossy().to_string()).ok_or("bad source")?;
    let tpl = kind.store.as_ref().ok_or("copy kind needs `store`")?;
    // the ones before stay, and two PCs that each choose a "face.png" have two files
    let file = if kind.one_each() { resources::named_by_content(&file, &hash()?) } else { file };
    Ok(util::render_template(tpl, |k| if k == "file" { Some(file.clone()) } else { owner.get(k).map(|v| value_str(&v)) }))
}

fn register(ws: &Workspace, a: &RegisterArgs, also: &Also, first: &First, git: Option<&str>, o: &Opts) -> Result<Value, String> {
    let none = Map::new();
    let (fields, checked) = (also.fields.unwrap_or(&none), also.checked);
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let kind = rc.kinds.iter().find(|k| k.name == a.kind).ok_or_else(|| format!("unknown resource kind {}", a.kind))?;
    resources::check_fields(kind, fields)?;
    resources::check_expression(kind, fields)?;
    let oi = bundle::resolve_exact(&s.graph, a.owner, &kind.owner_types)?;
    let owner = &s.graph.nodes[oi];
    resources::room_for_one(&s, rc, kind, owner, fields)?;
    let mut plan = records_plan();
    let mut file = || match kind.mode.as_str() {
        "link" => {
            let rel = &resources::settled(ws, a.path.ok_or("link resources need `path` (workspace-relative)")?);
            if let Some(p) = txn::protected(rel, &protected_paths(ws, cfg)) {
                return Err(format!("{rel} is inside protected path {p}"));
            }
            let p = txn::safe_path(&ws.root, rel)?;
            if let Some(pp) = protected_on_disk(ws, &p, &protected_paths(ws, cfg)) {
                return Err(format!("{rel} is inside protected path {pp}"));
            }
            if let Some(data) = waiting_import(ws, rc, rel)? {
                Ok((rel.to_string(), txn::sha256(&data), data.len() as u64))
            } else {
                if !std::fs::symlink_metadata(&p).map(|m| m.is_file()).unwrap_or(false) {
                    return Err(format!("{rel} is not a regular file"));
                }
                let (hash, bytes) = resources::read_before(&p).map_or_else(|| txn::sha256_file(&p, u64::MAX), |(hash, bytes, _)| Ok((hash, bytes)))?;
                Ok((rel.to_string(), hash, bytes))
            }
        }
        "copy" => {
            let src = a.source.ok_or("copy resources need `source`")?;
            if let Some(d) = &first.drawn {
                let rel = copied_to(kind, owner, &d.name, || Ok(d.made.sha256.clone()))?;
                if accept::read(ws, &rel)?.is_some_and(|there| !kind.one_each() || there != d.webp) {
                    return Err(format!("{rel} already exists"));
                }
                // (the SVG may have been drawn right here)
                let source = parts::source_path(&rel);
                if accept::read(ws, &source)?.is_some_and(|there| there != d.source) {
                    return Err(format!("{source}, where the SVG belongs, is there already and is another file; give yours another name"));
                }
                plan.put(ws, &rel, Some(d.webp.clone()))?;
                plan.put(ws, &source, Some(d.source.clone()))?;
                return Ok((rel, d.made.sha256.clone(), d.made.bytes));
            }
            if let Some((copy, hash, bytes)) = &first.copy {
                let rel = copied_to(kind, owner, src, || Ok(hash.clone()))?;
                let there = txn::safe_path(&ws.root, &rel)?;
                // where an owner has one at a time the name says what is in it
                let same = || kind.one_each() && resources::read(&there, u64::MAX).is_ok_and(|(h, ..)| h == *hash);
                if std::fs::symlink_metadata(&there).is_err() {
                    if !copy.is_here() {
                        return Err(format!("the copy of {src} is gone; call again"));
                    }
                    plan.place(&copy.rel, &rel, hash);
                } else if !same() {
                    return Err(format!("{rel} already exists"));
                }
                return Ok((rel, hash.clone(), *bytes));
            }
            let data = read_import(ws, rc, src)?;
            let (hash, bytes) = (txn::sha256(&data), data.len() as u64);
            let rel = copied_to(kind, owner, src, || Ok(hash.clone()))?;
            if accept::read(ws, &rel)?.is_some_and(|there| !kind.one_each() || there != data) {
                return Err(format!("{rel} already exists"));
            }
            plan.put(ws, &rel, Some(data))?;
            Ok((rel, hash, bytes))
        }
        m => Err(format!("unknown resource mode {m}")),
    };
    let (rel, hash, bytes) = file()?;
    if let Some(n) = resources::same_content(&s, rc, kind, owner, &hash) {
        // the picture may have been another expression
        let had = n.get_str(EXPRESSION);
        let asked = kind.place(fields).filter(|_| !kind.single).map(|_| resources::as_kept(EXPRESSION, &fields[EXPRESSION]));
        let asked = asked.filter(|x| *x != *util::nfc(&had));
        let which = format!("{} {had}", kind.name);
        let named = asked.map(|x| format!("fields = {}", json!({EXPRESSION: x})));
        return Err(match (n.get_str("status").as_str(), named) {
            ("active", None) => format!("{} is the {} of {} already", n.id, kind.name, owner.id),
            ("active", Some(f)) => {
                format!("{} is the {} of {} already; resource_update with id = \"{0}\" and {f} gives it the other name", n.id, which.trim_end(), owner.id)
            }
            (_, None) => format!("{} is the same file, used before; resource_update with id = \"{0}\" and status = \"active\" brings it back", n.id),
            (_, Some(f)) => format!("{} is the same file, used before; resource_update with id = \"{0}\", status = \"active\" and {f} brings it back", n.id),
        });
    }
    let same_path = |n: &Node| util::nfc(&n.get_str("path")) == util::nfc(&rel);
    if s.graph.of_type(&rc.node_type).any(|(_, n)| same_path(n) && n.get_str("status") == "active") {
        return Err(format!("{rel} is already registered"));
    }
    if let Some((n, what)) = parts::owner_of(&s, rc, &rel) {
        return Err(format!("{rel} is the {what} of {}, so it is no file of its own", n.id));
    }
    if let Some(n) = first.drawn.as_ref().and_then(|_| parts::of_another(&s, rc, "", &parts::source_path(&rel))) {
        return Err(format!("{}, where the SVG belongs, is registered already as {}; give yours another name", parts::source_path(&rel), n.id));
    }
    let preview = first.preview.as_ref().map(|p| p.still(ws).then(|| p.entry()).ok_or(resources::CHANGED)).transpose()?;
    let (beside, made) = (parts::source_path(&rel), pictures::made(also.made, first.drawn.is_some())?);
    let source = first.drawn.as_ref().map(|d| (parts::SOURCE, (beside.as_str(), d.made.from.as_str(), d.source.len() as u64)));
    let belongs = parts::new(preview.into_iter().chain(source), &(hash.clone(), bytes));
    let made = made.map(|m| pictures::note_of_made(m, &hash));
    let face = first.face.map(|f| crate::faces::note_of(f, &hash));
    let id = format!("r-{}", util::ulid());
    let before = resources::archive_others(&s, rc, (kind, kind.place(fields)), owner, std::slice::from_ref(&id));
    let (date, recorded) = resources::after(&s, &before);
    plan.volatile(id.clone());
    plan.volatile(recorded.clone());
    let file = resources::File { rel: &rel, hash: &hash, bytes };
    let look = json!({"on": today(cfg), "by": o.caller.actor, "sha256": hash, "bytes": bytes});
    let of_this = |m: &&Value| m["of"] == hash.as_str();
    let seen = [
        (pictures::CHECKED, checked.then_some(&look)),
        (media::MEDIA, first.media.as_ref().filter(of_this)),
        (parts::PARTS, belongs.as_ref()),
        (pictures::MADE, made.as_ref()),
        (crate::faces::FACE, face.as_ref()),
    ];
    let seen: Vec<(&str, &Value)> = seen.into_iter().filter_map(|(k, v)| Some((k, v?))).collect();
    let ev = resources::register_event(kind, (&owner.ty, &owner.id), &file, a.description, (fields, &seen), &id, (&date, &recorded));
    add_event(ws, &mut plan, &rc.registry, &ev)?;
    for old in &before {
        let ev = json!({"date": date, "recorded": recorded, "op": "archive", "id": old, "reason": format!("{id} was chosen")});
        add_event(ws, &mut plan, &rc.registry, &event_line(ev.as_object().unwrap()))?;
    }
    plan.says.insert("id".into(), json!(id));
    plan.says.insert("owner".into(), bundle::target_json(owner));
    if !fields.is_empty() || kind.single || kind.local_only.is_some() || first.drawn.is_some() {
        plan.says.insert("path".into(), json!(rel));
    }
    if !before.is_empty() {
        plan.says.insert("archived".into(), json!(before));
    }
    if let Some(note) = git {
        plan.says.insert("git".into(), json!(note));
    }
    if kind.mode == "link" && convert::is_svg_file(&ws.root.join(&rel)) {
        plan.says.insert("note".into(), json!("this is an SVG, and it is registered as it is: chats and the panel do not show it. Given as source, in a kind that keeps pictures, it becomes a webp"));
    }
    if crate::files::media(&rel) == Some("video") {
        plan.says.extend(pictures::of_new_video(seen.iter().find(|(k, _)| *k == media::MEDIA).map(|(_, m)| *m), preview.is_some(), a.description));
    }
    finish(ws, cfg, plan, o, "resource_register", vec![id.clone()], None)
}

/// Number, kind and path of the files that an answer says are registered now, for
/// the `on_change` hook. Those of a whole folder are not named.
pub(crate) fn registered(ws: &Workspace, answer: &Value) -> Value {
    let ids = answer["pictures"].as_array().into_iter().flatten().chain([answer]).filter_map(|v| v["id"].as_str());
    // (right after files were moved the snapshot is still the one before)
    let Ok((Ok(s), _)) = ws.refresh() else { return json!([]) };
    let ty = s.cfg.resources.as_ref().map_or("", |rc| &rc.node_type);
    ids.filter_map(|id| s.graph.node(ty, id))
        .map(|i| &s.graph.nodes[i])
        .map(|n| json!({"id": n.id, "kind": n.get_str("kind"), "path": n.get_str("path")}))
        .collect()
}

pub fn resource_update(ws: &Workspace, id: &str, description: Option<&str>, replace_with: Option<&str>, o: &Opts) -> Result<Value, String> {
    let c = resources::Change { ids: &[id.to_string()], description, replace_with, ..Default::default() };
    resource_change(ws, &c, o)
}

/// Change one registered file, or some of them in the same way.
pub fn resource_change(ws: &Workspace, c: &resources::Change, o: &Opts) -> Result<Value, String> {
    if let Some(source) = c.replace_with
        && let Some(v) = crate::keep::replace(ws, c, source, o)?
    {
        return Ok(v);
    }
    let (seen, mut first) = accept::reading(resources::READING, |stop| Ok::<_, String>((pictures::seen(ws, c)?, look_at_previews(ws, c, stop)?)))?;
    first.drawn = accept::reading(resources::READING, |_| look_at_picture(ws, c))?;
    let mut v = accept::op_on_all(ws, || change_resources(ws, c, seen.clone(), &first, o))?;
    let face = c.face.and_then(|f| crate::faces::square(f, None).ok());
    if let ([id], true) = (c.ids, face.is_some() || first.drawn.is_some()) {
        let s = ws.snapshot()?;
        let node = s.cfg.resources.as_ref().and_then(|rc| s.graph.node(&rc.node_type, id)).map(|i| &s.graph.nodes[i]);
        // (what is only to take its place is not there yet)
        let path = c.replace_with.filter(|_| o.dry_run).map(String::from).or_else(|| Some(node?.get_str("path"))).unwrap_or_default();
        let plain = node.and_then(|n| crate::faces::plain_of(ws, &n.get_str("kind"), &n.get_str("owner")));
        crate::faces::look_at(ws, &mut v, &path, first.drawn.as_ref().map(|d| &d.webp[..]), face, plain);
    }
    Ok(v)
}

/// What takes the place of a file when that is an SVG; and whether the square of a face fits into
/// each picture that it is for.
fn look_at_picture(ws: &Workspace, c: &resources::Change) -> Result<Option<crate::keep::Drawn>, String> {
    pictures::made(c.made.filter(|m| !m.is_empty()), false)?;
    let face = c.face.filter(|f| !f.is_empty());
    if c.replace_with.is_none() && face.is_none() {
        return Ok(None);
    }
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let nodes = resources::to_change(&s, rc, c)?;
    let fits = |shape: Option<(usize, usize)>| match face {
        Some(f) => crate::faces::square(f, Some(shape.ok_or(crate::faces::NO_SMALL)?)).map(|_| ()),
        None => Ok(()),
    };
    if let (Some(source), [n]) = (c.replace_with, &nodes[..]) {
        let draws = rc.kinds.iter().any(|k| k.name == n.get_str("kind") && crate::keep::draws(&s.cfg, k));
        let drawn = if draws { crate::keep::drawn(ws, rc, source)? } else { None };
        fits(match &drawn {
            Some(d) => convert::shape(&d.webp),
            None if face.is_some() => crate::faces::shape(&import_path(ws, rc, source)?),
            None => None,
        })?;
        return Ok(drawn);
    }
    for n in &nodes {
        // (one that is not here is cut later, where it is: what goes over the edge is moved into it)
        let path = n.get_str("path");
        if ws.is_file(&path) {
            fits(crate::faces::shape(&ws.root.join(&path))).map_err(|e| if nodes.len() == 1 { e } else { format!("{}: {e}", n.id) })?;
        } else {
            face.map(|f| crate::faces::square(f, None)).transpose()?;
        }
    }
    Ok(None)
}

/// What a change found out before the write.
#[derive(Default)]
struct Previews {
    /// By the id of the file, with the file that it is of.
    found: HashMap<String, (parts::Seen, parts::Of)>,
    /// How many have none, and why the first one has not.
    without: Option<(usize, String)>,
    /// There was no time for these.
    left: usize,
    git: Option<String>,
    /// What is kept in the place of an SVG that replaces a file.
    drawn: Option<crate::keep::Drawn>,
}

fn look_at_previews(ws: &Workspace, c: &resources::Change, stop: Option<std::time::Instant>) -> Result<Previews, String> {
    let mut out = Previews::default();
    let Some(pattern) = c.preview.filter(|p| !p.is_empty()) else { return Ok(out) };
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let nodes = resources::to_change(&s, rc, c)?;
    if nodes.len() > 1 {
        parts::for_many(pattern)?;
    }
    if c.replace_with.is_some() {
        return Err("give the preview after the file was replaced: it is of the new one".into());
    }
    let (waiting, protected) = (ws.unsaved(), protected_paths(ws, &s.cfg));
    for (i, n) in nodes.iter().enumerate() {
        if i > 0 && stop.is_some_and(|stop| std::time::Instant::now() >= stop) {
            out.left = nodes.len() - i;
            break;
        }
        match parts::look(ws, rc, (&waiting, &protected), pattern, &n.get_str("path")) {
            Ok(seen) => drop(out.found.insert(n.id.clone(), (seen, parts::of(ws, n)))),
            Err(why) if nodes.len() == 1 => return Err(why),
            Err(why) => out.without.get_or_insert((0, why)).0 += 1,
        }
    }
    let mut by_kind: std::collections::BTreeMap<String, Vec<&str>> = Default::default();
    for n in &nodes {
        if let Some((seen, _)) = out.found.get(&n.id) {
            by_kind.entry(n.get_str("kind")).or_default().push(seen.rel());
        }
    }
    let git: Vec<String> = by_kind.iter().filter_map(|(kind, files)| crate::ingit::note(ws, kind, files)).collect();
    out.git = (!git.is_empty()).then(|| git.join(". "));
    Ok(out)
}

/// The biggest file that takes the place of another one: it is in memory, and the
/// one before it stays in the record of the change.
const MOST_REPLACED: u64 = 64 << 20;

fn change_resources(ws: &Workspace, c: &resources::Change, seen: Option<pictures::Seen>, previews: &Previews, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let nodes = resources::to_change(&s, rc, c)?;
    let ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
    // of each file: the ones it takes the place of
    let others = |n: &Node| -> Vec<String> {
        let kind = rc.kinds.iter().find(|k| k.name == n.get_str("kind"));
        let owner = s.graph.node(&n.get_str("owner_type"), &n.get_str("owner")).map(|i| &s.graph.nodes[i]);
        let (Some(kind), Some(owner)) = (kind, owner) else { return Vec::new() };
        resources::archive_others(&s, rc, (kind, resources::place_after(kind, n, c)), owner, &ids)
    };
    let mut before = Vec::new();
    let mut plan = records_plan();
    let mut ev = json!({"date": "", "recorded": "", "op": "update", "id": ""});
    let known = pictures::Pictures::new(ws, &s, rc, 0);
    let seen_file = seen.clone();
    let about = pictures::change(&known, &nodes, c, seen, &o.caller.actor, &today(cfg))?;
    if let (Some(d), [_]) = (about.get("description"), &nodes[..]) {
        plan.says.insert("description_sha".into(), json!(pictures::sha(&value_str(d))));
    }
    for (k, v) in about.iter().chain(c.fields) {
        ev[k] = resources::as_kept(k, v);
    }
    if let Some(status) = c.status {
        ev["status"] = json!(status);
        ev["reason"] = Value::Null;
    }
    if let Some(src) = c.replace_with {
        let [n] = nodes[..] else { return Err("replace_with changes one resource at a time".into()) };
        if n.get_str("mode") != "copy" {
            return Err("only copied resources can be replaced, and photos and videos of a kind with a `store`; other linked files belong to their owner. Register the new file, then take this one out (resource_delete)".into());
        }
        let path = n.get_str("path");
        let drawn = previews.drawn.as_ref();
        if drawn.is_some() && !path.to_lowercase().ends_with(".webp") {
            return Err(format!("an SVG becomes a webp, and {path} is none; register it as a new one instead (resource_register with source)"));
        }
        let from = if drawn.is_some() { None } else { import_file(ws, rc, src)? };
        if from.as_ref().is_some_and(|(_, len)| *len > MOST_REPLACED) {
            return Err(format!(
                "replace_with takes files of up to {}. Register the new one instead (resource_register with source), then take the old one out (resource_delete)",
                util::size_text(MOST_REPLACED)
            ));
        }
        let data = match drawn {
            Some(d) => d.webp.clone(),
            None => read_import(ws, rc, src)?,
        };
        plan.put(ws, &path, Some(data.clone()))?;
        // the SVG that the one before was drawn from goes with it
        let of = (txn::sha256(&data), data.len() as u64);
        let before = parts::own_source(ws, &s, rc, n);
        if let Some(d) = drawn {
            let beside = before.clone().ok().flatten().unwrap_or_else(|| parts::source_path(&path));
            if !matches!(before, Ok(Some(_))) && accept::read(ws, &beside)?.is_some_and(|there| there != d.source) {
                let why = before.err().map(|why| format!(" ({why})")).unwrap_or_default();
                return Err(format!(
                    "{beside}, where the SVG belongs, is there already and is another file{why}; nothing was written. Register yours as a new one (resource_register with source)"
                ));
            }
            plan.put(ws, &beside, Some(d.source.clone()))?;
            ev[parts::PARTS] = parts::with_source(n, Some((&beside, &d.made.from, d.source.len() as u64)), &of);
        } else if parts::part_of(n, parts::SOURCE).is_some() {
            match before {
                Ok(beside) => {
                    if let Some(beside) = beside.filter(|p| ws.is_file(p)) {
                        plan.put(ws, &beside, None)?;
                    }
                }
                Err(why) => drop(plan.says.insert("note".into(), json!(why))),
            }
            ev[parts::PARTS] = parts::with_source(n, None, &of);
        }
        // what was said of the one before; whose work it is may still be so
        if let Some(mut from) = n.fields.get(crate::pack::place::FROM).filter(|f| f.get("made").is_some()).cloned() {
            from.as_object_mut().expect("it has a field").remove("made");
            ev[crate::pack::place::FROM] = from;
        }
        for k in [pictures::MADE, crate::faces::FACE] {
            if n.fields.contains_key(k) {
                ev[k] = Value::Null;
            }
        }
        if let Some(made) = pictures::made(c.made.filter(|m| !m.is_empty()), drawn.is_some())? {
            ev[pictures::MADE] = pictures::note_of_made(made, &of.0);
        }
        ev["sha256"] = json!(txn::sha256(&data));
        ev["bytes"] = json!(data.len());
        let head = from.and_then(|(p, _)| media::note(&p, &value_str(&ev["sha256"])));
        if head.is_some() || n.fields.contains_key(media::MEDIA) {
            ev[media::MEDIA] = head.unwrap_or(Value::Null);
        }
        if about.get("description").is_none()
            && let Some(note) = known.replaced(n)
        {
            ev[pictures::CHECKED] = note;
        }
    }
    // somebody looked at a video that may be another one than was registered
    if let (Some((hash, _)), [n]) = (seen_file, &nodes[..])
        && let head = media::note(&ws.root.join(n.get_str("path")), &hash)
        && n.fields.get(media::MEDIA).filter(|m| !m.is_null()) != head.as_ref()
    {
        ev[media::MEDIA] = head.unwrap_or(Value::Null);
    }
    let notes = c.preview.is_some() || c.made.is_some() || c.face.is_some();
    let only_notes = notes && about.is_empty() && c.fields.is_empty() && c.status.is_none() && c.replace_with.is_none();
    if (c.made.is_some() || c.face.is_some())
        && let Some(n) = nodes.iter().find(|n| !matches!(crate::files::media(&n.get_str("path")), Some("image" | "video")))
    {
        return Err(format!("{} is no picture; made and face are for those", n.id));
    }
    let mut events: Vec<Value> = Vec::new();
    for n in &nodes {
        let old = others(n);
        // a time of its own: one file with a time far ahead does not move the others there
        let (date, recorded) = resources::after(&s, old.iter().chain([&n.id]));
        (ev["date"], ev["recorded"], ev["id"]) = (json!(date), json!(recorded), json!(n.id));
        let mut own = ev.clone();
        let parts = match c.preview {
            Some("") => parts::without(n),
            _ => previews.found.get(&n.id).filter(|(p, _)| p.still(ws)).and_then(|(p, of)| p.parts(n, of)),
        };
        if let Some(parts) = parts {
            own[parts::PARTS] = parts;
        }
        let other = |own: &Value, k: &str, v: &Value| own.get(k).or(n.fields.get(k)).unwrap_or(&Value::Null) != v;
        let hash = own.get("sha256").map_or_else(|| n.get_str("sha256"), value_str);
        // (of a new file it is noted above)
        if let Some(m) = c.made.filter(|_| c.replace_with.is_none()) {
            let note = if m.is_empty() { Value::Null } else { pictures::note_of_made(m, &hash) };
            if other(&own, pictures::MADE, &note) {
                own[pictures::MADE] = note;
            }
        }
        if let Some(f) = c.face {
            let note = if f.is_empty() { Value::Null } else { crate::faces::note_of(crate::faces::square(f, None)?, &hash) };
            if other(&own, crate::faces::FACE, &note) {
                own[crate::faces::FACE] = note;
            }
        }
        if only_notes && own == ev {
            continue;
        }
        events.push(own);
        for old in &old {
            events.push(json!({"date": date, "recorded": recorded, "op": "archive", "id": old, "reason": format!("{} was chosen", n.id)}));
        }
        before.extend(old);
    }
    if let Some((n, first)) = &previews.without {
        plan.says.insert("without_preview".into(), json!({"count": n, "first": first}));
    }
    if previews.left > 0 {
        plan.says.insert("left".into(), json!(previews.left));
        plan.says.insert("next".into(), json!("there was no time to look at all previews; the same call again goes on"));
    }
    if let Some(note) = &previews.git {
        plan.says.insert("git".into(), json!(note));
    }
    if events.is_empty() {
        let mut v = json!({"ok": true, "changed": [], "note": "nothing to change"});
        v.as_object_mut().expect("an object").extend(plan.says);
        return Ok(v);
    }
    let lines = |events: &[Value]| events.iter().map(|e| event_line(e.as_object().unwrap())).collect::<Vec<_>>();
    let text = lines(&events);
    events.iter_mut().for_each(|e| e["recorded"] = json!(""));
    add_timed_events(ws, &mut plan, &rc.registry, &text, &lines(&events).join("\n"))?;
    let gone: Vec<String> = nodes.iter().map(|n| n.get_str("path")).filter(|p| c.status.is_some() && !ws.is_file(p)).collect();
    if let Some(first) = gone.first() {
        plan.says.insert("note".into(), json!(format!("{} of the files are not on this computer, e.g. {first}", gone.len())));
    }
    if !before.is_empty() {
        plan.says.insert("archived".into(), json!(before));
    }
    finish(ws, cfg, plan, o, "resource_update", ids, None)
}

pub fn resource_delete(ws: &Workspace, id: &str, reason: &str, purge: bool, o: &Opts) -> Result<Value, String> {
    accept::op_on_all(ws, || delete_resource(ws, id, reason, purge, o))
}

fn delete_resource(ws: &Workspace, id: &str, reason: &str, purge: bool, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    let n = &s.graph.nodes[i];
    // what is purged would stay in the log of answered writes
    let mut plan = if purge { Plan::default() } else { records_plan() };
    // two PCs may have registered one path each: then the file is not only this one's
    let shared = parts::of_another(&s, rc, &n.id, &n.get_str("path")).map(|m| m.id.clone());
    let mut stays = None;
    let op = if purge && shared.is_none() { "purge" } else { "archive" };
    if purge {
        if n.get_str("mode") != "copy" {
            return Err("only copied resources can be purged; linked files belong to their owner".into());
        }
        if shared.is_none() {
            let path = n.get_str("path");
            // (it would be read into the memory for the undo)
            let len = Some(util::stamp(&ws.root.join(&path)).1).filter(|l| (MOST_REPLACED + 1..u64::MAX).contains(l));
            if let Some(len) = len {
                return Err(format!(
                    "{path} has {}, and purge deletes files of up to {}; nothing was written. Call again without purge, which takes it out of all lists and keeps the file; then a person can delete the file by hand",
                    util::size_text(len),
                    util::size_text(MOST_REPLACED)
                ));
            }
            plan.put(ws, &path, None)?;
            match parts::own_source(ws, &s, rc, n) {
                Ok(source) => {
                    if let Some(source) = source.filter(|p| ws.is_file(p)) {
                        plan.put(ws, &source, None)?;
                    }
                }
                Err(why) => stays = Some(why),
            }
        }
    }
    // without this one, those that only count as archived would be back
    let kind = rc.kinds.iter().find(|k| k.one_each() && k.name == n.get_str("kind"));
    let owner = s.graph.node(&n.get_str("owner_type"), &n.get_str("owner")).map(|i| &s.graph.nodes[i]);
    let more =
        kind.zip(owner).map(|(k, owner)| resources::archive_others(&s, rc, (k, k.place(&n.fields)), owner, std::slice::from_ref(&n.id))).unwrap_or_default();
    let more: Vec<String> = more.into_iter().filter(|m| n.get_str("status") == "active" && s.graph.set_aside.contains(m)).collect();
    let (date, recorded) = resources::after(&s, more.iter().chain([&n.id]));
    plan.volatile(recorded.clone());
    let mut line = |op: &str, id: &str, reason: &str| {
        let ev = json!({"date": date, "recorded": recorded, "op": op, "id": id, "reason": reason});
        add_event(ws, &mut plan, &rc.registry, &event_line(ev.as_object().unwrap()))
    };
    line(op, id, reason)?;
    for m in &more {
        line("archive", m, &format!("{id} was chosen later"))?;
    }
    let mut r = finish(ws, cfg, plan, o, if purge { "resource_delete:purge" } else { "resource_delete" }, vec![id.to_string()], None)?;
    if purge && r["ok"] == true && kind.is_some_and(|k| !k.single) {
        // (the small picture of an expression is named after the plain one)
        crate::faces::forget_set(&ws.root, cfg, &s.graph, owner);
    }
    if let Some(other) = shared.filter(|_| purge) {
        r["note"] = json!(format!("the file {} stays, because {other} uses it too; {id} is archived", n.get_str("path")));
    } else if let Some((preview, _)) = parts::preview_of(n).filter(|(p, _)| purge && ws.is_file(p)) {
        r["note"] = json!(format!("its preview {preview} stays: seogo did not make it"));
    } else if let Some(why) = stays {
        r["note"] = json!(why);
    }
    Ok(r)
}

pub fn resource_list(ws: &Workspace, owner: Option<&str>, kind: Option<&str>, status: Option<&str>) -> Result<Value, String> {
    resource_page(ws, owner, kind, status, 0..usize::MAX)
}

/// [`resource_list`], with nothing but null for those that are not on `page`:
/// only what an answer shows is looked for on the disk.
pub(crate) fn resource_page(
    ws: &Workspace,
    owner: Option<&str>,
    kind: Option<&str>,
    status: Option<&str>,
    page: std::ops::Range<usize>,
) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let owner_id = owner.map(|o| bundle::resolve(&s.graph, o, &[]).map(|i| s.graph.nodes[i].id.clone())).transpose()?;
    let status = status.unwrap_or("active");
    let pictures = pictures::Pictures::new(ws, &s, rc, 0);
    let mut out = Vec::new();
    for (_, n) in s.graph.of_type(&rc.node_type) {
        if owner_id.as_ref().is_some_and(|o| &n.get_str("owner") != o)
            || kind.is_some_and(|k| n.get_str("kind") != k)
            || (status != "all" && n.get_str("status") != status)
        {
            continue;
        }
        out.push(if page.contains(&out.len()) { resource_json(ws, n, &pictures, false) } else { Value::Null });
    }
    Ok(json!({"count": out.len(), "resources": out}))
}

/// What is said about a file that an answered write changes.
pub(crate) const NOT_YET: &str = "answered, but not in its file yet. It is safe: do not write it again. Before you open or edit the file by its path, \
                                  call workspace_flush (`seogo flush` where there is no such tool)";

fn resource_json(ws: &Workspace, n: &Node, pictures: &pictures::Pictures, verify: bool) -> Value {
    let mut v = json!({"id": n.id});
    for (k, x) in &n.fields {
        if !k.starts_with('_') {
            v[k] = x.clone();
        }
    }
    let abs = ws.root.join(n.get_str("path"));
    v["absolute_path"] = json!(util::slash_path(&abs));
    // the file of an answered write may not be there yet
    let waiting = ws.waiting().has(&n.get_str("path")).then(|| ws.read_file(&n.get_str("path")).ok().flatten());
    let here = waiting.as_ref().map_or_else(|| abs.is_file(), Option::is_some);
    v["exists"] = json!(here);
    if here && waiting.is_some() {
        v["note"] = json!(NOT_YET);
    }
    if !here {
        v["note"] = json!("missing on this computer (excluded from git or not synced yet; see `seogo doctor`)");
    }
    pictures.tell(n, &mut v, here);
    if verify {
        verify_hash(ws, n, &mut v);
    }
    v
}

/// Whether the file of a registered resource is still the one registered.
pub(crate) fn verify_hash(ws: &Workspace, n: &Node, v: &mut Value) {
    let abs = ws.root.join(n.get_str("path"));
    if ws.waiting().has(&n.get_str("path"))
        && let Ok(Some(t)) = ws.read_file(&n.get_str("path"))
    {
        v["hash_ok"] = json!(txn::sha256(&t) == n.get_str("sha256"));
        return;
    }
    // (one that was read lately and is still of that size and time is not read again)
    match resources::read_before(&abs).map_or_else(|| resources::read(&abs, u64::MAX), Ok) {
        Ok((h, ..)) => v["hash_ok"] = json!(h == n.get_str("sha256")),
        Err(e) if abs.is_file() => {
            v["hash_ok"] = Value::Null;
            v["hash_skipped"] = json!(e);
        }
        Err(_) => v["hash_ok"] = Value::Null,
    }
}

pub fn resource_get(ws: &Workspace, id: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    Ok(resource_json(ws, &s.graph.nodes[i], &pictures::Pictures::new(ws, &s, rc, rc.max_bytes), true))
}
