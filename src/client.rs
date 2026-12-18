//! Client side: `.seogo/client.toml` discovery and the server-first bundle
//! fetch used by `seogo bundle` (falls back to reading files directly).

use serde::Deserialize;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Per-project client settings (`.seogo/client.toml`). Holds no secrets:
/// tokens are referenced by file path.
#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// seogo workspace folder (default: the folder holding `.seogo/`).
    #[serde(default)]
    pub workspace: Option<String>,
    /// Room / session name used as the bundle target.
    #[serde(default)]
    pub room: Option<String>,
    /// Bundle name (default "room").
    #[serde(default)]
    pub bundle: Option<String>,
    /// Server port (default: the workspace's [server] port).
    #[serde(default)]
    pub port: Option<u16>,
    /// Server token file (default: the workspace's [server] token_file).
    #[serde(default)]
    pub token_file: Option<String>,
    /// File holding this room's token (outside the repository).
    #[serde(default)]
    pub room_token_file: Option<String>,
}

/// Find `.seogo/client.toml` from `start` upwards, stopping at the top of
/// the git repository (a folder with `.git`), so a file above the project
/// never applies. Returns (config, folder holding `.seogo`).
pub fn find(start: &Path) -> Result<Option<(ClientConfig, PathBuf)>, String> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        let p = d.join(".seogo").join("client.toml");
        if p.is_file() {
            let t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let c: ClientConfig = toml::from_str(&t).map_err(|e| format!("{}: {e}", p.display()))?;
            return Ok(Some((c, d.to_path_buf())));
        }
        if d.join(".git").exists() {
            break;
        }
        dir = d.parent();
    }
    Ok(None)
}

/// A token from a file: one line of letters, digits, `-` or `_`, 16 to 256
/// characters. Anything else (a file that is not a token) is not used, so
/// its content never ends up in a bundle or a URL.
pub fn read_token(file: &str) -> Option<String> {
    std::fs::read_to_string(crate::perms::expand(file))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| (16..=256).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn dechunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let Some(nl) = body[i..].windows(2).position(|w| w == b"\r\n") else { break };
        let size = usize::from_str_radix(String::from_utf8_lossy(&body[i..i + nl]).split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        i += nl + 2;
        if size == 0 || i + size > body.len() {
            break;
        }
        out.extend_from_slice(&body[i..i + size]);
        i += size + 2;
    }
    out
}

/// Plain HTTP GET to 127.0.0.1. Ok((status, body)).
pub fn get(port: u16, path: &str, connect: Duration, read: Duration) -> Result<(u16, String), String> {
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), connect).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(read)).ok();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad response")?;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut body = buf[split + 4..].to_vec();
    if head.to_lowercase().contains("transfer-encoding: chunked") {
        body = dechunk(&body);
    }
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

pub struct BundleQuery<'a> {
    pub name: &'a str,
    pub target: &'a str,
    pub people: &'a [String],
    pub include: &'a [String],
}

/// Ask a running server for a bundle. Errors mean "use the files directly".
pub fn bundle_from_server(port: u16, token: &str, workspace: &Path, q: &BundleQuery) -> Result<String, String> {
    let path = format!(
        "/bundle/{token}?name={}&target={}&people={}&include={}&workspace={}",
        enc(q.name),
        enc(q.target),
        enc(&q.people.join(",")),
        enc(&q.include.join(",")),
        enc(&workspace.to_string_lossy())
    );
    let (status, body) = get(port, &path, Duration::from_millis(300), Duration::from_secs(20))?;
    match status {
        200 => Ok(body),
        _ => Err(format!("server answered {status}: {}", body.trim())),
    }
}
