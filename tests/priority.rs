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

fn server_priority(env: &[(&str, &str)]) -> Value {
    let fx = common::fixture();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _srv = Kill(
        Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(["--workspace", fx.root().to_str().unwrap(), "serve", "--http", "--port", &port.to_string()])
            .env("SEOGO_STATE_DIR", fx.dir.path().join("state"))
            .env("SEOGO_LOG_DIR", fx.dir.path().join("logs"))
            .env_remove("SEOGO_PRIORITY")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let cfg = fx.ws.config().unwrap();
    for _ in 0..200 {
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
    // the server inherits the low priority from this process
    assert_eq!(server_priority(&[("SEOGO_PRIORITY", "inherit")]), all("low"));
    assert_eq!(server_priority(&[]), all("normal"));
    seogo::priority::restore_normal();
    assert_eq!(seogo::priority::status().unwrap(), all("normal"));
}
