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

pub fn room_tokens(cfg: &Config) -> Result<BTreeMap<String, String>, String> {
    let Some(f) = &cfg.permissions.room_tokens_file else { return Ok(BTreeMap::new()) };
    let path = expand(f);
    match std::fs::read_to_string(&path) {
        Ok(t) => toml::from_str::<BTreeMap<String, String>>(&t).map_err(|e| format!("{path}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

/// Create (or return) the token of a room in the room token file.
pub fn issue_room_token(cfg: &Config, room: &str) -> Result<String, String> {
    let f = cfg.permissions.room_tokens_file.as_ref().ok_or("permissions.room_tokens_file is not set")?;
    let path = expand(f);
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
/// folders such as %APPDATA% are already private on Windows).
pub fn write_private(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).write(true).truncate(true);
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
            d.groups.iter().any(|g| g == r.group) && (r.node_type.is_none() || d.types.is_empty() || d.types.iter().any(|t| Some(t.as_str()) == r.node_type))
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

/// Does this operation need a confirmation token?
pub fn needs_confirm(cfg: &Config, op: &str) -> bool {
    cfg.permissions.confirm.iter().any(|c| c == op)
}
