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
    // a file of the last 2 s is looked at by every reload, reported or not
    common::age_files(fx.root());
    // there from the start, so it is watched from the start
    std::fs::create_dir_all(fx.root().join("memories")).unwrap();
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    assert!(ws.set_scheduler(Scheduler::new(s)));
    let w = seogo::watch::start(&ws, None);
    (fx, ws, w)
}

fn notes(ws: &Workspace) -> String {
    let s = ws.snapshot().unwrap();
    let n = s.graph.nodes.iter().find(|n| n.ty == "person" && n.id == "0001").unwrap();
    n.docs.iter().find(|d| d.name == "NOTES.md").map(|d| d.text().to_string()).unwrap_or_default()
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

/// What waited when the workspace went is nobody's any more: the scheduler does not
/// go round and round for it.
#[test]
fn nothing_waits_for_a_workspace_that_is_gone() {
    use seogo::idle::IdleJob as _;
    let (_fx, ws, w) = watched(settings(3_600_000, 3_600_000));
    w.simulate_overflow();
    assert!(w.waiting().count > 0);
    let gone = Arc::downgrade(&ws);
    drop(ws);
    // (its thread may have it for a moment)
    wait_for("the workspace is gone", Duration::from_secs(60), || gone.strong_count() == 0);
    assert!(w.pending() > 0 && w.waiting().count == 0, "{}", w.status());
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

/// One changed file is one file read, not the whole workspace again.
#[test]
fn a_reload_reads_only_changed_files() {
    let fx = common::fixture();
    for i in 0..50 {
        fx.write(&format!("wiki/extra-{i}.md"), &format!("# Extra {i}\n\nText {i}.\n"));
    }
    common::age_files(fx.root());
    let ws = &fx.ws;
    let page = |id: &str| ws.snapshot().unwrap().graph.nodes.iter().find(|n| n.id.ends_with(id)).map(|n| n.docs[0].text().to_string());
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

/// Everything the graph holds, as text to compare.
fn graph(ws: &Workspace) -> Vec<String> {
    let s = ws.snapshot().unwrap();
    let g = &s.graph;
    let node = |i: usize| format!("{}:{}", g.nodes[i].ty, g.nodes[i].id);
    let mut v: Vec<String> = g.nodes.iter().map(|n| format!("{} {} {} {:?} {:?}", n.ty, n.id, n.label, n.fields, n.docs)).collect();
    v.extend(g.edges.iter().map(|e| format!("{} {} -> {}", e.rel, node(e.from), node(e.to))));
    let mut files: Vec<String> = g.files.iter().map(|(p, t)| format!("{p}: {t}")).collect();
    files.sort();
    v.extend(files);
    v.extend(g.warnings.iter().chain(&g.load_errors).chain(&g.duplicates).cloned());
    v
}

/// Apply what the watcher reported until the server shows what a new process
/// reads from the files, in the time a report may take.
fn same_as_the_files(what: &str, ws: &Workspace, w: &seogo::watch::Watch) {
    let start = Instant::now();
    loop {
        w.catch_up(Duration::from_secs(10));
        let files = match Workspace::open(&ws.root, None).unwrap().snapshot() {
            Ok(_) => graph(&Workspace::open(&ws.root, None).unwrap()),
            Err(e) => vec![e],
        };
        let shown = ws.snapshot().map(|_| graph(ws)).unwrap_or_else(|e| vec![e]);
        if shown == files {
            return;
        }
        let differ: Vec<_> = shown.iter().filter(|x| !files.contains(x)).chain(files.iter().filter(|x| !shown.contains(x))).collect();
        assert!(start.elapsed() < Duration::from_secs(10), "{what}: {differ:#?} {}", w.status());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Applies only when asked, so the test decides what is one apply.
fn on_request() -> Settings {
    settings(600_000, 600_000)
}

fn full_checks(w: &seogo::watch::Watch) -> u64 {
    w.status()["full_checks"].as_u64().unwrap()
}

#[test]
fn only_reported_paths_are_checked_and_the_result_is_that_of_a_full_load() {
    let (fx, ws, w) = watched(on_request());
    fx.write("wiki/pages/deep/er/one.md", "# One\n\n[alpha](../../alpha.md)\n");
    seogo::tools::memory_add(&ws, seogo::tools::NewMemory { owner: "0001", text: "Plays chess.", source: "test", ..Default::default() }).unwrap();
    same_as_the_files("a new folder and a memory", &ws, &w);
    let checks = full_checks(&w);
    let at = |p: &str| fx.root().join(p);
    let step = |what: &str, f: &dyn Fn()| {
        f();
        same_as_the_files(what, &ws, &w);
    };
    step("a changed page", &|| fx.write("wiki/pages/alpha.md", "# Alpha\n\nNew. [beta](beta.md)\n"));
    step("a changed document of a person", &|| edit(&fx, "Likes coffee."));
    step("a changed event log", &|| fx.write("people.jsonl", &(fx.read("people.jsonl") + "not an event\n")));
    step("a new page", &|| fx.write("wiki/pages/new.md", "# New\n\n[alpha](alpha.md)\n"));
    step("a removed page", &|| std::fs::remove_file(at("wiki/pages/gamma.md")).unwrap());
    step("a removed document", &|| std::fs::remove_file(at("people/0002-bora/MEMORY.md")).unwrap());
    step("a document that was missing", &|| fx.write("people/0002-bora/MEMORY.md", "# Memory\n\nBack.\n"));
    step("a renamed page", &|| std::fs::rename(at("wiki/pages/new.md"), at("wiki/pages/newer.md")).unwrap());
    step("a page replaced by rename", &|| {
        fx.write("wiki/pages/alpha.md.tmp", "# Alpha\n\nReplaced.\n");
        std::fs::rename(at("wiki/pages/alpha.md.tmp"), at("wiki/pages/alpha.md")).unwrap();
    });
    step("a renamed folder", &|| std::fs::rename(at("wiki/pages/deep"), at("wiki/pages/moved")).unwrap());
    step("the folder of a person renamed", &|| std::fs::rename(at("people/0004-dee"), at("people/0004-dora")).unwrap());
    step("and back", &|| std::fs::rename(at("people/0004-dora"), at("people/0004-dee")).unwrap());
    fx.write("wiki/pages/x/same.md", "# X\n");
    fx.write("wiki/pages/y/same.md", "# Y, longer\n");
    same_as_the_files("two folders", &ws, &w);
    step("two folders change places", &|| {
        std::fs::rename(at("wiki/pages/x"), at("wiki/pages/z")).unwrap();
        std::fs::rename(at("wiki/pages/y"), at("wiki/pages/x")).unwrap();
        std::fs::rename(at("wiki/pages/z"), at("wiki/pages/y")).unwrap();
    });
    step("a folder moved in from outside", &|| {
        let outside = fx.dir.path().join("outside");
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        std::fs::write(outside.join("sub/in.md"), "# In\n").unwrap();
        std::fs::rename(&outside, at("wiki/pages/in")).unwrap();
    });
    step("a removed folder", &|| std::fs::remove_dir_all(at("wiki/pages/moved")).unwrap());
    step("a page and a folder change places", &|| {
        std::fs::remove_file(at("wiki/pages/newer.md")).unwrap();
        fx.write("wiki/pages/newer.md/inside.md", "# Inside\n");
    });
    step("a page changes only the case of its name", &|| std::fs::rename(at("wiki/pages/beta.md"), at("wiki/pages/Beta.md")).unwrap());
    step("a memory entry changed by hand", &|| {
        let dir = at("memories/0001");
        let entry = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "md")).unwrap();
        let text = std::fs::read_to_string(&entry).unwrap();
        std::fs::write(&entry, text.replace("chess", "go")).unwrap();
    });
    assert_eq!(full_checks(&w), checks, "everything was checked: {}", w.status());
    // a page that is no text makes the load fail, and its repair mends it
    std::fs::write(at("wiki/pages/newest.md"), [0xff, 0xfe, 0x00]).unwrap();
    same_as_the_files("a page that cannot be read", &ws, &w);
    fx.write("wiki/pages/newest.md", "# Newest\n");
    same_as_the_files("the page is mended", &ws, &w);
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("wiki/**/*.md", "wiki/pages/*.md"));
    same_as_the_files("a changed setting", &ws, &w);
}

/// One changed page is one page read, among many.
#[test]
fn one_reported_page_is_the_only_one_read() {
    let fx = common::fixture();
    for i in 0..50 {
        fx.write(&format!("wiki/extra-{i}.md"), &format!("# Extra {i}\n"));
    }
    common::age_files(fx.root());
    std::fs::create_dir_all(fx.root().join("memories")).unwrap();
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    assert!(ws.set_scheduler(Scheduler::new(on_request())));
    let w = seogo::watch::start(&ws, None);
    let checks = full_checks(&w);
    fx.write("wiki/extra-7.md", "# Extra 7\n\nNew.\n");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    assert!(w.catch_up(Duration::from_secs(10)));
    assert_eq!((ws.files_read(), full_checks(&w)), (1, checks), "{}", w.status());
    let one = ws.paths_looked_at();
    same_as_the_files("one page", &ws, &w);
    // nothing to do: a full check right after finds the same state
    assert!(!ws.refresh().unwrap().1, "the reload left a wrong signature");
    let all = ws.paths_looked_at();
    assert!(all > 60 && one < 30, "looked at {one} paths for one page, {all} for everything");
}

#[test]
fn a_pull_of_many_files_gives_what_a_full_load_gives() {
    let git = |dir: &std::path::Path, args: &[&str]| {
        let o =
            std::process::Command::new("git").args(["-c", "user.name=Test", "-c", "user.email=test@example.com"]).args(args).current_dir(dir).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    let (fx, ws, w) = watched(on_request());
    let other = fx.dir.path().join("other");
    for i in 0..30 {
        fx.write(&format!("wiki/pages/p{i}.md"), &format!("# P {i}\n"));
    }
    git(fx.root(), &["init", "-q", "-b", "main"]);
    git(fx.root(), &["add", "wiki", "people", "rooms", "people.jsonl"]);
    git(fx.root(), &["commit", "-q", "-m", "one"]);
    git(fx.dir.path(), &["clone", "-q", "ws", "other"]);
    same_as_the_files("before the pull", &ws, &w);
    let checks = full_checks(&w);
    for i in 0..10 {
        std::fs::write(other.join(format!("wiki/pages/p{i}.md")), format!("# P {i}\n\n[next](p{}.md)\n", i + 1)).unwrap();
        std::fs::remove_file(other.join(format!("wiki/pages/p{}.md", i + 10))).unwrap();
        std::fs::write(other.join(format!("wiki/pages/q{i}.md")), format!("# Q {i}\n")).unwrap();
    }
    std::fs::create_dir_all(other.join("wiki/moved")).unwrap();
    std::fs::rename(other.join("wiki/pages/p25.md"), other.join("wiki/moved/p25.md")).unwrap();
    std::fs::write(other.join("people/0001-ada/NOTES.md"), "# Notes\n\nPulled.\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "two"]);
    git(fx.root(), &["pull", "-q", "--ff-only", "../other", "main"]);
    same_as_the_files("after the pull", &ws, &w);
    assert!(notes(&ws).contains("Pulled."));
    assert_eq!(full_checks(&w), checks, "{}", w.status());
}

/// A report that never came is made good by the next full check, also when
/// other reports kept the server from ever being without work.
#[test]
fn a_missed_report_is_made_good_by_the_next_full_check() {
    let mut s = settings(100, 1_000);
    s.full_check = Duration::from_secs(8);
    let (fx, ws, w) = watched(s);
    let busy = ws.scheduler().call_guard();
    edit(&fx, "Likes milk.");
    wait_for("the change is seen", Duration::from_secs(10), || w.pending() > 0);
    std::thread::sleep(Duration::from_millis(700));
    w.forget_pending();
    drop(busy);
    let checks = full_checks(&w);
    let start = Instant::now();
    let mut missed = false;
    let mut i = 0;
    while !notes(&ws).contains("Likes milk.") {
        // reported changes elsewhere: they do not bring the missed one in
        i += 1;
        fx.write(&format!("wiki/pages/n{i}.md"), "# N\n");
        std::thread::sleep(Duration::from_millis(300));
        missed |= full_checks(&w) == checks && w.status()["reloads"].as_u64().unwrap() > 0;
        assert!(start.elapsed() < Duration::from_secs(30), "{}", w.status());
    }
    assert!(missed, "{}", w.status());
    // it is counted a moment after its result can be read
    wait_for("the full check", Duration::from_secs(5), || full_checks(&w) > checks);
}

/// Writes that are accepted and not saved stay on top of what the paths say.
#[test]
fn waiting_writes_stay_on_top_of_reported_changes() {
    use seogo::accept_log::{Accept, FileOp};
    let (fx, ws, w) = watched(on_request());
    let page = |p: &str| ws.snapshot().unwrap().graph.nodes.iter().flat_map(|n| &n.docs).find(|d| d.path == p).map(|d| d.text().to_string());
    let write = |op: &str, path: &str, after: &str| Accept {
        op: op.into(),
        records: false,
        files: vec![FileOp::Put { path: path.into(), before: std::fs::read_to_string(fx.root().join(path)).ok(), after: after.into() }],
        at: "2026-01-05T01:02:03.456Z".into(),
        date: "2026-01-05".into(),
        request: None,
        tool: "wiki_page_update".into(),
        room: "Build".into(),
        actor: "ada".into(),
        targets: vec![path.into()],
        confirm: None,
        answer: serde_json::json!({"ok": true}),
    };
    let (alpha, new) = ("wiki/pages/alpha.md", "wiki/pages/waiting.md");
    ws.accepted(Arc::new(write("1", alpha, "# Alpha\n\nwaiting\n")));
    ws.index(ws.accepted(Arc::new(write("2", new, "# Waiting\n"))));
    let checks = full_checks(&w);
    // the same file and its folder change outside, and another page
    fx.write("wiki/pages/beta.md", "# Beta\n\noutside\n");
    fx.write("wiki/pages/other.md", "# Other\n");
    fx.write(alpha, "# Alpha\n\noutside\n");
    wait_for("the changes are loaded", Duration::from_secs(10), || w.catch_up(Duration::from_secs(5)) && page("wiki/pages/other.md").is_some());
    assert!(page(alpha).unwrap().contains("waiting") && page(new).is_some() && page("wiki/pages/beta.md").unwrap().contains("outside"));
    assert_eq!(full_checks(&w), checks, "{}", w.status());
    // set aside, not saved: a listing or text of theirs must not live on
    ws.saved(&["1".into(), "2".into()]);
    fx.write("rooms/02-ops.md", &(fx.read("rooms/02-ops.md") + "\nmore\n"));
    wait_for("the files count again", Duration::from_secs(10), || {
        w.catch_up(Duration::from_secs(5));
        page(new).is_none()
    });
    same_as_the_files("without waiting writes", &ws, &w);
}

/// A check that finds a change and the reload it leads to look at a file once,
/// and so do two sources that name the same file.
#[test]
fn one_check_looks_at_each_file_once() {
    let fx = common::fixture();
    for i in 0..50 {
        fx.write(&format!("wiki/extra-{i}.md"), &format!("# Extra {i}\n"));
    }
    fx.write("seogo.toml", &fx.read("seogo.toml").replace(r#"["wiki/**/*.md"]"#, r#"["wiki/**/*.md", "wiki/*.md"]"#));
    common::age_files(fx.root());
    let ws = Workspace::open(fx.root(), None).unwrap();
    ws.snapshot().unwrap();
    assert!(!ws.refresh().unwrap().1);
    let check = ws.paths_looked_at();
    fx.write("wiki/extra-7.md", "# Extra 7\n\nNew.\n");
    assert!(ws.refresh().unwrap().1);
    assert_eq!(ws.files_read(), 1);
    // the page, its folder's others, and what only the reload asks for
    let reload = ws.paths_looked_at();
    assert!(check > 50 && reload < check + 10, "{check} paths for a check, {reload} with a reload");
    assert!(graph(&ws).iter().any(|n| n.contains("New.")));
}

/// A memory write that is answered and not saved is not in the memory folder:
/// a reload for a change elsewhere must not take the entries from before it.
#[test]
fn a_waiting_memory_stays_when_something_else_is_reported() {
    use seogo::accept_log::{Accept, FileOp};
    let (fx, ws, w) = watched(on_request());
    seogo::tools::memory_add(&ws, seogo::tools::NewMemory { owner: "0001", text: "Plays chess.", source: "test", ..Default::default() }).unwrap();
    common::age_files(&fx.root().join("memories"));
    // settled files, so the next reload has no reason of its own to read them
    std::thread::sleep(Duration::from_millis(1_500));
    same_as_the_files("a saved memory", &ws, &w);
    assert!(!ws.refresh().unwrap().1);
    let entry =
        std::fs::read_dir(fx.root().join("memories/0001")).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|x| x == "md")).unwrap();
    let (id, new) = (entry.file_stem().unwrap().to_string_lossy().to_string(), "01ARZ3NDEKTSV4RRFFQ69G5FAV");
    let after = std::fs::read_to_string(&entry).unwrap().replace(&id, new).replace("chess", "go");
    let write = Accept {
        op: "1".into(),
        records: false,
        at: "2026-01-05T01:02:03.456Z".into(),
        date: "2026-01-05".into(),
        request: None,
        tool: "memory_add".into(),
        room: "Build".into(),
        actor: "ada".into(),
        targets: vec!["0001".into()],
        confirm: None,
        files: vec![FileOp::Put { path: format!("memories/0001/{new}.md"), before: None, after }],
        answer: serde_json::json!({"ok": true}),
    };
    ws.index(ws.accepted(Arc::new(write)));
    let has = |text: &str| graph(&ws).iter().any(|n| n.contains(text));
    assert!(has("Plays go."));
    let checks = full_checks(&w);
    for i in 0..2 {
        fx.write(&format!("wiki/pages/other{i}.md"), &format!("# Other page {i}\n"));
        wait_for("the page is loaded", Duration::from_secs(10), || w.catch_up(Duration::from_secs(5)) && has(&format!("Other page {i}")));
        assert!(has("Plays go.") && has("Plays chess."), "after change {i}: {}", w.status());
    }
    assert_eq!(full_checks(&w), checks, "{}", w.status());
}
