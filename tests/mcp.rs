//! MCP protocol end to end: the real binary over stdio and HTTP.
mod common;
#[path = "common/running.rs"]
mod running;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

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
        Self::start_with(fx, env, &[])
    }
    fn start_with(fx: &common::Fx, env: &[(&str, &str)], args: &[&str]) -> Stdio1 {
        let mut child = common::seogo()
            .args(["--workspace", fx.root().to_str().unwrap(), "serve"])
            .args(args)
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .env("SEOGO_LOG_DIR", fx.dir.path().join("logs"))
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
        assert!(init["result"]["instructions"].as_str().unwrap().contains("seogo: context"), "{init}");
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
    for t in ["workspace_ping", "workspace_types", "node_get", "context_bundle", "memory_add", "node_create", "wiki_lint"] {
        assert!(names.contains(&t), "{t} missing from {names:?}");
    }
    // the liveness check answers without loading anything
    let p = s.call("workspace_ping", json!({})).unwrap();
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["seogo"], env!("CARGO_PKG_VERSION"));
    assert!(p["prepare"].as_str().unwrap().contains("context_bundle"), "{p}");
    let v = s.call("workspace_check", json!({})).unwrap();
    assert!(v["prepare"].as_str().unwrap().contains("context_bundle"), "{v}");
    // also before the workspace is loaded: this process answers one call
    let (_, out, _) = cli(&fx, &["call", "workspace_ping", "--direct"]);
    assert!(out.contains("\"prepare\"") && out.contains("<this room's name>"), "{out}");
    // list_types shows wiki and resource types and built-in relations
    let lt = s.call("workspace_types", json!({})).unwrap();
    let types: Vec<&str> = lt["types"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(types.contains(&"page") && types.contains(&"resource"), "{types:?}");
    let rels: Vec<&str> = lt["relations"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert!(rels.contains(&"links_to") && rels.contains(&"resource_of") && rels.contains(&"about"), "{rels:?}");
    // the documented short filter form works
    let v = s.call("node_get", json!({"type": "person", "filter": {"status": "active", "team": {"in": ["02"]}}})).unwrap();
    let ids: Vec<&str> = v["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["0003"], "{v}");
    // and the explicit form
    let v = s.call("node_query", json!({"type": "person", "filter": {"all": [{"field": "status", "eq": "active"}, {"field": "team", "eq": "01"}]}})).unwrap();
    assert_eq!(v["count"], 2, "{v}");
    // related follows a relation backwards; depth is bounded
    let v = s.call("node_related", json!({"id": "01", "type": "room", "relation": "<-in_room"})).unwrap();
    assert_eq!(v["count"], 2, "{v}");
    assert!(v["related"].as_array().unwrap().iter().all(|r| r["direction"] == "in"));
    let v = s.call("node_related", json!({"id": "01", "relation": "in_room"})).unwrap();
    assert_eq!(v["count"], 0, "outgoing only: {v}");
    assert!(v["hint"].as_str().unwrap().contains("relation=\"<-in_room\""), "{v}");
    let v = s.call("node_related", json!({"id": "0001", "relation": "<-in_room"})).unwrap();
    assert!(v["count"] == 0 && v["hint"].as_str().unwrap().contains("relation=\"in_room\""), "{v}");
    let v = s.call("node_related", json!({"id": "01", "relation": "members"})).unwrap();
    assert!(v["count"] == 0 && v["hint"].as_str().unwrap().contains("known: ") && v["hint"].as_str().unwrap().contains("in_room"), "{v}");
    assert!(s.call("node_related", json!({"id": "01", "type": "room", "relation": "<-in_room"})).unwrap()["hint"].is_null());
    let t = std::time::Instant::now();
    s.call("node_related", json!({"id": "01", "depth": 1_000_000})).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    // bundle as plain text
    let b = s.call("context_bundle", json!({"name": "room", "id": "Dev"})).unwrap();
    assert!(b.as_str().unwrap().contains("room ready"));
}

#[test]
fn stdio_write_permissions() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    // a listed room without its token cannot write, not even memory
    let e = s.call("memory_add", json!({"id": "0001", "text": "x", "room": "HR", "actor": "a"})).unwrap_err();
    assert!(e.contains("room_token"), "{e}");
    // an unlisted room writes memory with the default role
    s.call("memory_add", json!({"id": "0001", "text": "Likes tea.", "room": "Dev", "actor": "a"})).unwrap();
    // but no persona writes
    let e = s.call("node_update", json!({"id": "0001", "docs": {"NOTES.md": "x"}, "room": "Dev", "actor": "a"})).unwrap_err();
    assert!(e.contains("may not"), "{e}");
    // invalid input fails the same way with and without dry_run
    let e = s.call("memory_add", json!({"id": "0001", "text": "x", "expires": "tomorrow", "dry_run": true, "room": "Dev", "actor": "a"})).unwrap_err();
    assert!(e.contains("expires"), "{e}");
}

#[test]
fn reads_follow_the_default_role() {
    let fx = common::fixture();
    // a role without "read" cannot read
    set_config(&fx, "[permissions]\ndefault_role = \"member\"", "[permissions]\ndefault_role = \"nobody\"");
    let cfg = fx.read("seogo.toml") + "\n[[permissions.roles]]\nname = \"nobody\"\ngroups = []\n";
    fx.write("seogo.toml", &cfg);
    let mut s = Stdio1::start(&fx);
    let e = s.call("node_get", json!({"id": "0001"})).unwrap_err();
    assert!(e.contains("may not use read"), "{e}");
    assert!(s.call("node_search", json!({"text": "engine"})).is_err());
}

#[test]
fn wiki_writes_obey_the_global_write_switch() {
    let fx = common::fixture();
    set_config(&fx, "[write]\nenabled = true\n", "[write]\nenabled = false\n");
    let cfg = seogo::store::Workspace::open(fx.root(), None).unwrap().config().unwrap();
    let token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let mut s = Stdio1::start(&fx);
    // hidden from the tool list and refused when called anyway
    let tools = s.request("tools/list", json!({}));
    assert!(!tools.to_string().contains("wiki_page_create"), "{tools}");
    assert!(tools.to_string().contains("wiki_page_get"), "reads stay");
    let e = s.call("wiki_page_create", json!({"title": "New", "text": "x", "room": "HR", "room_token": token, "actor": "a"})).unwrap_err();
    assert!(e.contains("not available"), "{e}");
}

// ------------------------------------------------------------------ HTTP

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
    let (srv, port, token) = start_http(&fx);
    let host = format!("127.0.0.1:{port}");
    let (code, body) = post_init(port, &format!("/mcp/{token}"), &host, None);
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"name\":\"seogo\""), "{body}");
    // the same through Authorization: Bearer
    let (code, body) = post_init(port, "/mcp", &host, Some(&token));
    assert_eq!(code, 200, "{body}");
    let (code, _) = post_init(port, "/mcp", &host, Some("wrong"));
    assert_eq!(code, 401);
    let (code, _) = post_init(port, "/mcp", &host, None);
    assert_eq!(code, 401);
    let (code, _) = post_init(port, "/mcp/wrong", &host, None);
    assert!(code == 404 || code == 401, "{code}");
    // a foreign Host header (DNS rebinding) is refused
    let (code, _) = post_init(port, &format!("/mcp/{token}"), "evil.example", None);
    assert_eq!(code, 403);
    let (code, _) = raw(port, &format!("GET /health HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"));
    assert_eq!(code, 200);
    // the scheme is case-insensitive
    let (code, _) = raw(port, &format!("GET /health HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: bearer {token}\r\nConnection: close\r\n\r\n"));
    assert_eq!(code, 200);
    // a browser page from another origin is refused; the server's own origin is fine
    let get = |origin: &str| raw(port, &format!("GET /health/{token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n")).0;
    assert_eq!(get("https://evil.example"), 403);
    assert_eq!(get("null"), 403);
    assert_eq!(get(&format!("http://localhost:{}", port + 1)), 403);
    assert_eq!(get(&format!("http://127.0.0.1:{port}")), 200);
    let (code, _) = raw(port, &format!("GET /bundle/{token}?name=room&target=Dev HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert_eq!(code, 200);
    // oversized bodies are refused from the Content-Length header alone, before
    // any of the body is read. So the client sends only the headers and waits
    // (Expect: 100-continue, as curl does for large uploads): writing the body
    // after the refusal hits a closed socket (EPIPE on Linux), and the reset that
    // unread data causes can drop the 413 before the client reads it.
    let (code, body) = raw(
        port,
        &format!(
            "POST /mcp/{token} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
            seogo::server::MAX_BODY + 1
        ),
    );
    assert_eq!(code, 413, "{body}");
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
    let mut s = Stdio1::start_env(&fx, &[("SEOGO_TEST_PANIC_TOOL", "workspace_check")]);
    let e = s.call("workspace_check", json!({})).unwrap_err();
    assert!(e.contains("internal error in workspace_check"), "{e}");
    let v = s.call("workspace_types", json!({})).unwrap();
    assert!(v["types"].is_array(), "{v}");
}

// ------------------------------------------------------------------ public API shape (stage 2)

fn tool_list(s: &mut Stdio1) -> Vec<Value> {
    s.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone()
}

#[test]
fn unknown_arguments_are_refused_and_errors_are_structured() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    // an unknown argument is an error, not silently ignored, in the same
    // JSON shape as every other error
    let e = s.call("node_get", json!({"id": "0001", "owner": "x"})).unwrap_err();
    assert!(e.contains("unknown field"), "{e}");
    let j: Value = serde_json::from_str(&e).unwrap_or_else(|_| panic!("not JSON: {e}"));
    assert_eq!(j["error"]["code"], "invalid_argument", "{j}");
    // an unknown tool is a protocol error that carries the same object in `data`
    let r = s.request("tools/call", json!({"name": "no_such_tool", "arguments": {}}));
    assert_eq!(r["error"]["data"]["error"]["code"], "unavailable", "{r}");
    assert!(!r["error"]["message"].as_str().unwrap().starts_with('{'), "{r}");
    let e = s.call("memory_add", json!({"id": "0001", "text": "x", "owner": "0001", "room": "Dev", "actor": "a"})).unwrap_err();
    assert!(e.contains("unknown field"), "{e}");
    // errors are {"error": {code, message, hint}}
    let e = s.call("node_get", json!({"id": "no-such-person"})).unwrap_err();
    let v: Value = serde_json::from_str(&e).unwrap();
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("node_search"));
    let e = s.call("memory_add", json!({"id": "0001", "text": "x", "room": "HR", "actor": "a"})).unwrap_err();
    assert_eq!(serde_json::from_str::<Value>(&e).unwrap()["error"]["code"], "permission_denied", "{e}");
}

#[test]
fn tools_carry_annotations_and_answers_are_compact() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    let tools = tool_list(&mut s);
    let ann = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n}"))["annotations"].clone();
    assert_eq!(ann("node_get")["readOnlyHint"], true);
    assert_eq!(ann("node_end")["destructiveHint"], true);
    assert_eq!(ann("memory_add")["readOnlyHint"], false);
    assert_eq!(ann("memory_add")["idempotentHint"], true);
    for old in ["get", "get_many", "list_types", "bundle", "node_delete", "node_replace", "query", "search", "related", "check"] {
        assert!(!tools.iter().any(|t| t["name"] == old), "old name {old} is gone");
    }
    // compact JSON, and `fields` returns only the fields asked for
    let r = s.request("tools/call", json!({"name": "node_get", "arguments": {"id": "0001", "fields": ["name"]}}));
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("\n "), "compact: {text}");
    let v: Value = serde_json::from_str(text).unwrap();
    assert_eq!(v["fields"].as_object().unwrap().len(), 1, "{v}");
    assert!(v.get("docs").is_none() && v.get("relations").is_none() && v.get("text").is_none(), "{v}");
}

#[test]
fn large_answers_come_in_parts() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    // lists: limit, offset and a next hint
    let v = s.call("node_query", json!({"type": "person", "limit": 2})).unwrap();
    assert_eq!(v["count"], 2);
    assert_eq!(v["truncated"], true, "{v}");
    let n = v["next"]["offset"].as_u64().unwrap();
    let v2 = s.call("node_query", json!({"type": "person", "limit": 2, "offset": n})).unwrap();
    assert_ne!(v["nodes"][0]["id"], v2["nodes"][0]["id"]);
    // a bundle in parts joins back to the whole text
    let full = s.call("context_bundle", json!({"name": "room", "id": "Dev", "max_bytes": 0})).unwrap();
    let full = full.as_str().unwrap().to_string();
    let mut joined = String::new();
    let mut offset = 0;
    for _ in 0..50 {
        let part = s.call("context_bundle", json!({"name": "room", "id": "Dev", "max_bytes": 200, "offset": offset})).unwrap();
        let part = part.as_str().unwrap().to_string();
        match part.split_once("\n<!-- seogo: truncated at byte ") {
            Some((body, rest)) => {
                joined.push_str(body);
                offset = rest.split_whitespace().next().unwrap().parse().unwrap();
            }
            None => {
                joined.push_str(&part);
                break;
            }
        }
    }
    assert_eq!(joined, full);
    // table of contents
    let toc = s.call("context_bundle", json!({"name": "room", "id": "Dev", "mode": "toc"})).unwrap();
    assert!(toc["sections"].as_array().unwrap().len() >= 2, "{toc}");
    assert_eq!(toc["bytes"].as_u64().unwrap() as usize, full.len());
    // only the size, by part: the same over MCP and on the command line
    let size = s.call("context_bundle", json!({"name": "room", "id": "Dev", "mode": "size"})).unwrap();
    assert_eq!(size["targets"][0]["bytes"].as_u64().unwrap() as usize, full.len(), "{size}");
    let (code, out, err) = cli(&fx, &["bundle", "room", "Dev", "--size"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), size);
    // without a target: every target
    let (_, out, _) = cli(&fx, &["bundle", "room", "--size"]);
    assert!(serde_json::from_str::<Value>(&out).unwrap()["targets"].as_array().unwrap().len() >= 3, "{out}");
    assert!(s.call("context_bundle", json!({"name": "room", "id": "Dev", "mode": "sizes"})).unwrap_err().to_string().contains("size"));
}

#[test]
fn the_parts_of_an_answer_keep_the_speaker_that_was_chosen() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml").replace("people = \"full\"\n", "pick_random = 1\n");
    fx.write("seogo.toml", &cfg);
    fx.write("people/0001-ada/NOTES.md", &format!("# Notes\n\n{}", "Ada has a long story.\n".repeat(200)));
    fx.write("people/0002-bora/NOTES.md", &format!("# Notes\n\n{}", "Bora has a long story.\n".repeat(200)));
    let mut s = Stdio1::start(&fx);
    for args in [json!({"for": "How are you?"}), json!({"pick": 1}), json!({"for": "Ada, how are you?"})] {
        let mut first = json!({"name": "room", "id": "Dev", "max_bytes": 3000});
        first.as_object_mut().unwrap().extend(args.as_object().unwrap().clone());
        let t = s.call("context_bundle", first.clone()).unwrap();
        let t = t.as_str().unwrap();
        let (mut all, note) = t.rsplit_once("\n<!-- seogo: truncated").map(|(a, b)| (a.to_string(), b.to_string())).unwrap();
        // the note names the speaker; a new pick could be somebody else
        let ids: Value = serde_json::from_str(&note[note.find("ids=").unwrap() + 4..note.find(" instead of for and pick").unwrap()]).unwrap();
        assert_eq!(ids.as_array().unwrap().len(), 1, "{note}");
        let mut offset: u64 = note.split("offset=").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        loop {
            let t = s.call("context_bundle", json!({"name": "room", "id": "Dev", "max_bytes": 3000, "ids": ids, "offset": offset})).unwrap();
            let t = t.as_str().unwrap();
            match t.rsplit_once("\n<!-- seogo: truncated") {
                Some((part, note)) => {
                    all.push_str(part);
                    offset = note.split("offset=").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
                }
                None => {
                    all.push_str(t);
                    break;
                }
            }
        }
        let who = if ids[0] == "0001" { "Ada" } else { "Bora" };
        assert_eq!(all.matches(&format!("{who} has a long story.\n")).count(), 200, "{all}");
        assert_eq!(all.matches("has a long story.").count(), 200, "only that one");
        assert!(all.ends_with("room ready\n"), "{all}");
        // the same call with an offset would choose again
        first["offset"] = json!(offset);
        assert!(s.call("context_bundle", first).unwrap_err().to_string().contains("give the ids"));
    }
    // a part is never smaller than the card
    let t = s.call("context_bundle", json!({"name": "room", "id": "Dev", "for": "Ada, look.", "max_bytes": 10})).unwrap();
    assert!(t.as_str().unwrap().contains("called in the message") && t.as_str().unwrap().contains("ids=[\"0001\"]"), "{t}");
    let v = s.call("context_bundle", json!({"name": "room", "id": "Dev", "for": "Ada, look.", "mode": "toc"})).unwrap();
    assert!(v["hint"].as_str().unwrap().contains("ids=[\"0001\"]"), "{v}");
    assert!(s.call("context_bundle", json!({"name": "room", "id": "Dev", "pick": 1, "mode": "size"})).unwrap_err().to_string().contains("takes ids"));
    // the command line, without a server; the code is on the card
    let (_, out, _) = cli(&fx, &["bundle", "room", "Dev"]);
    let room = format!("room:{}", &out.split("have=[\"room:").nth(1).unwrap()[..8]);
    let (code, out, err) = cli(&fx, &["bundle", "room", "Dev", "--for", "Ada, look.", "--have", &room]);
    assert!(code == 0 && out.contains("called in the message") && out.contains("Not sent again") && !out.contains("# Dev room"), "{err}{out}");
    let (_, out, _) = cli(&fx, &["bundle", "room", "Dev", "--pick", "2"]);
    assert!(out.contains("Ada has a long story.") && out.contains("Bora has a long story."), "{out}");
}

#[test]
fn recent_memories_and_dry_run_summaries() {
    let fx = common::fixture();
    for (d, t) in [("2026-01-05", "First."), ("2026-01-06", "Second."), ("2026-01-07", "Third.")] {
        seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "0002", text: t, date: Some(d), source: "t", ..Default::default() }).unwrap();
    }
    let cfg = fx.ws.config().unwrap();
    let token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let mut s = Stdio1::start(&fx);
    let b = s.call("context_bundle", json!({"name": "room", "id": "Dev", "recent_memories": 1, "max_bytes": 0})).unwrap();
    let b = b.as_str().unwrap();
    assert!(b.contains("Third.") && !b.contains("First."), "{b}");
    assert!(b.contains("latest 1 of 3"), "{b}");
    // dry runs summarise by default; diff=true shows the diff
    let args = json!({"id": "0002", "docs": {"NOTES.md": "new notes\n"}, "dry_run": true, "room": "HR", "room_token": token, "actor": "a"});
    let v = s.call("node_update", args.clone()).unwrap();
    assert!(v["files"][0].get("diff").is_none(), "{v}");
    assert!(v["files"][0]["added_lines"].as_u64().unwrap() >= 1, "{v}");
    let mut with = args;
    with["diff"] = json!(true);
    let v = s.call("node_update", with).unwrap();
    assert!(v["files"][0]["diff"].as_str().unwrap().contains("+new notes"), "{v}");
    // write results name the resolved target
    let v = s.call("node_update", json!({"id": "Cy Young", "docs": {"NOTES.md": "x\n"}, "room": "HR", "room_token": token, "actor": "a"})).unwrap();
    assert_eq!(v["target"]["id"], "0003", "{v}");
}

/// One MCP session over HTTP (session id header, SSE answers).
struct HttpSession {
    port: u16,
    path: String,
    extra: String,
    session: String,
    next: u64,
}

impl HttpSession {
    fn post(&self, body: &Value) -> (u16, String) {
        let b = body.to_string();
        let sess = if self.session.is_empty() { String::new() } else { format!("Mcp-Session-Id: {}\r\n", self.session) };
        raw(
            self.port,
            &format!(
                "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}{sess}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                self.path,
                self.port,
                self.extra,
                b.len()
            ),
        )
    }
    fn start(port: u16, path: &str, extra: &str) -> HttpSession {
        let mut s = HttpSession { port, path: path.into(), extra: extra.into(), session: String::new(), next: 2 };
        let (code, text) = s.post(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}));
        assert_eq!(code, 200, "{text}");
        s.session = text
            .lines()
            .find_map(|l| l.to_lowercase().starts_with("mcp-session-id:").then(|| l.split_once(':').unwrap().1.trim().to_string()))
            .unwrap_or_default();
        s.post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let (_, text) = self.post(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        text.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|v| v["id"] == id)
            .or_else(|| text.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok()))
            .unwrap_or_else(|| panic!("no answer: {text}"))
    }
}

fn start_http(fx: &common::Fx) -> (running::Server, u16, String) {
    let (srv, port) = running::serve(fx);
    let token = seogo::client::read_token(&fx.ws.config().unwrap().server.token_file).unwrap();
    (srv, port, token)
}

/// Q1: a connection bound to a room (headers or URL) fills in room and
/// room_token, refuses different values, and lists only what that room may do.
#[test]
fn http_connections_can_be_bound_to_a_room() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let hr = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let toml = fx.read("seogo.toml").replacen("name = \"member\"\ngroups = [\"read\", \"memory\"]", "name = \"member\"\ngroups = [\"memory\"]", 1);
    assert!(toml.contains("groups = [\"memory\"]"));
    fx.write("seogo.toml", &toml);
    let (_srv, port, token) = start_http(&fx);
    let names = |v: &Value| v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    // unbound: everything configured is listed
    let mut plain = HttpSession::start(port, &format!("/mcp/{token}"), "");
    assert!(names(&plain.request("tools/list", json!({}))).contains(&"node_create".to_string()));
    // bound by headers to HR: writes need no room arguments
    let mut s = HttpSession::start(port, &format!("/mcp/{token}"), &format!("X-Seogo-Room: HR\r\nX-Seogo-Room-Token: {hr}\r\n"));
    let r = s.request("tools/call", json!({"name": "node_update", "arguments": {"id": "0002", "docs": {"NOTES.md": "bound\n"}, "actor": "a"}}));
    assert_ne!(r["result"]["isError"], true, "{r}");
    assert_eq!(fx.read("people/0002-bora/NOTES.md"), "bound\n");
    // reads use the bound room's role too: the default role here cannot read,
    // HR can (and `types` limits only its writes)
    let r = s.request("tools/call", json!({"name": "node_query", "arguments": {"type": "room"}}));
    assert_ne!(r["result"]["isError"], true, "{r}");
    let r = plain.request("tools/call", json!({"name": "node_query", "arguments": {"type": "room"}}));
    assert!(r.to_string().contains("may not use read tools"), "{r}");
    // a different room in the arguments is refused
    let r = s.request("tools/call", json!({"name": "memory_add", "arguments": {"id": "0002", "text": "x", "room": "Dev", "actor": "a"}}));
    assert!(r.to_string().contains("differs from the identity bound"), "{r}");
    // bound by URL query to a room without persona rights: person writes are hidden
    let dev = seogo::perms::issue_room_token(&cfg, "Dev").unwrap();
    let mut d = HttpSession::start(port, &format!("/mcp/{token}?room_token={dev}"), "");
    let listed = names(&d.request("tools/list", json!({})));
    assert!(!listed.contains(&"node_create".to_string()) && listed.contains(&"memory_add".to_string()), "{listed:?}");
    // a wrong token is refused
    let mut w = HttpSession::start(port, &format!("/mcp/{token}"), "X-Seogo-Room-Token: nope\r\n");
    let r = w.request("tools/call", json!({"name": "memory_add", "arguments": {"id": "0002", "text": "x", "actor": "a"}}));
    assert!(r.to_string().contains("not known"), "{r}");
}

/// Saving what waits is for everybody, also where no role may change the
/// workspace, and is listed only where answered writes can wait. The keeper is
/// changed by a role that may, whatever waits; a write is undone by whoever may write.
#[test]
fn the_tools_for_answered_writes_are_listed_where_there_are_some() {
    let fx = common::fixture();
    let dev = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "Dev").unwrap();
    let listed = || {
        let (_srv, port, token) = start_http(&fx);
        [String::new(), format!("?room_token={dev}")].map(|bound| {
            let v = HttpSession::start(port, &format!("/mcp/{token}{bound}"), "").request("tools/list", json!({}));
            let has = |name: &str| v["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == name);
            [has("workspace_flush"), has("write_resolve"), has("workspace_keeper"), has("workspace_undo")]
        })
    };
    assert_eq!(listed(), [[false, false, false, true]; 2]);
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let file = fx.dir.path().join("config").join("workspaces").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[accept]\nmode = \"async\"\n").unwrap();
    assert_eq!(listed(), [[true, true, false, true]; 2]);
    let more = "groups = [\"read\", \"memory\", \"persona\", \"resource\", \"wiki\"]";
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains(more));
    fx.write("seogo.toml", &cfg.replacen(more, &more.replace("\"wiki\"", "\"wiki\", \"workspace\""), 1));
    assert_eq!(listed(), [[true, true, true, true], [true, true, false, true]]);
}

// ------------------------------------------------------------------ CLI (clap, seogo call)

fn cli(fx: &common::Fx, args: &[&str]) -> (i32, String, String) {
    let o = common::seogo()
        .arg("--workspace")
        .arg(fx.root())
        .args(args)
        .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
        .env("SEOGO_LOG_DIR", fx.dir.path().join("logs"))
        .output()
        .unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

#[test]
fn cli_refuses_unknown_options_and_calls_tools() {
    let fx = common::fixture();
    // an unknown option is an error
    let (code, _, err) = cli(&fx, &["check", "--frobnicate"]);
    assert_ne!(code, 0);
    assert!(err.contains("--frobnicate"), "{err}");
    let (code, _, _) = cli(&fx, &["memory", "add", "--owner", "0001", "--text", "x", "--room", "Dev", "--actor", "a", "--tagz", "y"]);
    assert_ne!(code, 0);
    // seogo call goes through the MCP tool, with the same answers and errors
    let (code, out, err) = cli(&fx, &["call", "node_get", "--json", r#"{"id": "0001", "fields": ["name"]}"#]);
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["fields"]["name"], "Ada Lovelace", "{v}");
    let (code, out, _) = cli(&fx, &["call", "node_get", "--json", r#"{"id": "0001", "bogus": 1}"#]);
    assert_eq!(code, 1);
    assert!(out.contains("unknown field"), "{out}");
    let (code, out, _) = cli(&fx, &["call", "no_such_tool"]);
    assert_eq!(code, 1);
    assert!(serde_json::from_str::<Value>(out.trim()).unwrap()["error"]["code"].is_string(), "{out}");
    // a bundle through the MCP tool is byte for byte the CLI bundle
    let (_, via_cli, _) = cli(&fx, &["bundle", "room", "01"]);
    let (code, via_mcp, err) = cli(&fx, &["call", "context_bundle", "--json", r#"{"name": "room", "id": "01", "max_bytes": 0}"#]);
    assert_eq!(code, 0, "{err}");
    assert!(via_cli.len() > 100);
    assert_eq!(via_mcp, via_cli);
    // so is the guide; a topic there is none of is refused
    let (_, via_cli, _) = cli(&fx, &["guide", "person", "--lang", "en"]);
    let (code, via_mcp, err) = cli(&fx, &["call", "workspace_guide", "--json", r#"{"topic": "person", "lang": "en"}"#]);
    assert_eq!(code, 0, "{err}");
    assert!(via_cli.contains("## Add a person"), "{via_cli}");
    assert_eq!(via_mcp, via_cli);
    assert_ne!(cli(&fx, &["guide", "nothing"]).0, 0);
    // query lists nodes of one type
    let (code, out, err) = cli(&fx, &["query", "room", "--fields", "name"]);
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert!(v["count"].as_u64().unwrap() >= 2, "{v}");
    // .seogo is never read as workspace content
    fx.write(".seogo/stray.md", "# Stray\n\nqwertyuniq\n");
    fx.ws.invalidate();
    let (_, out, _) = cli(&fx, &["search", "qwertyuniq"]);
    assert_eq!(serde_json::from_str::<Value>(out.trim()).unwrap()["count"], 0, "{out}");
    // check prints JSON even when the workspace cannot load
    fx.write("seogo.toml", "this is = not [valid toml");
    let (code, out, _) = cli(&fx, &["check"]);
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], false, "{v}");
}

/// The DESIGN tool table names exactly the tools the server has.
#[test]
fn design_tool_table_matches_the_server() {
    let fx = common::fixture();
    // a tool that no room may use is not listed
    let config = fx.read("seogo.toml").replace("\"resource\", \"wiki\"]", "\"resource\", \"wiki\", \"workspace\"]");
    assert!(config.contains("\"workspace\""));
    fx.write("seogo.toml", &config);
    let mut s = Stdio1::start(&fx);
    let mut have: Vec<String> = tool_list(&mut s).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    have.sort();
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/DESIGN.md")).unwrap();
    let section = doc.split("## 6. Tool summary").nth(1).unwrap().split("\n## ").next().unwrap();
    let mut listed: Vec<String> = section.lines().filter_map(|l| l.strip_prefix("| `")).filter_map(|l| l.split('`').next()).map(String::from).collect();
    listed.sort();
    // in the table, but not offered while nothing is answered first
    for later in [seogo::saver::FLUSH, seogo::resolve::TOOL] {
        listed.remove(listed.iter().position(|t| t == later).unwrap());
    }
    assert_eq!(listed, have);
}

/// A room whose guide is older still calls them.
#[test]
fn unlisted_tools_still_answer() {
    let fx = common::fixture();
    fx.write("people/0001-ada/avatar.webp", "fakeimage");
    let a = seogo::write::RegisterArgs { owner: "0001", kind: "avatar", path: Some("people/0001-ada/avatar.webp"), source: None, description: "face" };
    let c = common::hr();
    let o = seogo::write::Opts { caller: &c, tool: "resource_register", dry_run: false, confirm: None, date: None };
    let id = seogo::write::resource_register(&fx.ws, &a, &o).unwrap()["id"].as_str().unwrap().to_string();
    let mut s = Stdio1::start(&fx);
    let have: Vec<String> = tool_list(&mut s).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    for t in seogo::server::UNLISTED {
        assert!(!have.iter().any(|h| h == t), "{t}");
    }
    let old = s.call("node_query", json!({"type": "person"})).unwrap();
    let new = s.call("node_get", json!({"type": "person"})).unwrap();
    assert!(old["count"].as_u64() > Some(0) && old["nodes"] == new["nodes"], "{old} {new}");
    assert!(old["deprecated"].as_str().unwrap().contains("node_get with type and filter") && new.get("deprecated").is_none(), "{old}");
    // node_get says of a resource what resource_get said
    for (changed, ok) in [(false, true), (true, false)] {
        if changed {
            fx.write("people/0001-ada/avatar.webp", "another");
        }
        let old = s.call("resource_get", json!({"id": id})).unwrap();
        let new = s.call("node_get", json!({"id": id})).unwrap();
        assert_eq!((&old["hash_ok"], &new["hash_ok"]), (&json!(ok), &json!(ok)), "{new}");
        for (k, v) in old.as_object().unwrap().iter().filter(|(k, _)| *k != "deprecated") {
            let there = if k == "exists" { &new["present"] } else { new.get(k).unwrap_or(&new["fields"][k]) };
            assert_eq!(v, there, "{k}");
        }
        assert!(!new["absolute_path"].as_str().unwrap().contains("//"), "{new}");
        assert!(std::path::Path::new(new["absolute_path"].as_str().unwrap()).is_file(), "{new}");
        assert!(old["deprecated"].as_str().unwrap().ends_with("use node_get with id"), "{old}");
    }
}

// ------------------------------------------------------------------ writes without a [write] table

fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A memory entry that is already committed can be corrected and archived
/// through MCP, and `seogo commit` picks up every file those writes changed
/// (the audit entry carries the content before the write).
#[test]
fn memory_update_and_forget_through_mcp_are_committed() {
    let fx = common::fixture();
    let root = fx.root();
    git_in(root, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git_in(root, &["config", k, v]);
    }
    std::fs::write(root.join(".gitignore"), "/.seogo/local/\n").unwrap();
    git_in(root, &["add", "-A"]);
    git_in(root, &["commit", "-q", "-m", "init"]);
    let mut s = Stdio1::start(&fx);
    let who = json!({"room": "Dev", "actor": "tester"});
    let args = |extra: Value| {
        let mut a = who.clone();
        a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        a
    };
    let added = s.call("memory_add", args(json!({"id": "0001", "text": "First fact.", "tags": ["history"]}))).unwrap();
    let id = added["item"]["id"].as_str().unwrap().to_string();
    let c = seogo::write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["files"].as_array().unwrap().len(), 1, "{c}");
    // correct it (append mode: the old file is archived, a new one is added)
    let upd = s.call("memory_update", args(json!({"id": id, "text": "First fact, corrected."}))).unwrap();
    assert!(upd.get("warning").is_none(), "{upd}");
    let new_id = upd["item"]["id"].as_str().unwrap().to_string();
    let c = seogo::write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["skipped"], json!([]), "{c}");
    assert_eq!(c["files"].as_array().unwrap().len(), 2, "{c}");
    // archive the corrected one
    s.call("memory_forget", args(json!({"id": new_id, "reason": "no longer true"}))).unwrap();
    let c = seogo::write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["skipped"], json!([]), "{c}");
    assert_eq!(c["files"].as_array().unwrap().len(), 1, "{c}");
    let status = git_in(root, &["status", "--porcelain", "--untracked-files=all"]);
    assert_eq!(status, "", "the working tree is clean after seogo commit (lock files are ignored)");
}

/// H4: a token file that cannot be read as a token is never replaced; only a
/// missing file is created, and secrets inside the workspace are refused.
#[test]
fn unreadable_token_files_are_never_overwritten() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("test.bin");
    std::fs::write(&f, [0xFF, 0xFE, 0xFD]).unwrap();
    let e = seogo::server::load_or_create_token(f.to_str().unwrap()).unwrap_err();
    assert!(e.contains("not a token"), "{e}");
    assert_eq!(std::fs::read(&f).unwrap(), vec![0xFF, 0xFE, 0xFD], "left as it was");
    // a value that would not be safe in a URL path
    std::fs::write(&f, "abc/def?ghijklmnopqrst").unwrap();
    assert!(seogo::server::load_or_create_token(f.to_str().unwrap()).is_err());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "abc/def?ghijklmnopqrst");
    // a missing file is created once and then read back
    let n = d.path().join("sub/new.token");
    let t = seogo::server::load_or_create_token(n.to_str().unwrap()).unwrap();
    assert_eq!(seogo::server::load_or_create_token(n.to_str().unwrap()).unwrap(), t);
    let left: Vec<_> = std::fs::read_dir(d.path().join("sub")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "no temporary file left: {left:?}");
    // a token file inside the workspace is refused when the config loads
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml");
    let secrets = fx.token_dir().join("token").to_string_lossy().replace('\\', "/");
    let ws = fx.root().to_path_buf();
    let inside = ws.join("inside.token").to_string_lossy().replace('\\', "/");
    fx.write("seogo.toml", &cfg.replace(&secrets, &inside));
    let e = seogo::store::Workspace::open(&ws, None).map(|_| ()).unwrap_err();
    assert!(e.contains("inside the workspace"), "{e}");
}

/// H4: a corrupt room token file is not rewritten when a room token is issued.
#[test]
fn corrupt_room_token_files_are_not_rewritten() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let f = cfg.permissions.room_tokens_file.clone().unwrap();
    std::fs::write(&f, [0xFF, 0xFE]).unwrap();
    assert!(seogo::perms::issue_room_token(&cfg, "HR").is_err());
    assert_eq!(std::fs::read(&f).unwrap(), vec![0xFF, 0xFE]);
}

/// L1: a limit of 0 or over the maximum is refused (0 would page forever),
/// a huge offset does not overflow, and one item over max_bytes is flagged.
#[test]
fn list_limits_are_checked_and_paging_always_moves_on() {
    let fx = common::fixture();
    let mut s = Stdio1::start(&fx);
    for bad in [0usize, 1001] {
        let e = s.call("node_query", json!({"type": "person", "limit": bad})).unwrap_err();
        assert!(e.contains("out of range"), "{e}");
    }
    let v = s.call("node_query", json!({"type": "person", "offset": u64::MAX})).unwrap();
    assert_eq!(v["count"], 0, "{v}");
    let v = s.call("node_query", json!({"type": "person", "limit": 1, "max_bytes": 10})).unwrap();
    assert_eq!(v["count"], 1, "{v}");
    assert_eq!(v["item_over_max_bytes"], true, "{v}");
    assert_eq!(v["next"]["offset"], 1, "{v}");
}

/// Re-review D: authentication reads room tokens by the same rules as
/// issuing: a weak key is refused (not accepted as HR's token), a broken
/// file or a linked one is refused, and no error shows the file's text.
#[test]
fn room_token_auth_uses_the_issuing_rules() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let f = std::path::PathBuf::from(cfg.permissions.room_tokens_file.clone().unwrap());
    let req = |tok: &'static str| seogo::perms::Request {
        group: "persona",
        node_type: Some("person"),
        room: Some("HR"),
        room_token: Some(tok),
        actor: Some("t"),
        write: true,
    };
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, "weakkey = \"HR\"\n").unwrap();
    let e = seogo::perms::authorize(&cfg, &req("weakkey")).unwrap_err();
    assert!(!e.contains("weakkey"), "{e}");
    assert!(e.contains("not a valid token"), "{e}");
    // a broken file: the parser's message would quote the line
    std::fs::write(&f, "Secret0123456789abcdef = \n").unwrap();
    let e = seogo::perms::authorize(&cfg, &req("Secret0123456789abcdef")).unwrap_err();
    assert!(!e.contains("Secret0123456789abcdef"), "{e}");
    // a good file still works
    let good = "Good0123456789abcdefXYZ";
    std::fs::write(&f, format!("{good} = \"HR\"\n")).unwrap();
    assert_eq!(seogo::perms::authorize(&cfg, &req("Good0123456789abcdefXYZ")).unwrap().role, "hr");
    // a linked token file is refused
    let real = f.with_file_name("real.toml");
    std::fs::rename(&f, &real).unwrap();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&real, &f).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&real, &f).is_ok();
    if linked {
        let e = seogo::perms::authorize(&cfg, &req("Good0123456789abcdefXYZ")).unwrap_err();
        assert!(e.contains("link"), "{e}");
    } else {
        eprintln!("symlinks not permitted here; link case skipped");
    }
}

/// Over MCP an ambiguous lookup is an error result with `code: ambiguous`,
/// a hint and the candidates; `type` picks one, and node_related takes the
/// optional `related_type`.
#[test]
fn ambiguous_lookup_is_an_error_with_candidates() {
    let fx = common::fixture();
    fx.write(
        "resources.jsonl",
        "{\"date\": \"2026-01-01\", \"op\": \"register\", \"id\": \"01\", \"owner\": \"0001\", \"owner_type\": \"person\", \"kind\": \"avatar\", \"path\": \"media/a.jpg\", \"sha256\": \"x\", \"bytes\": 1, \"mime\": \"image/jpeg\", \"description\": \"\", \"mode\": \"link\"}\n",
    );
    let mut s = Stdio1::start(&fx);
    for (tool, args) in [("node_get", json!({"id": "01"})), ("node_get", json!({"ids": ["01"]})), ("node_related", json!({"id": "01"}))] {
        let e: Value = serde_json::from_str(&s.call(tool, args).unwrap_err()).unwrap();
        let err = &e["error"];
        assert_eq!(err["code"], "ambiguous", "{e}");
        assert_eq!(err["hint"], "call again with type set to one of: room, resource", "{e}");
        let c: Vec<(&str, &str)> = err["candidates"].as_array().unwrap().iter().map(|c| (c["type"].as_str().unwrap(), c["id"].as_str().unwrap())).collect();
        assert_eq!(c, [("room", "01"), ("resource", "01")], "{e}");
        assert!(err["message"].as_str().unwrap().contains("give type"), "{e}");
    }
    assert_eq!(s.call("node_get", json!({"id": "01", "type": "room"})).unwrap()["type"], "room");
    // related_type: optional; without it the answer is the same as before
    let all = s.call("node_related", json!({"id": "01", "type": "room"})).unwrap();
    assert!(all["related"].as_array().unwrap().iter().any(|r| r["type"] == "person"), "{all}");
    let people = s.call("node_related", json!({"id": "0001", "depth": 2, "related_type": "person"})).unwrap();
    let r = people["related"].as_array().unwrap();
    assert!(!r.is_empty() && r.iter().all(|x| x["type"] == "person"), "{people}");
    let rooms = s.call("node_related", json!({"id": "0001", "related_type": "room"})).unwrap();
    assert_eq!(rooms["count"], 1, "{rooms}");
    assert_eq!(rooms["related"][0]["via_type"], "person", "{rooms}");
    let e: Value = serde_json::from_str(&s.call("node_related", json!({"id": "0001", "related_type": "nope"})).unwrap_err()).unwrap();
    assert!(e["error"]["message"].as_str().unwrap().contains("unknown type"), "{e}");
}

// ------------------------------------------------------------------ call log

/// Every tool call over stdio leaves one log line with its time, tool,
/// outcome, size and steps, and never a token, confirm code or text body.
/// workspace_check in a git repository answers over stdio (git once
/// inherited the MCP pipe as its stdin and hung on Windows).
#[test]
fn stdio_calls_are_logged_without_secrets_and_check_answers() {
    let fx = common::fixture();
    git_in(fx.root(), &["init", "-q"]);
    let logs = fx.dir.path().join("logs");
    let (tx, rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let fx = std::sync::Arc::new(fx);
    let fx2 = fx.clone();
    std::thread::spawn(move || {
        let mut s = Stdio1::start(&fx2);
        let check = s.call("workspace_check", json!({}));
        let added = s.call("memory_add", json!({"id": "0001", "text": "PRIVATE-BODY tea", "dry_run": true, "room": "Dev", "actor": "a"}));
        let refused = s.call("memory_add", json!({"id": "0001", "text": "PRIVATE-BODY two", "room": "HR", "room_token": "WRONG-TOKEN-abcdefgh0123", "confirm": "CONFIRM-CODE-77", "actor": "a"}));
        let _ = tx.send((check, added, refused));
        // keep the server running until the log has been read
        let _ = done_rx.recv_timeout(Duration::from_secs(30));
    });
    let (check, added, refused) = rx.recv_timeout(Duration::from_secs(120)).expect("workspace_check over stdio did not answer in 120 s");
    assert!(check.unwrap()["nodes"].as_u64().unwrap() > 0);
    added.unwrap();
    refused.unwrap_err();
    // log lines are written off the request path: wait for all three
    let mut all = String::new();
    for _ in 0..100 {
        all = seogo::calllog::files(&logs).iter().map(|f| std::fs::read_to_string(&f.2).unwrap()).collect();
        if all.lines().count() >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = done_tx.send(());
    let entries: Vec<Value> = all.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(entries.len(), 3, "{all}");
    for secret in ["PRIVATE-BODY", "WRONG-TOKEN", "abcdefgh0123", "CONFIRM-CODE"] {
        assert!(!all.contains(secret), "{secret} in the log: {all}");
    }
    let check = entries.iter().find(|e| e["tool"] == "workspace_check").unwrap();
    assert_eq!(check["ok"], true);
    assert_eq!(check["transport"], "stdio");
    assert!(check["bytes"].as_u64().unwrap() > 0 && check["ms"].as_f64().is_some(), "{check}");
    for step in ["snapshot.signature", "check.bundles", "check.git_check_ignore", "wait.thread"] {
        assert!(check["steps"][step]["ms"].as_f64().is_some(), "{step} missing: {check}");
    }
    let refused = entries.iter().find(|e| e["ok"] == false).unwrap();
    assert_eq!(refused["tool"], "memory_add");
    assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
    assert_eq!(refused["args"]["room_token"], "str:24");
    assert_eq!(refused["args"]["text"], "str:16");
    assert_eq!(refused["args"]["confirm"], "str:15");
    // doctor reads the same folder
    let o = common::seogo().arg("--workspace").arg(fx.root()).arg("doctor").env("SEOGO_LOG_DIR", &logs).output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let item = v["items"].as_array().unwrap().iter().find(|i| i["check"] == "call log").unwrap().clone();
    assert!(item["detail"].as_str().unwrap().contains("3 calls, 1 failed (0 not caused by the request)"), "{item}");
}

/// `SEOGO_LOG=off` turns the log off.
#[test]
fn the_call_log_can_be_turned_off() {
    let fx = common::fixture();
    let mut s = Stdio1::start_env(&fx, &[("SEOGO_LOG", "off")]);
    s.call("workspace_types", json!({})).unwrap();
    drop(s);
    assert!(seogo::calllog::files(&fx.dir.path().join("logs")).is_empty());
}

// ------------------------------------------------------------------ file watcher

/// A change made outside seogo waits until the server is quiet; meanwhile
/// reads answer from the loaded snapshot and say so.
#[test]
fn reads_say_when_outside_changes_wait() {
    let fx = common::fixture();
    // never quiet, never overdue during the test: the change stays waiting
    let mut s = Stdio1::start_env(&fx, &[("SEOGO_IDLE_QUIET_MS", "600000"), ("SEOGO_IDLE_MAX_DELAY_MS", "600000")]);
    let v = s.call("node_get", json!({"id": "0001", "type": "person", "docs": ["NOTES.md"]})).unwrap();
    assert!(v.get("snapshot_stale").is_none(), "{v}");
    fx.write("people/0001-ada/NOTES.md", "# Notes — Ada Lovelace\n\nLikes coffee.\n");
    let t = std::time::Instant::now();
    let v = loop {
        let v = s.call("node_get", json!({"id": "0001", "type": "person", "docs": ["NOTES.md"]})).unwrap();
        if v.get("snapshot_stale").is_some() || t.elapsed() > Duration::from_secs(10) {
            break v;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(v["snapshot_stale"], true, "{v}");
    assert!(v["pending_changes"].as_u64().unwrap() >= 1, "{v}");
    assert!(v["snapshot_loaded_at"].as_str().unwrap().ends_with('Z'), "{v}");
    assert!(v.to_string().contains("Likes tea."), "the loaded snapshot answers: {v}");
    // text answers carry the same note as a last line
    let b = s.call("context_bundle", json!({"name": "room", "id": "Dev"})).unwrap();
    assert!(b.as_str().unwrap().trim_end().ends_with("-->") && b.as_str().unwrap().contains("<!-- seogo: snapshot_stale pending_changes="), "{b}");
    // a write is visible at once; it does not load changes of other files,
    // and reads go on saying that they wait
    s.call("memory_add", json!({"id": "0001", "text": "Plays chess.", "room": "Dev", "actor": "a"})).unwrap();
    let b = s.call("context_bundle", json!({"name": "room", "id": "Dev"})).unwrap();
    let b = b.as_str().unwrap();
    assert!(b.contains("Plays chess.") && b.contains("Likes tea.") && b.contains("snapshot_stale"), "{b}");
    // workspace_check reads the files as they are now
    s.call("workspace_check", json!({})).unwrap();
    let v = s.call("node_get", json!({"id": "0001", "type": "person", "docs": ["NOTES.md"]})).unwrap();
    assert!(v.to_string().contains("Likes coffee."), "{v}");
}

const NEVER_IDLE: [(&str, &str); 2] = [("SEOGO_IDLE_QUIET_MS", "600000"), ("SEOGO_IDLE_MAX_DELAY_MS", "600000")];

fn add_room(fx: &common::Fx) {
    let room = fx.read("rooms/01-dev.md").replace("Dev", "Lab");
    fx.write("rooms/07-lab.md", &room);
}

/// Wait until the server has seen an outside change (it is not applied).
fn wait_pending(s: &mut Stdio1) {
    for _ in 0..100 {
        if s.call("node_query", json!({"type": "person"})).unwrap().get("snapshot_stale").is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the change was not seen");
}

/// A room whose file was added moments ago: the lookup applies the waiting
/// changes and finds it instead of answering not_found.
#[test]
fn a_lookup_finds_a_new_file_among_waiting_changes() {
    let fx = common::fixture();
    let mut s = Stdio1::start_env(&fx, &NEVER_IDLE);
    let e = s.call("node_get", json!({"type": "room", "id": "Lab"})).unwrap_err();
    assert!(e.contains("not_found") && !e.contains("snapshot_stale"), "nothing waits: {e}");
    add_room(&fx);
    wait_pending(&mut s);
    let b = s.call("node_get", json!({"type": "room", "id": "Lab"})).unwrap();
    assert!(b.to_string().contains("Lab") && !b.to_string().contains("snapshot_stale"), "{b}");
}

/// When the reload takes too long the answer is not_found, and says that
/// changes wait and what to do.
#[test]
fn not_found_says_when_changes_still_wait() {
    let fx = common::fixture();
    let mut env = NEVER_IDLE.to_vec();
    env.push(("SEOGO_TEST_RELOAD_DELAY_MS", "9000"));
    let mut s = Stdio1::start_env(&fx, &env);
    add_room(&fx);
    wait_pending(&mut s);
    let t = std::time::Instant::now();
    let e = s.call("context_bundle", json!({"name": "room", "id": "Lab"})).unwrap_err();
    assert!(t.elapsed() < Duration::from_millis(8_500), "bounded: {:?}", t.elapsed());
    let v: Value = serde_json::from_str(&e).unwrap();
    assert_eq!(v["error"]["code"], "not_found", "{v}");
    assert_eq!(v["snapshot_stale"], true, "{v}");
    assert!(v["pending_changes"].as_u64().unwrap() >= 1 && v["snapshot_loaded_at"].is_string(), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("retry"), "{v}");
}

/// `seogo doctor` reports the running server's watcher.
#[test]
fn doctor_shows_the_server_watcher() {
    let fx = common::fixture();
    let (_srv, port, _t) = start_http(&fx);
    set_config(&fx, "port = 47821", &format!("port = {port}"));
    let (_, out, _) = cli(&fx, &["doctor"]);
    let v: Value = serde_json::from_str(&out).unwrap();
    let item = v["items"].as_array().unwrap().iter().find(|i| i["check"] == "watch").cloned().unwrap_or_default();
    assert_eq!(item["status"], "ok", "{v}");
    assert!(item["detail"].as_str().unwrap().starts_with("watching;"), "{item}");
}

#[test]
fn wiki_create_and_update_take_the_new_arguments() {
    let fx = common::fixture();
    let cfg = seogo::store::Workspace::open(fx.root(), None).unwrap().config().unwrap();
    let token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let mut s = Stdio1::start(&fx);
    let who = |mut v: Value| {
        v["room"] = json!("HR");
        v["room_token"] = json!(token);
        v["actor"] = json!("a");
        v
    };
    let v = s
        .call("wiki_page_create", who(json!({"title": "Note", "text": "body", "dir": "research", "frontmatter": {"kind": "research", "rooms": ["HR"]}})))
        .unwrap();
    assert_eq!(v["path"], "wiki/pages/research/note.md", "{v}");
    let e = s.call("wiki_page_create", who(json!({"title": "Bad", "text": "x", "dir": "../out"}))).unwrap_err();
    assert!(e.contains("invalid_argument"), "{e}");
    let g = s.call("wiki_page_get", json!({"id": "wiki/pages/research/note"})).unwrap();
    assert!(g["text"].as_str().unwrap().contains("rooms: [\"HR\"]"), "{g}");
    let e = s.call("wiki_page_update", who(json!({"id": "Note", "text": "new", "body_only": true, "expect_sha": "00"}))).unwrap_err();
    let sha = g["sha256"].as_str().unwrap();
    assert!(e.contains("\"code\":\"conflict\"") && e.contains(&format!("expect_sha={sha}")), "{e}");
    s.call("wiki_page_update", who(json!({"id": "Note", "text": "new", "body_only": true, "expect_sha": sha}))).unwrap();
    assert!(fx.read("wiki/pages/research/note.md").contains("kind: \"research\""));
    // move: a non-ASCII folder (Korean, as escapes), with the current hash
    let sha = s.call("wiki_page_get", json!({"id": "wiki/pages/research/note"})).unwrap()["sha256"].as_str().unwrap().to_string();
    let dir = "business/\u{bd80}\u{b3d9}\u{c0b0}/2026";
    let v = s.call("wiki_page_move", who(json!({"id": "wiki/pages/research/note", "dir": dir, "expect_sha": sha}))).unwrap();
    let new = format!("wiki/pages/{dir}/note.md");
    assert_eq!(v["path"], new.as_str(), "{v}");
    assert!(fx.read(&new).contains("kind: \"research\"") && !fx.root().join("wiki/pages/research/note.md").exists());
    let h = s.call("wiki_history", json!({"id": new})).unwrap();
    let last = h["changes_by_seogo"].as_array().unwrap().last().cloned().unwrap();
    assert_eq!(
        (last["tool"].as_str(), last["actor"].as_str(), last["from"].as_str()),
        (Some("wiki_page_move"), Some("a"), Some("wiki/pages/research/note.md")),
        "{h}"
    );
}

/// Many files over MCP: reading them takes longer than a write may wait to be
/// accepted, and the call is still answered.
#[test]
fn a_folder_of_pictures_is_registered_through_mcp() {
    let fx = common::fixture();
    fx.write("media/1.png", "1");
    fx.write("media/2.png", "2");
    let kinds = "kinds = [\n  { name = \"photo\", mode = \"link\", owner_types = [\"person\"], fields = [\"scene\"] },\n";
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"old/index.json\"\nitems = \"photos[]\"\nowner = \"who\"\n\n[wiki]\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", kinds, 1).replacen("\n[wiki]\n", catalog, 1));
    fx.write("old/3.png", "3");
    fx.write("old/index.json", &json!({"photos": [{"path": "old/3.png", "who": "0002"}]}).to_string());
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    let mut s = Stdio1::start_env(&fx, &[("SEOGO_TEST_READ_MS", "3000")]);
    let who = json!({"kind": "photo", "room": "HR", "actor": "tester", "room_token": token});
    let with = |more: Value| {
        let mut a = who.clone();
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        a
    };
    let v = s.call("resource_register", with(json!({"id": "0001", "path": "media", "fields": {"scene": "cafe"}}))).unwrap();
    assert_eq!((&v["registered"], &v["left"]), (&json!(2), &json!(0)), "{v}");
    // the log says where the time went; its line is written beside the answer, so it may come a little later
    let of = |l: &str| serde_json::from_str::<Value>(l).ok().filter(|l| l["tool"] == "resource_register" && l["steps"].is_object());
    let logged = || {
        let files = std::fs::read_dir(fx.dir.path().join("logs")).ok()?;
        files.filter_map(|f| std::fs::read_to_string(f.ok()?.path()).ok()).find_map(|log| log.lines().find_map(of))
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let steps = loop {
        match logged() {
            Some(l) => break l["steps"].clone(),
            None => assert!(std::time::Instant::now() < end, "no line in the call log"),
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(steps["read.files"]["ms"].as_f64().unwrap() >= 3000.0, "{steps}");
    // one big file as well
    fx.write("big/4.png", "4");
    let v = s.call("resource_register", with(json!({"id": "0001", "path": "big/4.png"}))).unwrap();
    assert!(v["ok"] == true && v["id"].is_string(), "{v}");
    let v = s.call("resource_list", json!({"kind": "photo", "where": {"scene": "cafe"}, "limit": 1})).unwrap();
    assert_eq!((&v["matches"], &v["count"], &v["next"]["offset"]), (&json!(2), &json!(1), &json!(1)), "{v}");
    // only what is shown is looked at; the numbers go on
    let v = s.call("resource_list", json!({"kind": "photo", "offset": 1, "limit": 1})).unwrap();
    assert!(v["count"] == 1 && v["resources"][0]["exists"] == true, "{v}");
    let id = v["resources"][0]["id"].clone();
    let mut change = with(json!({"ids": [id], "fields": {"scene": "sea"}}));
    change.as_object_mut().unwrap().remove("kind");
    assert_eq!(s.call("resource_update", change).unwrap()["ok"], true);
    assert!(s.call("resource_register", with(json!({"path": "media"}))).unwrap_err().contains("give the owner as `id`"));
    // the owners are in the catalog
    let v = s.call("resource_register", with(json!({"catalog": "old"}))).unwrap();
    assert_eq!((&v["registered"], &v["first"]), (&json!(1), &json!(["old/3.png"])), "{v}");
    assert!(s.call("resource_register", with(json!({"catalog": "old", "path": "media"}))).unwrap_err().contains("give no path"));
}

// ------------------------------------------------------------------ a room that changed

/// Changes of files are taken in at once, not when the server has been idle for a while.
const AT_ONCE: [(&str, &str); 2] = [("SEOGO_IDLE_QUIET_MS", "50"), ("SEOGO_IDLE_MAX_DELAY_MS", "100")];

fn start_quick(fx: &common::Fx) -> (running::Server, u16, String) {
    let (srv, port) = running::serve_as(fx, "state", |c| c.envs(AT_ONCE).spawn().unwrap());
    let token = seogo::client::read_token(&fx.ws.config().unwrap().server.token_file).unwrap();
    (srv, port, token)
}

/// The team fixture with rules and a room card.
fn with_card() -> common::Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    let team = fx.read("seogo.toml").replace("people = \"full\"\n", "");
    fx.write("seogo.toml", &(team + include_str!("fixtures/bundles.toml")));
    fx
}

/// The last rule is another one.
fn new_rule(fx: &common::Fx, text: &str) {
    let was = include_str!("fixtures/RULES.md");
    let now = was.replacen("Speak one at a time.", text, 1);
    assert_ne!(was, now);
    fx.write("RULES.md", &now);
}

impl HttpSession {
    /// The text of an answer, and whether it is an error.
    fn tool(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let text = r["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("no text: {r}"));
        (text.to_string(), r["result"]["isError"] == true)
    }
    fn room(&mut self, have: &[&str]) -> String {
        let (t, failed) = self.tool("context_bundle", json!({"name": "session", "id": "01", "have": have}));
        assert!(!failed, "{t}");
        t
    }
    /// What an answer says about the room.
    fn hears(&mut self) -> Option<String> {
        let (t, failed) = self.tool("node_get", json!({"id": "0001"}));
        assert!(!failed, "{t}");
        serde_json::from_str::<Value>(&t).unwrap()["room_changed"].as_str().map(String::from)
    }
}

fn code(card: &str) -> String {
    let at = card.find("room:").expect("a card with a code");
    card[at..at + 13].to_string()
}

/// Ask in a session of its own until the server serves another text than this one.
fn wait_changed(port: u16, path: &str, old: &str) -> String {
    let mut other = HttpSession::start(port, path, "");
    for _ in 0..600 {
        let now = code(&other.room(&[]));
        if now != old {
            return now;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the server did not see the new rules");
}

#[test]
fn a_session_hears_once_that_its_room_changed() {
    let fx = with_card();
    let (_srv, port, token) = start_quick(&fx);
    let path = format!("/mcp/{token}");
    let [mut a, mut b, mut never] = [(); 3].map(|_| HttpSession::start(port, &path, ""));
    let old = code(&a.room(&[]));
    assert_eq!(code(&b.room(&[])), old);
    let before = a.tool("node_get", json!({"id": "0001"}));
    assert_eq!(a.tool("node_get", json!({"id": "0001"})), before);
    assert_eq!((a.hears(), b.hears(), never.hears()), (None, None, None));

    new_rule(&fx, "Three sentences.");
    let new = wait_changed(port, &path, &old);
    // an answer that failed says only why, and the next one has it
    let (t, failed) = a.tool("node_get", json!({"id": "nobody-of-this-name"}));
    assert!(failed && !t.contains("room_changed"), "{t}");
    let said = a.hears().expect("the first answer after a change");
    for s in ["context_bundle(name=\"session\", id=\"01\")", &old, "changed"] {
        assert!(said.contains(s), "{s}: {said}");
    }
    assert!(!said.contains(&new), "{said}");
    // from then on the same bytes as before
    assert_eq!(a.tool("node_get", json!({"id": "0001"})), before);
    // each session for itself, and one without a card never
    assert!(b.hears().is_some_and(|t| t == said));
    assert_eq!((b.hears(), never.hears()), (None, None));

    // the new text, with the old code: it says so itself, and nothing is added
    let t = a.room(&[&old]);
    assert!(t.contains("changed since the text you have") && !t.contains("room_changed") && code(&t) == new, "{t}");
    assert_eq!(a.hears(), None);
    // changed again: `a` names the text it has now, `b` never read the second one
    new_rule(&fx, "Two sentences.");
    let third = wait_changed(port, &path, &new);
    assert!(a.hears().is_some_and(|t| t.contains(&new)));
    assert!(b.hears().is_some_and(|t| t.contains(&old)));
    assert_eq!((a.hears(), b.hears()), (None, None));
    // back to the text that `b` has: nothing to read again
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    assert_eq!(wait_changed(port, &path, &third), old);
    assert_eq!(b.hears(), None);
    assert!(a.hears().is_some_and(|t| t.contains(&new)));
}

/// A card has no code when nobody is left to choose: the texts of all are there, or of the only one.
/// These rooms hear it too.
#[test]
fn a_room_whose_card_has_no_code_hears_it_too() {
    let everyone = || {
        let fx = common::fixture();
        fx.write("RULES.md", include_str!("fixtures/RULES.md"));
        fx.write("seogo.toml", &(fx.read("seogo.toml") + include_str!("fixtures/bundles.toml")));
        fx
    };
    let for_all = with_card();
    for_all.write("rooms/01-dev.md", &format!("{}\n{}\n", for_all.read("rooms/01-dev.md"), seogo::everyone::MARK));
    for (fx, id, more) in [(everyone(), "01", json!({})), (with_card(), "02", json!({})), (for_all, "01", json!({"for": "What does everyone think?"}))] {
        let (_srv, port, token) = start_quick(&fx);
        let path = format!("/mcp/{token}");
        let [mut a, mut other] = [(); 2].map(|_| HttpSession::start(port, &path, ""));
        let mut args = json!({"name": "session", "id": id});
        args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let (t, failed) = a.tool("context_bundle", args.clone());
        assert!(!failed && t.starts_with("# Room card") && !t.contains("room:"), "{id} {more}: {t}");
        assert_eq!(a.hears(), None, "{id} {more}");
        for (n, rule) in ["Three sentences.", "Two sentences."].into_iter().enumerate() {
            new_rule(&fx, rule);
            let end = std::time::Instant::now() + Duration::from_secs(30);
            while !other.tool("context_bundle", args.clone()).0.contains(rule) {
                assert!(std::time::Instant::now() < end, "the server did not see the new rules");
                std::thread::sleep(Duration::from_millis(50));
            }
            let said = a.hears().unwrap_or_else(|| panic!("{id} {more}: change {n} was not said"));
            assert!(said.contains(&format!("context_bundle(name=\"session\", id=\"{id}\")")), "{said}");
            assert_eq!(a.hears(), None, "{id} {more}");
        }
    }
}

/// A text for a person gets a last line, a part of a room does not count as the room, and a room
/// that was asked for by its name is the same one.
#[test]
fn a_room_that_changed_is_told_in_texts_too() {
    let fx = with_card();
    let (_srv, port, token) = start_quick(&fx);
    let path = format!("/mcp/{token}");
    let [mut a, mut sizes] = [(); 2].map(|_| HttpSession::start(port, &path, ""));
    let old = code(&a.room(&[]));
    let (t, failed) = a.tool("context_bundle", json!({"name": "session", "id": "Dev"}));
    assert!(!failed && code(&t) == old, "{t}");
    let toc = json!({"name": "session", "id": "01", "offset": 1021});
    let was = sizes.tool("context_bundle", toc.clone()).0;
    assert!(!was.contains("room_changed"));
    new_rule(&fx, "Three sentences.");
    wait_changed(port, &path, &old);
    let (t, failed) = a.tool("context_bundle", toc.clone());
    let last = t.trim_end().lines().last().unwrap();
    assert!(!failed && last.starts_with("<!-- seogo: room_changed: ") && last.ends_with(" -->") && last.contains(&old), "{t}");
    assert_eq!(t.matches("room_changed").count(), 1, "one room, not two: {t}");
    assert!(!a.tool("context_bundle", toc.clone()).0.contains("room_changed"));
    assert!(!sizes.tool("context_bundle", toc).0.contains("room_changed"));
}

/// A program without sessions gets its answers as ever.
#[test]
fn a_call_without_a_session_is_answered_and_hears_nothing() {
    let fx = with_card();
    let (_srv, port, token) = start_quick(&fx);
    let path = format!("/mcp/{token}");
    let extra = "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\n";
    let post = |name: &str, args: Value| {
        let s = HttpSession { port, path: path.clone(), extra: format!("{extra}Mcp-Name: {name}\r\n"), session: String::new(), next: 2 };
        s.post(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args, "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "0"}, "io.modelcontextprotocol/clientCapabilities": {}}}}))
    };
    let (status, t) = post("context_bundle", json!({"name": "session", "id": "01"}));
    assert!(status == 200 && t.contains("# Room card"), "{status} {t}");
    let old = code(&t);
    new_rule(&fx, "Three sentences.");
    wait_changed(port, &path, &old);
    let (status, t) = post("node_get", json!({"id": "0001"}));
    assert!(status == 200 && t.contains("Ada") && !t.contains("room_changed"), "{status} {t}");
}

/// One that nobody watches the files for, and that asks no server, looks at them itself.
#[test]
fn a_session_without_a_watcher_hears_it_too() {
    let fx = with_card();
    let local = seogo::local::path(fx.root());
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(local, "[idle]\nwatch = false\n").unwrap();
    let mut s = Stdio1::start_with(&fx, &AT_ONCE, &["--direct"]);
    let room = json!({"name": "session", "id": "01"});
    let old = code(s.call("context_bundle", room).unwrap().as_str().unwrap());
    new_rule(&fx, "Three sentences.");
    let v = s.call("workspace_ping", json!({})).unwrap();
    assert!(v["room_changed"].as_str().is_some_and(|t| t.contains(&old)), "{v}");
}

/// The same for a client that starts seogo itself, alone and with a server that answers for it.
#[test]
fn a_stdio_session_hears_that_its_room_changed() {
    for served in [false, true] {
        let fx = with_card();
        let _srv = served.then(|| start_quick(&fx));
        let mut s = Stdio1::start_env(&fx, &AT_ONCE);
        let room = json!({"name": "session", "id": "01"});
        let old = code(s.call("context_bundle", room.clone()).unwrap().as_str().unwrap());
        assert!(s.call("node_get", json!({"id": "0001"})).unwrap().get("room_changed").is_none());
        new_rule(&fx, "Three sentences.");
        let mut heard = Vec::new();
        for _ in 0..600 {
            let v = s.call("node_get", json!({"id": "0001"})).unwrap();
            if let Some(t) = v["room_changed"].as_str() {
                heard.push(t.to_string());
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(heard.len() == 1 && heard[0].contains(&old), "served={served}: {heard:?}");
        for _ in 0..3 {
            assert!(s.call("node_get", json!({"id": "0001"})).unwrap().get("room_changed").is_none(), "served={served}");
        }
        assert_ne!(code(s.call("context_bundle", room).unwrap().as_str().unwrap()), old);
    }
}
