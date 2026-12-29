//! Permissions: roles, room grants with room tokens, confirmation gates.
//!
//! The MCP request does not say which chat it came from, so write tools take
//! `room` and `room_token` arguments. A room listed in `[[permissions.rooms]]`
//! gets its role only when the token matches the one stored outside the
//! workspace (`room_tokens_file`). Everything else uses `default_role`.
//! This prevents mistakes and false claims; it is not a security boundary
//! against code running as the same OS user.

use crate::config::Config;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct Caller {
    pub role: String,
    pub room: String,
    pub actor: String,
}

pub struct Request<'a> {
    pub group: &'a str,
    pub node_type: Option<&'a str>,
    pub room: Option<&'a str>,
    pub room_token: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub write: bool,
}

/// Expand %APPDATA%, %LOCALAPPDATA%, %USERPROFILE%, $HOME and ~ in a path.
pub fn expand(path: &str) -> String {
    let mut p = path.to_string();
    for var in ["APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "XDG_CONFIG_HOME"] {
        let val = std::env::var(var).ok().or_else(|| match var {
            "APPDATA" | "LOCALAPPDATA" => std::env::var("XDG_CONFIG_HOME").ok().or_else(|| std::env::var("HOME").ok().map(|h| format!("{h}/.config"))),
            "USERPROFILE" => std::env::var("HOME").ok(),
            _ => None,
        });
        if let Some(v) = val {
            p = p.replace(&format!("%{var}%"), &v).replace(&format!("${var}"), &v);
        }
    }
    if let Some(rest) = p.strip_prefix("~/")
        && let Ok(h) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
    {
        p = format!("{h}/{rest}");
    }
    p
}

/// The room token file (token -> room), read by the same rules for issuing
/// and for checking a caller: the file must not be a link and every key
/// must be a [`valid_token`]. A file that breaks these rules is refused as a
/// whole; the error names the file and the line, never its text (it holds
/// secrets).
pub fn room_tokens(cfg: &Config) -> Result<BTreeMap<String, String>, String> {
    let Some(f) = &cfg.permissions.room_tokens_file else { return Ok(BTreeMap::new()) };
    let path = expand(f);
    refuse_link(std::path::Path::new(&path))?;
    let text = match std::fs::read(&path) {
        Ok(b) => String::from_utf8(b).map_err(|_| format!("{path}: not UTF-8; fix the room token file by hand"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("{path}: {e}")),
    };
    let map = toml::from_str::<BTreeMap<String, String>>(&text).map_err(|e| {
        let line = e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        format!("{path}: not a valid room token file{}; fix it by hand", line.map(|l| format!(" (line {l})")).unwrap_or_default())
    })?;
    let bad = map.keys().filter(|t| !valid_token(t)).count();
    if bad > 0 {
        return Err(format!(
            "{path}: {bad} entr{} not a valid token (16 to 256 letters, digits, - or _); fix the room token file by hand",
            if bad == 1 { "y is" } else { "ies are" }
        ));
    }
    Ok(map)
}

/// A token seogo accepts anywhere (server, room, client files): one line of
/// 16 to 256 ASCII letters, digits, `-` or `_`, so it is safe in a URL path.
pub fn valid_token(t: &str) -> bool {
    (16..=256).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Refuse a secret path that is a symlink or junction.
pub fn refuse_link(path: &std::path::Path) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{}: secret files must not be links", path.display()));
    }
    Ok(())
}

/// Create (or return) the token of a room in the room token file. Issuing
/// takes a lock next to the file, so two issuers never drop each other's
/// token.
pub fn issue_room_token(cfg: &Config, room: &str) -> Result<String, String> {
    let f = cfg.permissions.room_tokens_file.as_ref().ok_or("permissions.room_tokens_file is not set")?;
    let path = expand(f);
    refuse_link(std::path::Path::new(&path))?;
    let _lock = crate::txn::lock_file(std::path::Path::new(&format!("{path}.lock")), crate::txn::LOCK_TIMEOUT)?;
    let mut map = room_tokens(cfg)?;
    if let Some((t, _)) = map.iter().find(|(_, r)| r.as_str() == room) {
        return Ok(t.clone());
    }
    let token = crate::server::random_token();
    map.insert(token.clone(), room.to_string());
    write_private(std::path::Path::new(&path), toml::to_string(&map).map_err(|e| e.to_string())?.as_bytes())?;
    Ok(token)
}

/// Write a secret file readable only by its owner (0600 on Unix; per-user
/// folders such as %APPDATA% are already private on Windows). The new
/// content goes to a temporary file that replaces the old one in one rename,
/// so a reader never sees a half-written token.
pub fn write_private(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    refuse_link(path)?;
    let tmp = private_tmp(path);
    write_private_at(&tmp, data).and_then(|_| std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Replace a file of the user that may hold secrets, with its rights as they were: the new one is
/// readable by its owner alone until it has them, and has them before it takes the name.
pub fn replace_as_it_was(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    let tmp = private_tmp(path);
    let rest = || {
        let f = std::fs::OpenOptions::new().write(true).open(&tmp)?;
        #[cfg(unix)]
        if let Ok(m) = std::fs::metadata(path) {
            f.set_permissions(m.permissions())?;
        }
        crate::calllog::disk_sync(|| f.sync_all())?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    write_private_at(&tmp, data).and_then(|_| rest().map_err(|e| format!("{}: {e}", path.display()))).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Create a secret file only if it does not exist yet (written in full to a
/// temporary file, then linked into place, which fails if the name exists).
/// Returns false when the file already existed.
pub fn create_private(path: &std::path::Path, data: &[u8]) -> Result<bool, String> {
    refuse_link(path)?;
    let tmp = private_tmp(path);
    write_private_at(&tmp, data)?;
    let r = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match r {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// A temporary name next to `path` that no one else uses.
fn private_tmp(path: &std::path::Path) -> std::path::PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.seogo-tmp", &crate::server::random_token()[..16]))
}

fn write_private_at(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    crate::txn::fault::run("private_file");
    // a fresh name every time: never opens (or truncates) an existing file
    let mut o = std::fs::OpenOptions::new();
    o.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    f.write_all(data).map_err(|e| format!("{}: {e}", path.display()))
}

/// Compare secrets without an early exit on the first differing byte.
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn authorize(cfg: &Config, r: &Request) -> Result<Caller, String> {
    let p = &cfg.permissions;
    let room = r.room.unwrap_or("").trim().to_string();
    if r.write && p.require_room && room.is_empty() {
        return Err("write tools need `room` (the chat room name)".into());
    }
    if r.write && r.group == WORKSPACE && !p.rooms.is_empty() && (r.room_token.is_none() || !p.rooms.iter().any(|g| g.room == room)) {
        return Err("workspace tools need the room_token of a room in `[[permissions.rooms]]`".into());
    }
    let mut role = p.default_role.clone();
    if let Some(grant) = p.rooms.iter().find(|g| g.room == room) {
        let tokens = room_tokens(cfg)?;
        match r.room_token {
            Some(t) if tokens.get(t).is_some_and(|x| x == &room) => role = grant.role.clone(),
            Some(_) => return Err(format!("room token does not match room {room}")),
            None if r.write && !grant.token_optional.iter().any(|g| g == r.group) => {
                return Err(format!("room {room} must send its room_token for this tool"));
            }
            None => {}
        }
    }
    let def = p.roles.iter().find(|x| x.name == role);
    let allowed = match def {
        Some(d) => {
            // `types` limits what a role may write; reads see every type
            d.groups.iter().any(|g| g == r.group)
                && (!r.write || r.node_type.is_none() || d.types.is_empty() || d.types.iter().any(|t| Some(t.as_str()) == r.node_type))
        }
        // no roles configured: reads only
        None => r.group == "read",
    };
    if !allowed {
        return Err(format!(
            "role {role} (room {}) may not use {} tools{}",
            if room.is_empty() { "-" } else { &room },
            r.group,
            r.node_type.map(|t| format!(" on {t}")).unwrap_or_default()
        ));
    }
    let actor = r.actor.unwrap_or("").trim();
    if r.write && actor.is_empty() {
        return Err("write tools need `actor` (who is writing)".into());
    }
    Ok(Caller { role, room, actor: actor.to_string() })
}

/// The group that may change the config. A room token is always needed when
/// there are rooms: whoever can hand over the keeper's job can take it.
pub const WORKSPACE: &str = "workspace";

/// Tool groups a role can be given.
pub const GROUPS: &[&str] = &["read", "memory", "persona", "resource", "wiki", WORKSPACE];

/// Every write tool, and every write of a command that is no tool, with the group that may do it.
pub const WRITES: &[(&str, &str)] = &[
    ("memory_add", "memory"),
    ("memory_update", "memory"),
    ("memory_forget", "memory"),
    ("node_create", "persona"),
    ("node_update", "persona"),
    ("node_end", "persona"),
    ("node_restore", "persona"),
    ("node_suspend", "persona"),
    ("node_resume", "persona"),
    (crate::rename::TOOL, "persona"),
    ("resource_register", "resource"),
    ("resource_update", "resource"),
    ("resource_delete", "resource"),
    ("wiki_ingest", "wiki"),
    ("wiki_page_create", "wiki"),
    ("wiki_page_update", "wiki"),
    ("wiki_page_archive", "wiki"),
    ("wiki_page_move", "wiki"),
    (crate::resolve::TOOL, "wiki"),
    (crate::pack::import::TOOL, "persona"),
    (crate::backup::people::TOOL, "persona"),
    (crate::keeper::TOOL, WORKSPACE),
    // these two ask for the group of the writes they are about
    (crate::saver::FLUSH, WORKSPACE),
    (crate::undo::TOOL, WORKSPACE),
];

/// The group of a write tool, or of a gate ([`GATES`]). What is not in [`WRITES`] needs the most.
pub(crate) fn write_group(tool: &str) -> &'static str {
    let tool = tool.split(':').next().unwrap_or_default();
    WRITES.iter().find(|(t, _)| *t == tool).map_or(WORKSPACE, |(_, g)| g)
}

/// Operations `[permissions] confirm` can gate: the write tool's name, or
/// `tool:variant` for a variant of it.
pub const GATES: &[&str] = &[
    "node_create",
    "node_update",
    "node_update:replace",
    "node_end",
    "node_end:purge",
    "node_restore",
    "node_suspend",
    "node_resume",
    crate::rename::TOOL,
    "resource_register",
    "resource_update",
    "resource_delete",
    "resource_delete:purge",
    "wiki_ingest",
    "wiki_page_create",
    "wiki_page_update",
    "wiki_page_archive",
    "wiki_page_move",
    crate::keeper::TOOL,
];

/// Gate names from before the tool rename; still accepted (`seogo check` warns).
pub const OLD_GATES: &[(&str, &str)] = &[
    ("node_replace", "node_update:replace"),
    ("node_delete", "node_end"),
    ("node_delete:purge", "node_end:purge"),
    ("page_create", "wiki_page_create"),
    ("page_update", "wiki_page_update"),
    ("page_archive", "wiki_page_archive"),
];

/// The current name of a gate (None = not a gate).
pub fn gate_name(name: &str) -> Option<&'static str> {
    GATES.iter().find(|g| **g == name).copied().or_else(|| OLD_GATES.iter().find(|(old, _)| *old == name).map(|(_, new)| *new))
}

/// Does this operation need a confirmation token?
pub fn needs_confirm(cfg: &Config, op: &str) -> bool {
    let named = |op: &str| cfg.permissions.confirm.iter().any(|c| gate_name(c) == Some(op));
    // (settings from before there was such a tool name only the change of a node)
    named(op) || (op == crate::rename::TOOL && named("node_update"))
}

/// Check `[permissions]`: gates, approval mode, groups and role names.
/// `types` are the node types of the workspace.
pub fn validate(p: &crate::config::Permissions, types: &[&str]) -> Result<(), String> {
    for c in &p.confirm {
        if gate_name(c).is_none() {
            return Err(format!("permissions.confirm: unknown operation {c:?} (one of: {})", GATES.join(", ")));
        }
    }
    if !matches!(p.approval.as_str(), "terminal" | "code") {
        return Err(format!("permissions.approval must be \"terminal\" or \"code\", not {:?}", p.approval));
    }
    let mut names = std::collections::HashSet::new();
    for r in &p.roles {
        if !names.insert(r.name.as_str()) {
            return Err(format!("permissions.roles: duplicate role {}", r.name));
        }
        for g in &r.groups {
            if !GROUPS.contains(&g.as_str()) {
                return Err(format!("permissions.roles {}: unknown group {g:?} (one of: {})", r.name, GROUPS.join(", ")));
            }
        }
        for t in &r.types {
            if !types.contains(&t.as_str()) {
                return Err(format!("permissions.roles {}: unknown type {t:?}", r.name));
            }
        }
    }
    // "reader" is built in: reads only, unless a role of that name is defined
    let known = |role: &str| role == "reader" || names.contains(role);
    if !known(&p.default_role) {
        return Err(format!("permissions.default_role: no role named {:?}", p.default_role));
    }
    for g in &p.rooms {
        if !known(&g.role) {
            return Err(format!("permissions.rooms {}: no role named {:?}", g.room, g.role));
        }
        for t in &g.token_optional {
            if !GROUPS.contains(&t.as_str()) {
                return Err(format!("permissions.rooms {}: token_optional has unknown group {t:?}", g.room));
            }
            if t == WORKSPACE {
                return Err(format!("permissions.rooms {}: the group {t:?} always needs the room token", g.room));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Seogo;

    #[test]
    fn every_write_tool_has_a_group() {
        let mut tools: Vec<String> = Seogo::tool_names().into_iter().filter(|t| Seogo::writes(t) == Some(true)).collect();
        // (no tool: only the command of that name does it)
        let mut known: Vec<String> =
            WRITES.iter().map(|(t, _)| t.to_string()).filter(|t| ![crate::pack::import::TOOL, crate::backup::people::TOOL].contains(&t.as_str())).collect();
        tools.sort();
        known.sort();
        assert_eq!(tools, known);
        for (t, g) in WRITES {
            assert!(GROUPS.contains(g), "{t}");
        }
        for g in GATES {
            assert!(WRITES.iter().any(|(t, _)| Some(*t) == g.split(':').next()), "{g}");
        }
        // what no table has is not for everybody
        assert_eq!(write_group("something_new"), WORKSPACE);
    }
}
