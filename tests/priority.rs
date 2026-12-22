//! A server started at low priority (as the Windows Task Scheduler does)
//! puts itself back to normal. One test: it changes this whole process.
#![cfg(windows)]
mod common;
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The priority a server reports that was started by this process at low
/// priority. This process goes back to normal right after the start, so a
/// busy PC does not hold up the test itself.
fn server_priority() -> Value {
    let fx = common::fixture();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _srv = Kill(
        Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(["--workspace", fx.root().to_str().unwrap(), "serve", "--http", "--port", &port.to_string()])
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .env("SEOGO_LOG_DIR", fx.dir.path().join("logs"))
            .env_remove("SEOGO_PRIORITY")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    seogo::priority::restore_normal();
    let cfg = fx.ws.config().unwrap();
    for _ in 0..1200 {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(t) = seogo::client::read_token(&cfg.server.token_file)
            && let Ok((200, body)) = seogo::client::get(port, &format!("/health/{t}"), Duration::from_millis(200), Duration::from_secs(5))
        {
            return serde_json::from_str::<Value>(&body).unwrap()["priority"].clone();
        }
    }
    panic!("server did not start");
}

#[test]
fn a_server_started_at_low_priority_returns_to_normal() {
    let all = |w: &str| json!({"cpu": w, "io": w, "memory": w});
    seogo::priority::lower_like_a_task();
    assert_eq!(seogo::priority::status().unwrap(), all("low"));
    // asked to keep it: nothing changes
    // SAFETY: this test binary has one test and no other thread uses the environment
    unsafe { std::env::set_var("SEOGO_PRIORITY", "inherit") };
    seogo::priority::restore_normal();
    assert_eq!(seogo::priority::status().unwrap(), all("low"));
    unsafe { std::env::remove_var("SEOGO_PRIORITY") };
    // a server inherits the low priority and leaves it
    assert_eq!(server_priority(), all("normal"));
    assert_eq!(seogo::priority::status().unwrap(), all("normal"));
}
