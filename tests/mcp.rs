//! MCP protocol end to end: the real binary over stdio and HTTP.
mod common;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_seogo");

struct Stdio1 {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Stdio1 {
    fn start(fx: &common::Fx) -> Stdio1 {
        Self::start_env(fx, &[])
    }
    fn start_env(fx: &common::Fx, env: &[(&str, &str)]) -> Stdio1 {
        let mut child = Command::new(EXE)
            .args(["--workspace", fx.root().to_str().unwrap(), "serve"])
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut s = Stdio1 { child, stdin, stdout, next: 1 };
        let init = s.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}));
        assert_eq!(init["result"]["serverInfo"]["name"], "seogo", "{init}");
        assert_eq!(init["result"]["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "server closed stdout");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }
    /// Call a tool: Ok(parsed JSON or text) / Err(error text).
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        if let Some(e) = r.get("error") {
            return Err(e.to_string());
        }
        let res = &r["result"];
        let text: String = res["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect();
        if res["isError"] == true {
            return Err(text);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

impl Drop for Stdio1 {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn set_config(fx: &common::Fx, from: &str, to: &str) {
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains(from), "{from}");
    fx.write("seogo.toml", &cfg.replacen(from, to, 1));
}

#[test]
fn stdio_lists_tools_and_answers_reads() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    let tools = s.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for t in ["list_types", "get", "bundle", "memory_add", "node_create", "wiki_lint"] {
        assert!(names.contains(&t), "{t} missing from {names:?}");
    }
    // H-6: list_types shows wiki and resource types and built-in relations
    let lt = s.call("list_types", json!({})).unwrap();
    let types: Vec<&str> = lt["types"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(types.contains(&"page") && types.contains(&"resource"), "{types:?}");
    let rels: Vec<&str> = lt["relations"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert!(rels.contains(&"links_to") && rels.contains(&"resource_of"), "{rels:?}");
    // the documented short filter form works
    let v = s.call("get_many", json!({"type": "person", "filter": {"status": "active", "team": {"in": ["02"]}}})).unwrap();
    let ids: Vec<&str> = v["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["0003"], "{v}");
    // and the explicit form
    let v = s.call("query", json!({"type": "person", "filter": {"all": [{"field": "status", "eq": "active"}, {"field": "team", "eq": "01"}]}})).unwrap();
    assert_eq!(v["count"], 2, "{v}");
    // H-6: related follows a relation backwards; depth is bounded
    let v = s.call("related", json!({"id": "01", "type": "room", "relation": "<-in_room"})).unwrap();
    assert_eq!(v["count"], 2, "{v}");
    assert!(v["related"].as_array().unwrap().iter().all(|r| r["direction"] == "in"));
    let v = s.call("related", json!({"id": "01", "relation": "in_room"})).unwrap();
    assert_eq!(v["count"], 0, "outgoing only: {v}");
    let t = std::time::Instant::now();
    s.call("related", json!({"id": "01", "depth": 1_000_000})).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    // bundle as plain text
    let b = s.call("bundle", json!({"name": "room", "target": "Dev"})).unwrap();
    assert!(b.as_str().unwrap().contains("room ready"));
}

#[test]
fn stdio_write_permissions() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    // H-1: a listed room without its token cannot write, not even memory
    let e = s.call("memory_add", json!({"owner": "0001", "text": "x", "room": "HR", "actor": "a"})).unwrap_err();
    assert!(e.contains("room_token"), "{e}");
    // an unlisted room writes memory with the default role
    s.call("memory_add", json!({"owner": "0001", "text": "Likes tea.", "room": "Dev", "actor": "a"})).unwrap();
    // but no persona writes
    let e = s.call("node_update", json!({"id": "0001", "docs": {"NOTES.md": "x"}, "room": "Dev", "actor": "a"})).unwrap_err();
    assert!(e.contains("may not"), "{e}");
    // invalid input fails the same way with and without dry_run (H-4)
    let e = s.call("memory_add", json!({"owner": "0001", "text": "x", "expires": "tomorrow", "dry_run": true, "room": "Dev", "actor": "a"})).unwrap_err();
    assert!(e.contains("expires"), "{e}");
}

#[test]
fn reads_follow_the_default_role() {
    let fx = common::fixture();
    // H-1: a role without "read" cannot read
    set_config(&fx, "[permissions]\ndefault_role = \"member\"", "[permissions]\ndefault_role = \"nobody\"");
    let cfg = fx.read("seogo.toml") + "\n[[permissions.roles]]\nname = \"nobody\"\ngroups = []\n";
    fx.write("seogo.toml", &cfg);
    let mut s = Stdio1::start(&fx);
    let e = s.call("get", json!({"id": "0001"})).unwrap_err();
    assert!(e.contains("may not use read"), "{e}");
    assert!(s.call("search", json!({"text": "engine"})).is_err());
}

#[test]
fn wiki_writes_obey_the_global_write_switch() {
    let fx = common::fixture();
    set_config(&fx, "[write]\nenabled = true\n", "[write]\nenabled = false\n");
    let cfg = seogo::store::Workspace::open(fx.root(), None).unwrap().config().unwrap();
    let token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let mut s = Stdio1::start(&fx);
    let e = s.call("wiki_page_create", json!({"title": "New", "body": "x", "room": "HR", "room_token": token, "actor": "a"})).unwrap_err();
    assert!(e.contains("disabled"), "{e}");
}

// ------------------------------------------------------------------ HTTP

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn raw(port: u16, req: &str) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).to_string();
    let code = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (code, text)
}

fn post_init(port: u16, path: &str, host: &str, auth: Option<&str>) -> (u16, String) {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}).to_string();
    let auth = auth.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    raw(
        port,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn http_token_in_path_or_bearer_header_and_host_check() {
    let fx = common::fixture();
    let port = free_port();
    let srv = Server(
        Command::new(EXE)
            .args(["--workspace", fx.root().to_str().unwrap(), "serve", "--http", "--port", &port.to_string()])
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let cfg = fx.ws.config().unwrap();
    let mut token = String::new();
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(t) = seogo::client::read_token(&cfg.server.token_file)
            && seogo::client::get(port, &format!("/health/{t}"), Duration::from_millis(200), Duration::from_secs(5)).is_ok()
        {
            token = t;
            break;
        }
    }
    assert!(!token.is_empty(), "server did not start");
    let host = format!("127.0.0.1:{port}");
    let (code, body) = post_init(port, &format!("/mcp/{token}"), &host, None);
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"name\":\"seogo\""), "{body}");
    // H-5: the same through Authorization: Bearer
    let (code, body) = post_init(port, "/mcp", &host, Some(&token));
    assert_eq!(code, 200, "{body}");
    let (code, _) = post_init(port, "/mcp", &host, Some("wrong"));
    assert_eq!(code, 401);
    let (code, _) = post_init(port, "/mcp", &host, None);
    assert_eq!(code, 401);
    let (code, _) = post_init(port, "/mcp/wrong", &host, None);
    assert!(code == 404 || code == 401, "{code}");
    // H-5: a foreign Host header (DNS rebinding) is refused
    let (code, _) = post_init(port, &format!("/mcp/{token}"), "evil.example", None);
    assert_eq!(code, 403);
    let (code, _) = raw(port, &format!("GET /health HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"));
    assert_eq!(code, 200);
    // H-5: oversized bodies are refused
    let big = "x".repeat(5 * 1024 * 1024);
    let (code, _) = raw(
        port,
        &format!(
            "POST /mcp/{token} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{big}",
            big.len()
        ),
    );
    assert_eq!(code, 413);
    drop(srv);
}

#[cfg(unix)]
#[test]
fn token_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    seogo::server::load_or_create_token(&cfg.server.token_file).unwrap();
    seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    for f in [cfg.server.token_file.clone(), cfg.permissions.room_tokens_file.clone().unwrap()] {
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{f}");
    }
}

#[test]
fn tokens_are_random_and_long() {
    let a = seogo::server::random_token();
    let b = seogo::server::random_token();
    assert_ne!(a, b);
    assert_eq!(a.len(), 48);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
}

/// Item 13: a panicking tool returns an error and the server keeps serving.
#[test]
fn a_panicking_tool_does_not_take_the_server_down() {
    let fx = common::fixture();
    let mut s = Stdio1::start_env(&fx, &[("SEOGO_TEST_PANIC_TOOL", "check")]);
    let e = s.call("check", json!({})).unwrap_err();
    assert!(e.contains("internal error in check"), "{e}");
    let v = s.call("list_types", json!({})).unwrap();
    assert!(v["types"].is_array(), "{v}");
}
