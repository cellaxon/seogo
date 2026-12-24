//! Clients, people and commands that write to one workspace, and note in the
//! ledger what they were told.
#![allow(dead_code)]

use super::ledger::{self, Edit, Entry, Ledger, Said};
use super::{common, running};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// splitmix64
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len() as u64) as usize]
    }
}

/// Photos of people: one that counts, and folders of them.
const KINDS: &str = r#"kinds = [
  { name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["person"], single = true },
  { name = "photo", mode = "link", owner_types = ["person"], local_only = true, fields = ["scene"] },
"#;

pub struct World {
    pub fx: common::Fx,
    pub state: PathBuf,
    pub token: String,
    pub room_token: String,
    /// The port of the server that runs (high half: which one it is); 0: none.
    pub port: AtomicU32,
    pub over: AtomicBool,
    pub ledger: Mutex<Ledger>,
    pub marks: AtomicUsize,
    /// Answers that said they repeat an earlier one.
    pub repeated: AtomicUsize,
    /// The longest a server took to answer after its start, and a client waited for
    /// one (milliseconds): the limits here are wide, so say when it gets slow.
    pub longest: [AtomicUsize; 2],
}

/// What came of one try.
pub enum Got {
    Answer(Value),
    /// An error that says nothing is written; or one that says it is not known.
    Error(Value),
    Nothing(String),
}

impl World {
    pub fn new(state: Option<&Path>) -> World {
        let fx = common::fixture();
        let state = match state {
            Some(s) => s.join(fx.dir.path().file_name().unwrap()),
            None => fx.dir.path().join("state"),
        };
        std::fs::create_dir_all(fx.root().join("inbox")).unwrap();
        for i in 0..4 {
            fx.write(&format!("wiki/pages/shared-{i}.md"), &format!("# Shared {i}\n\nFirst.\n\nMiddle.\n\nLast.\n"));
        }
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", KINDS, 1));
        let cfg = fx.ws.config().unwrap();
        let token = seogo::server::load_or_create_token(&cfg.server.token_file).unwrap();
        let room_token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
        World {
            fx,
            state,
            token,
            room_token,
            port: AtomicU32::new(0),
            over: AtomicBool::new(false),
            ledger: Mutex::default(),
            longest: Default::default(),
            marks: AtomicUsize::new(0),
            repeated: AtomicUsize::new(0),
        }
    }

    pub fn command(&self) -> Command {
        let mut c = running::command(&self.fx);
        c.env("SEOGO_STATE_DIR", &self.state).env("SEOGO_ACCEPT_MODE", "async").env("SEOGO_IDLE_QUIET_MS", "200").env("SEOGO_IDLE_MAX_DELAY_MS", "1000");
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    pub fn mark(&self) -> String {
        format!("mk{:05}z", self.marks.fetch_add(1, Ordering::SeqCst))
    }

    pub fn with_room(&self, mut args: Value) -> Value {
        for (k, v) in [("room", "HR"), ("room_token", self.room_token.as_str()), ("actor", "t")] {
            args[k] = json!(v);
        }
        args
    }

    pub fn post(&self, port: u32, path: &str, head: &str, body: &Value) -> Result<(u16, String), String> {
        let port = port as u16;
        let to = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let mut s = std::net::TcpStream::connect_timeout(&to, Duration::from_secs(2)).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let b = body.to_string();
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{head}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            b.len()
        );
        s.write_all((head + &b).as_bytes()).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        let code = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("no answer")?;
        Ok((code, text))
    }

    /// The way a command of this PC hands its call to the server.
    pub fn by_call(&self, port: u32, tool: &str, args: &Value) -> Got {
        let body = json!({"workspace": self.fx.root().to_string_lossy(), "config": self.fx.root().join("seogo.toml").to_string_lossy(), "tool": tool, "args": args, "source": "", "client": "cli"});
        match self.post(port, "/call", &format!("Authorization: Bearer {}\r\n", self.token), &body) {
            Err(e) => Got::Nothing(e),
            Ok((200, t)) => match t.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str::<Value>(b).ok()) {
                Some(v) if v["text"].is_string() => said(v["is_error"] == true, v["text"].as_str().unwrap()),
                _ => Got::Nothing("half an answer".into()),
            },
            Ok((c, t)) => Got::Nothing(format!("{c}: {t}")),
        }
    }

    /// An MCP session for one call, bound to the room.
    pub fn by_mcp(&self, port: u32, tool: &str, args: &Value) -> Got {
        let path = format!("/mcp/{}", self.token);
        let mut args = args.clone();
        let mut head = String::new();
        if args["room_token"].is_string() {
            args.as_object_mut().unwrap().retain(|k, _| k != "room" && k != "room_token");
            head = format!("X-Seogo-Room: HR\r\nX-Seogo-Room-Token: {}\r\n", self.room_token);
        }
        let go = || -> Result<Got, String> {
            let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}});
            let (_, t) = self.post(port, &path, &head, &hello)?;
            let session = t.lines().find_map(|l| l.to_lowercase().starts_with("mcp-session-id:").then(|| l[15..].trim().to_string())).ok_or("no session")?;
            let head = format!("{head}Mcp-Session-Id: {session}\r\n");
            self.post(port, &path, &head, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
            let (_, t) =
                self.post(port, &path, &head, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": args}}))?;
            let v = t.lines().filter_map(|l| l.strip_prefix("data:")).filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok()).find(|v| v["id"] == 2);
            let v = v.ok_or("half an answer")?;
            match v["result"]["content"][0]["text"].as_str() {
                Some(t) => Ok(said(v["result"]["isError"] == true, t)),
                None => Err(v.to_string()),
            }
        };
        go().unwrap_or_else(Got::Nothing)
    }

    /// A command that writes; with `die` it may be killed on the way.
    pub fn by_command(&self, tool: &str, args: &Value, die: Option<&str>) -> Got {
        let mut c = self.command();
        c.args(["call", tool, "--json", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped());
        if let Some(d) = die {
            c.env("SEOGO_TEST_DIE", d);
        }
        let mut p = c.spawn().unwrap();
        let _ = p.stdin.take().unwrap().write_all(args.to_string().as_bytes());
        let o = p.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        match o.status.code() {
            Some(0 | 1) if text.contains('{') => said(o.status.code() == Some(1), &text),
            c => Got::Nothing(format!("exit {c:?}")),
        }
    }

    /// Note what came of the request; None: it has to be sent again.
    pub fn note(&self, tool: &str, args: &Value, marker: &str, got: Got) -> Option<Option<Value>> {
        let (said, answer) = match got {
            Got::Answer(v) => (Said::Yes, v),
            Got::Error(v) => {
                let t = v.to_string();
                if t.contains("outcome unknown") || t.contains("server_silent") || t.contains("server_no_answer") || t.contains("this request was not started")
                {
                    return None;
                }
                // a write without a server was killed: nobody can know
                let said = if t.contains("may have been written") { Said::Unknown } else { Said::No };
                (said, v)
            }
            Got::Nothing(_) => return None,
        };
        if answer["repeated"] == true {
            self.repeated.fetch_add(1, Ordering::SeqCst);
        }
        let ok = (said == Said::Yes).then(|| answer.clone());
        self.ledger.lock().unwrap().entries.push(Entry {
            request: args["request_id"].as_str().unwrap().into(),
            tool: tool.into(),
            page: tool.starts_with("wiki_").then(|| args["title"].as_str().or(args["id"].as_str()).unwrap().into()),
            marker: marker.into(),
            lines: self.lines(args),
            said,
            answer,
        });
        Some(ok)
    }

    /// How many files a write of resources is about.
    fn lines(&self, args: &Value) -> usize {
        let folder = |p: &str| std::fs::read_dir(self.fx.root().join(p)).map_or(1, Iterator::count);
        args["ids"].as_array().map(Vec::len).or(args["path"].as_str().map(folder)).unwrap_or(1)
    }

    /// Send a write until somebody says what came of it.
    pub fn write(&self, client: usize, rng: &mut Rng, tool: &str, args: Value, marker: &str) -> Option<Value> {
        let request = format!("req-{client}-{}", self.mark());
        let mut args = self.with_room(args);
        args["request_id"] = json!(request);
        loop {
            let port = self.up();
            let got = if client == 0 { self.by_mcp(port, tool, &args) } else { self.by_call(port, tool, &args) };
            if let Some(v) = self.note(tool, &args, marker, got) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(rng.below(60)));
        }
    }

    pub fn read(&self, tool: &str, args: Value) -> Option<Value> {
        for _ in 0..200 {
            match self.by_call(self.up(), tool, &args) {
                Got::Answer(v) => return Some(v),
                Got::Error(_) => return None,
                Got::Nothing(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        panic!("{tool}: no answer");
    }

    /// The port, once a server runs.
    pub fn up(&self) -> u32 {
        // on a hard disk a command that saves first what a killed server left takes a minute or more
        let begun = Instant::now();
        let end = begun + Duration::from_secs(600);
        loop {
            match self.port.load(Ordering::SeqCst) {
                0 => {
                    assert!(Instant::now() < end, "no server for ten minutes");
                    std::thread::sleep(Duration::from_millis(5));
                }
                p => {
                    self.longest[1].fetch_max(begun.elapsed().as_millis() as usize, Ordering::SeqCst);
                    return p;
                }
            }
        }
    }

    /// Start a server. `die`: at which step it ends itself; `under`: a program
    /// that runs it.
    pub fn start(&self, rng: &mut Rng, die: Option<&str>, under: &[&str]) -> (running::Server, u16) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let quiet = 50 + rng.below(1200);
        let mut c = self.command();
        if let Some((program, args)) = under.split_first() {
            let mut outer = Command::new(program);
            outer.args(args).arg(c.get_program()).args(c.get_args());
            outer.envs(c.get_envs().filter_map(|(k, v)| Some((k, v?)))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            c = outer;
        }
        c.args(["serve", "--http", "--port", &port.to_string()]);
        c.env("SEOGO_ACCEPT_QUIET_MS", quiet.to_string()).env("SEOGO_ACCEPT_MAX_DELAY_MS", (quiet * 2).to_string());
        if let Some(d) = die {
            c.env("SEOGO_TEST_DIE", d);
        }
        if let Ok(f) = std::fs::File::options().create(true).append(true).open(self.fx.dir.path().join("server.err")) {
            c.stderr(f);
        }
        (running::Server(c.spawn().unwrap()), port)
    }

    /// Wait until it answers; false when it ended before.
    pub fn ready(&self, s: &mut Child, port: u16) -> bool {
        let begun = Instant::now();
        let end = begun + Duration::from_secs(60);
        while s.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "the server does not answer");
            let r = seogo::client::get(port, &format!("/health/{}", self.token), Duration::from_millis(200), Duration::from_secs(5));
            if let Ok((200, h)) = r
                && serde_json::from_str::<Value>(&h).is_ok_and(|h| h["pid"] == s.id() || cfg!(target_os = "linux"))
            {
                self.longest[0].fetch_max(begun.elapsed().as_millis() as usize, Ordering::SeqCst);
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// One edit of a file by a person. Seogo does not write at that moment:
    /// an editor that read before and writes after it would lose seogo's text by itself.
    pub fn edit(&self, rng: &mut Rng) {
        let root = self.fx.root();
        let Ok(_lock) = seogo::txn::lock_file(&root.join(".seogo/local/write.lock"), Duration::from_secs(20)) else { return };
        if std::fs::read_dir(root.join(".seogo/local/txn")).is_ok_and(|d| d.flatten().any(|e| e.file_name() != "accept-log")) {
            // a killed server left half of a write: a person would edit what is taken back
            return;
        }
        let m = self.mark();
        let all: Vec<String> = ledger::files(root).into_keys().collect();
        let of = |pre: &str| all.iter().filter(|p| p.starts_with(pre)).cloned().collect::<Vec<_>>();
        let (pages, entries) = (of("wiki/pages/"), of("memories/"));
        let (path, text) = match rng.below(10) {
            0..2 => {
                let text = self.fx.read("people.jsonl");
                let day = seogo::util::now_rfc3339()[..10].to_string();
                ("people.jsonl".to_string(), format!("{text}{}\n", json!({"date": day, "op": "change", "id": "0002", "name": m})))
            }
            2..4 if !entries.is_empty() => {
                let p = rng.pick(&entries).clone();
                let t = self.fx.read(&p);
                (p, format!("{t}{m}\n"))
            }
            _ => {
                let p = rng.pick(&pages).clone();
                let t = self.fx.read(&p);
                // mostly in the middle, where no client writes
                let t = match t.split_once("First.\n") {
                    Some((a, b)) if rng.chance(80) => format!("{a}First.\n{m}\n{b}"),
                    _ => format!("{t}\n{m}\n"),
                };
                (p, t)
            }
        };
        let to = root.join(&path);
        if rng.chance(50) {
            let tmp = to.with_extension("editor");
            std::fs::write(&tmp, &text).unwrap();
            std::fs::rename(&tmp, &to).unwrap();
        } else {
            std::fs::write(&to, &text).unwrap();
        }
        self.ledger.lock().unwrap().edits.push(Edit { path, marker: m });
    }

    /// A write from the command line, sent again until it says what came of it.
    pub fn command_writes(&self, rng: &mut Rng, points: Option<&[&str]>) {
        let m = self.mark();
        let (tool, args) = match rng.below(3) {
            0 => ("wiki_page_create", page(&m)),
            1 => ("node_create", person(&m)),
            _ => ("memory_add", json!({"id": "0003", "text": m})),
        };
        let mut args = self.with_room(args);
        args["request_id"] = json!(format!("req-cli-{m}"));
        let mut die = points.map(|p| format!("{}@0", rng.pick(p)));
        for _ in 0..10 {
            let got = self.by_command(tool, &args, die.take().as_deref());
            if self.note(tool, &args, &m, got).is_some() {
                return;
            }
        }
        panic!("{tool} from the command line has no answer");
    }
}

pub fn said(error: bool, text: &str) -> Got {
    match serde_json::from_str(text) {
        Ok(v) if error => Got::Error(v),
        Ok(v) => Got::Answer(v),
        Err(_) if error => Got::Error(json!(text)),
        Err(e) => Got::Nothing(format!("{e}: {text}")),
    }
}

pub fn page(m: &str) -> Value {
    json!({"title": format!("Page {}", m.replace("mk", "p")), "text": format!("First.\n\nMiddle.\n\nLast.\n\n{m}\n")})
}

pub fn person(m: &str) -> Value {
    json!({"type": "person", "fields": {"team": "02", "lead": false, "tag": format!("{} [Ops·Eng] x", m.replace("mk", "e")), "name": m, "slug": m.replace("mk", "s")}})
}

/// One client: it goes on with what it made itself, and with pages others write too.
pub fn client(w: &World, n: usize, seed: u64) {
    let mut rng = Rng(seed ^ (n as u64 + 1) << 32);
    let (mut entries, mut people, mut kept) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    let mut pages: Vec<(String, String)> = Vec::new();
    let mut portraits = Vec::<String>::new();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    while !w.over.load(Ordering::SeqCst) {
        let m = w.mark();
        let r = &mut rng;
        match r.below(100) {
            0..18 => {
                if let Some(v) = w.write(n, r, "memory_add", json!({"id": "0001", "text": m}), &m) {
                    entries.push(text(&v["item"]["id"]));
                }
            }
            18..26 if !entries.is_empty() => {
                let i = r.below(entries.len() as u64) as usize;
                let id = entries.swap_remove(i);
                if let Some(v) = w.write(n, r, "memory_update", json!({"id": id, "text": m}), &m) {
                    entries.push(text(&v["item"]["id"]));
                }
            }
            26..32 if !entries.is_empty() => {
                let i = r.below(entries.len() as u64) as usize;
                let id = entries.swap_remove(i);
                w.write(n, r, "memory_forget", json!({"id": id, "reason": m}), &m);
            }
            32..42 => {
                if let Some(v) = w.write(n, r, "wiki_page_create", page(&m), &m) {
                    pages.push((format!("Page {}", m.replace("mk", "p")), text(&v["path"])));
                }
            }
            42..60 => {
                // a page that others change too, or one of its own
                let id = if pages.is_empty() || r.chance(40) { format!("Shared {}", r.below(4)) } else { r.pick(&pages).0.clone() };
                let Some(p) = w.read("wiki_page_get", json!({"id": id})) else { continue };
                let now = text(&p["text"]);
                let now = if r.chance(70) { format!("{}\n\n{m}\n", now.trim_end()) } else { now.replacen("Middle.\n", &format!("Middle.\n{m}\n"), 1) };
                if now.contains(&m) {
                    w.write(n, r, "wiki_page_update", json!({"id": id, "text": now, "expect_sha": p["sha256"]}), &m);
                }
            }
            60..66 if !pages.is_empty() => {
                let i = r.below(pages.len() as u64) as usize;
                let (title, from) = pages[i].clone();
                // the marker of a move is where the page was
                if let Some(v) = w.write(n, r, "wiki_page_move", json!({"id": title, "dir": m}), &from) {
                    pages[i].1 = text(&v["path"]);
                } else if let Some(p) = w.read("wiki_page_get", json!({"id": title})) {
                    pages[i].1 = text(&p["path"]);
                }
            }
            66..76 => {
                if let Some(v) = w.write(n, r, "node_create", person(&m), &m) {
                    people.push(text(&v["id"]));
                }
            }
            76..86 if !people.is_empty() => {
                let id = r.pick(&people).clone();
                match r.below(3) {
                    0 if w.read("node_get", json!({"id": id})).is_some_and(|p| p.to_string().contains("\"active\"")) => {
                        w.write(n, r, "node_suspend", json!({"id": id, "reason": m}), &m);
                        // there again, for the next one
                        let m = w.mark();
                        w.write(n, r, "node_resume", json!({"id": id, "reason": m}), &m);
                    }
                    _ => {
                        w.write(n, r, "node_update", json!({"id": id, "fields": {"name": m}}), &m);
                    }
                }
            }
            86..88 => {
                // a folder of photos in one write, and then a change of all of them
                let of = 2 + r.below(5);
                for i in 0..of {
                    w.fx.write(&format!("media/{m}/{i}.png"), &format!("{m} {i}"));
                }
                let args = json!({"id": "0001", "kind": "photo", "path": format!("media/{m}"), "fields": {"scene": "cafe"}, "text": m});
                if w.write(n, r, "resource_register", args, &m).is_some() && r.chance(60) {
                    let Some(v) = w.read("resource_list", json!({"kind": "photo", "where": {"description": m}})) else { continue };
                    let ids: Vec<&Value> = v["resources"].as_array().unwrap().iter().map(|p| &p["id"]).collect();
                    let m = w.mark();
                    w.write(n, r, "resource_update", json!({"ids": ids, "fields": {"scene": m}}), &m);
                }
            }
            88..90 => {
                // one takes the place of the one before, or an old one comes back
                if portraits.len() > 1 && r.chance(40) {
                    let id = r.pick(&portraits).clone();
                    w.write(n, r, "resource_update", json!({"id": id, "status": "active", "text": m}), &m);
                } else {
                    w.fx.write(&format!("inbox/{m}.txt"), &m);
                    let args = json!({"id": "0001", "kind": "portrait", "source": format!("inbox/{m}.txt"), "text": m});
                    if let Some(v) = w.write(n, r, "resource_register", args, &m) {
                        portraits.push(text(&v["id"]));
                    }
                }
            }
            90..92 => {
                w.fx.write(&format!("inbox/{m}.txt"), &m);
                let args = json!({"id": "0001", "kind": "file", "source": format!("inbox/{m}.txt"), "text": m});
                if let Some(v) = w.write(n, r, "resource_register", args, &m) {
                    kept.push(text(&v["id"]));
                }
            }
            92..96 if !kept.is_empty() => {
                let id = r.pick(&kept).clone();
                w.write(n, r, "resource_update", json!({"id": id, "text": m}), &m);
            }
            96.. => {
                let _ = w.by_call(w.up(), "workspace_flush", &json!({}));
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(rng.below(25)));
    }
}
