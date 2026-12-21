//! The file watcher and the idle scheduler: outside changes are collected,
//! applied when the server is quiet (or after the longest delay), never make
//! a read wait, and seogo's own writes are visible at once.
mod common;
use seogo::idle::{Scheduler, Settings};
use seogo::store::Workspace;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn settings(quiet_ms: u64, max_delay_ms: u64) -> Settings {
    Settings { quiet: Duration::from_millis(quiet_ms), max_delay: Duration::from_millis(max_delay_ms), full_check: Duration::from_secs(3600), watch: true }
}

/// A fixture workspace with a watcher using `s`.
fn watched(s: Settings) -> (common::Fx, Arc<Workspace>, Arc<seogo::watch::Watch>) {
    let fx = common::fixture();
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    assert!(ws.set_scheduler(Scheduler::new(s)));
    let w = seogo::watch::start(&ws, None);
    (fx, ws, w)
}

fn notes(ws: &Workspace) -> String {
    let s = ws.snapshot().unwrap();
    let n = s.graph.nodes.iter().find(|n| n.ty == "person" && n.id == "0001").unwrap();
    n.docs.iter().find(|d| d.name == "NOTES.md").map(|d| d.text.clone()).unwrap_or_default()
}

fn wait_for(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "{what}: not within {limit:?}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn edit(fx: &common::Fx, text: &str) {
    fx.write("people/0001-ada/NOTES.md", &format!("# Notes — Ada Lovelace\n\n{text}\n"));
}

#[test]
fn outside_changes_wait_for_a_quiet_moment() {
    let (fx, ws, w) = watched(settings(300, 20_000));
    assert!(w.active(), "{}", w.status());
    assert!(notes(&ws).contains("Likes tea."));
    let busy = ws.scheduler().call_guard();
    edit(&fx, "Likes coffee.");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    // a call is running: the read answers from the loaded snapshot
    std::thread::sleep(Duration::from_millis(600));
    assert!(notes(&ws).contains("Likes tea."), "applied while busy");
    drop(busy);
    wait_for("applied once quiet", Duration::from_secs(10), || notes(&ws).contains("Likes coffee."));
    assert_eq!(w.pending(), 0);
    assert_eq!(w.status()["reloads"], 1, "{}", w.status());
}

#[test]
fn a_busy_server_applies_after_the_longest_delay() {
    let (fx, ws, w) = watched(settings(200, 2_500));
    let _busy = ws.scheduler().call_guard();
    edit(&fx, "Likes cocoa.");
    let t = Instant::now();
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    std::thread::sleep(Duration::from_millis(800));
    assert!(notes(&ws).contains("Likes tea."), "applied before the longest delay while busy");
    wait_for("applied after the longest delay", Duration::from_secs(10), || notes(&ws).contains("Likes cocoa."));
    assert!(t.elapsed() >= Duration::from_millis(2_000), "{:?}", t.elapsed());
}

#[test]
fn reads_do_not_wait_for_a_reload() {
    let (fx, ws, w) = watched(settings(100, 20_000));
    w.set_test_delay(3_000);
    edit(&fx, "Likes juice.");
    wait_for("the reload starts", Duration::from_secs(10), || w.pending() > 0);
    // the reload sleeps 3 s; a read meanwhile answers at once from the old snapshot
    std::thread::sleep(Duration::from_millis(900));
    let t = Instant::now();
    let old = notes(&ws);
    assert!(t.elapsed() < Duration::from_millis(500), "a read waited {:?}", t.elapsed());
    assert!(old.contains("Likes tea."), "{old}");
    wait_for("applied", Duration::from_secs(15), || notes(&ws).contains("Likes juice."));
}

#[test]
fn an_overflow_checks_everything() {
    let (fx, ws, w) = watched(settings(200, 20_000));
    let busy = ws.scheduler().call_guard();
    edit(&fx, "Likes milk.");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    // every event has arrived; then they are lost
    std::thread::sleep(Duration::from_millis(1_500));
    w.forget_pending();
    drop(busy);
    std::thread::sleep(Duration::from_millis(800));
    assert!(notes(&ws).contains("Likes tea."), "nothing was waiting");
    w.simulate_overflow();
    assert_eq!(w.status()["overflows"], 1);
    wait_for("the full check finds the change", Duration::from_secs(10), || notes(&ws).contains("Likes milk."));
}

#[test]
fn own_writes_are_visible_at_once_and_not_reloaded_twice() {
    let (_fx, ws, w) = watched(settings(200, 20_000));
    let count = |ws: &Workspace| ws.snapshot().unwrap().graph.nodes.iter().filter(|n| n.ty == "memory").count();
    let before = count(&ws);
    let reloads = w.status()["reloads"].as_u64().unwrap();
    seogo::tools::memory_add(&ws, seogo::tools::NewMemory { owner: "0001", text: "Plays chess.", source: "test", ..Default::default() }).unwrap();
    assert_eq!(count(&ws), before + 1, "the write is visible to the next read");
    // the events the write caused are applied, but find nothing new
    std::thread::sleep(Duration::from_millis(1_500));
    wait_for("events applied", Duration::from_secs(10), || w.pending() == 0);
    assert_eq!(w.status()["reloads"].as_u64().unwrap(), reloads, "{}", w.status());
}

#[test]
fn without_a_watch_every_call_checks() {
    seogo::watch::fail_next_watch();
    let (fx, ws, w) = watched(settings(200, 20_000));
    assert!(!w.active());
    assert!(w.status()["fallback_reason"].as_str().unwrap().contains("cannot watch"), "{}", w.status());
    edit(&fx, "Likes water.");
    // seen by the very next read, as before watchers
    wait_for("seen at once", Duration::from_secs(3), || notes(&ws).contains("Likes water."));

    let mut s = settings(200, 20_000);
    s.watch = false;
    let (_fx, _ws, w) = watched(s);
    assert!(!w.active());
    assert!(w.status()["fallback_reason"].as_str().unwrap().starts_with("turned off"), "{}", w.status());
}

/// Hundreds of files written next to the sources (images in a person's
/// folder) do not slow reads down: the watcher ignores them and reads never
/// check the files themselves.
#[test]
fn reads_stay_fast_while_many_files_are_written() {
    let (fx, ws, w) = watched(settings(200, 20_000));
    let writer = {
        let root = fx.root().to_path_buf();
        std::thread::spawn(move || {
            for i in 0..300 {
                let d = root.join(["people/0001-ada", "people/0002-bora", "people/0003-cy", "people/0004-dee"][i % 4]).join("chat-avatar");
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join(format!("a{i}.png")), vec![0u8; 4096]).unwrap();
            }
        })
    };
    let mut worst = Duration::ZERO;
    while !writer.is_finished() {
        let t = Instant::now();
        let _ = notes(&ws);
        worst = worst.max(t.elapsed());
    }
    writer.join().unwrap();
    assert!(worst < Duration::from_millis(500), "slowest read {worst:?}");
    let _ = w;
}
