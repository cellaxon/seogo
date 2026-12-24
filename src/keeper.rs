//! `workspace_keeper`: hand the job of the keeper (`[persona] keeper`) to
//! another person. It is the only write to `seogo.toml`, and it changes this one
//! value: when anything else would come out different, nothing is written.
//!
//! Preview, confirmation, lock and audit log are those of every write. There is
//! no journal: one file is replaced by one rename, so there is nothing to roll
//! back, and recovery goes on refusing a journal that names the config.

use crate::accept;
use crate::config::Config;
use crate::store::Workspace;
use crate::txn::{self, FileChange, Plan};
use crate::write::{self, Go, Opts};
use crate::{bundle, persona, util};
use serde_json::{Value, json};

/// The tool, and its gate for `[permissions] confirm`.
pub const TOOL: &str = "workspace_keeper";

/// Make the person `id` the keeper. Nothing in their own files changes.
pub fn set(ws: &Workspace, id: &str, o: &Opts) -> Result<Value, String> {
    accept::op_on_all(ws, || set_once(ws, id, o))
}

fn set_once(ws: &Workspace, id: &str, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let (cfg, g) = (&s.cfg, &s.graph);
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let types = persona::types(cfg);
    if types.is_empty() {
        return Err("this workspace has no people ([persona] types)".into());
    }
    let i = bundle::resolve_exact(g, id, &types)?;
    let n = &g.nodes[i];
    if !persona::working(cfg, n) {
        return Err(format!("{} ({}) does not work now; bring them back first (node_resume, or node_restore for somebody who left)", n.label, n.id));
    }
    let who = |i: usize| json!({"id": g.nodes[i].id, "label": g.nodes[i].label});
    let before = match persona::keeper(cfg, g) {
        Some(Ok(i)) => who(i),
        Some(Err(_)) => json!({"id": cfg.persona.keeper}),
        None => Value::Null,
    };
    let keeper = json!({"before": before, "after": who(i)});
    if cfg.persona.keeper.as_deref() == Some(&n.id) {
        return Ok(crate::tools::said(ws, json!({"ok": true, "changed": [], "note": "nothing to change", "keeper": keeper}), false));
    }

    let by_hand = |why: &str| format!("{why}; change it by hand: `keeper = \"{}\"` in `[persona]` of {}", n.id, util::display_path(&ws.config_path));
    let rel = ws.config_path.strip_prefix(&ws.root).map_err(|_| by_hand("the config is outside the workspace"))?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    if let Some(p) = txn::listed(&rel, &cfg.write.protected) {
        return Err(by_hand(&format!("`[write] protected` names {p}")));
    }
    let old = Plan::read(&ws.root, &rel)?.ok_or_else(|| format!("{rel} is gone"))?;
    let text = std::str::from_utf8(&old).map_err(|_| by_hand(&format!("{rel} is not UTF-8")))?;
    let new = edit(text, &n.id).ok_or_else(|| by_hand("seogo cannot change this one value for sure"))?;
    toml::from_str::<Config>(&new).map_err(|e| e.to_string()).and_then(|c| c.validate()).map_err(|e| by_hand(&e))?;

    let mut plan = Plan::default();
    plan.files.push(FileChange { rel: rel.clone(), before: Some(old.clone()), after: Some(new.into_bytes()) });
    let targets = vec![format!("{}:{}", n.ty, n.id)];
    let approval = match write::confirmed(ws, cfg, &plan, o, TOOL, &targets, None)? {
        Go::Answer(mut preview) => {
            preview["keeper"] = keeper;
            return Ok(preview);
        }
        Go::Write { approval } => approval,
    };
    let loaded = accept::loaded().ok_or("a write runs inside accept::op")?;
    let alone = accept::alone(ws);
    let first = !accept::has_lock();
    if first {
        accept::hold(accept::writer_for(ws, &plan, alone)?);
        txn::recover_locked(&ws.root, &cfg.write.audit_log, &write::protected_paths(ws, cfg))?;
    }
    if Plan::read(&ws.root, &rel)?.as_ref() != Some(&old) {
        return Err(format!("conflict: {rel} changed since it was read; nothing written"));
    }
    // the person may have left meanwhile, here or by another program: plan again
    if first && ws.loaded().and_then(Result::ok).is_some_and(|s| !std::sync::Arc::ptr_eq(&s, &loaded)) {
        return Err(accept::newer());
    }
    let others = accept::others(ws)?;
    if !others.is_empty() {
        return Err(accept::changed(others));
    }
    let _change = change();
    txn::fault::run("keeper_checked");
    if accept::answered_since(ws) {
        return Err(accept::newer());
    }
    accept::begin()?;
    if let Some(code) = approval {
        crate::approval::take(&ws.root, &code, TOOL)?;
    }
    let changed = json!([{"path": rel, "before": txn::sha256(&old), "after": plan.files[0].after.as_deref().map(txn::sha256)}]);
    plan.replace_config(ws, &cfg.write.audit_log, o, &targets)?;
    ws.recheck();
    Ok(crate::tools::said(ws, json!({"ok": true, "changed": changed, "keeper": keeper}), false))
}

/// Held while the keeper changes, and while somebody leaves with a write that is
/// answered before it is saved: such a write takes no write lock.
pub(crate) fn change() -> std::sync::MutexGuard<'static, ()> {
    static CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    CHANGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The keeper as the config file says it now: a change of a moment ago may not
/// be loaded yet. None when the file cannot be read as a config.
pub(crate) fn on_disk(ws: &Workspace) -> Option<Option<String>> {
    let text = std::fs::read_to_string(&ws.config_path).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    Some(table.get("persona").and_then(|p| p.get("keeper")).and_then(|k| k.as_str()).map(String::from))
}

/// The config with another keeper, or None when a change of this one value
/// cannot be made for sure (`[persona]` written in another way, say).
/// Comments, order and line ends stay.
pub fn edit(text: &str, id: &str) -> Option<String> {
    let mut want: toml::Table = toml::from_str(text).ok()?;
    let table = want.entry("persona").or_insert_with(|| toml::Table::new().into()).as_table_mut()?;
    table.insert("keeper".into(), id.into());
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let value = toml::Value::from(id).to_string();

    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let is = |line: &str, pattern: &str| util::regex(pattern).is_ok_and(|r| r.is_match(line));
    let header = lines.iter().position(|l| is(l, r"^\s*\[\s*persona\s*\]\s*(#.*)?\s*$"));
    match header {
        Some(h) => {
            let next = lines[h + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |n| h + 1 + n);
            match (h + 1..next).find(|n| is(&lines[*n], r"^\s*keeper\s*=")) {
                Some(n) => {
                    let line = util::regex(r#"^(\s*keeper\s*=\s*)("[^"]*"|'[^']*')"#).ok()?;
                    let c = line.captures(&lines[n])?;
                    lines[n] = format!("{}{value}{}", &c[1], &lines[n][c[0].len()..]);
                }
                None => {
                    if !lines[h].ends_with('\n') {
                        lines[h].push_str(end);
                    }
                    lines.insert(h + 1, format!("keeper = {value}{end}"));
                }
            }
        }
        None => {
            if lines.last().is_some_and(|l| !l.ends_with('\n')) {
                lines.push(end.into());
            }
            lines.push(format!("{end}[persona]{end}keeper = {value}{end}"));
        }
    }
    let new = lines.concat();
    // the proof: everything else reads the same
    (toml::from_str::<toml::Table>(&new).ok()? == want).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::edit;

    #[test]
    fn only_the_value_changes() {
        let cases = [
            // a value, with its comment and line ends
            ("[persona] # people\r\nkeeper = '0001'  # who\r\ntypes = [\"p\"]\r\n", "[persona] # people\r\nkeeper = \"0002\"  # who\r\ntypes = [\"p\"]\r\n"),
            // none yet
            ("a = 1\n[persona]\ntypes = [\"p\"]\n[x]\nkeeper = \"y\"\n", "a = 1\n[persona]\nkeeper = \"0002\"\ntypes = [\"p\"]\n[x]\nkeeper = \"y\"\n"),
            ("a = 1\n[persona]", "a = 1\n[persona]\nkeeper = \"0002\"\n"),
            // no table yet
            ("[x]\na = 1", "[x]\na = 1\n\n[persona]\nkeeper = \"0002\"\n"),
        ];
        for (from, to) in cases {
            assert_eq!(edit(from, "0002").as_deref(), Some(to), "{from:?}");
        }
        assert_eq!(edit("", "a\"b").unwrap(), "\n[persona]\nkeeper = 'a\"b'\n");
    }

    #[test]
    fn what_is_not_certain_is_left_alone() {
        for text in [
            // the table written in other ways
            "persona = { types = [\"p\"] }\n",
            "persona.keeper = \"0001\"\n",
            // a text that only looks like the table
            "[settings]\ninstructions = '''\n[persona]\nkeeper = \"0001\"\n'''\n",
            // not a config
            "[persona\n",
        ] {
            assert_eq!(edit(text, "0002"), None, "{text}");
        }
    }
}
