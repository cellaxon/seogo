//! Write tools: persona (node) CRUD, resources, and `seogo commit`.

use crate::accept;
use crate::bundle;
use crate::config::{Config, EventWrite, EventsDef, FieldKind, SourceDef, TypeDef};
use crate::graph::Node;
use crate::perms::{self, Caller};
use crate::store::{Prepared, Snapshot, Workspace, Written};
use crate::txn::{self, Context, Plan};
use crate::util::{self, value_str};
use serde_json::{Map, Value, json};
use std::path::Path;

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

fn events_of(t: &TypeDef) -> Option<&EventsDef> {
    t.sources.iter().find_map(|s| match s {
        SourceDef::Events(e) => Some(&**e),
        _ => None,
    })
}

fn writable(cfg: &Config) -> Result<(), String> {
    if cfg.write.enabled { Ok(()) } else { Err("writes are disabled ([write] enabled = false)".into()) }
}

/// Protected paths of this workspace: `[write] protected` plus the config file.
pub fn protected_paths(ws: &Workspace, cfg: &Config) -> Vec<String> {
    let mut extra = cfg.write.protected.clone();
    if let Ok(r) = ws.config_path.strip_prefix(&ws.root) {
        extra.push(r.to_string_lossy().replace('\\', "/"));
    }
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
    let after = ws.with_files(base, plan.files.iter().map(|f| (f.rel.clone(), f.after.clone())).collect())?;
    no_new_errors(&base.graph.load_errors, &after)?;
    Ok(after)
}

/// Lines that could not be applied before this write (`known`) are not its
/// fault; a new one is.
fn no_new_errors(known: &[String], after: &Snapshot) -> Result<(), String> {
    let new: Vec<&str> = after.graph.load_errors.iter().filter(|e| !known.contains(e)).map(String::as_str).collect();
    if new.is_empty() { Ok(()) } else { Err(new.join("; ")) }
}

/// Get a plan ready to be written: take the write lock, make sure the plan was
/// made on the files as they are now, and check it.
fn prepare(ws: &Workspace, plan: &Plan, audit_log: &str, protected: &[String]) -> Result<Prepared, String> {
    let (Some(loaded), Some(base)) = (accept::loaded(), accept::base()) else { return Err("a write runs inside accept::op".into()) };
    crate::txn::fault::run("planned");
    let first = !accept::has_lock();
    if first {
        accept::hold(crate::calllog::phase("write.lock", || accept::writer(ws))?);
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
    let after = crate::calllog::phase("write.check", || check_plan(ws, &base, plan))
        .map_err(|e| accept::or_catch_up(format!("verification failed, nothing written: {e}")))?;
    Ok((loaded, after))
}

/// Run a plan: preview on dry run, confirmation gate, check, write.
pub fn finish(ws: &Workspace, cfg: &Config, plan: Plan, o: &Opts, gate: &str, targets: Vec<String>, notice: Option<String>) -> Result<Value, String> {
    let extra = protected_paths(ws, cfg);
    for f in plan.changed() {
        if let Some(p) = txn::protected(&f.rel, &extra) {
            return Err(format!("{} is inside protected path {p}", f.rel));
        }
    }
    // the plan must not rest on an old copy of a file it changes
    accept::current_as(ws, plan.files.iter().map(|f| (f.rel.clone(), f.before.clone())).collect())?;
    let mut preview = plan.preview();
    if let Some(n) = &notice {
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
                targets: targets.clone(),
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
        return Ok(preview);
    }
    if gated && o.confirm != Some(code.as_str()) {
        preview["confirmation_required"] = json!(if terminal {
            format!(
                "{gate} needs the owner's approval: show this dry run to the owner; the owner runs `seogo approve {code}` in a terminal; then call again with confirm=\"{code}\""
            )
        } else {
            format!("{gate} needs the owner's approval: show this dry run to the owner and, once approved, call again with confirm=\"{code}\"")
        });
        return Ok(preview);
    }
    // tests compare the check before the write with the one it replaced
    let old_check = txn::fault::hit("check_after_write");
    let prepared = if plan.changed().is_empty() || old_check { None } else { Some(prepare(ws, &plan, &cfg.write.audit_log, &extra)?) };
    accept::begin()?;
    if gated && terminal {
        crate::approval::take(&ws.root, &code, gate)?;
    }
    let ctx =
        Context { root: &ws.root, audit_log: &cfg.write.audit_log, actor: &o.caller.actor, room: &o.caller.room, tool: o.tool, targets, protected: &extra };
    let res = match prepared {
        Some(p) => {
            let r = crate::calllog::phase("write.files", || plan.apply_locked(&ctx, || Ok(())));
            match r {
                Ok(_) => {
                    let mut files = accept::others_found();
                    files.retain(|(p, _)| !plan.files.iter().any(|f| f.rel == *p));
                    files.extend(plan.files.into_iter().map(|f| (f.rel, f.after)));
                    ws.wrote(Written { files, ..Default::default() }, Some(p));
                    ws.seen_all(cfg);
                }
                Err(_) => ws.recheck(),
            }
            r?
        }
        None => {
            let known: Vec<String> = ws.snapshot().map(|s| s.graph.load_errors.clone()).unwrap_or_default();
            let r = plan.apply(&ctx, || {
                ws.recheck();
                no_new_errors(&known, &*ws.refresh()?.0?)
            });
            ws.recheck();
            r?
        }
    };
    let mut out = json!({"ok": true, "changed": res["changed"]});
    if let Some(n) = notice {
        out["notice"] = json!(n);
    }
    Ok(out)
}

fn today(cfg: &Config) -> String {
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

fn event(plan: &mut Plan, ev: &EventsDef, date: &str, op: &str, key: &str, fields: Map<String, Value>) -> Map<String, Value> {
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

/// Check the fields a caller wants to write into an event.
/// The op, key, order (date), status and folder fields and `_`-prefixed
/// fields belong to seogo and are never taken from the caller; values are
/// one-line scalars; a configured schema limits names and values.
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
        let Some(spec) = spec else { continue };
        if v.is_null() {
            continue;
        }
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
            let re = regex::Regex::new(p).map_err(|e| format!("fields.{k}.pattern: {e}"))?;
            if !re.is_match(&text) {
                return Err(format!("field {k} does not match {p}"));
            }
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
        plan.put(&ws.root, &format!("{folder}/{name}"), Some(text.as_bytes().to_vec()))?;
    }
    Ok(())
}

/// The event logs and the resource registry: which nodes there are and what
/// their fields say is decided on these files as they are now.
pub(crate) fn current_records(ws: &Workspace, cfg: &Config) -> Result<(), String> {
    let logs = cfg.types.iter().filter_map(events_of).map(|e| e.path.as_str());
    accept::current(ws, logs.chain(cfg.resources.as_ref().map(|r| r.registry.as_str())))
}

pub fn node_create(ws: &Workspace, ty: &str, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    accept::op(ws, || create(ws, ty, fields.clone(), docs.clone(), o))
}

fn create(ws: &Workspace, ty: &str, mut fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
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
            Some(width) => {
                let max = s.graph.of_type(ty).filter_map(|(_, n)| n.id.parse::<u64>().ok()).max().unwrap_or(0);
                format!("{:0width$}", max + 1)
            }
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
        if ws.root.join(&folder).exists() {
            return Err(format!("{folder} already exists"));
        }
    }
    let mut plan = Plan::default();
    if !given && w.id_width.is_none() {
        // a new ULID on every call
        plan.volatile(id.clone());
    }
    let date = effective_date(cfg, ev, o.date)?;
    let line = event_line(&event(&mut plan, ev, &date, &w.create, &id, fields.clone()));
    plan.append_line(&ws.root, &ev.path, &line)?;
    if !folder.is_empty() {
        let mut all_docs = Map::new();
        // template values: the new fields plus the type's derived fields
        let mut vals = fields.clone();
        for d in &t.derive {
            let re = regex::Regex::new(&d.pattern).map_err(|e| format!("derive {}: {e}", d.field))?;
            if let Some(v) = vals.get(&d.from).map(value_str)
                && let Some(c) = re.captures(&v)
            {
                let mut out = String::new();
                c.expand(&d.replace, &mut out);
                vals.insert(d.field.clone(), json!(out));
            }
        }
        if let Some(tpls) = cfg.write.templates.get(ty) {
            for (doc, tpl_path) in tpls {
                let tpl = util::read_text(&ws.root.join(tpl_path))?;
                let text = util::render_template(&tpl, |k| match k {
                    "id" => Some(id.clone()),
                    "date" => Some(today(cfg)),
                    _ => vals.get(k).map(value_str),
                });
                all_docs.insert(doc.clone(), json!(text));
            }
        }
        for (k, v) in docs {
            all_docs.insert(k, v);
        }
        doc_plan(ws, cfg, &mut plan, ty, &folder, &all_docs, true)?;
    }
    let mut r = finish(ws, cfg, plan, o, "node_create", vec![format!("{ty}:{id}")], cfg.write.notices.get(ty).cloned())?;
    r["id"] = json!(id);
    r["target"] = json!({"type": ty, "id": id});
    Ok(r)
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
    accept::op(ws, || lifecycle_once(ws, id, ty, which, change.clone(), o, gate))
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
    let (_, n) = existing(&s, id, ty)?;
    let t = type_def(cfg, &n.ty)?;
    let mut plan = Plan::default();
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
            check_event_fields(ev, w, &fields)?;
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
                plan.append_line(&ws.root, &ev.path, &line)?;
            }
        }
        None if o.date.is_some() => return Err(format!("type {} has no event log; date cannot be set", n.ty)),
        None if !fields.is_empty() || which != "update" => return Err(format!("type {} has no event log; only docs can be updated", n.ty)),
        None => {}
    }
    doc_plan(ws, cfg, &mut plan, &n.ty, &folder_of(n), &docs, false)?;
    if plan.changed().is_empty() {
        return Ok(json!({"ok": true, "changed": [], "note": "nothing to change", "target": bundle::target_json(n)}));
    }
    let mut r = finish(ws, cfg, plan, o, gate, vec![format!("{}:{}", n.ty, n.id)], cfg.write.notices.get(&n.ty).cloned())?;
    r["target"] = bundle::target_json(n);
    Ok(r)
}

/// Person fields and documents are refused like memories when they look
/// like a secret.
fn no_secrets(cfg: &Config, fields: &Map<String, Value>, docs: &Map<String, Value>) -> Result<(), String> {
    for v in fields.values().chain(docs.values()) {
        let text = match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        crate::tools::refuse_secrets(&text, &cfg.settings)?;
    }
    Ok(())
}

pub fn node_update(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    lifecycle(ws, id, ty, "update", (fields, docs), o, "node_update")
}

pub fn node_replace(ws: &Workspace, id: &str, ty: Option<&str>, fields: Map<String, Value>, docs: Map<String, Value>, o: &Opts) -> Result<Value, String> {
    accept::op(ws, || replace(ws, id, ty, fields.clone(), docs.clone(), o))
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
        return accept::op(ws, || {
            let s = ws.snapshot()?;
            let (_, n) = existing(&s, id, ty)?;
            if !s.cfg.write.purge.contains(&n.ty) {
                return Err(format!("purging {} is not allowed by configuration; nodes are archived instead", n.ty));
            }
            if events_of(type_def(&s.cfg, &n.ty)?).is_some() {
                return Err(format!("{} nodes come from an event log and are never purged; archive them instead", n.ty));
            }
            let mut plan = Plan::default();
            for d in &n.docs {
                if !d.path.is_empty() {
                    plan.put(&ws.root, &d.path, None)?;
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

// ------------------------------------------------------------------ resources

fn mime(path: &str) -> &'static str {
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
            return Err(format!("{src} is outside the workspace and every [resources] import_roots folder"));
        }
        canon
    } else {
        txn::safe_path(&ws.root, &src.replace('\\', "/"))?
    };
    // a file inside the workspace: never from a protected path
    let cfg = ws.config()?;
    if let Some(pp) = protected_on_disk(ws, &path, &protected_paths(ws, &cfg)) {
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
        return Err(format!("{src} is {} bytes, over [resources] max_bytes = {}", meta.len(), rc.max_bytes));
    }
    std::fs::read(&path).map_err(|e| format!("{src}: {e}"))
}

/// The protected path a file inside the workspace is in, checked on the
/// name as given and on its real name on disk (which resolves Windows short
/// names and case), or None.
fn protected_on_disk(ws: &Workspace, path: &Path, extra: &[String]) -> Option<String> {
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
    accept::op(ws, || register(ws, a, o))
}

fn register(ws: &Workspace, a: &RegisterArgs, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let kind = rc.kinds.iter().find(|k| k.name == a.kind).ok_or_else(|| format!("unknown resource kind {}", a.kind))?;
    let oi = bundle::resolve_exact(&s.graph, a.owner, &kind.owner_types)?;
    let owner = &s.graph.nodes[oi];
    let mut plan = Plan::default();
    let (rel, hash, bytes) = match kind.mode.as_str() {
        "link" => {
            let rel = a.path.ok_or("link resources need `path` (workspace-relative)")?;
            if let Some(p) = txn::protected(rel, &protected_paths(ws, cfg)) {
                return Err(format!("{rel} is inside protected path {p}"));
            }
            let p = txn::safe_path(&ws.root, rel)?;
            if let Some(pp) = protected_on_disk(ws, &p, &protected_paths(ws, cfg)) {
                return Err(format!("{rel} is inside protected path {pp}"));
            }
            if !std::fs::symlink_metadata(&p).map(|m| m.is_file()).unwrap_or(false) {
                return Err(format!("{rel} is not a regular file"));
            }
            let (hash, bytes) = txn::sha256_file(&p, rc.max_bytes)?;
            (rel.to_string(), hash, bytes)
        }
        "copy" => {
            let src = a.source.ok_or("copy resources need `source`")?;
            let data = read_import(ws, rc, src)?;
            let file = Path::new(src).file_name().map(|f| f.to_string_lossy().to_string()).ok_or("bad source")?;
            let tpl = kind.store.as_ref().ok_or("copy kind needs `store`")?;
            let rel = util::render_template(tpl, |k| if k == "file" { Some(file.clone()) } else { owner.get(k).map(|v| value_str(&v)) });
            if Plan::read(&ws.root, &rel)?.is_some() {
                return Err(format!("{rel} already exists"));
            }
            let (hash, bytes) = (txn::sha256(&data), data.len() as u64);
            plan.put(&ws.root, &rel, Some(data))?;
            (rel, hash, bytes)
        }
        m => return Err(format!("unknown resource mode {m}")),
    };
    if s.graph.of_type(&rc.node_type).any(|(_, n)| n.get_str("path") == rel && n.get_str("status") == "active") {
        return Err(format!("{rel} is already registered"));
    }
    let id = format!("r-{}", util::ulid());
    let recorded = util::now_rfc3339();
    plan.volatile(id.clone());
    plan.volatile(recorded.clone());
    let ev = json!({"date": today(cfg), "recorded": recorded, "op": "register", "id": id, "owner": owner.id, "owner_type": owner.ty, "kind": a.kind, "path": rel, "sha256": hash, "bytes": bytes, "mime": mime(&rel), "description": a.description, "mode": kind.mode});
    plan.append_line(&ws.root, &rc.registry, &event_line(ev.as_object().unwrap()))?;
    let mut r = finish(ws, cfg, plan, o, "resource_register", vec![id.clone()], None)?;
    r["id"] = json!(id);
    r["owner"] = bundle::target_json(owner);
    Ok(r)
}

pub fn resource_update(ws: &Workspace, id: &str, description: Option<&str>, replace_with: Option<&str>, o: &Opts) -> Result<Value, String> {
    accept::op(ws, || update_resource(ws, id, description, replace_with, o))
}

fn update_resource(ws: &Workspace, id: &str, description: Option<&str>, replace_with: Option<&str>, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    let n = &s.graph.nodes[i];
    let mut plan = Plan::default();
    let recorded = util::now_rfc3339();
    plan.volatile(recorded.clone());
    let mut ev = json!({"date": today(cfg), "recorded": recorded, "op": "update", "id": id});
    if let Some(d) = description {
        ev["description"] = json!(d);
    }
    if let Some(src) = replace_with {
        if n.get_str("mode") != "copy" {
            return Err("only copied resources can be replaced; linked files belong to their owner".into());
        }
        let data = read_import(ws, rc, src)?;
        plan.put(&ws.root, &n.get_str("path"), Some(data.clone()))?;
        ev["sha256"] = json!(txn::sha256(&data));
        ev["bytes"] = json!(data.len());
    }
    plan.append_line(&ws.root, &rc.registry, &event_line(ev.as_object().unwrap()))?;
    finish(ws, cfg, plan, o, "resource_update", vec![id.to_string()], None)
}

pub fn resource_delete(ws: &Workspace, id: &str, reason: &str, purge: bool, o: &Opts) -> Result<Value, String> {
    accept::op(ws, || delete_resource(ws, id, reason, purge, o))
}

fn delete_resource(ws: &Workspace, id: &str, reason: &str, purge: bool, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    writable(cfg)?;
    current_records(ws, cfg)?;
    let rc = cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    let n = &s.graph.nodes[i];
    let mut plan = Plan::default();
    let op = if purge { "purge" } else { "archive" };
    if purge {
        if n.get_str("mode") != "copy" {
            return Err("only copied resources can be purged; linked files belong to their owner".into());
        }
        plan.put(&ws.root, &n.get_str("path"), None)?;
    }
    let recorded = util::now_rfc3339();
    plan.volatile(recorded.clone());
    let ev = json!({"date": today(cfg), "recorded": recorded, "op": op, "id": id, "reason": reason});
    plan.append_line(&ws.root, &rc.registry, &event_line(ev.as_object().unwrap()))?;
    finish(ws, cfg, plan, o, if purge { "resource_delete:purge" } else { "resource_delete" }, vec![id.to_string()], None)
}

pub fn resource_list(ws: &Workspace, owner: Option<&str>, kind: Option<&str>, status: Option<&str>) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let owner_id = owner.map(|o| bundle::resolve(&s.graph, o, &[]).map(|i| s.graph.nodes[i].id.clone())).transpose()?;
    let status = status.unwrap_or("active");
    let mut out = Vec::new();
    for (_, n) in s.graph.of_type(&rc.node_type) {
        if owner_id.as_ref().is_some_and(|o| &n.get_str("owner") != o)
            || kind.is_some_and(|k| n.get_str("kind") != k)
            || (status != "all" && n.get_str("status") != status)
        {
            continue;
        }
        out.push(resource_json(ws, n, false));
    }
    Ok(json!({"count": out.len(), "resources": out}))
}

fn resource_json(ws: &Workspace, n: &Node, verify: bool) -> Value {
    let mut v = json!({"id": n.id});
    for (k, x) in &n.fields {
        if !k.starts_with('_') {
            v[k] = x.clone();
        }
    }
    let abs = ws.root.join(n.get_str("path"));
    v["absolute_path"] = json!(abs.to_string_lossy().replace('\\', "/"));
    v["exists"] = json!(abs.is_file());
    if !abs.is_file() {
        v["note"] = json!("missing on this PC (excluded from git or not synced yet; see `seogo doctor`)");
    }
    if verify {
        let max = ws.config().ok().and_then(|c| c.resources.as_ref().map(|r| r.max_bytes)).unwrap_or(u64::MAX);
        match txn::sha256_file(&abs, max) {
            Ok((h, _)) => v["hash_ok"] = json!(h == n.get_str("sha256")),
            Err(e) if abs.is_file() => {
                v["hash_ok"] = Value::Null;
                v["hash_skipped"] = json!(e);
            }
            Err(_) => v["hash_ok"] = Value::Null,
        }
    }
    v
}

pub fn resource_get(ws: &Workspace, id: &str) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let i = s.graph.node(&rc.node_type, id).ok_or_else(|| format!("resource {id} not found"))?;
    Ok(resource_json(ws, &s.graph.nodes[i], true))
}

// ------------------------------------------------------------------ commit

/// Longest a single git command may run.
pub const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Run git in the workspace with a time limit. Errors carry the exit code and stderr.
pub(crate) fn git_run(root: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<Vec<u8>, String> {
    git_input(root, args, env, None)
}

/// [`git_run`] with `input` on git's standard input.
fn git_input(root: &Path, args: &[&str], env: &[(&str, &Path)], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut cmd = std::process::Command::new("git");
    // the person's git settings must not change what seogo reads or writes
    let set: &[&str] = match args.first() {
        // no signature check between the lines; text is UTF-8
        Some(&"log") => &["-c", "log.showSignature=false", "-c", "i18n.logOutputEncoding=UTF-8"],
        Some(&"commit") => &["-c", "i18n.commitEncoding=UTF-8"],
        _ => &[],
    };
    cmd.args(set).args(args).current_dir(root);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = util::run_command_input(cmd, GIT_TIMEOUT, input.map(<[u8]>::to_vec)).map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if out.code != Some(0) {
        let code = out.code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
        return Err(format!("git {} failed (exit {code}): {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    git_env(root, args, &[])
}

pub(crate) fn git_env(root: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, String> {
    git_run(root, args, env).map(|b| String::from_utf8_lossy(&b).trim().to_string())
}

/// Whether content with this hash (None = no file) is what HEAD has for
/// `path`. Both forms count: the blob as stored and the file as `git
/// checkout` writes it. They differ under `core.autocrlf=true` (the Git for
/// Windows default) or other filters: a file seogo wrote with LF and
/// committed stays LF on disk while checkout would give CRLF, and both mean
/// "unchanged since HEAD" to git.
fn matches_head(root: &Path, path: &str, before: &Option<String>) -> bool {
    // `./`: relative to the workspace, also in a subfolder of the repository
    let spec = format!("HEAD:./{path}");
    let Ok(raw) = git_run(root, &["cat-file", "blob", &spec], &[]) else {
        return before.is_none();
    };
    let Some(b) = before else { return false };
    if &txn::sha256(&raw) == b {
        return true;
    }
    git_run(root, &["cat-file", "--filters", &spec], &[]).is_ok_and(|f| &txn::sha256(&f) == b)
}

/// Paths (workspace-relative) that `git status` reports as changed or untracked.
fn git_changed(root: &Path, paths: &[String]) -> Result<std::collections::HashSet<String>, String> {
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let mut out = std::collections::HashSet::new();
    for batch in batches(&paths.iter().map(String::as_str).collect::<Vec<_>>()) {
        let mut args = vec!["status", "--porcelain=v1", "-z", "--untracked-files=all", "--"];
        args.extend(batch);
        out.extend(status_paths(root, &args)?);
    }
    Ok(out)
}

/// Workspace-relative paths from `git status --porcelain=v1 -z` (the old
/// name of a rename or copy is skipped; a workspace in a subfolder of the
/// repository gets its own relative paths; paths outside it are dropped).
pub(crate) fn status_paths(root: &Path, args: &[&str]) -> Result<std::collections::HashSet<String>, String> {
    let mut out = std::collections::HashSet::new();
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let raw = git_run(root, args, &[])?;
    let text = String::from_utf8_lossy(&raw);
    let mut it = text.split('\0').filter(|s| !s.is_empty());
    while let Some(rec) = it.next() {
        if rec.len() < 4 {
            continue;
        }
        let (xy, p) = rec.split_at(3);
        if xy.starts_with('R') || xy.starts_with('C') {
            it.next(); // the old name
        }
        if let Some(rel) = p.strip_prefix(prefix.as_str()) {
            out.insert(rel.to_string());
        }
    }
    Ok(out)
}

/// The blob id git would store for `data` at `path` (with the clean
/// filters and line-ending rules of that path); None for a deletion. The
/// bytes go to git on standard input: no file is written.
pub(crate) fn expected_blob(root: &Path, path: &str, data: Option<&[u8]>) -> Result<Option<String>, String> {
    let Some(data) = data else { return Ok(None) };
    let out = git_input(root, &["hash-object", "--stdin", &format!("--path={path}")], &[], Some(data))?;
    Ok(Some(String::from_utf8_lossy(&out).trim().to_string()))
}

/// An index or tree entry: (mode, blob id). The mode counts too: a change of
/// only the mode (`git add --chmod=+x`) or a link in place of a file is a
/// different entry.
type Entry = (String, String);

/// Path lists that each fit on one command line (Windows allows 32767
/// characters); a first memory export can have thousands of files.
fn batches<'a>(paths: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut len = 0;
    for p in paths {
        // quoting can add a few characters
        let n = p.len() + 4;
        match out.last_mut() {
            Some(b) if len + n <= 20_000 => {
                b.push(p);
                len += n;
            }
            _ => {
                out.push(vec![p]);
                len = n;
            }
        }
    }
    out
}

/// [`expected_blob`] of many files. A long list goes to one git process,
/// which reads the files itself; each file is read again afterwards and must
/// still be the content that was checked.
fn expected_blobs(root: &Path, prefix: &str, files: &[(String, Option<Vec<u8>>)]) -> Result<std::collections::HashMap<String, Option<String>>, String> {
    let plain = |p: &str| !p.contains(['"', '\n', '\\']);
    if files.len() <= 16 || files.iter().any(|(p, d)| d.is_none() || !plain(p)) || !plain(prefix) {
        return files.iter().map(|(p, d)| Ok((p.clone(), expected_blob(root, p, d.as_deref())?))).collect();
    }
    // paths on standard input are read from the top of the repository
    let list: String = files.iter().map(|(p, _)| format!("{prefix}{p}\n")).collect();
    let out = git_input(root, &["hash-object", "--stdin-paths"], &[], Some(list.as_bytes()))?;
    let ids: Vec<String> = String::from_utf8_lossy(&out).lines().map(|l| l.trim().to_string()).collect();
    if ids.len() != files.len() {
        return Err(format!("git hash-object answered {} of {} files; nothing committed", ids.len(), files.len()));
    }
    let mut map = std::collections::HashMap::new();
    for ((p, data), id) in files.iter().zip(ids) {
        if std::fs::read(root.join(p)).ok() != *data {
            return Err(format!("{p} changed while it was being committed; nothing committed"));
        }
        map.insert(p.clone(), Some(id));
    }
    Ok(map)
}

/// path -> (mode, blob id) of the stage-0 entries of an index (the real one,
/// or the one in `env`), for workspace-relative paths.
fn index_blobs(root: &Path, paths: &[&str], env: &[(&str, &Path)]) -> Result<std::collections::HashMap<String, Entry>, String> {
    let mut raw = Vec::new();
    for b in batches(paths) {
        raw.extend(git_run(root, &[&["ls-files", "-s", "-z", "--"], b.as_slice()].concat(), env)?);
    }
    let mut out = std::collections::HashMap::new();
    for rec in String::from_utf8_lossy(&raw).split('\0').filter(|s| !s.is_empty()) {
        // "<mode> <sha> <stage>\t<path>"
        if let Some((meta, p)) = rec.split_once('\t') {
            let f: Vec<&str> = meta.split(' ').collect();
            if f.len() == 3 && f[2] == "0" {
                out.insert(p.to_string(), (f[0].to_string(), f[1].to_string()));
            }
        }
    }
    Ok(out)
}

/// path -> (mode, blob id) in a commit, for workspace-relative paths.
fn tree_blobs(root: &Path, commit: &str, paths: &[&str]) -> Result<std::collections::HashMap<String, Entry>, String> {
    let mut raw = Vec::new();
    for b in batches(paths) {
        raw.extend(git_run(root, &[&["ls-tree", "-z", commit, "--"], b.as_slice()].concat(), &[])?);
    }
    let mut out = std::collections::HashMap::new();
    for rec in String::from_utf8_lossy(&raw).split('\0').filter(|s| !s.is_empty()) {
        // "<mode> <type> <sha>\t<path>"
        if let Some((meta, p)) = rec.split_once('\t') {
            let f: Vec<&str> = meta.split(' ').collect();
            if f.len() == 3 && f[1] == "blob" {
                out.insert(p.to_string(), (f[0].to_string(), f[2].to_string()));
            }
        }
    }
    Ok(out)
}

/// What [`commit_paths`] did.
pub(crate) struct Committed {
    /// New short HEAD.
    pub head: String,
    /// Paths whose real index entry was left alone because someone staged
    /// something for them while the commit was built.
    pub index_kept: Vec<String>,
    /// Why the commit must not be pushed: a hook put more in it ([`crate::held`]).
    pub held: Option<String>,
}

/// Commit exactly these workspace-relative files with `msg`. Each file comes
/// with the content that was checked (None = deleted); the commit is built
/// in a temporary index (the HEAD seen at the start + these files) and is
/// made only if what git added is exactly that content and nothing else in
/// the whole repository differs from that HEAD (also outside a workspace in
/// a subfolder), so an edit between the check and `git add` is never
/// committed. The new commit must have that HEAD as its parent: if another
/// commit landed just before it, the branch is put back (compare-and-swap)
/// and nothing is committed; a commit that lands after it stays
/// ([`settle_own_commit`]: no one else's commit is ever taken off the
/// branch). Afterwards the real index follows the new HEAD only
/// for paths whose entry nobody changed in the meantime, checked and reset
/// while seogo holds git's index lock.
///
/// During a merge, rebase, cherry-pick or revert of a person nothing is
/// committed: `git commit` would make it the end of that.
pub(crate) fn commit_paths(root: &Path, files: &[(String, Option<Vec<u8>>)], msg: &str) -> Result<Committed, String> {
    not_busy(root)?;
    crate::held::settle(root, None)?;
    let local = txn::local_folder(root, &[], true)?;
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    let old_head = git(root, &["rev-parse", "HEAD"])?;
    // repository-relative names of these paths (the workspace may be a
    // subfolder of the repository)
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let expected = expected_blobs(root, &prefix, files)?;
    let before_index = index_blobs(root, &paths, &[])?;
    let index = local.join("commit-index");
    let _ = std::fs::remove_file(&index);
    // a full path: git reads a relative one from the top of the repository,
    // not from the workspace (and a \\?\ path breaks git on Windows)
    let index_env = std::path::PathBuf::from(util::display_path(&index));
    let env = [("GIT_INDEX_FILE", index_env.as_path())];
    let result = (|| {
        git_env(root, &["read-tree", &old_head], &env)?;
        txn::fault::run("commit_before_add");
        for b in batches(&paths) {
            git_env(root, &[&["add", "-A", "--"], b.as_slice()].concat(), &env)?;
        }
        let added = index_blobs(root, &paths, &env)?;
        for p in &paths {
            // a plain file (not a link or a submodule) with the checked content
            let got = added.get(*p).filter(|(mode, _)| mode == "100644" || mode == "100755").map(|(_, b)| b);
            if got != expected[*p].as_ref() || (got.is_none() && added.contains_key(*p)) {
                return Err(format!("{p} changed while it was being committed; nothing committed"));
            }
        }
        // nothing else changed: no path under these (a deleted file that
        // became a folder), no other path anywhere in the repository
        let wanted: std::collections::HashSet<&str> = paths.iter().copied().collect();
        if let Some(extra) = added.keys().find(|k| !wanted.contains(k.as_str())) {
            return Err(format!("{extra} appeared while the commit was built; nothing committed"));
        }
        let full: std::collections::HashSet<String> = paths.iter().map(|p| format!("{prefix}{p}")).collect();
        let raw = git_run(root, &["diff-index", "--cached", "--no-renames", "--name-only", "-z", &old_head], &env)?;
        if let Some(extra) = String::from_utf8_lossy(&raw).split('\0').find(|s| !s.is_empty() && !full.contains(*s)) {
            return Err(format!("{extra} (repository path) appeared while the commit was built; nothing committed"));
        }
        if git(root, &["rev-parse", "HEAD"])? != old_head {
            return Err("HEAD moved while the commit was built (another commit); nothing committed".into());
        }
        // the tree seogo's commit gets: how that commit is found afterwards
        let tree = git_env(root, &["write-tree"], &env)?;
        txn::fault::run("commit_before_commit");
        // the message goes on standard input: no file is written
        let action = crate::held::begin(root, &old_head, msg, full.into_iter().collect())?;
        let env = [env[0], ("GIT_REFLOG_ACTION", Path::new(&action))];
        txn::fault::run("commit_noted");
        not_busy(root).and_then(|()| git_input(root, &["commit", "-q", "-F", "-"], &env, Some(msg.as_bytes()))).inspect_err(|_| {
            if git(root, &["rev-parse", "HEAD"]).is_ok_and(|h| h == old_head) {
                let _ = crate::held::cancel(root);
            }
        })?;
        txn::fault::run("commit_after_commit");
        settle_own_commit(root, &old_head, &tree)
    })();
    let _ = std::fs::remove_file(&index);
    let ours = result?;
    let old_tree = tree_blobs(root, &old_head, &paths)?;
    let new_tree = tree_blobs(root, &ours, &paths)?;
    let index_kept = reset_index_locked(root, &local, &paths, |p, now| {
        // mode and blob: an index entry whose mode alone changed is kept
        now == before_index.get(p) && (now == old_tree.get(p) || now == new_tree.get(p))
    })?;
    // last: until then the note tells the next seogo that this one was stopped.
    // While it is not known what the commit holds, it stays and is looked at before a push
    let what = crate::held::finish(root, &ours).map_err(|e| format!("commit {ours} was made, but not checked: {e}"))?;
    let held = (!what.is_empty()).then(|| crate::held::advice(&ours, &what));
    Ok(Committed { head: git(root, &["rev-parse", "--short", &ours])?, index_kept, held })
}

/// After `git commit`: find seogo's own commit among the commits made since
/// `old_head` (on the first-parent line of HEAD) by its `tree`, and return
/// its id if it was built on `old_head`. Other commits are never taken off
/// the branch:
/// - seogo's commit on `old_head`, others on top of it: success.
/// - seogo's commit on another commit (one landed just before it, so it
///   would undo that one) and still the branch tip: the branch is put back
///   to that commit (compare-and-swap on the tip) and nothing is committed.
/// - the same, with more commits already on top of seogo's: the branch is
///   left as it is and the error says what to check.
fn settle_own_commit(root: &Path, old_head: &str, tree: &str) -> Result<String, String> {
    let range = format!("{old_head}..HEAD");
    let log = git(root, &["log", "--first-parent", "--format=%H %T %P", "-n", "1000", &range])?;
    // newest first: (commit, tree, first parent)
    let commits: Vec<(&str, &str, &str)> = log
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((f.next()?, f.next()?, f.next().unwrap_or("")))
        })
        .collect();
    // the oldest commit with that tree: a later empty commit on top of it has the same tree
    let found = commits.iter().rev().find(|(_, t, _)| *t == tree).copied().or_else(|| {
        // a hook changed what was committed: still ours if it is the only new commit, on old_head
        (commits.len() == 1 && commits[0].2 == old_head).then_some(commits[0])
    });
    let Some((ours, _, parent)) = found else {
        return Err(format!("seogo's commit was made but cannot be found on the branch since {old_head}; the branch was left as it is: check `git log`"));
    };
    if parent == old_head {
        return Ok(ours.to_string());
    }
    if commits[0].0 == ours {
        // built on another commit that landed first: it would undo that
        // one. Put the branch back, only if it still points at seogo's commit.
        git(root, &["update-ref", "-m", "seogo: undo a commit built on an older HEAD", "HEAD", parent, ours])
            .map_err(|e| format!("HEAD moved while the commit was built and seogo's commit {ours} could not be undone ({e}); check `git log`"))?;
        return Err("HEAD moved while the commit was built (another commit); nothing committed".into());
    }
    Err(format!(
        "HEAD moved while the commit was built: seogo's commit {ours} was made on {parent}, not on {old_head}, and may undo its changes; other commits are already on top, so the branch was left as it is. Check `git log` (`git revert {ours}` undoes seogo's commit)"
    ))
}

/// Let the real index follow HEAD (`git reset -- <path>`) for the paths
/// `nobody_changed` accepts, and return the others. The check and the reset
/// run on a copy of the index while seogo holds git's own `index.lock`, and
/// the copy then replaces the index, so a `git add` cannot slip in between
/// (it waits for or fails on the lock). If the lock is held by someone else
/// for long, every path is kept as it is.
fn reset_index_locked(root: &Path, local: &Path, paths: &[&str], nobody_changed: impl Fn(&str, Option<&Entry>) -> bool) -> Result<Vec<String>, String> {
    let real = root.join(git(root, &["rev-parse", "--git-path", "index"])?);
    let mut lock_name = real.clone().into_os_string();
    lock_name.push(".lock");
    let lock_path = std::path::PathBuf::from(lock_name);
    let start = std::time::Instant::now();
    let mut lock = loop {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(f) => break f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && start.elapsed() < std::time::Duration::from_secs(5) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(_) => return Ok(paths.iter().map(|p| p.to_string()).collect()),
        }
    };
    let copy = local.join("commit-index-real");
    let copy_env = std::path::PathBuf::from(util::display_path(&copy));
    let env = [("GIT_INDEX_FILE", copy_env.as_path())];
    // (kept paths, whether the copy was written to the lock file)
    let result = (|| -> Result<(Vec<String>, bool), String> {
        let _ = std::fs::remove_file(&copy);
        match std::fs::copy(&real, &copy) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", util::display_path(&real))),
        }
        txn::fault::run("index_locked");
        let now = index_blobs(root, paths, &env)?;
        let (reset, kept): (Vec<&str>, Vec<&str>) = paths.iter().partition(|p| nobody_changed(p, now.get(**p)));
        let kept = kept.into_iter().map(String::from).collect();
        if reset.is_empty() {
            return Ok((kept, false));
        }
        for b in batches(&reset) {
            git_env(root, &[&["reset", "-q", "--"], b.as_slice()].concat(), &env)?;
        }
        use std::io::Write as _;
        let data = std::fs::read(&copy).map_err(|e| format!("{}: {e}", util::display_path(&copy)))?;
        lock.write_all(&data).and_then(|_| lock.sync_all()).map_err(|e| format!("{}: {e}", util::display_path(&lock_path)))?;
        Ok((kept, true))
    })();
    drop(lock);
    let _ = std::fs::remove_file(&copy);
    // the lock file becomes the index (as git itself does); otherwise it goes.
    // On Windows another program reading the index can make the rename fail
    // for a moment, so it is retried (git does too). If it still fails, the
    // commit stands and the index is left as it was: every path is kept.
    let done = match result {
        Ok((kept, true)) => {
            let mut tries = 0;
            loop {
                let r = if txn::fault::hit("index_rename") { Err(std::io::Error::other("injected failure")) } else { std::fs::rename(&lock_path, &real) };
                match r {
                    Ok(()) => break Ok(kept),
                    Err(_) if tries < 20 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Err(_) => break Ok(paths.iter().map(|p| p.to_string()).collect()),
                }
            }
        }
        other => other.map(|(kept, _)| kept),
    };
    if std::fs::symlink_metadata(&lock_path).is_ok() {
        let _ = std::fs::remove_file(&lock_path);
    }
    done
}

/// Let the real index follow a commit whose seogo was stopped before it did
/// that: the entries of `paths` (repository paths) that still are what they
/// were in `from`, the HEAD before `commit`. Anything else was staged by a
/// person and stays. False = git's index was in use.
pub(crate) fn index_follows(root: &Path, from: &str, commit: &str, paths: &[String]) -> Result<bool, String> {
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let paths: Vec<&str> = paths.iter().filter_map(|p| p.strip_prefix(prefix.as_str())).collect();
    let (old, new, head) = (tree_blobs(root, from, &paths)?, tree_blobs(root, commit, &paths)?, tree_blobs(root, "HEAD", &paths)?);
    let index = index_blobs(root, &paths, &[])?;
    let behind: Vec<&str> =
        paths.into_iter().filter(|p| index.get(*p) == old.get(*p) && index.get(*p) != head.get(*p) && head.get(*p) == new.get(*p)).collect();
    if behind.is_empty() {
        return Ok(true);
    }
    let local = txn::local_folder(root, &[], true)?;
    Ok(reset_index_locked(root, &local, &behind, |p, now| now == old.get(p))?.is_empty())
}

/// Whether a staged index entry (that differs from HEAD) is exactly what
/// seogo wrote: for a deletion, no entry at all (`git add -A` of the
/// deletion); otherwise the expected blob with the mode HEAD has (100644
/// for a new file).
fn staged_as_written(index: Option<&Entry>, head: Option<&Entry>, want: Option<String>) -> bool {
    match (index, want) {
        (None, None) => true,
        (Some((mode, blob)), Some(want)) => *blob == want && Some(mode) == head.map(|(m, _)| m).or(Some(&"100644".to_string())),
        _ => false,
    }
}

fn commit_state_path(root: &Path) -> std::path::PathBuf {
    txn::local_dir(root).join("commit-state.json")
}

/// A note when the export folder `dir` is committed although `[commit] paths`
/// does not list it. None when it is listed, or git ignores it.
pub(crate) fn export_auto_included(root: &Path, cfg: &Config, dir: &str) -> Option<String> {
    let globs: Vec<regex::Regex> = cfg.commit.paths.iter().filter_map(|p| util::glob_regex(p).ok()).collect();
    let listed = globs.is_empty() || globs.iter().any(|g| g.is_match(&format!("{dir}/x/x.md")));
    (!listed && !export_ignored(root, dir)).then(|| {
        format!(
            "{dir}/ is committed although [commit] paths does not list it: it holds the memory entries; to keep them out of git, ignore /{dir}/ in .gitignore"
        )
    })
}

/// Whether git ignores new entry files in the export folder `dir`.
pub(crate) fn export_ignored(root: &Path, dir: &str) -> bool {
    git(root, &["check-ignore", "-q", "--no-index", &format!("{dir}/x/x.md")]).is_ok()
}

/// The entry files of a store whose own file is not committed.
#[derive(Default)]
struct MemoryFiles {
    /// Files to commit, with the content that was checked.
    files: Vec<(String, Option<Vec<u8>>)>,
    skipped: Vec<Value>,
    report: Option<Value>,
}

/// Export the memory store ([`crate::memory::export`]) and list the files
/// git does not have yet. A file is committed when it says exactly what the
/// store says, whoever wrote it: also one a crash left uncommitted.
fn export_memory(ws: &Workspace, cfg: &Config, dry_run: bool) -> Result<MemoryFiles, String> {
    let mut out = MemoryFiles::default();
    let Some(dir) = cfg.memory.as_ref().and_then(|m| m.export_dir()) else { return Ok(out) };
    // during a rebase the files belong to git
    if git_busy(&ws.root)?.is_some() || git(&ws.root, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        out.report = Some(json!({"note": "not exported: a merge or rebase is in progress, or no branch is checked out"}));
        return Ok(out);
    }
    let Some(svc) = ws.memory()? else { return Ok(out) };
    let Some(r) = svc.backend.export(dry_run)? else { return Ok(out) };
    let mut report = r.to_json();
    report["dir"] = json!(dir);
    if export_ignored(&ws.root, &dir) {
        report["ignored"] = json!(format!("git ignores {dir}/, so memory is not committed; change the ignore rule"));
    }
    // `[commit] paths` does not hold memory back; an ignore rule does
    if let Some(note) = export_auto_included(&ws.root, cfg, &dir) {
        report["auto_included"] = json!(note);
    }
    let mut changed: std::collections::BTreeSet<String> = git_changed(&ws.root, std::slice::from_ref(&dir))?.into_iter().collect();
    if dry_run {
        let written: Vec<String> = r.written.iter().map(|f| format!("{dir}/{f}")).collect();
        // git status leaves ignored files out by itself; these are not written
        // yet (git answers with an error when it ignores none)
        let ignored = git_input(&ws.root, &["check-ignore", "-z", "--stdin"], &[], Some(written.join("\0").as_bytes())).unwrap_or_default();
        let ignored = String::from_utf8_lossy(&ignored);
        let ignored: std::collections::HashSet<&str> = ignored.split('\0').collect();
        changed.extend(written.iter().filter(|f| !ignored.contains(f.as_str())).cloned());
    }
    for path in changed {
        let Some(want) = path.strip_prefix(&format!("{dir}/")).and_then(|f| r.current.get(f)) else { continue };
        let data = std::fs::read(ws.root.join(&path)).ok();
        let says = data.as_deref().and_then(crate::memory::export::Exported::digest_of);
        if dry_run || says.as_ref() == Some(want) {
            out.files.push((path, data));
        } else {
            out.skipped.push(json!({"path": path, "why": "changed by someone else after seogo wrote it"}));
        }
    }
    // HEAD can have the content already while git's index has something else:
    // `git status` names the file, but there is nothing to commit
    let paths: Vec<&str> = out.files.iter().map(|(p, _)| p.as_str()).collect();
    let (index, head) = (index_blobs(&ws.root, &paths, &[])?, tree_blobs(&ws.root, "HEAD", &paths).unwrap_or_default());
    let mut files = Vec::new();
    for (p, data) in std::mem::take(&mut out.files) {
        // in a dry run the new content is not written yet
        let later = dry_run && p.strip_prefix(&format!("{dir}/")).is_some_and(|f| r.written.iter().any(|w| w == f));
        let same = !later
            && match head.get(&p) {
                Some((_, blob)) if index.get(&p) != head.get(&p) => expected_blob(&ws.root, &p, data.as_deref())?.as_ref() == Some(blob),
                _ => false,
            };
        if !same {
            files.push((p, data));
        }
    }
    out.files = files;
    out.report = Some(report);
    Ok(out)
}

/// What a person has in progress in git, if anything.
pub(crate) fn git_busy(root: &Path) -> Result<Option<&'static str>, String> {
    let gd = root.join(git(root, &["rev-parse", "--git-dir"])?);
    let signs = [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        // between two commits of a cherry-pick or revert of several
        ("sequencer", "cherry-pick or revert"),
    ];
    Ok(signs.iter().find(|(f, _)| gd.join(f).exists()).map(|(_, what)| *what))
}

fn not_busy(root: &Path) -> Result<(), String> {
    git_busy(root)?.map_or(Ok(()), |what| Err(format!("a {what} is in progress; not committing")))
}

/// Files the last `seogo commit` left out because someone changed them:
/// path -> {why, first, last} (RFC 3339 times it was first and last left out).
pub fn commit_skipped(root: &Path) -> Map<String, Value> {
    std::fs::read_to_string(commit_state_path(root))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["skipped"].as_object().cloned())
        .unwrap_or_default()
}

/// A file seogo wrote since the last commit, by the audit log.
struct Noted {
    /// The content before seogo first wrote it.
    before: Option<String>,
    /// The content seogo last wrote.
    after: Option<String>,
    /// Someone changed it between two seogo writes.
    gap: bool,
    /// When seogo first wrote it.
    first: Option<String>,
}

/// The audit log since the last `seogo commit`.
struct SinceCommit {
    /// What that commit remembered.
    state: Value,
    /// Hash of the first line and number of entries of the whole log.
    first_sha: String,
    entries: usize,
    last_id: Option<String>,
    /// The entries since then, without writes that were rolled back.
    new: Vec<Value>,
    files: std::collections::BTreeMap<String, Noted>,
    notes: Vec<String>,
}

fn since_commit(ws: &Workspace, cfg: &Config) -> Result<SinceCommit, String> {
    // state from before the .seogo/local split is read once
    let state: Value = std::fs::read_to_string(commit_state_path(&ws.root))
        .or_else(|_| std::fs::read_to_string(ws.root.join(".seogo/commit-state.json")))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(json!({}));
    let text = crate::audit::text(&ws.root.join(&cfg.write.audit_log))?;
    let mut entries: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let first_sha = text.lines().next().map(|l| txn::sha256(l.as_bytes())).unwrap_or_default();
    let mut notes = Vec::new();
    let start = if let Some(id) = state["last_id"].as_str() {
        match entries.iter().position(|e| e["id"].as_str() == Some(id)) {
            Some(i) => i + 1,
            None => {
                notes.push("the audit log no longer has the last entry seen; reading it from the start".to_string());
                0
            }
        }
    } else if let Some(n) = state["last_line"].as_u64() {
        // older state: a line count
        if n as usize > entries.len() || state["first_line"].as_str().is_some_and(|f| f != first_sha) {
            notes.push("the audit log was replaced or rotated; reading it from the start".to_string());
            0
        } else {
            n as usize
        }
    } else {
        0
    };
    let (count, last_id) = (entries.len(), entries.last().and_then(|e| e["id"].as_str()).map(String::from));
    let mut new = entries.split_off(start.min(count));
    let rolled_back: std::collections::HashSet<String> =
        new.iter().filter(|e| e["rolled_back"] == true).filter_map(|e| e["txn"].as_str().map(String::from)).collect();
    // files a sync pulled are no writes of seogo
    new.retain(|e| e["rolled_back"] != true && e["pulled"].is_null() && !e["txn"].as_str().is_some_and(|t| rolled_back.contains(t)));
    let text_of = |v: &Value| v.as_str().map(String::from);
    let mut files = std::collections::BTreeMap::new();
    for (path, v) in state["pending"].as_object().into_iter().flatten() {
        let first = text_of(&state["skipped"][path]["first"]);
        files.insert(path.clone(), Noted { before: text_of(&v["before"]), after: text_of(&v["after"]), gap: v["gap"] == true, first });
    }
    for e in &new {
        for f in e["files"].as_array().into_iter().flatten() {
            let (before, after) = (text_of(&f["before"]), text_of(&f["after"]));
            match files.entry(value_str(&f["path"])) {
                std::collections::btree_map::Entry::Occupied(mut x) => {
                    let x: &mut Noted = x.get_mut();
                    // the next write must start from what the last one left
                    x.gap |= x.after != before;
                    x.after = after;
                }
                std::collections::btree_map::Entry::Vacant(x) => {
                    x.insert(Noted { before, after, gap: false, first: text_of(&e["time"]) });
                }
            }
        }
    }
    Ok(SinceCommit { state, first_sha, entries: count, last_id, new, files, notes })
}

/// See [`uncommitted`].
pub(crate) struct Uncommitted {
    /// Path -> when seogo first wrote it since the last commit (RFC 3339;
    /// None = not known).
    pub files: std::collections::BTreeMap<String, Option<String>>,
    /// Why there may be more files than that.
    pub note: Option<String>,
}

/// Files changed by seogo that are not committed yet. Changes nothing and
/// takes no lock.
pub(crate) fn uncommitted(ws: &Workspace) -> Result<Uncommitted, String> {
    let cfg = ws.config()?;
    let since = since_commit(ws, &cfg)?;
    let log = &cfg.write.audit_log;
    let note = if !ws.root.join(log).is_file() {
        Some(format!("there is no audit log ({log}) on this PC, so changes seogo made before are not counted; `git status` shows every change"))
    } else if !since.notes.is_empty() {
        Some(format!(
            "the audit log ({log}) was replaced since the last `seogo commit`, so changes seogo made before may not be counted; `git status` shows every change"
        ))
    } else {
        None
    };
    let noted = since.files;
    let globs: Vec<regex::Regex> = cfg.commit.paths.iter().filter_map(|p| util::glob_regex(p).ok()).collect();
    let candidates: Vec<String> = noted.keys().filter(|p| globs.is_empty() || globs.iter().any(|g| g.is_match(p))).cloned().collect();
    let changed = git_changed(&ws.root, &candidates)?;
    let mut out: std::collections::BTreeMap<String, Option<String>> =
        noted.into_iter().filter(|(p, _)| changed.contains(p)).map(|(p, n)| (p, n.first)).collect();
    // entries of a sqlite store, by the time in the entry itself
    let memory = export_memory(ws, &cfg, true)?.files;
    if !memory.is_empty() {
        let all = ws.memory()?.map(|s| s.backend.all()).transpose()?.unwrap_or_default();
        let at: std::collections::HashMap<&str, &str> = all.iter().map(|m| (m.id.as_str(), m.updated.as_str())).collect();
        out.extend(memory.into_iter().map(|(p, _)| {
            let id = p.rsplit('/').next().and_then(|f| f.strip_suffix(".md")).unwrap_or_default();
            let when = at.get(id).filter(|t| !t.is_empty()).map(|t| t.to_string());
            (p, when)
        }));
    }
    Ok(Uncommitted { files: out, note })
}

/// Commit the files seogo changed since the last `seogo commit`.
///
/// Candidates come from the audit log after the last entry the previous run
/// saw (remembered by entry id). A file is committed only if git reports it
/// as changed, it still has the content seogo wrote and, before seogo first
/// wrote it, it matched HEAD (so a person's uncommitted edits are never swept
/// in). Skipped files are remembered and retried on later runs until they are
/// committed or someone commits or reverts them. The commit is built in a
/// temporary index: the real index is never touched on failure. Every git
/// command has a time limit; errors carry git's exit code and stderr.
pub fn commit(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    // first everything accepted is saved, then it is exported and committed
    let waiting = if dry_run { Vec::new() } else { ws.save_waiting_writes()? };
    let _lock = txn::write_lock(&ws.root)?;
    commit_held(ws, &cfg, dry_run, waiting)
}

/// [`commit`] for a caller that has the writer lock. `waiting` are notes about
/// accepted writes that are not in the files; saving those takes other locks
/// that come before this one.
pub(crate) fn commit_held(ws: &Workspace, cfg: &Config, dry_run: bool, waiting: Vec<String>) -> Result<Value, String> {
    // a write a crash left half done is rolled back before anything is
    // committed; one that could not be rolled back needs a person
    let recovered = if dry_run { Vec::new() } else { txn::recover_locked(&ws.root, &cfg.write.audit_log, &protected_paths(ws, cfg))? };
    // a finished write whose folder is still there blocks nothing (also in a
    // dry run, which does not clean it up)
    let left: Vec<String> =
        txn::leftover_status(&ws.root, &protected_paths(ws, cfg)).into_iter().filter(|(_, s)| *s != txn::Leftover::CleanupPending).map(|(d, _)| d).collect();
    if !left.is_empty() {
        return Ok(json!({
            "ok": false,
            "error": format!("an interrupted write is not finished ({}); not committing. Compare the backups with the current files (`seogo check` lists them), then delete the folder", left.join(", ")),
            "recovered": recovered,
        }));
    }
    let in_git = git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    // a commit whose seogo was stopped: first, because git's index may still lack it
    if in_git && !dry_run && git_busy(&ws.root)?.is_none() {
        crate::held::settle(&ws.root, None)?;
    }
    let state_path = commit_state_path(&ws.root);
    let since = since_commit(ws, cfg)?;
    let (state, new, latest) = (&since.state, &since.new, &since.files);
    let mut notes: Vec<String> = recovered.iter().map(|r| format!("recovered an interrupted write: {r}")).collect();
    notes.extend(waiting);
    notes.extend(since.notes.iter().cloned());
    let globs: Vec<regex::Regex> = cfg.commit.paths.iter().filter_map(|p| util::glob_regex(p).ok()).collect();
    let mut summary: Vec<String> = new
        .iter()
        .map(|e| {
            format!(
                "- {} {} {} {} {}",
                e["time"].as_str().unwrap_or(""),
                e["actor"].as_str().unwrap_or(""),
                e["room"].as_str().unwrap_or(""),
                e["tool"].as_str().unwrap_or(""),
                e["targets"].as_array().map(|a| a.iter().map(value_str).collect::<Vec<_>>().join(",")).unwrap_or_default()
            )
        })
        .collect();
    let memory = if in_git { export_memory(ws, cfg, dry_run) } else { Ok(MemoryFiles::default()) };
    let memory = match memory {
        Ok(m) => m,
        // never a commit that silently leaves memory behind
        Err(e) => {
            let error = format!("the memory store could not be exported ({e}); nothing committed");
            return Ok(json!({"ok": false, "dry_run": dry_run, "error": error, "memory_export": {"error": e}}));
        }
    };
    let candidates: Vec<String> = latest.keys().filter(|p| globs.is_empty() || globs.iter().any(|g| g.is_match(p))).cloned().collect();
    let changed = if in_git { git_changed(&ws.root, &candidates)? } else { Default::default() };
    let mut include = Vec::new();
    let mut skipped = Vec::new();
    let mut pending = Map::new();
    let staged_before = if in_git && !candidates.is_empty() {
        let paths: Vec<&str> = candidates.iter().map(String::as_str).collect();
        Some((index_blobs(&ws.root, &paths, &[])?, tree_blobs(&ws.root, "HEAD", &paths).unwrap_or_default()))
    } else {
        None
    };
    for (path, Noted { before, after, gap, .. }) in latest {
        if !candidates.contains(path) {
            skipped.push(json!({"path": path, "why": "not in commit.paths"}));
            continue;
        }
        if in_git && !changed.contains(path) {
            // already committed, reverted, or ignored by git: nothing to do
            continue;
        }
        let data = match std::fs::read(ws.root.join(path)) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{path}: {e}")),
        };
        let now = data.as_ref().map(|d| txn::sha256(d));
        let why = if *gap {
            Some("changed by someone else between two seogo writes")
        } else if &now != after {
            Some("changed by someone else after seogo wrote it")
        } else if in_git && !matches_head(&ws.root, path, before) {
            Some("had uncommitted changes before seogo wrote it")
        } else if let Some((index, head)) = &staged_before
            && index.get(path) != head.get(path)
            && !staged_as_written(index.get(path), head.get(path), expected_blob(&ws.root, path, data.as_deref())?)
        {
            Some("other content is staged for it in the index")
        } else {
            None
        };
        match why {
            Some(w) => {
                skipped.push(json!({"path": path, "why": w}));
                // keep trying while the difference is still uncommitted
                pending.insert(path.clone(), json!({"before": before, "after": after, "gap": gap}));
            }
            None => include.push((path.clone(), data)),
        }
    }
    // the exported entry files: compared with the store, not the audit log
    skipped.extend(memory.skipped);
    if !memory.files.is_empty() {
        summary.push(format!("- memory: {} exported entry file(s)", memory.files.len()));
        include.extend(memory.files);
    }
    let day = util::today(cfg.settings.utc_offset_hours);
    let mut msg = format!("seogo: {day} changes ({} audit entries, {} files)\n\n{}\n", new.len(), include.len(), summary.join("\n"));
    if !cfg.commit.trailer.is_empty() {
        msg.push('\n');
        msg.push_str(&cfg.commit.trailer.join("\n"));
        msg.push('\n');
    }
    let include_paths: Vec<&String> = include.iter().map(|(p, _)| p).collect();
    let mut report = json!({"ok": true, "dry_run": dry_run, "files": include_paths, "skipped": skipped, "message": msg, "pushed": false});
    if !notes.is_empty() {
        report["notes"] = json!(notes);
    }
    if let Some(m) = memory.report {
        report["memory_export"] = m;
    }
    if dry_run {
        return Ok(report);
    }
    // files left out because someone changed them, with when that was first
    // and last seen (`seogo doctor` shows them); a file leaves the list once
    // it is committed or its change is committed or reverted
    let now = util::now_rfc3339();
    let mut held = Map::new();
    for s in &skipped {
        let path = value_str(&s["path"]);
        if !pending.contains_key(&path) {
            continue;
        }
        let first = state["skipped"][&path]["first"].as_str().map(String::from).unwrap_or_else(|| now.clone());
        held.insert(path, json!({"why": s["why"], "first": first, "last": now}));
    }
    let save_state = |head: Option<&str>| -> Result<(), String> {
        // entries without an id (older logs) fall back to a line count
        let mut st = match &since.last_id {
            Some(id) => json!({"last_id": id, "pending": pending, "commit": head}),
            None => json!({"last_line": since.entries, "first_line": since.first_sha, "pending": pending, "commit": head}),
        };
        if !held.is_empty() {
            st["skipped"] = json!(held);
        }
        txn::local_folder(&ws.root, &[], true)?;
        util::replace_file(&state_path, st.to_string().as_bytes())?;
        let _ = std::fs::remove_file(ws.root.join(".seogo/commit-state.json"));
        Ok(())
    };
    if include.is_empty() {
        save_state(None)?;
        return Ok(report);
    }
    if let Err(e) = not_busy(&ws.root) {
        return Ok(json!({"ok": false, "error": e}));
    }
    if git(&ws.root, &["rev-parse", "--abbrev-ref", "HEAD"])? == "HEAD" {
        return Ok(json!({"ok": false, "error": "detached HEAD; not committing"}));
    }
    let done = commit_paths(&ws.root, &include, &msg)?;
    save_state(Some(&done.head))?;
    report["commit"] = json!(done.head);
    if !done.index_kept.is_empty() {
        report["index_kept"] = json!(done.index_kept);
    }
    if let Some(why) = done.held {
        report["ok"] = json!(false);
        report["error"] = json!(why);
    }
    Ok(report)
}
