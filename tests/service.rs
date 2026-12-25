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

/// `seogo status` may ask just before the port opens and look at the notes just
/// after: that server answers, and is not taken for one that is off.
#[test]
fn a_server_that_has_just_opened_its_port_answers() {
    let fx = common::fixture();
    let port = free_port();
    let (s, r) = start(&fx, port, LONG);
    assert_eq!(r.unwrap(), "answers");
    let status = || {
        let mut c = Command::new(EXE);
        c.arg("--workspace").arg(fx.root()).arg("status").env("SEOGO_TEST_STATUS_EARLY", "1");
        c.env("SEOGO_STATE_DIR", common::isolate_state().join("state")).env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"));
        String::from_utf8(c.output().unwrap().stdout).unwrap()
    };
    let out = status();
    assert!(out.contains("\"pid\"") && !out.contains("last_start"), "{out}");
    drop(s);
    let out = status();
    assert!(out.contains("\"running\":false") && out.contains("last_start"), "{out}");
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

fn unit() -> service::Unit {
    service::Unit {
        name: "seogo-team-abc123".into(),
        exe: "/opt/my $tools 5%/seogo".into(),
        workspace: "/srv/teams/50% $HOME \"team\" <a&b>".into(),
        env: vec![("SEOGO_STATE_DIR".into(), "/var/$x 100%".into())],
    }
}

/// What systemd and launchd get, letter for letter: a path is never read as
/// something else than a path. (`$` is a variable only in the command line.)
#[test]
fn the_files_that_start_the_server_at_login() {
    let u = unit();
    assert_eq!(
        u.systemd().unwrap(),
        r#"[Unit]
Description=seogo MCP server (/srv/teams/50%% $HOME "team" <a&b>)

[Service]
Environment="SEOGO_STATE_DIR=/var/$x 100%%"
ExecStart="/opt/my $tools 5%%/seogo" --workspace "/srv/teams/50%% $$HOME \"team\" <a&b>" serve --http
Restart=on-failure

[Install]
WantedBy=default.target
"#
    );
    assert_eq!(
        u.launchd().unwrap(),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>dev.seogo.seogo-team-abc123</string>
  <key>ProgramArguments</key><array><string>/opt/my $tools 5%/seogo</string><string>--workspace</string><string>/srv/teams/50% $HOME "team" &lt;a&amp;b&gt;</string><string>serve</string><string>--http</string></array>
  <key>EnvironmentVariables</key><dict><key>SEOGO_STATE_DIR</key><string>/var/$x 100%</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
</dict></plist>
"#
    );
    // a line break in a path would be a line of its own
    for bad in [
        service::Unit { workspace: "/a\nExecStartPre=/bin/false".into(), ..unit() },
        service::Unit { env: vec![("XDG_CONFIG_HOME".into(), "/a\nb".into())], ..unit() },
    ] {
        assert!(bad.systemd().is_err() && bad.launchd().is_err());
    }
    for exe in ["/opt/a\"b/seogo", "/opt/a'b/seogo", "/opt/a\\b/seogo"] {
        let u = service::Unit { exe: exe.into(), ..unit() };
        let e = service::Registration::systemd(&u, std::path::Path::new("/units")).unwrap_err();
        assert!(e.contains(exe) && e.contains("another folder") && u.launchd().is_ok(), "{e}");
    }
}

/// A file somebody wrote or changed is kept; the commands are those for this user only.
#[test]
fn a_unit_that_is_there_is_kept() {
    use service::{Registration, There};
    let d = tempfile::tempdir().unwrap();
    let r = Registration::systemd(&unit(), &d.path().join("user")).unwrap();
    assert!(r.commands.iter().chain([&r.start]).all(|c| c[..2] == ["systemctl", "--user"]), "{r:?}");
    assert_eq!(r.there(), There::Nothing);
    r.write().unwrap();
    assert_eq!((std::fs::read_to_string(&r.file).unwrap(), r.there()), (r.text.clone(), There::NotEnabled));
    // the link systemd makes
    let link = d.path().join("user/default.target.wants/seogo-team-abc123.service");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::fs::write(link, "").unwrap();
    assert_eq!(r.there(), There::All);
    let changed = r.text.replace("on-failure", "always");
    std::fs::write(&r.file, &changed).unwrap();
    assert!(matches!(r.there(), There::Other(d) if d.contains("-Restart=always") && d.contains("+Restart=on-failure")), "{:?}", r.there());
    assert!(r.write().is_err());
    assert_eq!(std::fs::read_to_string(&r.file).unwrap(), changed);

    let mac = Registration::launchd(&unit(), d.path(), "501").unwrap();
    assert_eq!(mac.start, ["launchctl", "kickstart", "gui/501/dev.seogo.seogo-team-abc123"]);
    assert_eq!(mac.commands.len(), 1);
    assert_eq!(mac.commands[0][..3], ["launchctl", "bootstrap", "gui/501"]);
    assert!(mac.commands[0][3].ends_with("dev.seogo.seogo-team-abc123.plist") && mac.note.contains("not tested"));
    mac.write().unwrap();
    assert_eq!(mac.there(), There::All);
}

/// When the port is taken nothing is registered: it would fail at every login.
#[test]
fn a_taken_port_is_found_before_anything_is_registered() {
    let fx = common::fixture();
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let cfg = std::fs::read_to_string(fx.root().join("seogo.toml")).unwrap();
    fx.write("seogo.toml", &cfg.replace("\nport = 47821\n", &format!("\nport = {port}\n")));
    fx.write(".seogo/setup.toml", &format!("schema_version = 1\n[server]\nport = {port}\nautostart = true\n"));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    for apply in [false, true] {
        let v = seogo::setup::setup(&ws, apply).unwrap();
        let steps: Vec<&str> = v["actions"].as_array().unwrap().iter().filter_map(|a| a["step"].as_str()).collect();
        assert!(v["ok"] == false && steps.contains(&"server port") && !steps.contains(&"autostart") && !steps.contains(&"server"), "{v}");
        let why = v["actions"].as_array().unwrap().iter().find(|a| a["step"] == "server port").unwrap()["detail"].as_str().unwrap();
        assert!(why.contains(&port.to_string()) && why.contains("another program") && why.contains("setup.toml"), "{why}");
    }
}

/// Two folders with one `token_file` and one port: the server of the one that
/// runs is not taken for that of the other.
#[test]
fn the_server_of_another_folder_is_not_ones_own() {
    let (a, b) = (common::fixture(), common::fixture());
    let token = a.dir.path().join("token").to_string_lossy().replace('\\', "/");
    let port = free_port();
    let one = |fx: &common::Fx| {
        let cfg = std::fs::read_to_string(fx.root().join("seogo.toml")).unwrap();
        let own = cfg.lines().find(|l| l.trim_start().starts_with("token_file")).unwrap().to_string();
        fx.write("seogo.toml", &cfg.replace(&own, &format!("token_file = \"{token}\"")).replace("\nport = 47821\n", &format!("\nport = {port}\n")));
        fx.write(".seogo/setup.toml", &format!("schema_version = 1\n[server]\nport = {port}\nautostart = true\n"));
        seogo::store::Workspace::open(fx.root(), None).unwrap()
    };
    let (wa, wb) = (one(&a), one(&b));
    let mut c = Command::new(EXE);
    c.arg("--workspace").arg(a.root()).args(["serve", "--http"]);
    c.env("SEOGO_STATE_DIR", common::isolate_state().join("state")).env("SEOGO_CONFIG_DIR", a.dir.path().join("config"));
    let _s = Server(c.env("SEOGO_LOG_DIR", a.dir.path().join("logs")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let none = || -> Vec<String> { vec!["seogo-test-no-such-program".into()] };
    let start = |ws: &seogo::store::Workspace| seogo::setup::start_server(ws, &ws.config().unwrap(), &none(), SHORT);
    let until = std::time::Instant::now() + Duration::from_secs(60);
    while start(&wa).is_err() {
        assert!(std::time::Instant::now() < until, "the server of the first folder answers");
        std::thread::sleep(Duration::from_millis(100));
    }
    use seogo::setup::{ServerIs, server_is};
    assert_eq!((server_is(&wa).unwrap(), server_is(&wb).unwrap()), (ServerIs::On, ServerIs::Off));
    let e = start(&wb).unwrap_err();
    assert!(e.contains(&port.to_string()) && e.contains(&seogo::util::display_path(a.root())), "{e}");
    let v = seogo::setup::setup(&wb, false).unwrap();
    assert!(v["ok"] == false && v["actions"].as_array().unwrap().iter().any(|a| a["step"] == "server port"), "{v}");
}

/// The server of a folder on a network share is known as its own.
#[cfg(windows)]
#[test]
fn the_server_of_a_folder_on_a_share_is_ones_own() {
    use seogo::setup::{ServerIs, server_is};
    let fx = common::fixture();
    let port = free_port();
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("\nport = 47821\n", &format!("\nport = {port}\n")));
    // the share every Windows PC has for its administrators
    let local = seogo::util::display_path(&fx.root().canonicalize().unwrap());
    let share = std::path::PathBuf::from(format!(r"\\localhost\{}", local.replacen(':', "$", 1)));
    let ws = seogo::store::Workspace::open(&share, None).unwrap();
    assert!(seogo::util::display_path(&ws.root).starts_with("UNC"), "{}", ws.root.display());
    let mut c = Command::new(EXE);
    c.arg("--workspace").arg(&share).args(["serve", "--http"]);
    c.env("SEOGO_STATE_DIR", common::isolate_state().join("state")).env("SEOGO_CONFIG_DIR", fx.dir.path().join("config"));
    let _s = Server(c.env("SEOGO_LOG_DIR", fx.dir.path().join("logs")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let until = std::time::Instant::now() + Duration::from_secs(60);
    while answers(&fx, port).is_none() {
        assert!(std::time::Instant::now() < until, "the server answers");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(server_is(&ws).unwrap(), ServerIs::On);
    // a command of the same folder by its other name is not one of this server's
    assert_ne!(server_is(&fx.ws).unwrap(), ServerIs::On);
}

/// The lock of a server that has ended may go a little later: a new one waits for it.
#[test]
fn a_server_waits_for_the_lock_of_one_that_has_ended() {
    let fx = common::fixture();
    let state = common::isolate_state().join("state");
    let file = |ext: &str| state.join(format!("{}.{ext}", seogo::server::instance_key(fx.root())));
    let port = free_port();
    let (s, r) = start(&fx, port, LONG);
    assert_eq!(r.unwrap(), "answers");
    drop(s);
    for ext in ["start.lock", "lock"] {
        let held = seogo::txn::lock_file(&file(ext), Duration::from_secs(30)).unwrap();
        let gone = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(held);
        });
        let mut s = serve(&fx, port);
        let until = std::time::Instant::now() + Duration::from_secs(60);
        while answers(&fx, port).is_none() {
            assert!(s.0.try_wait().unwrap().is_none(), "{ext}: it ended");
            assert!(std::time::Instant::now() < until, "{ext}: it does not answer");
            std::thread::sleep(Duration::from_millis(100));
        }
        gone.join().unwrap();
    }
}

/// A server beside an older one that runs (it says nothing about its start) ends at
/// once, and `doctor` does not call that a failed start while the first one runs.
#[test]
fn a_second_server_beside_an_old_one_is_no_failed_start() {
    let fx = common::fixture();
    let state = common::isolate_state().join("state");
    let file = |ext: &str| state.join(format!("{}.{ext}", seogo::server::instance_key(fx.root())));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(file("json"), "{\"port\": 1}").unwrap();
    let old = seogo::txn::lock_file(&file("lock"), Duration::from_secs(5)).unwrap();
    assert!(!serve(&fx, free_port()).0.wait().unwrap().success());
    assert_eq!(doctor(&fx), None);
    drop(old);
    let (status, why) = doctor(&fx).unwrap();
    assert!(status == "warn" && why.contains("already running"), "{why}");
}
