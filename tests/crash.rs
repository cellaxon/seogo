//! A real server that is killed again and again while several clients write,
//! people edit files and commands write too. In the end what everybody was told
//! is compared with the files, the audit log and the kept conflicts
//! ([`ledger::check`]).
//!
//! `cargo test` runs a few kills. The long run, about 300 kills in chains of ten:
//!
//! ```text
//! cargo test --test crash -- --ignored --nocapture many_kills
//! SEOGO_CRASH_CHAINS=30 SEOGO_CRASH_KILLS=10 SEOGO_CRASH_PARALLEL=3 SEOGO_CRASH_SEED=1
//! ```
//!
//! The workspaces are made in the temp folder (`TMP`, `TMPDIR`: the disk to
//! test); `SEOGO_CRASH_STATE` is a folder for the state of the PC (the accept
//! log), when that is to be on another disk. A chain that fails keeps its folder
//! and says its seed; a chain of that seed makes the same choices, though not at
//! the same microsecond.
//!
//! `many_kills_during_syncs` is the same (and takes the same variables) in a git
//! repository: `seogo sync --push` runs in a process of its own all the time and
//! is killed too, and another PC pushes pages of its own.

mod common;
#[path = "common/ledger.rs"]
mod ledger;
#[path = "common/other_pc.rs"]
mod other_pc;
#[path = "common/running.rs"]
mod running;
#[path = "common/writers.rs"]
mod writers;

use ledger::{Before, Counts, Edit, Entry, Ledger, Said};
use other_pc::OtherPc;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use writers::{Got, Rng, World, client};

/// Every step of answering and saving at which a kill leaves something else.
const POINTS: [&str; 12] = [
    "accept",
    "log_half",
    "log_synced",
    "accepted",
    "save_begin",
    "txn_staging",
    "txn_audited",
    "txn_renaming",
    "txn_committed",
    "save_files",
    "save_answers",
    "save_noted",
];

const CLIENTS: usize = 4;

#[derive(Debug, Default, Clone)]
struct Kills(BTreeMap<String, usize>);

/// One workspace: `kills` times a server is killed. Returns what was compared.
fn chain(seed: u64, kills: usize, state: Option<&Path>, syncs: bool, then: impl FnOnce(&Path, Before, &Ledger)) -> Result<(Kills, Counts, usize), String> {
    let w = World::new(state);
    let mut before = Before { people: w.fx.read("people.jsonl").lines().count(), synced: syncs, ..Default::default() };
    // with the line ends of Git for Windows in every second one
    let other = syncs.then(|| OtherPc::new(&w, seed.is_multiple_of(2)));
    let mut rng = Rng(seed);
    let mut how = Kills::default();
    // a sync takes some seconds
    let slower = if syncs { 5 } else { 1 };
    let mut last = None;
    std::thread::scope(|t| {
        // a panic of this thread must not leave the others waiting for a server
        struct Over<'a>(&'a World);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                self.0.over.store(true, Ordering::SeqCst);
            }
        }
        let over = Over(&w);
        let clients: Vec<_> = (0..CLIENTS)
            .map(|n| {
                let w = &w;
                t.spawn(move || client(w, n, seed))
            })
            .collect();
        // (a sync refuses to rebase over what a person did not commit)
        let person = other.is_none().then(|| {
            let w = &w;
            t.spawn(move || {
                let mut rng = Rng(seed ^ 0xed17);
                while !w.over.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(150 + rng.below(700)));
                    if w.port.load(Ordering::SeqCst) != 0 {
                        w.edit(&mut rng);
                    }
                }
            })
        });
        if let Some(o) = &other {
            t.spawn(|| o.syncs(&w, seed));
            t.spawn(|| o.pushes(&w, seed));
        }
        for _ in 0..kills {
            let kind = rng.below(100);
            // half at a step of the work, some while it starts, the others whenever
            let point = (kind < 50).then(|| *rng.pick(&POINTS));
            let after = if point.is_some() { rng.below(700 * slower) } else { 0 };
            let (mut s, port) = w.start(&mut rng, point.map(|p| format!("{p}@{after}")).as_deref(), &[]);
            let name = if kind >= 85 {
                std::thread::sleep(Duration::from_millis(rng.below(500)));
                "while it starts".to_string()
            } else {
                let up = w.ready(&mut s.0, port);
                if up {
                    w.port.store(port.into(), Ordering::SeqCst);
                }
                let end = Instant::now() + Duration::from_millis(if point.is_some() { 6000 * slower } else { 100 + rng.below(1500 * slower) });
                while Instant::now() < end && s.0.try_wait().unwrap().is_none() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                match (point, s.0.try_wait().unwrap()) {
                    (Some(p), Some(_)) => p.to_string(),
                    (None, Some(e)) => panic!("the server ended by itself: {e}"),
                    _ => "at any time".to_string(),
                }
            };
            w.port.store(0, Ordering::SeqCst);
            drop(s);
            *how.0.entry(name).or_default() += 1;
            // what happens while no server runs
            for _ in 0..if syncs { 0 } else { rng.below(3) } {
                w.edit(&mut rng);
            }
            if rng.chance(35) {
                let die = rng.chance(50);
                w.command_writes(&mut rng, die.then_some(&POINTS));
            }
        }
        // the last server answers what is still open
        w.over.store(true, Ordering::SeqCst);
        let (mut s, port) = w.start(&mut rng, None, &[]);
        assert!(w.ready(&mut s.0, port), "the last server does not start");
        w.port.store(port.into(), Ordering::SeqCst);
        for c in clients {
            c.join().unwrap();
        }
        let [start, none] = [&w.longest[0], &w.longest[1]].map(|n| n.load(Ordering::SeqCst));
        println!("seed {seed}: a server answered after {start} ms at most, a client waited {none} ms at most for one");
        if let Some(p) = person {
            p.join().unwrap();
        }
        // a short run may have none of a kind that nobody changed: `compared` needs one, and of the pages two
        for tool in ["memory_add", "wiki_page_create", "wiki_page_create", "node_create"] {
            let m = w.mark();
            let args = match tool {
                "memory_add" => json!({"id": "0001", "text": m}),
                "node_create" => writers::person(&m),
                _ => writers::page(&m),
            };
            w.write(1, &mut rng, tool, args, &m);
        }
        // the command, as a person runs it: it waits as long as saving gets on
        let begun = Instant::now();
        let o = w.command().arg("flush").stdout(Stdio::piped()).stderr(Stdio::piped()).output().unwrap();
        let said = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let f: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
        if !o.status.success() || f["ok"] != true || f["left"] != 0 {
            let log = std::fs::read_to_string(w.fx.dir.path().join("server.err")).unwrap_or_default();
            last = Some(format!("the last flush, after {:.1?}: {} {}\nthe servers said: {log}", begun.elapsed(), said(&o.stdout), said(&o.stderr)));
        }
        drop(s);
        drop(over);
    });

    let ledger = w.ledger.lock().unwrap().clone();
    let run = |args: &[&str]| {
        let o = w.command().args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).output().unwrap();
        (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let mut bad: Vec<String> = last.into_iter().collect();
    let (c, f) = run(&["flush"]);
    if c != Some(0) {
        bad.push(format!("flush: {f}"));
    }
    if let Some(o) = &other {
        bad.extend(o.end(&w, &run));
        before.others = o.pushed();
        println!("seed {seed}: {}", o.said());
    }
    let (counts, found) = ledger::check(w.fx.root(), before, &ledger);
    bad.extend(found);
    // once more changes nothing, and an old request is answered as before
    let now = ledger::files(w.fx.root());
    let old: Vec<&Entry> = ledger.entries.iter().filter(|e| e.said == Said::Yes && e.tool == "memory_add").collect();
    if let Some(e) = old.first().copied() {
        let owner = if e.request.contains("cli") { "0003" } else { "0001" };
        let mut args = w.with_room(json!({"id": owner, "text": e.marker}));
        args["request_id"] = json!(e.request);
        match w.by_command("memory_add", &args, None) {
            Got::Answer(v) if v["repeated"] == true && v["item"]["id"] == e.answer["item"]["id"] => {}
            Got::Answer(v) | Got::Error(v) => bad.push(format!("the request {} again: {v}", e.request)),
            Got::Nothing(e) => bad.push(e),
        }
    }
    if ledger::files(w.fx.root()) != now {
        bad.push("a repeated request changed files".into());
    }
    // the rooms of the fixture are lists by hand: the new people are not in them
    let (_, t) = run(&["check"]);
    let v: Value = serde_json::from_str(&t[..t.rfind('}').map_or(0, |i| i + 1)]).unwrap_or(json!({"errors": [t]}));
    bad.extend(v["errors"].as_array().unwrap().iter().map(|e| format!("check: {e}")).filter(|e| !e.contains("bundle room")));
    if !bad.is_empty() {
        ledger.save(&w.fx.dir.path().join("ledger.jsonl"));
        let dir = w.fx.dir.path().to_path_buf();
        // kept to look at
        std::mem::forget(w);
        return Err(format!("seed {seed}, {}:\n  {}", dir.display(), bad.join("\n  ")));
    }
    then(w.fx.root(), before, &ledger);
    if let Some(dir) = std::env::var_os("SEOGO_CRASH_LEDGERS") {
        ledger.save(&Path::new(&dir).join(format!("{seed}.jsonl")));
    }
    let repeated = w.repeated.load(Ordering::SeqCst);
    if w.state.parent() != Some(w.fx.dir.path()) && w.state != w.fx.dir.path().join("state") {
        let _ = std::fs::remove_dir_all(&w.state);
    }
    Ok((how, counts, repeated))
}

fn number(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn chains(syncs: bool) {
    let (seed, chains) = (number("SEOGO_CRASH_SEED", 1000) as u64, number("SEOGO_CRASH_CHAINS", 30));
    let (kills, parallel) = (number("SEOGO_CRASH_KILLS", 10), number("SEOGO_CRASH_PARALLEL", 3));
    common::isolate_state();
    let state = std::env::var_os("SEOGO_CRASH_STATE").map(PathBuf::from);
    let next = AtomicUsize::new(0);
    let all = Arc::new(Mutex::new((Kills::default(), Counts::default(), 0, Vec::new())));
    let start = Instant::now();
    std::thread::scope(|t| {
        for _ in 0..parallel {
            t.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::SeqCst);
                    if n >= chains {
                        return;
                    }
                    let seed = seed + n as u64;
                    let r = std::panic::catch_unwind(|| chain(seed, kills, state.as_deref(), syncs, |_, _, _| ()));
                    let r = r.unwrap_or_else(|_| Err(format!("seed {seed}: the test itself failed, see above")));
                    let mut a = all.lock().unwrap();
                    match r {
                        Ok((how, c, repeated)) => {
                            println!("seed {seed}: ok, {c:?}, {repeated} repeated, after {:.0?}", start.elapsed());
                            for (k, v) in how.0 {
                                *a.0.0.entry(k).or_default() += v;
                            }
                            let s = &mut a.1;
                            s.answered += c.answered;
                            s.refused += c.refused;
                            s.unknown += c.unknown;
                            s.edits += c.edits;
                            s.aside += c.aside;
                            a.2 += repeated;
                        }
                        Err(e) => {
                            println!("FAILED {e}");
                            a.3.push(e);
                        }
                    }
                }
            });
        }
    });
    let a = all.lock().unwrap();
    let kills: usize = a.0.0.values().sum();
    println!("{kills} kills in chains that are right: {:?}\n{:?}, {} answers repeated, {:.0?}", a.0.0, a.1, a.2, start.elapsed());
    assert!(a.3.is_empty(), "{} of {chains} chains failed:\n{}", a.3.len(), a.3.join("\n"));
    assert!(!syncs || other_pc::WORKED.load(Ordering::SeqCst) > 0, "no sync worked beside a server");
}

#[test]
fn a_few_kills_lose_nothing() {
    compared(4);
}

/// The clients have no time to write: what the comparison is tried on is there all the same.
#[test]
fn a_short_run_is_compared_too() {
    compared(0);
}

/// `kills` in one workspace; and the comparison would find a mistake of each kind.
fn compared(kills: usize) {
    common::isolate_state();
    let r = chain(1, kills, None, false, |root, before, ledger| {
        let tmp = tempfile::tempdir().unwrap();
        let mut n = 0;
        let mut found = |what: &str, spoil: &dyn Fn(&Path, &mut Ledger)| {
            n += 1;
            let copy = tmp.path().join(n.to_string());
            copy_all(root, &copy);
            let mut l = ledger.clone();
            assert_eq!(ledger::check(&copy, before, &l).1, Vec::<String>::new());
            spoil(&copy, &mut l);
            let bad = ledger::check(&copy, before, &l).1;
            assert!(bad.iter().any(|b| b.starts_with(what)), "{what} is not found: {bad:?}");
        };
        // (what a person changed in a file of memory is theirs and not compared)
        let edited = |p: &String| p.starts_with("memories/") && ledger.edits.iter().any(|e| e.path == *p);
        let yes = |tool: &str| {
            let there = |e: &&Entry| files_with(root, &e.marker).first().is_some_and(|p| !edited(p));
            ledger.entries.iter().filter(|e| e.said == Said::Yes && e.tool == tool).find(there).unwrap_or_else(|| panic!("no {tool} to try it on")).clone()
        };
        let line = |root: &Path, file: &str, with: &str, times: usize| {
            let t = std::fs::read_to_string(root.join(file)).unwrap();
            // the last one: a write that was taken back and made again has an audit
            // entry before it that counts no more
            let hit = t.lines().enumerate().filter(|(_, l)| l.contains(with)).last().map(|(n, _)| n).unwrap_or_else(|| panic!("{with} in {file}"));
            let out: String = t.lines().enumerate().flat_map(|(n, l)| std::iter::repeat_n(format!("{l}\n"), if n == hit { times } else { 1 })).collect();
            std::fs::write(root.join(file), out).unwrap();
        };
        let audit = ".seogo/local/audit.jsonl";
        let (entry, page, new) = (yes("memory_add"), yes("wiki_page_create"), yes("node_create"));
        let (file, at) = (files_with(root, &entry.marker).remove(0), files_with(root, &page.marker).remove(0));
        assert!(file.starts_with("memories/") && at.starts_with("wiki/pages/"), "{file} {at}");
        found("LOST memory_add", &|r, _| std::fs::remove_file(r.join(&file)).unwrap());
        found("TWICE memory_add", &|r, _| assert!(std::fs::copy(r.join(&file), r.join("memories/0001/copy.md")).is_ok()));
        found("LOST wiki_page_create", &|r, _| line(r, &at, &page.marker, 0));
        found("TWICE wiki_page_create", &|r, _| line(r, &at, &page.marker, 2));
        found("LINES wiki/log.md", &|r, _| line(r, "wiki/log.md", "- ", 0));
        found("LINES wiki/log.md", &|r, _| line(r, "wiki/log.md", "- ", 2));
        // one is lost and another is there twice: the number of lines is right
        let its = format!(" create [{}](", page.page.as_deref().unwrap());
        let one_for_another = |r: &Path| {
            line(r, "wiki/log.md", &its, 0);
            line(r, "wiki/log.md", "- ", 2);
        };
        found("LOST the line of wiki_page_create", &|r, _| one_for_another(r));
        found("TWICE the line of ", &|r, _| one_for_another(r));
        found("LOST node_create", &|r, _| line(r, "people.jsonl", &new.marker, 0));
        found("TWICE node_create", &|r, _| line(r, "people.jsonl", &new.marker, 2));
        found("NUMBER", &|r, _| {
            let t = std::fs::read_to_string(r.join("people.jsonl")).unwrap();
            std::fs::write(r.join("people.jsonl"), t.replace(&format!("\"id\": {}", new.answer["id"]), "\"id\": \"0001\"")).unwrap();
        });
        found("AUDIT", &|r, _| line(r, audit, &entry.request, 0));
        found("AUDIT", &|r, _| line(r, audit, &entry.request, 2));
        found("REFUSED", &|_, l| l.entries.iter_mut().find(|e| e.request == entry.request).unwrap().said = Said::No);
        found("PERSON", &|_, l| l.edits.push(Edit { path: "people.jsonl".into(), marker: "mk-none".into() }));
        found("FILE", &|r, _| std::fs::write(r.join(&file), std::fs::read_to_string(r.join(&file)).unwrap() + "more\n").unwrap());
    });
    println!("{:?}", r.unwrap());
}

fn files_with(root: &Path, marker: &str) -> Vec<String> {
    ledger::files(root).into_iter().filter(|(_, t)| t.contains(marker)).map(|(p, _)| p).collect()
}

fn copy_all(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy_all(&e.path(), &to) } else { assert!(std::fs::copy(e.path(), to).is_ok()) }
    }
}

#[test]
#[ignore = "takes minutes"]
fn many_kills_lose_nothing() {
    chains(false);
}

#[test]
#[ignore = "takes minutes"]
fn many_kills_during_syncs_lose_nothing() {
    chains(true);
}
