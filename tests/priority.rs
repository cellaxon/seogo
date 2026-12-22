//! A server started at low priority (as the Windows Task Scheduler does)
//! puts itself back to normal. One test: it changes this whole process.
#![cfg(windows)]
mod common;
#[path = "common/running.rs"]
mod running;
use serde_json::{Value, json};
use std::time::Duration;

/// The priority a server reports that was started by this process at low
/// priority. This process goes back to normal right after the start, so a
/// busy PC does not hold up the test itself.
fn server_priority() -> Value {
    let fx = common::fixture();
    // started at low priority each time, also when the port was taken
    let start = |c: &mut std::process::Command| {
        seogo::priority::lower_like_a_task();
        let child = c.env_remove("SEOGO_PRIORITY").spawn().unwrap();
        seogo::priority::restore_normal();
        child
    };
    let (_srv, port) = running::serve_as(&fx, "state", start);
    let token = running::token(&fx);
    let (_, body) = seogo::client::get(port, &format!("/health/{token}"), Duration::from_secs(1), Duration::from_secs(5)).unwrap();
    serde_json::from_str::<Value>(&body).unwrap()["priority"].clone()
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
