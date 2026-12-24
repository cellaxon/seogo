//! The HTTP server as a program of this PC: what it says about its start, how a
//! command waits for it, and how it ends.
mod common;
#[path = "common/running.rs"]
mod running;
use running::{EXE, Server};
use seogo::service::{self, Patience};
use std::process::{Command, Stdio};
use std::time::Duration;

const SHORT: Patience = Patience { first: Duration::from_secs(20), reading: Duration::from_secs(1) };
const LONG: Patience = Patience { first: Duration::from_secs(60), reading: Duration::from_secs(120) };

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A server that shares the state folder with this process.
fn serve(fx: &common::Fx, port: u16) -> Server {
    let state = common::isolate_state().join("state");
    let mut c = Command::new(EXE);
    c.arg("--workspace").arg(fx.root()).args(["serve", "--http", "--port", &port.to_string()]);
    c.env("SEOGO_STATE_DIR", state).env("SEOGO_CONFIG_DIR", fx.dir.path().join("config")).env("SEOGO_LOG_DIR", fx.dir.path().join("logs"));
    Server(c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
}

fn answers(fx: &common::Fx, port: u16) -> Option<String> {
    let token = seogo::client::read_token(&fx.ws.config().unwrap().server.token_file)?;
    let r = seogo::client::get(port, &format!("/health/{token}"), Duration::from_millis(200), Duration::from_secs(5));
    matches!(r, Ok((200, _))).then(|| "answers".to_string())
}

/// Start a server as `seogo setup` does.
fn start(fx: &common::Fx, port: u16, p: Patience) -> (Option<Server>, Result<String, String>) {
    let mut s = None;
    let mut run = || {
        s = Some(serve(fx, port));
        Ok(())
    };
    let r = service::start(fx.root(), &mut run, &|| answers(fx, port), p);
    (s, r)
}

fn doctor(fx: &common::Fx) -> Option<(String, String)> {
    let v = seogo::setup::doctor(&fx.ws);
    let i = v["items"].as_array().unwrap().iter().find(|i| i["check"] == "server start")?.clone();
    Some((i["status"].as_str().unwrap().into(), i["detail"].as_str().unwrap().into()))
}

/// Why a server did not start is known to the command that started it and to
/// `doctor`, and is forgotten when one starts.
#[test]
fn a_server_says_why_it_did_not_start() {
    let fx = common::fixture();
    assert!(service::seen(fx.root()).is_none() && doctor(&fx).is_none());
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let (_s, r) = start(&fx, port, LONG);
    let e = r.unwrap_err();
    assert!(e.contains("started and ended") && e.contains(&format!("127.0.0.1:{port}")), "{e}");
    let (status, detail) = doctor(&fx).unwrap();
    assert!(status == "warn" && detail.contains(&format!("127.0.0.1:{port}")) && detail.contains(env!("CARGO_PKG_VERSION")), "{detail}");
    drop(other);

    let (s, r) = start(&fx, port, LONG);
    assert_eq!(r.unwrap(), "answers");
    let seen = service::seen(fx.root()).unwrap();
    assert!(seen.alive && seen.says["state"] == "serving" && seen.says["port"] == port, "{seen:?}");
    assert_eq!((seen.says["pid"].as_u64(), doctor(&fx)), (Some(s.as_ref().unwrap().0.id().into()), None));
    // a second one ends, and says nothing over the words of the first
    let mut second = serve(&fx, free_port());
    assert!(!second.0.wait().unwrap().success());
    assert_eq!(service::seen(fx.root()).unwrap(), seen);
    // a killed one cannot say anything; it had started, so that is no failed start
    drop(s);
    let gone = service::seen(fx.root()).unwrap();
    assert!(!gone.alive && gone.failure().is_none() && doctor(&fx).is_none(), "{gone:?}");
}

/// A server that reads for long has not failed; one that ended while it read has.
#[test]
fn a_slow_server_is_not_a_failed_one() {
    let fx = common::fixture();
    let port = free_port();
    // what a killed write left waits for the writer that runs; the server waits as for a slow disk
    std::fs::create_dir_all(fx.root().join(".seogo/local/txn/left")).unwrap();
    let held = seogo::txn::lock_file(&fx.root().join(".seogo/local/write.lock"), Duration::from_secs(5)).unwrap();
    let (s, r) = start(&fx, port, SHORT);
    let said = r.unwrap();
    assert!(said.contains("still reading"), "{said}");
    let (status, detail) = doctor(&fx).unwrap();
    assert!(status == "info" && detail.contains("reads the folder"), "{detail}");
    // nobody starts a second one meanwhile
    let mut second = serve(&fx, free_port());
    assert!(!second.0.wait().unwrap().success());
    drop(s);
    let (status, detail) = doctor(&fx).unwrap();
    assert!(status == "warn" && detail.contains("ended while it read"), "{detail}");

    let (_s, r) = start(&fx, port, SHORT);
    assert!(r.unwrap().contains("still reading"));
    drop(held);
    // the same server comes; nothing new is started for it
    let r = service::start(fx.root(), &mut || Ok(()), &|| answers(&fx, port), LONG);
    assert_eq!(r.unwrap(), "answers");
}

/// The words of an earlier start are not taken for those of this one.
#[test]
fn an_old_failure_is_not_taken_for_a_new_one() {
    let fx = common::fixture();
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (_s, r) = start(&fx, other.local_addr().unwrap().port(), LONG);
    assert!(r.is_err());
    let none = Patience { first: Duration::from_secs(1), ..LONG };
    let e = service::start(fx.root(), &mut || Ok(()), &|| None, none).unwrap_err();
    assert!(e.contains("nothing answers"), "{e}");
}

/// An MCP client keeps a stream open for as long as it runs. The server saves
/// what it answered and ends all the same.
#[cfg(unix)]
#[test]
fn a_server_ends_while_a_client_listens() {
    use std::io::{Read, Write};
    let fx = common::fixture();
    let port = free_port();
    let (s, r) = start(&fx, port, LONG);
    assert_eq!(r.unwrap(), "answers");
    let mut s = s.unwrap();
    let path = format!("/mcp/{}", running::token(&fx));
    let send = |head: String, body: &str| {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let more = if body.is_empty() { String::new() } else { format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()) };
        write!(c, "{head} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json, text/event-stream\r\n{more}").unwrap();
        c
    };
    let hello =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
    let mut c = send(format!("POST {path}"), hello);
    write!(c, "Connection: close\r\n\r\n{hello}").unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let session = text.lines().find_map(|l| l.to_lowercase().starts_with("mcp-session-id:").then(|| l[15..].trim().to_string())).expect("a session");
    let mut stream = send(format!("GET {path}"), "");
    write!(stream, "Mcp-Session-Id: {session}\r\n\r\n").unwrap();
    let mut head = [0u8; 15];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 200 OK");

    assert!(Command::new("kill").args(["-TERM", &s.0.id().to_string()]).status().unwrap().success());
    let begun = std::time::Instant::now();
    let status = loop {
        if let Some(s) = s.0.try_wait().unwrap() {
            break s;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "the server still runs");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}");
    let seen = service::seen(fx.root()).unwrap();
    assert!(!seen.alive && seen.says["state"] == "stopped" && seen.says["error"] == serde_json::Value::Null, "{seen:?}");
}
