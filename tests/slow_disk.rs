//! The disk of the workspace stands still in the middle of a save. A save is held at a
//! step of its own until the test lets it go (`SEOGO_TEST_HOLD`), so nothing here
//! depends on how fast a disk is.

mod common;
#[path = "common/ledger.rs"]
mod ledger;
#[path = "common/running.rs"]
mod running;
#[path = "common/writers.rs"]
mod writers;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use writers::{Got, World};

/// A request may wait 5 s until its write starts. The rest is for this PC, which may have
/// much else to do; a call that waits for the disk never comes back here.
const LIMIT: Duration = Duration::from_secs(60);

const PRIVATE: &str = ", memory = \"private\"";

struct Pc {
    w: World,
    server: Mutex<running::Server>,
    port: u32,
    hold: PathBuf,
    env: Vec<(String, String)>,
}

/// A server that ended before it answered.
struct Ended {
    port_taken: bool,
    said: String,
}

impl Pc {
    /// A server that is held at `step` of the next save, and saves only when it is asked to.
    fn new(mode: &str, step: &str, sqlite: bool) -> Pc {
        let never = "3600000";
        Pc::with(sqlite, &[("SEOGO_ACCEPT_MODE", mode), ("SEOGO_ACCEPT_QUIET_MS", never), ("SEOGO_ACCEPT_MAX_DELAY_MS", never)], |hold| {
            ("SEOGO_TEST_HOLD", format!("{step}@{}", hold.display()))
        })
    }

    /// `fault`: what goes wrong as long as the file it is given is there.
    fn with(sqlite: bool, env: &[(&str, &str)], fault: impl Fn(&Path) -> (&'static str, String)) -> Pc {
        let w = World::new(None);
        let mut cfg = w.fx.read("seogo.toml");
        // the lists of people in the documents of the rooms are not what this is about
        cfg = cfg.replacen("consistent_with = [\"lists\"]\nrequire_docs = true\n", "", 1);
        // an owner whose memory is private, or is to be
        let me =
            format!("[[types]]\nname = \"me\"\n[[types.sources]]\nkind = \"inline\"\nrecords = [{{ id = \"me\", name = \"Me\"{PRIVATE} }}]\n\n[[relations]]\n");
        cfg = cfg.replacen("[[relations]]\n", &me, 1).replacen("owner_types = [\"person\"]\nallowed", "owner_types = [\"person\", \"me\"]\nallowed", 1);
        if sqlite {
            cfg = cfg.replacen("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"mem.db\"", 1);
            assert!(cfg.contains("mem.db"));
        }
        w.fx.write("seogo.toml", &cfg);
        w.fx.write("docs/guide.md", "# Guide\n\nWords.\n");
        let hold = w.fx.dir.path().join("hold");
        std::fs::write(&hold, "").unwrap();
        let (name, what) = fault(&hold);
        let env: Vec<_> = env.iter().copied().chain([(name, what.as_str())]).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        // another test may take the free port first: then this server ends, and gets another one
        let (server, port) = (0..20)
            .find_map(|_| {
                let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
                match Pc::serve(&w, port, &env) {
                    Ok(s) => Some((Mutex::new(s), port)),
                    Err(e) if e.port_taken => None,
                    Err(e) => panic!("the first start: {}", e.said),
                }
            })
            .expect("twenty free ports were taken by others");
        Pc { w, server, port: port.into(), hold, env }
    }

    /// A server that answers, or how it ended and what it said.
    fn serve(w: &World, port: u16, env: &[(String, String)]) -> Result<running::Server, Ended> {
        let file = w.fx.dir.path().join("server-said.txt");
        let mut c = w.command();
        c.envs(env.iter().map(|(k, v)| (k, v))).stderr(std::fs::File::create(&file).unwrap());
        let mut server = running::Server(c.args(["serve", "--http", "--port", &port.to_string()]).spawn().unwrap());
        if w.ready(&mut server.0, port) {
            return Ok(server);
        }
        let how = server.0.wait().unwrap();
        let said = String::from_utf8_lossy(&std::fs::read(file).unwrap()).to_string();
        // (only what opens the port says it like this)
        let port_taken = said.contains(&format!("127.0.0.1:{port}: "));
        Err(Ended { port_taken, said: format!("the server ended with {how} and said: {said}") })
    }

    /// End the server as a power failure does, and do something before the next one starts.
    fn killed(&self, meanwhile: impl FnOnce()) {
        let mut s = self.server.lock().unwrap();
        s.0.kill().unwrap();
        s.0.wait().unwrap();
        meanwhile();
        // the same port, as clients know it: when another program has it, only waiting helps
        // (a connection that is over keeps it for a minute on Linux)
        let end = Instant::now() + Duration::from_secs(90);
        *s = loop {
            match Pc::serve(&self.w, self.port as u16, &self.env) {
                Ok(s) => break s,
                Err(e) if e.port_taken && Instant::now() < end => std::thread::sleep(Duration::from_millis(500)),
                Err(e) => panic!("the start after a kill: {}", e.said),
            }
        };
    }

    fn call(&self, tool: &str, args: &Value) -> (Result<Value, Value>, Duration) {
        let begun = Instant::now();
        let got = match self.w.by_call(self.port, tool, args) {
            Got::Answer(v) => Ok(v),
            Got::Error(v) => Err(v),
            // an answer that is a text and no JSON
            Got::Nothing(e) if e.starts_with("expected value") => Ok(json!(e)),
            Got::Nothing(e) => panic!("{tool} {args}, after {:?}: {e}", begun.elapsed()),
        };
        (got, begun.elapsed())
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let (r, took) = self.call(tool, &args);
        assert!(took < LIMIT, "{tool} took {took:?}");
        r.unwrap_or_else(|e| panic!("{tool} {args}: {e}"))
    }

    fn write(&self, _tool: &str, n: usize, mut args: Value) -> Value {
        args["request_id"] = json!(format!("slow-disk-{n}"));
        self.w.with_room(args)
    }

    fn wait_held(&self) {
        let end = Instant::now() + Duration::from_secs(60);
        while !self.hold.with_extension("at").exists() {
            assert!(Instant::now() < end, "nothing got to the step");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What a room does while it is prepared and while it reads, and a check that looks at
    /// the files.
    fn reads(&self) {
        self.reads_only();
        self.ok("workspace_check", json!({}));
    }

    fn reads_only(&self) {
        let bundle = self.ok("context_bundle", json!({"name": "room", "id": "01"}));
        assert!(bundle.to_string().contains("room ready"), "{bundle}");
        self.ok("workspace_ping", json!({}));
        assert_eq!(self.ok("node_get", json!({"id": "0001"}))["id"], "0001");
        self.ok("node_search", json!({"text": "Ada"}));
        self.ok("memory_list", json!({"id": "0001"}));
        self.ok("memory_search", json!({"text": "tea"}));
        self.ok("wiki_page_get", json!({"id": "shared-0"}));
        self.ok("wiki_page_list", json!({}));
        self.ok("resource_list", json!({}));
        self.ok("file_read", json!({"paths": ["docs/guide.md"]}));
    }

    /// A command beside the server that only reads.
    fn check(&self) {
        let o = self.w.command().arg("check").stdout(Stdio::piped()).stderr(Stdio::piped()).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}

/// The disk goes on, also when the test fails.
struct GoesOn<'a>(&'a Pc);
impl Drop for GoesOn<'_> {
    fn drop(&mut self) {
        // (the server looks at it all the time: on Windows that may be in the way)
        let end = Instant::now() + Duration::from_secs(20);
        while std::fs::remove_file(&self.0.hold).is_err() && self.0.hold.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The writes of a room: (tool, arguments, a word that is in the files once it is saved).
fn writes() -> Vec<(&'static str, Value, &'static str)> {
    let person = |slug: &str, emoji: &str| json!({"type": "person", "fields": {"team": "02", "lead": false, "tag": format!("{emoji} [Ops\u{b7}Eng] {slug}"), "name": slug, "slug": slug}});
    vec![
        ("node_create", person("eve", "\u{1f989}"), "\"name\": \"eve\""),
        ("memory_add", json!({"id": "0001", "text": "Quartz tea at four."}), "Quartz tea"),
        ("wiki_page_create", json!({"title": "Basalt", "text": "Basalt words.\n"}), "Basalt words"),
        ("node_create", person("fay", "\u{1f995}"), "\"name\": \"fay\""),
        ("wiki_page_update", json!({"id": "shared-0", "text": "First.\n\nMarble.\n\nLast.\n", "body_only": true}), "Marble."),
        ("memory_add", json!({"id": "0002", "text": "Granite tea at five."}), "Granite tea"),
        ("node_update", json!({"id": "0001", "docs": {"NOTES.md": "# Notes\n\nLikes slate.\n"}}), "Likes slate"),
    ]
}

/// Whether an answered write is in the audit log more than once. A save that was taken back does not count.
fn saved_twice(audit: &str) -> bool {
    let mut ops: Vec<String> = running::stayed(audit).iter().filter_map(|e| e["op"].as_str().map(String::from)).collect();
    let all = ops.len();
    ops.sort();
    ops.dedup();
    ops.len() < all
}

#[test]
fn a_save_that_was_taken_back_is_not_one_of_two() {
    let first = r#"{"op":"a","txn":"1","tool":"memory_add"}"#;
    let again = r#"{"op":"a","txn":"2","tool":"memory_add"}"#;
    let back = r#"{"txn":"1","rolled_back":true,"complete":true}"#;
    assert!(!saved_twice(&[first, back, again].join("\n")));
    assert!(saved_twice(&[first, again].join("\n")));
    // a third one is one too many, whichever was taken back
    assert!(saved_twice(&[first, back, again, &again.replace("\"2\"", "\"3\"")].join("\n")));
}

/// Every write is in the files once, and so is its audit entry.
fn once(pc: &Pc, sqlite: bool) {
    let files = ledger::files(pc.w.fx.root());
    let audit = pc.w.fx.read(".seogo/local/audit.jsonl");
    for (tool, _, word) in writes().iter().filter(|(t, ..)| !(sqlite && t.starts_with("memory"))) {
        let n: usize = files.iter().filter(|(p, _)| !p.ends_with("log.md") && !p.contains(".seogo/")).map(|(_, t)| t.matches(word).count()).sum();
        assert_eq!(n, 1, "{tool} {word}: {files:?}");
    }
    assert!(!saved_twice(&audit), "an answered write was saved twice: {audit}");
    for (owner, word) in [("0001", "Quartz tea"), ("0002", "Granite tea")] {
        let v = pc.ok("memory_list", json!({"id": owner}));
        assert_eq!(v["items"].as_array().unwrap().iter().filter(|m| m["text"].as_str().unwrap().contains(word)).count(), 1, "{v}");
    }
}

fn answered_first(step: &str, sqlite: bool) {
    let pc = Pc::new("async", step, sqlite);
    let all = writes();
    let (tool, args, _) = &all[0];
    assert_eq!(pc.ok(tool, pc.write(tool, 0, args.clone()))["status"], "accepted");
    std::thread::scope(|t| {
        let flush = t.spawn(|| pc.call("workspace_flush", &json!({"actor": "t"})).0);
        let held = GoesOn(&pc);
        pc.wait_held();
        pc.reads();
        for (n, (tool, args, _)) in all.iter().enumerate().skip(1) {
            let v = pc.ok(tool, pc.write(tool, n, args.clone()));
            assert!(v["status"] == "accepted" || sqlite && tool.starts_with("memory"), "{step} {tool}: {v}");
            // the client did not see the answer
            assert_eq!(pc.ok(tool, pc.write(tool, n, args.clone()))["repeated"], true, "{step} {tool}");
        }
        // everybody sees them, the server and a command beside it
        pc.reads();
        assert_eq!(pc.ok("node_get", json!({"id": "0006"}))["id"], "0006");
        assert!(pc.ok("wiki_page_get", json!({"id": "shared-0"})).to_string().contains("Marble"));
        pc.check();
        assert!(!flush.is_finished() && pc.hold.exists(), "{step}: the disk did not stand still");
        drop(held);
        assert_eq!(flush.join().unwrap().unwrap()["ok"], true);
    });
    assert_eq!(pc.ok("workspace_flush", json!({"actor": "t"}))["left"], 0);
    once(&pc, sqlite);
    pc.check();
}

/// While the disk stands still in the middle of a save, a server that answers first goes on
/// with all else, and saves each write once when the disk is back.
#[test]
fn a_disk_that_stands_still_holds_up_only_the_saving() {
    let steps = ["save_begin", "txn_staged", "txn_audited", "txn_renaming", "txn_committed", "save_files", "save_answers"];
    std::thread::scope(|t| {
        for step in steps {
            t.spawn(move || answered_first(step, false));
        }
        t.spawn(|| answered_first("txn_renaming", true));
    });
}

/// Without that setting the writes wait for the one that is being saved, for as long as a
/// request may; everything that reads answers.
#[test]
fn where_writes_are_saved_first_the_reads_go_on() {
    std::thread::scope(|t| {
        for step in ["txn_staged", "txn_renaming"] {
            t.spawn(move || {
                let pc = Pc::new("sync", step, false);
                let all = writes();
                std::thread::scope(|t| {
                    let (tool, args, _) = &all[0];
                    let first = pc.write(tool, 0, args.clone());
                    let of = &pc;
                    let first = t.spawn(move || of.call("node_create", &first).0);
                    let held = GoesOn(&pc);
                    pc.wait_held();
                    pc.reads_only();
                    // at the same time, as several rooms do
                    let others: Vec<_> = all
                        .iter()
                        .enumerate()
                        .skip(1)
                        .map(|(n, (tool, args, _))| {
                            (
                                tool,
                                t.spawn({
                                    let (pc, args) = (&pc, pc.write(tool, n, args.clone()));
                                    move || pc.call(tool, &args)
                                }),
                            )
                        })
                        .collect();
                    for (tool, r) in others {
                        let (r, took) = r.join().unwrap();
                        assert!(took < LIMIT, "{step} {tool} took {took:?}");
                        // nothing is written later, so it can be sent again
                        assert_eq!(r.unwrap_err()["error"]["code"], "not_accepted", "{step} {tool}");
                    }
                    pc.reads_only();
                    assert!(!first.is_finished() && pc.hold.exists(), "{step}: the disk did not stand still");
                    drop(held);
                    first.join().unwrap().unwrap();
                });
                for (n, (tool, args, _)) in all.iter().enumerate() {
                    pc.ok(tool, pc.write(tool, n, args.clone()));
                }
                once(&pc, false);
                pc.check();
            });
        }
    });
}

/// A private entry is in no log, so its answer waits for the disk: the older writes to the
/// same memory first, then its own. It does not end while the disk may come back.
fn private_waits(sqlite: bool) {
    let pc = Pc::new("async", "txn_renaming", sqlite);
    let root = pc.w.fx.root();
    let private = pc.w.fx.read("seogo.toml");
    // written while the owner was not private yet
    pc.w.fx.write("seogo.toml", &private.replacen(PRIVATE, "", 1));
    let v = pc.ok("memory_add", pc.write("", 0, json!({"id": "me", "text": "The Zanzibar matter."})));
    let id = v["item"]["id"].clone();
    // much else waits too, before it and after it
    for n in 1..=3 {
        pc.ok("wiki_page_create", pc.write("", n, json!({"title": format!("Page {n}"), "text": "Words.\n"})));
    }
    pc.w.fx.write("seogo.toml", &private);
    std::thread::scope(|t| {
        let of = &pc;
        let held = GoesOn(&pc);
        // (with a database none of its older writes waits for a file)
        let flush = sqlite.then(|| t.spawn(move || of.call("workspace_flush", &json!({"actor": "t"})).0));
        if sqlite {
            pc.wait_held();
        }
        let update = pc.write("", 9, json!({"id": id, "text": "The Zanzibar matter is settled."}));
        let update = t.spawn(move || of.call("memory_update", &update).0);
        pc.wait_held();
        // longer than any request waits for its turn
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end && !update.is_finished() {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(held);
        let v = update.join().unwrap().unwrap();
        assert_eq!(v["private"], true, "{v}");
        // (a database has a log of its own, and says so)
        assert!(sqlite || v["status"] == "saved", "{v}");
        if let Some(f) = flush {
            assert_eq!(f.join().unwrap().unwrap()["ok"], true);
        } else {
            // it waited for its own, not for the rest
            assert!(!root.join("wiki/pages/page-1.md").exists());
            assert!(pc.w.fx.read(&format!("memories/me/{}.md", id.as_str().unwrap())).contains("is settled"));
        }
    });
    let v = pc.ok("memory_list", json!({"id": "me"}));
    assert_eq!(v["items"].as_array().unwrap().iter().map(|m| &m["text"]).collect::<Vec<_>>(), ["The Zanzibar matter is settled."], "{v}");
    assert_eq!(pc.ok("workspace_flush", json!({"actor": "t"}))["left"], 0);
}

#[test]
fn a_private_entry_waits_for_the_disk() {
    std::thread::scope(|t| {
        t.spawn(|| private_waits(false));
        t.spawn(|| private_waits(true));
    });
}

/// Git was in the middle of a merge, so the pause between two tries got long. A private entry that
/// is written after that does not wait for the rest of the pause.
#[test]
fn a_private_entry_does_not_wait_for_a_merge_that_is_over() {
    let at_once = [("SEOGO_ACCEPT_MODE", "async"), ("SEOGO_ACCEPT_QUIET_MS", "0"), ("SEOGO_ACCEPT_MAX_DELAY_MS", "0")];
    let pc = Pc::with(false, &at_once, |_| ("SEOGO_TEST_NOTHING", String::new()));
    let root = pc.w.fx.root();
    let o = std::process::Command::new("git").args(["init", "-q"]).current_dir(root).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let merge = root.join(".git/MERGE_HEAD");
    std::fs::write(&merge, "0000000000000000000000000000000000000000\n").unwrap();
    let private = pc.w.fx.read("seogo.toml");
    pc.w.fx.write("seogo.toml", &private.replacen(PRIVATE, "", 1));
    let v = pc.ok("memory_add", pc.write("", 0, json!({"id": "me", "text": "The Zanzibar matter."})));
    assert_eq!(v["status"], "accepted", "{v}");
    // tried after 0, 1, 3, 7, 15 and 31 seconds, and then after 63
    std::thread::sleep(Duration::from_millis(32_500));
    std::fs::remove_file(&merge).unwrap();
    pc.w.fx.write("seogo.toml", &private);
    let (v, took) = pc.call("memory_update", &pc.write("", 1, json!({"id": v["item"]["id"], "text": "The Zanzibar matter is settled."})));
    assert_eq!(v.unwrap()["status"], "saved");
    assert!(took < Duration::from_secs(25), "{took:?}");
}

/// `folder`: where there is no room (empty: nowhere). The first writes are answered before that.
fn no_room(folder: &str, killed: bool) {
    let never = "3600000";
    let env = [("SEOGO_ACCEPT_MODE", "async"), ("SEOGO_ACCEPT_QUIET_MS", never), ("SEOGO_ACCEPT_MAX_DELAY_MS", never)];
    let pc = Pc::with(false, &env, |file| {
        std::fs::remove_file(file).unwrap();
        ("SEOGO_TEST_FULL", file.display().to_string())
    });
    let all = writes();
    let send = |n: usize| pc.call(all[n].0, &pc.write(all[n].0, n, all[n].1.clone())).0;
    let before = 3;
    for n in 0..before {
        assert_eq!(send(n).unwrap()["status"], "accepted");
    }
    std::fs::write(&pc.hold, folder).unwrap();
    // the log is in the state folder: without room there nothing is answered as written
    let logs = folder == "ws";
    for n in before..all.len() {
        match send(n) {
            Ok(v) => assert!(logs && v["status"] == "accepted", "{folder}: {v}"),
            Err(e) => assert!(!logs && e["error"]["code"] == "not_accepted" && e.to_string().contains("accept_log_full"), "{folder}: {e}"),
        }
    }
    std::thread::scope(|t| {
        let flush = t.spawn(|| pc.w.by_call(pc.port, "workspace_flush", &json!({"actor": "t"})));
        // saving was tried more than once, and does not work
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let h = seogo::client::get(pc.port as u16, &format!("/health/{}", pc.w.token), Duration::from_secs(2), Duration::from_secs(5)).unwrap().1;
            let h: Value = serde_json::from_str(&h).unwrap();
            if h["writes"]["state"] == "failing" && h["writes"]["waiting"].as_u64() > Some(0) && !h["writes"]["last_error"].is_null() {
                break;
            }
            assert!(Instant::now() < end, "{folder}: {h}");
            std::thread::sleep(Duration::from_millis(100));
        }
        // everybody reads, also what was answered and is not in the files
        pc.reads_only();
        assert_eq!(pc.ok("node_get", json!({"id": "0005"}))["fields"]["name"], "eve");
        let room = || std::fs::remove_file(&pc.hold).unwrap();
        if killed {
            pc.killed(room)
        } else {
            room();
        }
        let r = flush.join().unwrap();
        assert!(killed || matches!(&r, Got::Answer(v) if v["ok"] == true), "{folder}: it goes on when there is room");
    });
    for n in 0..all.len() {
        let v = send(n).unwrap();
        assert_eq!(v["repeated"] == true, n < before || logs, "{folder} {n}: {v}");
    }
    let v = pc.ok("workspace_flush", json!({"actor": "t"}));
    assert!(v["ok"] == true && v["left"] == 0 && v["set_aside"].as_u64().unwrap_or(0) == 0, "{folder}: {v}");
    once(&pc, false);
    pc.check();
}

/// The disk is full, that of the folder, that of the log, or both are one. What was answered is there
/// once when there is room again, also when the server is killed meanwhile; what could not be noted
/// was not answered as written.
#[test]
fn a_full_disk_loses_nothing_that_was_answered() {
    std::thread::scope(|t| {
        for folder in ["", "ws", "state"] {
            for killed in [false, true] {
                // (what goes wrong is said with the name of the case)
                let case = format!("no room in {folder:?}, killed: {killed}");
                std::thread::Builder::new().name(case).spawn_scoped(t, move || no_room(folder, killed)).unwrap();
            }
        }
    });
}
