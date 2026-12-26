//! Which server runs for a workspace on this PC, and the token that opens it.

use crate::perms;
use crate::store::Workspace;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// 24 random bytes from the operating system's CSPRNG, as hex.
pub fn random_token() -> String {
    let mut buf = [0u8; 24];
    getrandom::fill(&mut buf).expect("the operating system random number generator failed");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Read the server token, or create it when (and only when) the file does
/// not exist. A file that cannot be read or does not hold a token
/// ([`perms::valid_token`]) is an error and is never replaced: it may be in
/// use, or not a token file at all.
pub fn load_or_create_token(token_file: &str) -> Result<String, String> {
    let path = perms::expand(token_file);
    let p = Path::new(&path);
    perms::refuse_link(p)?;
    let read = |p: &Path| -> Result<Option<String>, String> {
        match std::fs::read(p) {
            Ok(b) => {
                let t = std::str::from_utf8(&b).map(str::trim).unwrap_or("");
                if perms::valid_token(t) {
                    Ok(Some(t.to_string()))
                } else {
                    Err(format!("{path}: not a token (one line of 16 to 256 letters, digits, `-` or `_`); fix it or delete the file"))
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{path}: {e}")),
        }
    };
    if let Some(t) = read(p)? {
        return Ok(t);
    }
    let t = random_token();
    if perms::create_private(p, t.as_bytes())? {
        return Ok(t);
    }
    // someone else created it first: use theirs
    read(p)?.ok_or_else(|| format!("{path}: was created and removed again; retry"))
}

/// Per-user state folder for instance locks and request numbers
/// ($SEOGO_STATE_DIR overrides; `local::isolate_state` overrides both, as
/// `<dir>/state`).
pub(crate) fn state_dir() -> PathBuf {
    if let Some(d) = crate::local::state_override() {
        return d.join("state");
    }
    std::env::var("SEOGO_STATE_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(perms::expand("%LOCALAPPDATA%/seogo")))
}

/// The name of this workspace (its resolved root) in the state folder.
pub fn instance_key(root: &Path) -> String {
    format!("{:016x}", crate::util::fnv64(root.to_string_lossy().as_bytes()))
}

pub(super) fn instance_paths(ws: &Workspace) -> (PathBuf, PathBuf) {
    let h = instance_key(&ws.root);
    (state_dir().join(format!("{h}.lock")), state_dir().join(format!("{h}.json")))
}

/// What the state folder says about the HTTP server of a workspace.
pub(crate) enum Running {
    No,
    Port(u16),
    /// The instance lock is held, but nothing says on which port.
    Unknown,
}

/// Look for the HTTP server that runs for this workspace on this PC (it holds
/// the instance lock). The port may be an old one while a server starts.
pub(crate) fn running(ws: &Workspace) -> Running {
    let (lock_path, info_path) = instance_paths(ws);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&lock_path) else { return Running::No };
        // shared, so that two commands that look do not take each other for a server
        if f.try_lock_shared().is_ok() {
            drop(crate::txn::Locked::of(f));
            return Running::No;
        }
        let info: Value = std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        if let Some(p) = info["port"].as_u64().and_then(|p| u16::try_from(p).ok()) {
            return Running::Port(p);
        }
        // it is starting or stopping
        if std::time::Instant::now() >= until {
            return Running::Unknown;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub(crate) fn already_running(root: &Path) -> String {
    format!("a seogo server is already running for {} (see `seogo status`)", crate::util::display_path(root))
}

/// Ask a running HTTP server for its health (plain HTTP over loopback).
pub fn status(ws: &Workspace) -> Result<i32, String> {
    let cfg = ws.config()?;
    let (_, info_path) = instance_paths(ws);
    let read_info = || -> Value { std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) };
    let mut port = read_info()["port"].as_u64().map(|p| p as u16).unwrap_or(cfg.server.port);
    let token = match std::fs::read_to_string(perms::expand(&cfg.server.token_file)) {
        Ok(t) => t.trim().to_string(),
        Err(_) => {
            println!("{}", json!({"running": false, "reason": "no token file yet (run `seogo token`)"}));
            return Ok(1);
        }
    };
    let ask =
        |port| crate::client::get_with_token(port, &token, &format!("/health/{token}"), std::time::Duration::from_secs(2), std::time::Duration::from_secs(10));
    let mut answer = ask(port);
    #[cfg(feature = "fault-injection")]
    if crate::txn::fault::number("SEOGO_TEST_STATUS_EARLY").is_some() {
        answer = Err("the test asked before the port was open".into());
    }
    // a server that has just begun to serve opened its port after the question
    if answer.is_err() && crate::service::seen(&ws.root).is_some_and(|s| s.alive && s.says["state"] == "serving") {
        port = read_info()["port"].as_u64().map_or(port, |p| p as u16);
        answer = ask(port);
    }
    match answer {
        Ok((200, body)) => {
            println!("{}", body.trim());
            Ok(0)
        }
        Ok((code, _)) => {
            println!("{}", json!({"running": false, "port": port, "error": format!("HTTP {code} (another program or a different token)")}));
            Ok(1)
        }
        Err(e) => {
            let mut v = json!({"running": false, "port": port, "error": e});
            if let Some(s) = crate::service::seen(&ws.root) {
                v["starting"] = json!(s.reading());
                v["last_start"] = s.says;
            }
            println!("{v}");
            Ok(1)
        }
    }
}
