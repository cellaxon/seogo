//! Real seogo processes: the command line, HTTP servers and stand-ins for them.
#![allow(dead_code)]
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub const EXE: &str = env!("CARGO_BIN_EXE_seogo");

pub fn command(fx: &super::common::Fx) -> Command {
    let mut c = Command::new(EXE);
    c.arg("--workspace").arg(fx.root());
    c.env("SEOGO_TEST_ENDS_WITH", std::process::id().to_string());
    // commands give up on a lock sooner than for a person (debug builds)
    c.env("SEOGO_TEST_LOCK_SECS", "4");
    // the 5 seconds for an SVG are for a person who waits: on a busy PC a program may need them to start
    c.env("SEOGO_TEST_CONVERT_LIMIT_MS", "60000");
    for (k, d) in [("SEOGO_CONFIG_DIR", "config"), ("SEOGO_STATE_DIR", "state"), ("SEOGO_LOG_DIR", "logs")] {
        c.env(k, fx.dir.path().join(d));
    }
    c.env_remove("SEOGO_ROOM_TOKEN").env_remove("SEOGO_LOG");
    c
}

/// Run the CLI: (exit code, stdout as JSON or text, stderr).
pub fn run(fx: &super::common::Fx, args: &[&str], stdin: &str) -> (i32, Value, String) {
    let mut p = command(fx).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    p.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let o = p.wait_with_output().unwrap();
    let out = String::from_utf8(o.stdout).unwrap();
    (o.status.code().unwrap_or(-1), serde_json::from_str(&out).unwrap_or(Value::String(out)), String::from_utf8_lossy(&o.stderr).into())
}

/// `seogo call <tool>` with the arguments on standard input.
pub fn call(fx: &super::common::Fx, tool: &str, args: &Value, extra: &[&str]) -> (i32, Value, String) {
    run(fx, &[&["call", tool, "--json", "-"], extra].concat(), &args.to_string())
}

pub struct Server(pub Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn state_file(fx: &super::common::Fx, ext: &str) -> PathBuf {
    fx.dir.path().join("state").join(format!("{}.{ext}", seogo::server::instance_key(fx.root())))
}

pub fn serve(fx: &super::common::Fx) -> (Server, u16) {
    serve_with(fx, "state")
}

/// A server with its own state folder: it does not know of the others.
pub fn serve_with(fx: &super::common::Fx, state: &str) -> (Server, u16) {
    serve_as(fx, state, |c| c.spawn().unwrap())
}

/// `start` runs the command. What answers on the port is taken for the
/// server only when it knows the token and is that process.
pub fn serve_as(fx: &super::common::Fx, state: &str, start: impl Fn(&mut Command) -> Child) -> (Server, u16) {
    let file = fx.ws.config().unwrap().server.token_file.clone();
    // another test may take the free port first: then this server ends
    for _ in 0..5 {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut c = command(fx);
        c.env("SEOGO_STATE_DIR", fx.dir.path().join(state)).args(["serve", "--http", "--port", &port.to_string()]);
        let mut s = Server(start(c.stdout(Stdio::null()).stderr(Stdio::null())));
        while s.0.try_wait().unwrap().is_none() {
            if let Some(t) = seogo::client::read_token(&file)
                && let Ok((200, h)) = seogo::client::get(port, &format!("/health/{t}"), Duration::from_millis(200), Duration::from_secs(5))
            {
                assert_eq!(serde_json::from_str::<Value>(&h).unwrap()["pid"], s.0.id());
                return (s, port);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    panic!("the server did not start");
}

pub fn token(fx: &super::common::Fx) -> String {
    seogo::server::load_or_create_token(&fx.ws.config().unwrap().server.token_file).unwrap()
}

/// Another program on the port in the state file. `answer` gets each first
/// request and the connection.
pub fn other_program(fx: &super::common::Fx, answer: impl Fn(String, TcpStream) + Send + 'static) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::create_dir_all(fx.dir.path().join("state")).unwrap();
    let port = l.local_addr().unwrap().port();
    std::fs::write(state_file(fx, "json"), json!({"port": port}).to_string()).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let request = read_http(&mut s);
            answer(request, s);
        }
    });
    port
}

pub fn instance_lock(fx: &super::common::Fx) -> seogo::txn::Locked {
    seogo::txn::lock_file(&state_file(fx, "lock"), Duration::from_secs(5)).unwrap()
}

/// A stand-in for a server: it holds the instance lock and knows the token.
/// `answer` gets each request that comes after the proof, and the connection.
pub fn fake(fx: &super::common::Fx, answer: impl Fn(String, TcpStream) + Send + 'static) -> seogo::txn::Locked {
    let token = token(fx);
    other_program(fx, move |hello, mut s| {
        let nonce = hello.split_whitespace().nth(1).unwrap().strip_prefix("/hello?nonce=").expect("the proof comes first").to_string();
        let port = s.local_addr().unwrap().port();
        respond(s.try_clone().unwrap(), 200, &json!({"proof": seogo::client::proof(&token, &nonce, port)}));
        let request = read_http(&mut s);
        answer(request, s);
    });
    instance_lock(fx)
}

/// One HTTP message with its body.
pub fn read_http(s: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some((head, _)) = text.split_once("\r\n\r\n") {
            let n: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
            if buf.len() >= head.len() + 4 + n {
                return text;
            }
        }
        let n = s.read(&mut part).unwrap();
        if n == 0 {
            return text;
        }
        buf.extend_from_slice(&part[..n]);
    }
}

pub fn respond(mut s: TcpStream, status: u16, body: &Value) {
    let body = body.to_string();
    let _ = write!(s, "HTTP/1.1 {status} x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

pub fn hr(fx: &super::common::Fx, mut args: Value) -> Value {
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    for (k, v) in [("room", "HR"), ("room_token", token.as_str()), ("actor", "t")] {
        args[k] = json!(v);
    }
    args
}

pub fn page(fx: &super::common::Fx, title: &str) -> Value {
    hr(fx, json!({"title": title, "text": "Some words.\n"}))
}

/// The entries of an audit log without the writes that were taken back: a save that did not work,
/// or was cut off, has a line too, and is made again under another `txn`.
pub fn stayed(log: &str) -> Vec<Value> {
    let mut all: Vec<Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let back: Vec<Value> = all.iter().filter(|e| e["rolled_back"] == true).map(|e| e["txn"].clone()).collect();
    all.retain(|e| e["rolled_back"] != true && (e["txn"].is_null() || !back.contains(&e["txn"])));
    all
}

/// Audit entries of one tool.
pub fn audited(fx: &super::common::Fx, tool: &str) -> usize {
    let t = std::fs::read_to_string(fx.root().join(".seogo/local/audit.jsonl")).unwrap_or_default();
    stayed(&t).iter().filter(|e| e["tool"] == tool).count()
}

/// The call log lines of one tool, by the time the calls started. A server writes
/// a line after it has answered, so this waits until there are `n`.
pub fn log(fx: &super::common::Fx, tool: &str, n: usize) -> Vec<Value> {
    let mut v: Vec<Value> = Vec::new();
    let mut broken: Vec<String> = Vec::new();
    for _ in 0..500 {
        (v, broken) = (Vec::new(), Vec::new());
        for f in seogo::calllog::files(&fx.dir.path().join("logs")) {
            for l in std::fs::read_to_string(&f.2).unwrap().lines() {
                match serde_json::from_str::<Value>(l) {
                    Ok(l) if l["tool"] == tool => v.push(l),
                    Ok(_) => {}
                    Err(_) => broken.push(l.into()),
                }
            }
        }
        if v.len() >= n && broken.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(v.len() >= n && broken.is_empty(), "{n} log lines of {tool}, broken {broken:?}: {v:?}");
    v.sort_by_key(|l| l["ts"].as_str().unwrap_or_default().to_string());
    v
}

pub fn pending(fx: &super::common::Fx) -> usize {
    seogo::pending::files(fx.root()).len()
}

pub const ADD: &[&str] = &["memory", "add", "--owner", "0001", "--room", "R1", "--actor", "t", "--text"];

pub fn memories(fx: &super::common::Fx, text: &str) -> usize {
    let (_, l, _) = run(fx, &["memory", "list", "--owner", "0001", "--all"], "");
    l["items"].as_array().unwrap().iter().filter(|m| m["text"] == text).count()
}
