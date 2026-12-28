//! Memory import (legacy Markdown), export/migrate between backends, review.

use crate::memory::{self, ACTIVE, ARCHIVED, Change, MemoryItem};
use crate::store::Workspace;
use crate::util;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// One parsed legacy entry.
#[derive(Debug, Clone)]
pub struct Legacy {
    pub text: String,
    pub date: String,
    pub tag: Option<String>,
    pub source: String,
}

pub struct Parsed {
    pub entries: Vec<Legacy>,
    pub skipped: usize,
    pub failed: Vec<Value>,
}

/// Parse a legacy memory file: `## Section` headings, `- ` bullets with
/// indented continuation lines. Title, blockquotes and blank lines are format.
pub fn parse_legacy(text: &str, rel: &str, doc_tag: Option<&str>, sections: &BTreeMap<String, String>, skip: &[Regex], dated: &Regex) -> Parsed {
    let text = util::normalize_newlines(text);
    let mut out = Parsed { entries: Vec::new(), skipped: 0, failed: Vec::new() };
    let mut section: Option<String> = None;
    let mut cur: Option<(usize, String)> = None;
    let flush = |cur: &mut Option<(usize, String)>, section: &Option<String>, out: &mut Parsed| {
        let Some((line, body)) = cur.take() else { return };
        let body = body.trim_end().to_string();
        if skip.iter().any(|r| r.is_match(&body)) {
            out.skipped += 1;
            return;
        }
        if body.contains("<!-- seogo") {
            out.failed.push(json!({"source": format!("{rel}:{line}"), "line": body, "why": "contains a seogo metadata comment"}));
            return;
        }
        let tag = section.as_ref().and_then(|s| sections.get(s).cloned()).or_else(|| doc_tag.map(String::from));
        let (date, text) = match dated.captures(&body) {
            Some(c) if c.get(1).is_some_and(|d| util::is_date(d.as_str())) => (c[1].to_string(), c.get(2).map(|m| m.as_str()).unwrap_or("").to_string()),
            _ => (String::new(), body.clone()),
        };
        if text.trim().is_empty() {
            out.failed.push(json!({"source": format!("{rel}:{line}"), "line": body, "why": "empty entry"}));
            return;
        }
        out.entries.push(Legacy { text, date, tag, source: format!("{rel}:{line}") });
    };
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        if let Some(h) = raw.strip_prefix("## ") {
            flush(&mut cur, &section, &mut out);
            section = Some(h.trim().to_string());
            continue;
        }
        if raw.starts_with("# ") || raw.starts_with('>') {
            flush(&mut cur, &section, &mut out);
            continue;
        }
        if let Some(b) = raw.strip_prefix("- ").or_else(|| raw.strip_prefix("* ")) {
            flush(&mut cur, &section, &mut out);
            cur = Some((n, b.to_string()));
            continue;
        }
        if raw.trim().is_empty() {
            flush(&mut cur, &section, &mut out);
            continue;
        }
        if (raw.starts_with("  ") || raw.starts_with('\t'))
            && let Some((_, body)) = cur.as_mut()
        {
            body.push('\n');
            body.push_str(raw.trim_start());
            continue;
        }
        flush(&mut cur, &section, &mut out);
        out.failed.push(json!({"source": format!("{rel}:{n}"), "line": raw, "why": "not a bullet entry"}));
    }
    flush(&mut cur, &section, &mut out);
    out
}

fn import_id(e: &Legacy) -> String {
    let day = if e.date.is_empty() { "00000000".to_string() } else { e.date.replace('-', "") };
    // 64 bits of SHA-256 over source and text: stable across runs (so a
    // second import skips what the first one added) and without collisions
    format!("m{day}-{}", &crate::txn::sha256(format!("{}\n{}", e.source, e.text).as_bytes())[..16])
}

/// Import legacy memory docs of every owner (or one owner/file) into the
/// configured store. Idempotent: entries already imported (same id) are skipped.
pub fn import(ws: &Workspace, owner: Option<&str>, file: Option<&str>, dry_run: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    let m = cfg.memory.as_ref().ok_or("no [memory] configured")?;
    let ic = &m.import;
    let skip: Vec<Regex> = ic.skip.iter().map(|s| Regex::new(s).map_err(|e| format!("import.skip: {e}"))).collect::<Result<_, _>>()?;
    let dated = Regex::new(&format!("(?s){}", ic.dated)).map_err(|e| format!("import.dated: {e}"))?;
    let snap = ws.snapshot()?;
    let g = &snap.graph;
    // (owner id, [(file, dated section)])
    type Targets = Vec<(String, Vec<(String, Option<String>)>)>;
    let mut targets: Targets = Vec::new();
    if let Some(f) = file {
        let o = owner.ok_or("--file needs --owner")?;
        let i = crate::bundle::resolve(g, o, &m.owner_types)?;
        targets.push((g.nodes[i].id.clone(), vec![(f.to_string(), None)]));
    } else {
        for (i, n) in g.nodes.iter().enumerate() {
            if !m.owner_types.contains(&n.ty) {
                continue;
            }
            if let Some(o) = owner {
                let want = crate::bundle::resolve(g, o, &m.owner_types)?;
                if want != i {
                    continue;
                }
            }
            let dir = n.get_str("_path");
            if dir.is_empty() {
                continue;
            }
            let split: Vec<(String, Option<String>)> =
                ic.split_docs.iter().filter(|d| ws.root.join(&dir).join(d).is_file()).map(|d| (format!("{dir}/{d}"), ic.doc_tags.get(d).cloned())).collect();
            let docs = if split.is_empty() { ic.docs.iter().map(|d| (format!("{dir}/{d}"), ic.doc_tags.get(d).cloned())).collect() } else { split };
            targets.push((n.id.clone(), docs));
        }
    }
    let svc = ws.memory()?.ok_or("no memory store")?;
    let _writer = if dry_run { None } else { Some(ws.write_lock()?) };
    let existing: HashMap<String, MemoryItem> = svc.backend.all()?.into_iter().map(|x| (x.id.clone(), x)).collect();
    let now = util::now_rfc3339();
    let mut per_owner = Vec::new();
    let mut failed = Vec::new();
    let (mut total_new, mut total_seen, mut total_skipped) = (0, 0, 0);
    for (oid, docs) in targets {
        let mut items = Vec::new();
        let mut placeholders = 0;
        let mut by_tag: BTreeMap<String, usize> = BTreeMap::new();
        let mut already = 0;
        for (rel, tag) in docs {
            let path = if Path::new(&rel).is_absolute() { Path::new(&rel).to_path_buf() } else { ws.root.join(&rel) };
            if !path.is_file() {
                continue;
            }
            let text = util::read_text(&path)?;
            let p = parse_legacy(&text, &rel, tag.as_deref(), &ic.sections, &skip, &dated);
            placeholders += p.skipped;
            failed.extend(p.failed);
            for e in p.entries {
                let id = import_id(&e);
                *by_tag.entry(e.tag.clone().unwrap_or_else(|| "-".into())).or_default() += 1;
                if existing.contains_key(&id) {
                    already += 1;
                    continue;
                }
                items.push(MemoryItem {
                    id,
                    owner: oid.clone(),
                    text: e.text,
                    tags: e.tag.into_iter().collect(),
                    date: e.date,
                    created: now.clone(),
                    updated: now.clone(),
                    status: ACTIVE.into(),
                    source: e.source,
                    reason: String::new(),
                    expires: String::new(),
                });
            }
        }
        total_new += items.len();
        total_seen += already;
        total_skipped += placeholders;
        per_owner.push(json!({"owner": oid, "new": items.len(), "already_imported": already, "placeholders": placeholders, "by_tag": by_tag}));
        if !dry_run && !items.is_empty() {
            if svc.read_only {
                return Err("memory store is read-only (memory.read_only = true)".into());
            }
            let changes: Vec<Change> = items.into_iter().map(Change::Insert).collect();
            if crate::private::is_owner(&svc.private, &oid) {
                failed.extend(crate::private::rules_in_place(ws, &cfg).map(Value::from));
            }
            svc.backend.apply(&oid, &changes)?;
        }
    }
    ws.invalidate();
    Ok(json!({
        "dry_run": dry_run,
        "store": format!("{}:{}", svc.backend.kind(), util::rel(&ws.root, svc.backend.location())),
        "owners": per_owner.len(),
        "new": total_new,
        "already_imported": total_seen,
        "placeholders_skipped": total_skipped,
        "per_owner": per_owner,
        "failed_lines": failed,
    }))
}

fn open_spec(spec: &str, protected: &[String], owner_type: Option<&str>) -> Result<(String, std::path::PathBuf, Box<dyn memory::Backend>), String> {
    let (k, p) = memory::parse_spec(spec)?;
    memory::guard_location(&p, protected)?;
    let b = memory::open_typed(&k, &p, "Active", "Archived", owner_type.map(String::from))?;
    Ok((k, p, b))
}

/// The workspace a store is in: the nearest folder above it with a config or
/// the state seogo keeps in a workspace. None for a store of its own.
fn workspace_of(store: &Path) -> Option<std::path::PathBuf> {
    let store = std::path::absolute(store).ok()?;
    let root = |p: &Path| p.ancestors().skip(1).find(|d| d.join("seogo.toml").is_file() || d.join(".seogo/local").is_dir()).map(Path::to_path_buf);
    // as named first: a folder of the workspace may be a link to another place
    root(&store).or_else(|| root(&store.canonicalize().ok()?)).and_then(|r| r.canonicalize().ok())
}

/// Copy every entry from one store to another, losslessly.
pub fn migrate(from: &str, to: &str, merge: bool, force: bool, dry_run: bool, protected: &[String]) -> Result<Value, String> {
    migrate_typed(from, to, merge, force, dry_run, protected, None)
}

/// Like [`migrate`]; Markdown entries are written with the owner as
/// `<owner_type>:<id>`, as the workspace writes them when its memory has one
/// owner type, so a round trip gives the same files byte for byte.
pub fn migrate_typed(from: &str, to: &str, merge: bool, force: bool, dry_run: bool, protected: &[String], owner_type: Option<&str>) -> Result<Value, String> {
    copy(from, to, How { merge, force, dry_run }, protected, owner_type, &|_| true)
}

struct How {
    merge: bool,
    force: bool,
    dry_run: bool,
}

/// `seogo export`: the store of the workspace into another one. Private entries are
/// left out and counted; with `private_only` they are all there is.
pub fn export(ws: &Workspace, to: &str, merge: bool, force: bool, dry_run: bool, private_only: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    let m = cfg.memory.as_ref().ok_or("no [memory] configured")?;
    let private = crate::private::owners(&cfg);
    if private_only && private.is_empty() {
        return Err("no owner has memory = \"private\" in seogo.toml".into());
    }
    let waits = crate::swap::go_on(&ws.root, std::time::Duration::ZERO);
    // a copy that is not whole looks like one that is
    if private_only && let Some(w) = waits {
        return Err(format!("nothing was exported: {w}"));
    }
    // after a clone or pull the entries may be in the exported files only
    if m.export_dir().is_some_and(|d| ws.root.join(d).is_dir()) {
        ws.memory()?;
    }
    let from = format!("{}:{}", m.backend, ws.root.join(&m.path).display());
    let owner_type = (m.owner_types.len() == 1).then(|| m.owner_types[0].as_str());
    let take = |i: &MemoryItem| crate::private::is_owner(&private, &i.owner) == private_only;
    let mut r = copy(&from, to, How { merge, force, dry_run }, &cfg.settings.protected_paths, owner_type, &take)?;
    if private_only && r["ok"] == true {
        r["note"] = json!("this copy is not encrypted; who can read it can read the entries");
    } else if let Some(n) = r["left_out"].as_u64() {
        r["note"] = json!(format!("{n} private entr(ies) are not in it; --private-only copies those alone"));
    }
    if !private_only && let Some(n) = crate::hidden::note(ws, &cfg) {
        r["note"] = json!(r["note"].as_str().map_or(n.clone(), |had| format!("{had}. {n}")));
    }
    Ok(r)
}

/// `take`: the entries of the source to copy.
fn copy(from: &str, to: &str, how: How, protected: &[String], owner_type: Option<&str>, take: &dyn Fn(&MemoryItem) -> bool) -> Result<Value, String> {
    let How { merge, force, dry_run } = how;
    if merge && force {
        return Err("--merge and --force are exclusive".into());
    }
    // the source must exist: a missing folder or file is not an empty store
    // (and opening a missing SQLite file would create it)
    let (sk, sp) = memory::parse_spec(from)?;
    let exists = match sk.as_str() {
        "markdown" => sp.is_dir(),
        _ => sp.is_file(),
    };
    if !exists {
        return Err(format!("source {from} does not exist; nothing changed"));
    }
    // a store of a workspace changes like its other files: one writer at a
    // time. Without this an entry added between reading and replacing was gone
    let _writer = match workspace_of(&memory::parse_spec(to)?.1) {
        Some(root) if !dry_run => {
            let held = crate::txn::write_lock(&root)?;
            crate::accept_place::none_wait(&root)?;
            Some(held)
        }
        _ => None,
    };
    let (fk, fp, src) = open_spec(from, protected, owner_type)?;
    let (tk, tp, dst) = open_spec(to, protected, owner_type)?;
    if fk == tk && fp == tp {
        return Err("source and target are the same store".into());
    }
    let _l1 = memory::exclusive_presence(&fk, &fp)?;
    let _l2 = memory::exclusive_presence(&tk, &tp)?;
    // a killed server may have answered entries that are not in the source yet.
    // No server has it now, so none is added after this
    if let Some(root) = workspace_of(&sp) {
        crate::accept_place::none_wait(&root)?;
    }
    // changes that a server answered and did not write before it was ended are
    // entries as well
    let left = |f: fn(&Path) -> Result<(), String>| -> Result<(), String> {
        for (_, path) in [(&fk, &fp), (&tk, &tp)].into_iter().filter(|(kind, _)| *kind == "sqlite") {
            f(path).map_err(|e| format!("changes of a server that ended early: {e}; nothing changed"))?;
        }
        Ok(())
    };
    left(memory::sqlite_mem::check_left)?;
    if !dry_run {
        left(memory::sqlite_mem::write_left)?;
    }
    let read = |b: &dyn memory::Backend| if dry_run && b.kind() == "sqlite" { b.accepted() } else { b.all_checked() };
    // every entry of both stores must read: a file that does not parse would
    // otherwise be left out and, on the target, deleted
    let (mut items, bad) = read(&*src)?;
    if !bad.is_empty() {
        return Err(format!("source {from} has entries that could not be read ({}); nothing changed", bad.join("; ")));
    }
    let mut ids = std::collections::HashSet::new();
    if let Some(m) = items.iter().find(|m| !ids.insert(m.id.as_str())) {
        return Err(format!("source {from} has the id {} more than once; nothing changed", m.id));
    }
    let all = items.len();
    items.retain(|m| take(m));
    let left_out = all - items.len();
    let (current, bad) = read(&*dst)?;
    if !bad.is_empty() {
        return Err(format!("target {to} has entries that could not be read ({}); nothing changed", bad.join("; ")));
    }
    // an entry that was deleted for good on this PC does not come back with a copy
    let fence = match workspace_of(&tp).or_else(|| workspace_of(&sp)).filter(|r| r.join("seogo.toml").is_file()) {
        Some(root) => crate::private::Fence::at(&root, &crate::config::Config::load_for(&root, &root.join("seogo.toml"))?, &tk, &tp),
        None => None,
    };
    // (nor with one that comes to the new store later)
    let there = if fence.is_some() { crate::private::gone_in(&fk, &fp)? } else { Default::default() };
    let taken = items.len();
    items.retain(|m| !there.contains(&m.id));
    // one that is alive in the target was not deleted there: with --merge it stays, and a person
    // decides. With --force it goes, but it is not in the list before it has gone
    let (alive, there): (std::collections::HashSet<_>, _) = there.into_iter().partition(|id| current.iter().any(|m| m.id == *id));
    let mut conflicts = Vec::new();
    let mut result: Vec<MemoryItem> = if current.is_empty() || force {
        items.clone()
    } else if merge {
        let mut map: BTreeMap<String, MemoryItem> = current.iter().map(|m| (m.id.clone(), m.clone())).collect();
        for m in &items {
            match map.get(&m.id) {
                Some(old) if old == m => {}
                Some(old) => {
                    let keep_new = m.updated > old.updated;
                    conflicts.push(
                        json!({"id": m.id, "kept": if keep_new { "source" } else { "target" }, "source_updated": m.updated, "target_updated": old.updated}),
                    );
                    if keep_new {
                        map.insert(m.id.clone(), m.clone());
                    }
                }
                None => {
                    map.insert(m.id.clone(), m.clone());
                }
            }
        }
        map.into_values().collect()
    } else {
        return Ok(json!({"ok": false, "error": format!("target {to} is not empty ({} entries); use --merge or --force", current.len())}));
    };
    let (gone, before) = (fence.as_ref().map(|f| f.gone()).transpose()?.unwrap_or_default(), result.len());
    result.retain(|m| !gone.contains(&m.id));
    let purged = taken - items.len() + before - result.len();
    let mut report = json!({
        "ok": true, "dry_run": dry_run, "from": from, "to": to,
        "source_entries": taken, "target_entries_before": current.len(), "target_entries_after": result.len(),
        "conflicts": conflicts,
    });
    if left_out > 0 {
        report["left_out"] = json!(left_out);
    }
    if purged > 0 {
        report["purged_before"] = json!(purged);
    }
    // (one that was deleted for good here too only had its file left, and that goes now)
    let still: std::collections::BTreeSet<_> = alive.difference(&gone).collect();
    if !force && !still.is_empty() {
        report["deleted_elsewhere"] = json!(still);
        report["next"] = json!(crate::private::STILL_HERE);
    }
    if dry_run {
        return Ok(report);
    }
    // a new folder of private entries must not be open to git
    for owner in result.iter().map(|m| m.owner.as_str()).collect::<std::collections::BTreeSet<_>>() {
        if let Some(fence) = &fence {
            fence.before_write(owner, result.iter().filter(|m| m.owner == owner).map(|m| m.id.as_str()))?;
        }
    }
    if let Some(fence) = &fence {
        fence.take_gone(&there)?;
    }
    crate::txn::fault::run("migrate_read");
    dst.replace_all(&result)?;
    // verify: every written entry reads back identical, and nothing else
    let verify = || -> Result<(), String> {
        let (all, problems) = dst.all_checked()?;
        let back: HashMap<String, String> = all.iter().map(|m| (m.id.clone(), m.digest())).collect();
        let bad = result.iter().filter(|m| back.get(&m.id) != Some(&m.digest())).count();
        if all.len() != result.len() || back.len() != result.len() || bad > 0 || !problems.is_empty() {
            return Err(format!(
                "verification failed: {} entries expected, {} read back, {bad} differ, {} unreadable",
                result.len(),
                all.len(),
                problems.len()
            ));
        }
        Ok(())
    };
    if let Err(e) = verify() {
        // put the target back as it was read (all of it read cleanly above)
        return Err(match dst.replace_all(&current) {
            Ok(()) => format!("{e}; the target was put back to its {} earlier entries", current.len()),
            Err(r) => format!("{e}; putting the target back also failed ({r})"),
        });
    }
    if let Some(fence) = fence.as_ref().filter(|_| force) {
        fence.take_gone(&alive).map_err(|e| format!("the entries are in {to}, but not which ones were deleted for good: {e}; run it again"))?;
    }
    let mut r = report;
    r["verified"] = json!(true);
    Ok(r)
}

/// Weekly review: what was added or archived recently, per owner, plus
/// cleanup candidates (expired, duplicates, very long entries).
pub fn review(ws: &Workspace, since: Option<&str>, days: i64) -> Result<Value, String> {
    let cfg = ws.config()?;
    let svc = ws.memory()?.ok_or("no memory store")?;
    let since = match since {
        Some(s) => s.to_string(),
        None => {
            let (y, m, d) = util::civil((util::now_secs() + cfg.settings.utc_offset_hours as i64 * 3600) / 86400 - days);
            format!("{y:04}-{m:02}-{d:02}")
        }
    };
    let today = util::today(cfg.settings.utc_offset_hours);
    let all = svc.backend.all()?;
    let mut private: BTreeMap<String, usize> = BTreeMap::new();
    let mut owners: BTreeMap<String, Value> = BTreeMap::new();
    let mut seen: HashMap<(String, String), String> = HashMap::new();
    let mut duplicates = Vec::new();
    let mut expired = Vec::new();
    for m in &all {
        let created_day = m.created.get(..10).unwrap_or("");
        let updated_day = m.updated.get(..10).unwrap_or("");
        if crate::private::is_owner(&svc.private, &m.owner) {
            // only that something happened
            if created_day >= since.as_str() || updated_day >= since.as_str() {
                *private.entry(m.owner.clone()).or_default() += 1;
            }
            continue;
        }
        let e = owners.entry(m.owner.clone()).or_insert_with(|| json!({"added": [], "archived": []}));
        if m.status == ACTIVE && created_day >= since.as_str() && !m.source.contains(".md:") {
            e["added"].as_array_mut().unwrap().push(json!({"id": m.id, "date": m.date, "tags": m.tags, "text": m.text}));
        }
        if m.status == ARCHIVED && updated_day >= since.as_str() {
            e["archived"].as_array_mut().unwrap().push(json!({"id": m.id, "reason": m.reason, "text": m.text}));
        }
        if m.status == ACTIVE {
            if !m.expires.is_empty() && m.expires.as_str() < today.as_str() {
                expired.push(json!({"id": m.id, "owner": m.owner, "expires": m.expires}));
            }
            let k = (m.owner.clone(), util::norm(&m.text));
            if let Some(first) = seen.get(&k) {
                duplicates.push(json!({"owner": m.owner, "ids": [first, m.id]}));
            } else {
                seen.insert(k, m.id.clone());
            }
        }
    }
    owners.retain(|_, v| !v["added"].as_array().unwrap().is_empty() || !v["archived"].as_array().unwrap().is_empty());
    let active = all.iter().filter(|m| m.status == ACTIVE).count();
    let mut v = json!({"since": since, "owners": owners, "expired": expired, "duplicates": duplicates, "total_active": active});
    if !private.is_empty() {
        v["private"] = json!(private);
    }
    Ok(v)
}
