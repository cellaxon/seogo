//! One writer per workspace: stdio servers hand calls to the HTTP server, and
//! processes that write themselves take turns and lose nothing.
mod common;
#[path = "common/running.rs"]
mod running;
use running::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A stdio server and its client.
struct Mcp {
    _server: Server,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(fx: &common::Fx, args: &[&str]) -> Mcp {
        Mcp::patient(fx, args, "20")
    }

    /// `secs`: how long it waits for the HTTP server's answer.
    fn patient(fx: &common::Fx, args: &[&str], secs: &str) -> Mcp {
        let mut c = command(fx);
        c.env("SEOGO_TEST_FORWARD_SECS", secs).arg("serve").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut p = c.spawn().unwrap();
        let (to, from) = (p.stdin.take().unwrap(), BufReader::new(p.stdout.take().unwrap()));
        let mut m = Mcp { _server: Server(p), to, from, id: 0 };
        m.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
        writeln!(m.to, "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap();
        m
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(self.to, "{}", json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})).unwrap();
        loop {
            let mut l = String::new();
            assert!(self.from.read_line(&mut l).unwrap() > 0, "the stdio server ended");
            let v: Value = serde_json::from_str(&l).unwrap();
            if v["id"] == self.id {
                return v;
            }
        }
    }

    /// (is an error, answer), like the command line.
    fn call(&mut self, tool: &str, args: &Value) -> (i32, Value) {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        let text = r["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{r}"));
        ((r["result"]["isError"] == true) as i32, serde_json::from_str(text).unwrap_or(json!(text)))
    }
}

/// How the last logged call of `tool` with this title arrived: (transport, client).
fn way(fx: &common::Fx, tool: &str, n: usize) -> (String, String) {
    let l = log(fx, tool, n);
    assert_eq!(l.len(), n, "{l:?}");
    let s = |k: &str| l[n - 1][k].as_str().unwrap_or("").to_string();
    (s("transport"), s("client"))
}

fn is(way: (String, String), transport: &str, client: &str) {
    assert_eq!((way.0.as_str(), way.1.as_str()), (transport, client));
}

/// Every page of `titles` is on disk, in the index and in the log, once.
fn all_there(fx: &common::Fx, titles: &[String]) {
    let (index, log) = (fx.read("wiki/index.md"), fx.read("wiki/log.md"));
    for t in titles {
        assert!(fx.root().join(format!("wiki/pages/{t}.md")).is_file(), "{t} is not on disk");
        for (name, text) in [("index", &index), ("log", &log)] {
            assert_eq!(text.lines().filter(|l| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == t)).count(), 1, "{t} in the {name}:\n{text}");
        }
    }
}

#[test]
fn a_stdio_server_uses_the_http_server_whenever_one_runs() {
    let fx = common::fixture();
    let mut m = Mcp::start(&fx, &[]);
    let mut around = Mcp::start(&fx, &["--direct"]);
    let create = |m: &mut Mcp, title: &str| {
        let (code, v) = m.call("wiki_page_create", &page(&fx, title));
        assert_eq!(code, 0, "{v}");
        v
    };
    create(&mut m, "one");
    is(way(&fx, "wiki_page_create", 1), "stdio", "");
    // it starts later
    let (http, _) = serve(&fx);
    let v = create(&mut m, "two");
    assert!(v["request_id"].is_string(), "{v}");
    is(way(&fx, "wiki_page_create", 2), "http", "stdio");
    let (code, v) = m.call("wiki_page_get", &json!({"id": "one"}));
    assert_eq!(code, 0, "{v}");
    is(way(&fx, "wiki_page_get", 1), "http", "stdio");
    // errors and permissions are the server's
    let mut stranger = page(&fx, "no");
    stranger["room_token"] = json!("wrong-token-0123456");
    let (code, v) = m.call("wiki_page_create", &stranger);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("permission_denied")), "{v}");
    let r = m.request("tools/call", json!({"name": "no_such_tool", "arguments": {}}));
    assert!(r["error"].is_object(), "{r}");
    let (code, v) = m.call("memory_add", &hr(&fx, json!({"id": "0001", "text": "Likes tea."})));
    assert_eq!((code, v["item"]["source"].as_str()), (0, Some("mcp:HR:t")), "{v}");
    create(&mut around, "three");
    is(way(&fx, "wiki_page_create", 4), "stdio", "");
    // it stops, and another one starts
    drop(http);
    create(&mut m, "four");
    is(way(&fx, "wiki_page_create", 5), "stdio", "");
    let _http = serve(&fx);
    create(&mut m, "five");
    is(way(&fx, "wiki_page_create", 6), "http", "stdio");
    all_there(&fx, &["one", "two", "three", "four", "five"].map(String::from));
}

#[test]
fn a_stdio_server_never_writes_around_a_server_that_does_not_answer() {
    let fx = common::fixture();
    let mut m = Mcp::patient(&fx, &[], "1");
    // it hangs
    let held = std::sync::Mutex::new(Vec::new());
    let lock = fake(&fx, move |_, s| held.lock().unwrap().push(s));
    let args = page(&fx, "stuck");
    let (code, v) = m.call("wiki_page_create", &args);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("no_answer")), "{v}");
    let id = v["request_id"].as_str().unwrap().to_string();
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains(&id) && !hint.contains("--"), "{v}");
    is(way(&fx, "wiki_page_create", 1), "stdio", "");
    // a dry run has no number, and wrote nothing
    let mut dry = page(&fx, "dry");
    dry["dry_run"] = json!(true);
    let nothing_written = |(code, v): (i32, Value)| {
        assert_eq!((code, v["error"]["code"].as_str()), (1, Some("no_answer")), "{v}");
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains("nothing was written") && !message.contains("not known"), "{v}");
    };
    nothing_written(m.call("wiki_page_create", &dry));
    // reads come from the files, and do not wait again
    let t = Instant::now();
    for _ in 0..3 {
        assert_eq!(m.call("node_get", &json!({"id": "0001"})).0, 0);
    }
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    drop(lock);
    // the connection breaks
    let lock = fake(&fx, |_, s| drop(s));
    nothing_written(m.call("wiki_page_create", &dry));
    let (code, v) = m.call("memory_add", &hr(&fx, json!({"id": "0001", "text": "Cut."})));
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("no_answer")), "{v}");
    drop(lock);
    // another version
    let error = json!({"error": {"code": "invalid_argument", "message": "invalid arguments: unknown field `request_id`", "hint": "x"}}).to_string();
    let lock = fake(&fx, move |_, s| respond(s, 200, &json!({"seogo": "9.9.9", "is_error": true, "text": error})));
    let (code, v) = m.call("wiki_page_create", &page(&fx, "newer"));
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(code == 1 && hint.contains("9.9.9") && hint.contains(env!("CARGO_PKG_VERSION")), "{v}");
    drop(lock);
    // a server from before /hello
    other_program(&fx, |_, s| respond(s, 404, &json!(null)));
    let lock = instance_lock(&fx);
    let (code, v) = m.call("wiki_page_create", &page(&fx, "older"));
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("server_refused")), "{v}");
    assert!(!v["error"]["hint"].as_str().unwrap().contains("--"), "{v}");
    assert_eq!((audited(&fx, "wiki_page_create"), audited(&fx, "memory_add")), (0, 0));
    drop(lock);
    // no server: the same number is written now, once
    let mut args = args;
    args["request_id"] = json!(id);
    assert_eq!(m.call("wiki_page_create", &args).0, 0);
    let (code, v) = m.call("wiki_page_create", &args);
    assert_eq!((code, v["repeated"].as_bool()), (0, Some(true)), "{v}");
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
}

/// Append `line` to page `shared`, reading it again after every conflict.
fn append(mut call: impl FnMut(&str, &Value) -> (i32, Value), fx: &common::Fx, token: &Value, line: &str) {
    for _ in 0..200 {
        let (code, v) = call("wiki_page_get", &json!({"id": "shared", "max_bytes": 0}));
        assert_eq!(code, 0, "{v}");
        // the file itself: a server may not have seen another process's change yet
        let file = fx.read("wiki/pages/shared.md");
        let sha = seogo::txn::sha256(file.as_bytes());
        let mut args = json!({"id": "shared", "text": format!("{}\n{line}\n", file.trim_end()), "expect_sha": sha});
        args.as_object_mut().unwrap().extend(token.as_object().unwrap().clone());
        let (code, v) = call("wiki_page_update", &args);
        if code == 0 {
            return;
        }
        assert!(matches!(v["error"]["code"].as_str(), Some("conflict" | "not_accepted")), "{v}");
    }
    panic!("{line} never got through");
}

/// Two HTTP servers that do not know of each other, a stdio server and the
/// command line change the same files at the same time.
#[test]
fn processes_that_write_at_once_lose_nothing() {
    const EACH: usize = 6;
    let fx = common::fixture();
    // a busy disk: nothing was written, send it again
    let first = (0..5)
        .inspect(|n| println!("the first write, try {}", n + 1))
        .map(|_| call(&fx, "wiki_page_create", &page(&fx, "shared"), &[]))
        .find(|(_, v, _)| v["error"]["code"] != "not_accepted");
    let (code, v, err) = first.expect("never accepted");
    assert_eq!(code, 0, "{v} {err}");
    let (_a, _) = serve(&fx);
    let (_b, _) = serve_with(&fx, "state-b");
    // the second server of one state folder ends by itself
    let o = command(&fx).args(["serve", "--http", "--port", "1"]).output().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("already running"), "{o:?}");
    let who = hr(&fx, json!({}));
    let through = |state: &'static str, extra: &'static [&'static str]| {
        let fx = &fx;
        move |tool: &str, args: &Value| {
            let mut c = command(fx);
            c.env("SEOGO_STATE_DIR", fx.dir.path().join(state)).args(["call", tool, "--json", "-"]).args(extra);
            let mut p = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            p.stdin.take().unwrap().write_all(args.to_string().as_bytes()).unwrap();
            let o = p.wait_with_output().unwrap();
            (o.status.code().unwrap(), serde_json::from_slice(&o.stdout).unwrap_or_default())
        }
    };
    let mut stdio = Mcp::start(&fx, &["--direct"]);
    type Call<'a> = Box<dyn FnMut(&str, &Value) -> (i32, Value) + Send + 'a>;
    let ways: Vec<(&str, Call)> = vec![
        ("httpa", Box::new(through("state", &[]))),
        ("httpb", Box::new(through("state-b", &[]))),
        ("direct", Box::new(through("state", &["--direct"]))),
        ("stdio", Box::new(move |t, a| stdio.call(t, a))),
    ];
    let names: Vec<&str> = ways.iter().map(|w| w.0).collect();
    std::thread::scope(|t| {
        for (name, mut call) in ways {
            let (fx, who) = (&fx, &who);
            t.spawn(move || {
                let mut with = |tool: &str, mut args: Value| {
                    args.as_object_mut().unwrap().extend(who.as_object().unwrap().clone());
                    // a busy workspace may refuse a write; it says so and wrote nothing
                    for _ in 0..50 {
                        let (code, v) = call(tool, &args);
                        if code == 0 {
                            return;
                        }
                        assert!(matches!(v["error"]["code"].as_str(), Some("not_accepted" | "conflict" | "busy")), "{name}: {v}");
                    }
                    panic!("{name}: {tool} never got through");
                };
                for i in 0..EACH {
                    with("wiki_page_create", json!({"title": format!("{name}{i}"), "text": "x\n"}));
                    with("memory_add", json!({"id": "0001", "text": format!("{name} fact {i}")}));
                }
                for i in 0..EACH {
                    append(&mut call, fx, who, &format!("line {name} {i}"));
                }
            });
        }
    });
    let titles: Vec<String> = names.iter().flat_map(|n| (0..EACH).map(move |i| format!("{n}{i}"))).collect();
    all_there(&fx, &titles);
    let shared = fx.read("wiki/pages/shared.md");
    for n in names {
        for i in 0..EACH {
            assert_eq!(shared.lines().filter(|l| *l == format!("line {n} {i}")).count(), 1, "line {n} {i}:\n{shared}");
            assert_eq!(memories(&fx, &format!("{n} fact {i}")), 1);
        }
    }
    let total = titles.len();
    assert_eq!((audited(&fx, "wiki_page_create"), audited(&fx, "wiki_page_update"), audited(&fx, "memory_add")), (total + 1, total, total));
    let (code, v, _) = run(&fx, &["check"], "");
    assert_eq!(code, 0, "{v}");
}

fn stop(s: Server, gently: bool) {
    if cfg!(unix) && gently {
        let mut s = s;
        Command::new("kill").args(["-TERM", &s.0.id().to_string()]).status().unwrap();
        let t = Instant::now();
        while s.0.try_wait().unwrap().is_none() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Commands and a stdio server write without a pause while the HTTP server
/// starts, stops and is killed: every write is there once.
#[test]
fn writes_while_the_server_starts_and_stops_arrive_once() {
    let fx = common::fixture();
    let end = AtomicBool::new(false);
    let mut stdio = Mcp::start(&fx, &[]);
    let write = |name: &'static str, call: &mut dyn FnMut(&Value) -> (i32, Value)| {
        let mut done = Vec::new();
        while !end.load(Ordering::SeqCst) || done.len() < 3 {
            let title = format!("{name}{}", done.len());
            let mut args = page(&fx, &title);
            args["request_id"] = json!(format!("number-{title}"));
            let t = Instant::now();
            loop {
                let (code, v) = call(&args);
                if code == 0 {
                    break;
                }
                assert!(matches!(v["error"]["code"].as_str(), Some("no_answer" | "not_accepted" | "busy" | "conflict" | "server_refused")), "{v}");
                assert!(t.elapsed() < Duration::from_secs(60), "{title}: {v}");
            }
            done.push(title);
        }
        done
    };
    let titles = std::thread::scope(|t| {
        let (write, fx) = (&write, &fx);
        let writers = [
            t.spawn(move || {
                write("cmd", &mut |a| {
                    let r = call(fx, "wiki_page_create", a, &["--wait", "10"]);
                    (r.0, r.1)
                })
            }),
            t.spawn(move || write("mcp", &mut |a| stdio.call("wiki_page_create", a))),
        ];
        for i in 0..4 {
            let through = || log(fx, "wiki_page_create", 0).iter().filter(|l| l["transport"] == "http").count();
            let (before, t) = (through(), Instant::now());
            let (s, _) = serve(fx);
            // until it wrote something, however slow this PC is
            while through() == before && t.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(200));
            stop(s, i % 2 == 0);
            std::thread::sleep(Duration::from_millis(300));
        }
        end.store(true, Ordering::SeqCst);
        writers.into_iter().flat_map(|w| w.join().unwrap()).collect::<Vec<_>>()
    });
    all_there(&fx, &titles);
    // some were written by the server and some without it
    let ways: std::collections::BTreeSet<String> = log(&fx, "wiki_page_create", 1).iter().map(|l| l["transport"].as_str().unwrap().to_string()).collect();
    assert!(ways.contains("http") && ways.len() > 1, "{ways:?}");
    // a server that starts now knows them all
    let _s = serve(&fx);
    let (code, v, _) = call(&fx, "wiki_page_get", &json!({"id": titles.last()}), &[]);
    assert_eq!(code, 0, "{v}");
}

/// Not a test: the process that [`a_killed_writer_is_replaced_by_itself`] kills.
#[test]
#[ignore]
fn stay_the_writer() {
    let Ok(root) = std::env::var("SEOGO_TEST_WRITER_OF") else { return };
    let _keep = seogo::writer::hold(std::path::Path::new(&root), Duration::from_secs(5)).unwrap().keep();
    println!("HELD");
    std::thread::sleep(Duration::from_secs(120));
}

/// Another process stays the writer (as a server does that has accepted
/// changes it has not saved): nobody writes past it, everybody says so in
/// time, and when it is killed the next one goes on.
#[test]
fn a_killed_writer_is_replaced_by_itself() {
    let fx = common::fixture();
    let (_http, _) = serve(&fx);
    let entry = ["memory", "add", "--owner", "0002", "--room", "R1", "--actor", "t", "--text", "Queued.", "--direct", "--lock-wait", "1"];
    let mut stdio = Mcp::start(&fx, &["--direct"]);
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "stay_the_writer", "--ignored", "--nocapture"])
        .env("SEOGO_TEST_WRITER_OF", fx.root())
        .stdout(Stdio::piped())
        .spawn()
        .map(Server)
        .unwrap();
    let mut out = BufReader::new(holder.0.stdout.take().unwrap()).lines();
    assert!(out.any(|l| l.unwrap().contains("HELD")));
    let pid = format!("pid {}", holder.0.id());
    let t = Instant::now();
    std::thread::scope(|s| {
        for (title, extra) in [("viahttp", &[][..]), ("direct", &["--direct"][..])] {
            let (fx, pid) = (&fx, &pid);
            s.spawn(move || {
                let (code, v, _) = call(fx, "wiki_page_create", &page(fx, title), extra);
                let m = v["error"]["message"].as_str().unwrap_or_default();
                assert_eq!((code, v["error"]["code"].as_str()), (1, Some("not_accepted")), "{v}");
                assert!(m.contains(pid.as_str()) && m.contains("nothing was written"), "{v}");
            });
        }
        s.spawn(|| {
            let (code, v) = stdio.call("memory_add", &hr(&fx, json!({"id": "0001", "text": "Past it."})));
            assert_eq!((code, v["error"]["code"].as_str()), (1, Some("not_accepted")), "{v}");
        });
        s.spawn(|| {
            let (code, v, err) = run(&fx, &entry, "");
            assert_eq!((code, v["queued"].as_bool()), (2, Some(true)), "{v} {err}");
            let (code, v, _) = run(&fx, &["memory", "pending", "--apply"], "");
            assert_eq!((code, v["busy"].as_bool(), v["left"].as_u64()), (1, Some(true), Some(1)), "{v}");
        });
        for args in [&["commit"][..], &["memory", "upgrade"]] {
            let (fx, pid) = (&fx, &pid);
            s.spawn(move || {
                let (code, _, err) = run(fx, args, "");
                assert!(code == 1 && err.contains(pid.as_str()) && err.contains("nothing was written"), "{args:?}: {err}");
            });
        }
    });
    assert!(t.elapsed() < Duration::from_secs(25), "{:?}", t.elapsed());
    assert_eq!((audited(&fx, "wiki_page_create"), audited(&fx, "memory_add")), (0, 0));
    // reads never wait for the writer
    assert_eq!(call(&fx, "node_get", &json!({"id": "0001"}), &[]).0, 0);
    drop(holder);
    let t = Instant::now();
    assert_eq!(call(&fx, "wiki_page_create", &page(&fx, "after"), &["--direct"]).0, 0);
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    let (code, v, _) = run(&fx, &["memory", "pending", "--apply"], "");
    assert_eq!((code, v["left"].as_u64()), (0, Some(0)), "{v}");
    assert_eq!(memories(&fx, "Past it."), 0);
    all_there(&fx, &["after".into()]);
}

/// An entry added while `seogo migrate` replaces the workspace's store: either
/// the add says that it did not write, or the entry is there afterwards.
#[test]
fn an_entry_added_during_a_migrate_is_not_lost() {
    for backend in ["markdown", "sqlite"] {
        let fx = std::rc::Rc::new(common::fixture());
        if backend == "sqlite" {
            let (from, to) = ("backend = \"markdown\"\npath = \"memories\"\n", "backend = \"sqlite\"\npath = \"memories/m.db\"\n");
            fx.write("seogo.toml", &fx.read("seogo.toml").replacen(from, to, 1));
        }
        let add = |fx: &common::Fx, text: &str| {
            let to = ["memory", "add", "--owner", "0001", "--room", "R1", "--actor", "t", "--direct", "--no-queue", "--lock-wait", "0", "--text", text];
            let (code, _, err) = run(fx, &to, "");
            (code, err)
        };
        assert_eq!(add(&fx, "Before.").0, 0);
        let store = format!("{backend}:{}", fx.root().join(if backend == "sqlite" { "memories/m.db" } else { "memories" }).display());
        let copy = format!("markdown:{}", fx.dir.path().join("copy").display());
        let migrate = |from: &str, to: &str, merge: bool| seogo::migrate::migrate(from, to, merge, !merge, false, &[]).unwrap();
        // out of the workspace: only read, nobody waits
        let f = fx.clone();
        seogo::txn::fault::on("migrate_read", move || assert_eq!(add(&f, "Beside a copy.").0, 0));
        migrate(&store, &copy, false);
        for merge in [false, true] {
            let (f, seen) = (fx.clone(), std::rc::Rc::new(std::cell::Cell::new(None)));
            let s = seen.clone();
            seogo::txn::fault::on("migrate_read", move || s.set(Some(add(&f, "Meanwhile."))));
            assert_eq!(migrate(&copy, &store, merge)["verified"], true);
            let (code, err) = seen.take().unwrap();
            let there = run(&fx, &["memory", "list", "--owner", "0001"], "").1.to_string();
            assert!(there.contains("Before."), "{there}");
            assert_eq!(code == 0, there.contains("Meanwhile."), "{backend}: exit {code} {err}\n{there}");
            assert!(code != 0 && err.contains("write.lock"), "{err}");
        }
        let (code, err) = add(&fx, "Afterwards.");
        assert_eq!(code, 0, "{err}");
        let there = run(&fx, &["memory", "list", "--owner", "0001"], "").1.to_string();
        assert!(there.contains("Before.") && there.contains("Afterwards."), "{there}");
    }
}

/// A child has a copy of every open file from its fork until its program runs.
/// A lock that was let go must not live on in it.
#[cfg(unix)]
#[test]
fn a_lock_ends_when_it_is_let_go_also_while_a_child_starts() {
    use seogo::{accept_log, memory, txn, writer};
    use std::io::Read as _;
    use std::os::unix::process::CommandExt as _;
    let d = tempfile::tempdir().unwrap();
    let (root, file) = (d.path(), d.path().join("a.lock"));
    let (server, other, log) = (root.join("server"), root.join("other"), root.join("log"));
    let long = Duration::from_secs(5);
    let locks = (
        txn::lock_file(&file, long).unwrap(),
        writer::hold(root, long).unwrap(),
        memory::hold_presence("markdown", &server).unwrap(),
        memory::exclusive_presence("markdown", &other).unwrap(),
        accept_log::Log::open(&log, root, false, long).unwrap().0,
    );
    let (mut forked, tell) = std::os::unix::net::UnixStream::pair().unwrap();
    // it waits until everything was looked at, however slow the disk is
    tell.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut slow = Command::new("true");
    // SAFETY: between fork and exec only a write to and a read from an open socket
    unsafe {
        slow.pre_exec(move || {
            (&tell).write_all(b"x")?;
            (&tell).read_exact(&mut [0])
        })
    };
    let child = std::thread::spawn(move || slow.status().unwrap());
    forked.read_exact(&mut [0]).unwrap();
    drop(locks);
    let free = [
        txn::lock_file(&file, Duration::ZERO).is_ok(),
        writer::hold(root, Duration::ZERO).is_ok(),
        memory::exclusive_presence("markdown", &server).is_ok(),
        memory::exclusive_presence("markdown", &other).is_ok(),
        accept_log::Log::open(&log, root, true, Duration::ZERO).is_ok(),
    ];
    assert!(!child.is_finished(), "the child started too soon to show anything");
    assert_eq!(free, [true; 5], "file, writer, presence of a server, presence of a migrate, log of answered writes");
    forked.write_all(b"x").unwrap();
    assert!(child.join().unwrap().success());
}
