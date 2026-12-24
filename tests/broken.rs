//! A workspace that cannot be loaded for a while: a file that seogo.toml names
//! is not there, or seogo.toml itself is not. A server that had read it well
//! before goes on with that.

mod common;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use running::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const PLANS: &str = "\n[[types]]\nname = \"plan\"\n[[types.sources]]\nkind = \"records\"\npath = \"plans.jsonl\"\nkey = \"id\"\n";

/// Files are looked at soon after a change.
fn fixture(asynchronous: bool) -> Fx {
    let fx = common::fixture();
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let file = fx.dir.path().join("config").join("workspaces").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let accept = if asynchronous { "[accept]\nmode = \"async\"\n" } else { "" };
    std::fs::write(&file, format!("{accept}[idle]\nquiet_ms = 200\nmax_delay_ms = 1000\n")).unwrap();
    fx
}

fn get(fx: &Fx, id: &str) -> Value {
    let (code, v, err) = call(fx, "node_get", &json!({"id": id, "docs": ["NOTES.md"]}), &[]);
    assert_eq!(code, 0, "{v} {err}");
    v
}

/// Ask until the answer is so; every answer before it has to be a good one too.
fn until(fx: &Fx, what: &str, so: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let v = get(fx, "0001");
        if so(&v) {
            return v;
        }
        assert!(Instant::now() < end, "{what}: {v}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn error(fx: &Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 1, "{tool}: {v} {err}");
    v["error"].clone()
}

/// Ask the server itself: a command would look for seogo.toml first.
fn direct(fx: &Fx, port: u16, token: &str, tool: &str, args: &Value) -> Value {
    use std::io::{Read, Write};
    let body = json!({"workspace": fx.root().to_string_lossy(), "config": fx.ws.config_path.to_string_lossy(), "tool": tool, "args": args}).to_string();
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let head = format!(
        "POST /call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all((head + &body).as_bytes()).unwrap();
    let mut all = String::new();
    s.read_to_string(&mut all).unwrap();
    let v: Value = serde_json::from_str(all.split_once("\r\n\r\n").unwrap().1).unwrap_or_else(|e| panic!("{e}: {all}"));
    serde_json::from_str(v["text"].as_str().unwrap_or_else(|| panic!("{all}"))).unwrap()
}

fn a_file_is_missing(asynchronous: bool) {
    let fx = fixture(asynchronous);
    let (_s, port) = serve(&fx);
    let token = token(&fx);
    let (code, v, _) = call(&fx, "node_update", &hr(&fx, json!({"id": "0002", "docs": {"NOTES.md": "# Notes\n\nPlays go.\n"}})), &[]);
    assert_eq!((code, v["status"] == "accepted"), (0, asynchronous), "{v}");
    let config = fx.read("seogo.toml");
    fx.write("seogo.toml", &(config.clone() + PLANS));
    let v = until(&fx, "the file is missed", |v| v["snapshot_error"].is_string());
    let why = v["snapshot_error"].as_str().unwrap();
    assert!(why.contains("plans.jsonl") && why.contains("type plan") && why.contains("seogo.toml"), "{v}");
    assert!(v["snapshot_stale"] == true && !v["snapshot_loaded_at"].as_str().unwrap().is_empty(), "{v}");
    // what was answered before is not lost with it
    assert!(get(&fx, "0002").to_string().contains("Plays go."));
    let (code, page, _) = call(&fx, "context_bundle", &json!({"name": "room", "id": "home"}), &[]);
    let page = page.as_str().unwrap();
    assert!(code == 0 && page.contains("home ready") && page.contains("snapshot_stale") && page.contains("plans.jsonl"), "{page}");
    // the text that a hook gets when a session starts
    let (code, text) = seogo::client::get(port, &format!("/bundle/{token}?name=room&target=home"), Duration::from_secs(5), Duration::from_secs(20)).unwrap();
    assert!(code == 200 && text.contains("home ready") && text.contains("snapshot_error=plans.jsonl"), "{code}: {text}");
    // a write and a check say what is wrong, and that it is not the request
    for (tool, args) in [("node_update", hr(&fx, json!({"id": "0002", "docs": {"NOTES.md": "# Notes\n\nx\n"}}))), ("workspace_check", json!({}))] {
        let e = error(&fx, tool, args);
        assert!(e["code"] == "unreadable" && e["message"].as_str().unwrap().contains("type plan"), "{tool}: {e}");
        assert!(!e["hint"].as_str().unwrap().contains("input schema"), "{tool}: {e}");
    }
    // it is there again
    fx.write("plans.jsonl", "{\"id\": \"p1\"}\n");
    until(&fx, "it is loaded", |v| v.get("snapshot_error").is_none() && v.get("snapshot_stale").is_none());
    assert_eq!(get(&fx, "p1")["type"], "plan");
    assert!(get(&fx, "0002").to_string().contains("Plays go."));
    // the settings themselves are gone, or cannot be read
    let add = hr(&fx, json!({"id": "0001", "text": "x"}));
    let look = |when: &str| {
        let v = direct(&fx, port, &token, "node_get", &json!({"id": "0001"}));
        assert!(v["id"] == "0001" && v["snapshot_error"].as_str().is_some_and(|e| e.contains("seogo.toml")), "{when}: {v}");
        let v = direct(&fx, port, &token, "memory_add", &add);
        assert_eq!(v["error"]["code"], "unreadable", "{when}: {v}");
    };
    std::fs::remove_file(fx.root().join("seogo.toml")).unwrap();
    look("gone");
    fx.write("seogo.toml", "schema_version = [");
    look("broken");
    fx.write("seogo.toml", &config);
    until(&fx, "the settings are back", |v| v.get("snapshot_error").is_none() && v.get("snapshot_stale").is_none());
}

#[test]
fn a_server_goes_on_with_what_it_read() {
    a_file_is_missing(false);
}

#[test]
fn a_server_goes_on_with_what_it_read_and_answered() {
    a_file_is_missing(true);
}

/// Without anything read before there is nothing to go on with: then the error
/// says what is missing, and where it is named.
#[test]
fn a_first_load_names_the_missing_file() {
    let fx = fixture(false);
    fx.write("seogo.toml", &(fx.read("seogo.toml") + PLANS));
    let e = error(&fx, "node_get", json!({"id": "0001"}));
    assert_eq!(e["code"], "unreadable", "{e}");
    let m = e["message"].as_str().unwrap();
    assert!(m.contains("plans.jsonl") && m.contains("type plan") && m.contains("make the file, or correct"), "{e}");
}

/// A file that is put in place by a rename is away for a moment only.
#[test]
fn a_file_that_is_away_for_a_moment_is_read_again() {
    let fx = common::fixture();
    fx.write("plans.jsonl", "{\"id\": \"p1\"}\n");
    fx.write("seogo.toml", &(fx.read("seogo.toml") + PLANS));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    ws.snapshot().unwrap();
    let away = fx.root().join("plans.tmp");
    std::fs::rename(fx.root().join("plans.jsonl"), &away).unwrap();
    std::thread::scope(|t| {
        t.spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            std::fs::rename(&away, fx.root().join("plans.jsonl")).unwrap();
        });
        assert!(ws.snapshot().is_ok(), "{:?}", ws.snapshot().err());
    });
}

/// Another program holds a file for a while and lets it go without a change:
/// nothing reports that, so the server has to look again by itself.
#[cfg(windows)]
fn a_file_is_held(asynchronous: bool) {
    use std::os::windows::fs::OpenOptionsExt as _;
    let fx = fixture(asynchronous);
    let (_s, port) = serve(&fx);
    let token = token(&fx);
    let notes = "people/0001-ada/NOTES.md";
    get(&fx, "0001");
    fx.write(notes, "# Notes\n\nHeld for a while.\n");
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(fx.root().join(notes)).unwrap();
    until(&fx, "the file cannot be read", |v| v["snapshot_error"].is_string());
    let add = hr(&fx, json!({"id": "0001", "text": "x"}));
    assert_eq!(direct(&fx, port, &token, "memory_add", &add)["error"]["code"], "unreadable");
    // calls keep coming, and it is still held when it is tried again
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        assert!(get(&fx, "0001")["snapshot_error"].is_string());
    }
    drop(held);
    let v = until(&fx, "it is read again", |v| v.get("snapshot_error").is_none() && v.get("snapshot_stale").is_none());
    assert!(v.to_string().contains("Held for a while."), "{v}");
    let v = direct(&fx, port, &token, "memory_add", &add);
    assert!(v.get("error").is_none(), "{v}");
}

#[cfg(windows)]
#[test]
fn a_file_that_was_held_is_read_when_it_is_free() {
    a_file_is_held(false);
}

#[cfg(windows)]
#[test]
fn a_file_that_was_held_is_read_when_it_is_free_and_answered() {
    a_file_is_held(true);
}

/// Without a watcher each call looks: it finds a file that is free again, and
/// does not read everything on every call while it is not.
#[cfg(windows)]
#[test]
fn a_call_tries_a_held_file_again_after_a_pause() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let fx = common::fixture();
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(fx.root().join("people/0001-ada/NOTES.md")).unwrap();
    assert!(ws.snapshot().is_err());
    assert!((0..5).all(|_| !ws.refresh().unwrap().1), "every call reads everything");
    drop(held);
    std::thread::sleep(Duration::from_secs(4));
    assert!(ws.snapshot().is_ok(), "{:?}", ws.snapshot().err());
}
