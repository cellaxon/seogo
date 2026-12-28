//! Client side: `.seogo/client.toml` discovery, the server-first bundle
//! fetch used by `seogo bundle` (falls back to reading files directly), and
//! tool calls handed to the running server ([`call`]).

use crate::room_news::{Asked, Found};
use crate::server::Running;
use crate::store::Workspace;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
            let c: ClientConfig = toml::from_str(&t).map_err(|e| format!("{}: {}", p.display(), crate::setup::explain_unknown(&e)))?;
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
    std::fs::read_to_string(crate::perms::expand(file)).ok().map(|t| t.trim().to_string()).filter(|t| crate::perms::valid_token(t))
}

pub(crate) fn enc(s: &str) -> String {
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

fn connect(port: u16, limit: Duration) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), limit)
}

/// Plain HTTP GET to 127.0.0.1. Ok((status, body)).
pub fn get(port: u16, path: &str, wait: Duration, read: Duration) -> Result<(u16, String), String> {
    let mut s = connect(port, wait).map_err(|e| e.to_string())?;
    exchange(&mut s, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"), read)
}

/// Send one request and read its answer, at most `wait` in all. An answer cut
/// short is an error.
fn exchange(s: &mut TcpStream, request: &str, wait: Duration) -> Result<(u16, String), String> {
    let until = Instant::now() + wait;
    s.set_write_timeout(Some(wait)).ok();
    // a server that refuses a request may answer before it has read it all
    let sent = s.write_all(request.as_bytes());
    let mut buf = Vec::new();
    let mut part = [0u8; 1 << 16];
    while !complete(&buf) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!("no answer within {:.0} s", wait.as_secs_f64()));
        }
        s.set_read_timeout(Some(left)).ok();
        match s.read(&mut part) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&part[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(_) if !buf.is_empty() => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    if buf.is_empty() {
        return Err(sent.err().map_or("the connection closed without an answer".into(), |e| e.to_string()));
    }
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad response")?;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut body = buf[split + 4..].to_vec();
    if head.to_lowercase().contains("transfer-encoding: chunked") {
        body = dechunk(&body);
    }
    let length = head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("content-length"));
    if length.and_then(|(_, v)| v.trim().parse::<usize>().ok()).is_some_and(|n| body.len() < n) {
        return Err("the connection closed in the middle of the answer".into());
    }
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

/// The bytes hold a whole answer with a `Content-Length`; any other answer ends
/// with the connection.
fn complete(buf: &[u8]) -> bool {
    let Some(split) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
    let head = String::from_utf8_lossy(&buf[..split]).to_ascii_lowercase();
    head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok()).is_some_and(|n| buf.len() >= split + 4 + n)
}

/// Ask whoever is on this connection to prove that it knows the token
/// ([`proof`]). False: a server from before `/hello`, one with another token,
/// or another program.
fn proves(s: &mut TcpStream, port: u16, token: &str, wait: Duration) -> Result<bool, String> {
    let nonce = crate::server::random_token();
    let (status, body) = exchange(s, &format!("GET /hello?nonce={nonce} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"), wait)?;
    let answer: Value = serde_json::from_str(&body).unwrap_or_default();
    Ok(status == 200 && answer["proof"].as_str().is_some_and(|p| crate::perms::same_secret(p, &proof(token, &nonce, port))))
}

/// GET a path that holds the server token: sent only after the server proved
/// that it knows the token, on the same connection.
pub fn get_with_token(port: u16, token: &str, path: &str, wait: Duration, read: Duration) -> Result<(u16, String), String> {
    let mut s = connect(port, wait).map_err(|e| e.to_string())?;
    if !proves(&mut s, port, token, read)? {
        return Err(format!("what answers on port {port} is not a seogo of this version with this token; the token was not sent"));
    }
    exchange(&mut s, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"), read)
}

/// The same for a path without the token: it goes in a header.
pub(crate) fn get_with_bearer(port: u16, token: &str, path: &str, wait: Duration, read: Duration) -> Result<(u16, String), String> {
    let mut s = connect(port, wait).map_err(|e| e.to_string())?;
    if !proves(&mut s, port, token, read)? {
        return Err(format!("what answers on port {port} is not a seogo of this version with this token; the token was not sent"));
    }
    exchange(&mut s, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"), read)
}

/// What a server answers to `GET /hello?nonce=...`: only who has the token can
/// make it (HMAC-SHA256), and it says nothing about the token. The port is part
/// of it, so an answer taken from the server on another port does not fit.
pub fn proof(token: &str, nonce: &str, port: u16) -> String {
    use sha2::{Digest, Sha256};
    let mut key = [0u8; 64];
    match token.as_bytes() {
        t if t.len() <= 64 => key[..t.len()].copy_from_slice(t),
        t => key[..32].copy_from_slice(&Sha256::digest(t)),
    }
    let inner = Sha256::new().chain_update(key.map(|b| b ^ 0x36)).chain_update(format!("seogo hello\n{nonce}\n{port}")).finalize();
    let outer = Sha256::new().chain_update(key.map(|b| b ^ 0x5c)).chain_update(inner).finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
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
    let (status, body) = get_with_token(port, token, &path, Duration::from_millis(300), Duration::from_secs(20))?;
    match status {
        200 => Ok(body),
        _ => Err(format!("server answered {status}: {}", body.trim())),
    }
}

/// Who hands a call to the server: the server logs it, and the `source` of a
/// memory entry says "cli" for `seogo memory add`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Caller {
    /// `seogo call`.
    Command,
    /// `seogo memory add`.
    MemoryAdd,
    /// A stdio server.
    Stdio,
}

/// What became of a tool call handed to the server of a workspace.
#[derive(Debug)]
pub enum Reach {
    /// No server runs for this workspace: do the call in this process.
    NoServer,
    /// The server ran the tool.
    Answer { version: String, is_error: bool, text: String },
    /// The server did not run the tool. `hint`: what to do; `queue`: a memory
    /// entry may wait in the queue, which a server of the workspace writes.
    Refused { why: String, hint: &'static str, queue: bool },
    /// No answer. `sent`: the server may have run the tool.
    Silent { sent: bool, why: String },
}

/// How long the server may take to accept a connection. A closed port is
/// refused sooner (about 2 s on Windows, at once elsewhere).
const CONNECT: Duration = Duration::from_secs(4);

/// The longest wait a command takes; a longer one means this.
pub const MAX_WAIT: u64 = 86_400;

/// Hand one tool call to the HTTP server that runs for this workspace. The
/// server is found through its instance lock and state file. Another program
/// may have the port by now, so the server first proves that it knows the
/// token ([`proof`]); the token and the request go only to that server, on the
/// same connection.
pub fn call(ws: &Workspace, tool: &str, args: &Map<String, Value>, from: Caller, wait: Duration) -> Result<Reach, String> {
    call_about(ws, tool, args, from, wait, &[]).map(|(r, _)| r)
}

/// [`call`], and what the server says of these rooms ([`crate::room_news`]); an older one says nothing.
pub(crate) fn call_about(
    ws: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
    from: Caller,
    wait: Duration,
    rooms: &[Asked],
) -> Result<(Reach, Vec<Found>), String> {
    let mut found = Vec::new();
    send(ws, tool, args, from, wait, rooms, &mut found).map(|r| (r, found))
}

fn send(ws: &Workspace, tool: &str, args: &Map<String, Value>, from: Caller, wait: Duration, rooms: &[Asked], found: &mut Vec<Found>) -> Result<Reach, String> {
    let until = Instant::now() + wait;
    let hint = |command: &'static str, stdio: &'static str| if from == Caller::Stdio { stdio } else { command };
    let restart = hint(RESTART, "restart the HTTP server of this workspace, so that it has the current version and token, then send the request again");
    let refused = |why: String| Ok(Reach::Refused { why, hint: restart, queue: true });
    let port = match crate::server::running(ws) {
        Running::No => return Ok(Reach::NoServer),
        Running::Port(p) => p,
        Running::Unknown => return refused("a server runs for this workspace, but its state file cannot be read".into()),
    };
    let Some(token) = read_token(&ws.config()?.server.token_file) else {
        return refused("a server runs for this workspace, but its token file cannot be read".into());
    };
    let mut s = match connect(port, CONNECT) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Ok(Reach::Silent { sent: false, why: "it does not accept the connection".into() }),
        // it is starting or stopping
        Err(_) => return Ok(Reach::NoServer),
    };
    match proves(&mut s, port, &token, wait) {
        Err(why) => return Ok(Reach::Silent { sent: false, why }),
        Ok(true) => {}
        Ok(false) => {
            return refused(format!(
                "a server runs for this workspace, but what answers on port {port} is not a seogo of this version with this token; the request was not sent"
            ));
        }
    }
    let source = if from == Caller::MemoryAdd { "cli" } else { "" };
    let client = if from == Caller::Stdio { "stdio" } else { "cli" };
    let mut body = json!({"workspace": ws.root.to_string_lossy(), "config": ws.config_path.to_string_lossy(), "tool": tool, "args": args, "source": source, "client": client});
    if !rooms.is_empty() {
        body["rooms"] = json!(rooms);
    }
    let body = body.to_string();
    if body.len() > crate::server::MAX_BODY {
        let why = format!("the request is {} bytes; the server takes at most {}", body.len(), crate::server::MAX_BODY);
        return Ok(Reach::Refused { why, hint: hint(TOO_LARGE, "make the request smaller"), queue: true });
    }
    let request = format!(
        "POST /call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (status, body) = match exchange(&mut s, &request, until.saturating_duration_since(Instant::now())) {
        Ok(r) => r,
        Err(why) => return Ok(Reach::Silent { sent: true, why }),
    };
    Ok(match status {
        200 => match serde_json::from_str::<Value>(&body) {
            Ok(mut v) if v["text"].is_string() => {
                *found = serde_json::from_value(v["rooms"].take()).unwrap_or_default();
                Reach::Answer {
                    version: v["seogo"].as_str().unwrap_or("?").into(),
                    is_error: v["is_error"] == true,
                    text: v["text"].as_str().unwrap_or_default().into(),
                }
            }
            _ => Reach::Silent { sent: true, why: "the answer could not be read".into() },
        },
        412 => Reach::Refused {
            why: "the running server uses another config file than this command".into(),
            hint: hint(OTHER_CONFIG, "start the stdio server and the HTTP server with the same config file, or the stdio server with --direct"),
            queue: false,
        },
        500.. => Reach::Silent { sent: true, why: format!("the server answered HTTP {status}: {}", body.trim()) },
        _ => return refused(format!("the server answered HTTP {status}: {}", body.trim())),
    })
}

/// A sentence for an answer that shows that the server is another build than
/// this command: it does not know the tool or an argument.
pub fn other_build(version: &str, tool: &str, args: &Map<String, Value>, text: &str) -> Option<String> {
    let mine = crate::util::version();
    let argument = text.contains("unknown field");
    if !(argument || text.contains("is not available here")) || !(version != mine || (argument && crate::server::Seogo::knows(tool, args))) {
        return None;
    }
    let versions = if version == mine { format!("another build of seogo {mine}") } else { format!("seogo {version}, this command is seogo {mine}") };
    Some(format!("the running server is {versions}, so it may not know this tool or argument. Nothing was written"))
}

/// The answer to a write the server did not take. `hint`: what to do.
pub fn refused(why: &str, hint: &str) -> String {
    json!({"error": {"code": "server_refused", "message": format!("{why}; nothing was written"), "hint": hint}}).to_string()
}

/// The answer to a write the server did not answer. `again`: how to send the
/// request with this number once more. A dry run has no number and wrote nothing.
pub fn silent(args: &Map<String, Value>, again: impl Fn(&str) -> String, sent: bool, why: &str) -> String {
    if args.get("dry_run") == Some(&json!(true)) {
        let message = format!("no answer from the server ({why}); this was a dry run, so nothing was written");
        return json!({"error": {"code": "no_answer", "message": message, "hint": "send the dry run again when the server answers"}}).to_string();
    }
    let id = args.get("request_id").and_then(Value::as_str);
    let message = if sent {
        format!("no answer from the server ({why}): it is not known whether this was written")
    } else {
        format!("the server does not answer ({why}); the request was not sent and nothing was written")
    };
    let hint = match id.map(again) {
        Some(how) => format!("send exactly the same request with the same number, now or later: {how}; it is never written twice"),
        None => "read the target before you try again".into(),
    };
    json!({"error": {"code": "no_answer", "message": message, "hint": hint}, "request_id": id}).to_string()
}

/// What to do about a server that does not take the call.
pub const RESTART: &str = "Restart the server if its version or token is not the current one, or add --direct to run the command without the server";

const OTHER_CONFIG: &str = "Leave out --config to use the server's config, or add --direct to run the command without the server";
const TOO_LARGE: &str = "Add --direct to write it without the server, or make the request smaller";
