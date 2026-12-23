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
    // a longest delay that no PC reaches: only the quiet moment can apply it
    let (fx, ws, w) = watched(settings(300, 3_600_000));
    assert!(w.active(), "{}", w.status());
    assert!(notes(&ws).contains("Likes tea."));
    let busy = ws.scheduler().call_guard();
    edit(&fx, "Likes coffee.");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    // a call is running: the read answers from the loaded snapshot
    std::thread::sleep(Duration::from_millis(600));
    assert!(notes(&ws).contains("Likes tea."), "applied while busy");
    assert_eq!(w.status()["applies"], 0, "{}", w.status());
    let ends = Instant::now();
    drop(busy);
    wait_for("applied once quiet", Duration::from_secs(60), || notes(&ws).contains("Likes coffee."));
    assert!(ends.elapsed() >= Duration::from_millis(300), "applied {:?} after the call", ends.elapsed());
    // a read sees the new text a moment before the watcher has put it down as
    // applied, and one save can be reported twice: the second finds nothing new
    wait_for("nothing waits any more", Duration::from_secs(60), || w.pending() == 0 && w.status()["reloads"] != 0);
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
fn own_writes_are_visible_at_once_and_reloaded_once() {
    let (_fx, ws, w) = watched(settings(200, 20_000));
    let count = |ws: &Workspace| ws.snapshot().unwrap().graph.nodes.iter().filter(|n| n.ty == "memory").count();
    let before = count(&ws);
    let reloads = w.status()["reloads"].as_u64().unwrap();
    seogo::tools::memory_add(&ws, seogo::tools::NewMemory { owner: "0001", text: "Plays chess.", source: "test", ..Default::default() }).unwrap();
    assert_eq!(count(&ws), before + 1, "the write is visible to the next read");
    // the files are read again once, in the background; the events the write
    // caused find nothing new after that
    std::thread::sleep(Duration::from_millis(1_500));
    wait_for("events applied", Duration::from_secs(10), || w.pending() == 0);
    assert!(w.status()["reloads"].as_u64().unwrap() <= reloads + 1, "{}", w.status());
    assert_eq!(count(&ws), before + 1);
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

/// Changes are applied while a call runs when a lookup waits for them.
#[test]
fn a_waiting_lookup_applies_changes_at_once() {
    let (fx, ws, w) = watched(settings(600_000, 600_000));
    let _busy = ws.scheduler().call_guard();
    assert!(w.catch_up(Duration::ZERO), "nothing waits");
    edit(&fx, "Likes water.");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    assert!(w.status()["oldest_waiting_ms"].is_u64(), "{}", w.status());
    // the limit holds while a reload is slow; the reload goes on after it
    w.set_test_delay(1_500);
    let t = Instant::now();
    assert!(!w.catch_up(Duration::from_millis(200)));
    assert!(t.elapsed() < Duration::from_millis(1_200), "waited {:?}", t.elapsed());
    wait_for("applied after the limit", Duration::from_secs(10), || notes(&ws).contains("Likes water."));
    w.set_test_delay(0);
    edit(&fx, "Likes lemonade.");
    wait_for("the next change is seen", Duration::from_secs(10), || w.pending() > 0);
    assert!(w.catch_up(Duration::from_secs(10)));
    assert!(notes(&ws).contains("Likes lemonade."));
}

fn age_files(dir: &std::path::Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
        if e.file_type().unwrap().is_dir() {
            n += age_files(&e.path());
        } else {
            let old = std::time::SystemTime::now() - Duration::from_secs(3600);
            std::fs::File::options().write(true).open(e.path()).unwrap().set_modified(old).unwrap();
            n += 1;
        }
    }
    n
}

/// One changed file is one file read, not the whole workspace again.
#[test]
fn a_reload_reads_only_changed_files() {
    let fx = common::fixture();
    for i in 0..50 {
        fx.write(&format!("wiki/extra-{i}.md"), &format!("# Extra {i}\n\nText {i}.\n"));
    }
    age_files(fx.root());
    let ws = &fx.ws;
    let page = |id: &str| ws.snapshot().unwrap().graph.nodes.iter().find(|n| n.id.ends_with(id)).map(|n| n.docs[0].text.clone());
    assert!(page("extra-7").unwrap().contains("Text 7."));
    let all = ws.files_read();
    assert!(all > 50, "{all}");
    fx.write("wiki/extra-7.md", "# Extra 7\n\nNew text.\n");
    fx.write("wiki/brand-new.md", "# Brand new\n");
    std::fs::remove_file(fx.root().join("wiki/extra-8.md")).unwrap();
    assert!(page("extra-7").unwrap().contains("New text."));
    assert!(page("extra-9").unwrap().contains("Text 9."), "an unchanged page is still there");
    assert!(page("brand-new").is_some() && page("extra-8").is_none());
    assert_eq!(ws.files_read(), 2, "of {all} files");
    // a file changed moments ago may change again within the clock's
    // resolution: it is read again, the others are not
    fx.write("wiki/extra-9.md", "# Extra 9\n\nNewer.\n");
    assert!(page("extra-9").unwrap().contains("Newer."));
    assert_eq!(ws.files_read(), 3);
    // seogo's own write loads the graph again, with only the changed files
    // read: a write holds the write lock and its caller waits meanwhile
    let c = common::hr();
    let o = seogo::wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    seogo::wiki::page_update(ws, "wiki/extra-3.md", "# Extra 3\n\nWritten.\n", &o).unwrap();
    assert!(ws.files_read() <= 6, "{} of {all} files", ws.files_read());
    assert!(page("extra-3").unwrap().contains("Written."));
    // a second write at once, of the same size, is not missed
    seogo::wiki::page_update(ws, "wiki/extra-3.md", "# Extra 3\n\nwritteN.\n", &o).unwrap();
    assert!(page("extra-3").unwrap().contains("writteN."));
}
