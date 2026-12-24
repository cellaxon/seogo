//! The HTTP server as a program of this PC: what it says about its own start,
//! and how a command that starts it waits for it.
//!
//! A server reads the whole folder before it opens its port, which can take
//! minutes on a busy disk. Until then it holds no instance lock, so nobody could
//! tell one that reads from one that ended. So `serve --http` says it itself, from
//! its first moment on: `<key>.start.json` in the state folder has what it does
//! and, when it could not start, why. It holds `<key>.start.lock` until it ends,
//! which says more than a process number: another program can get that number.
use crate::store::Workspace;
use crate::txn::Locked;
use crate::util;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn paths(root: &Path) -> (PathBuf, PathBuf) {
    let (dir, key) = (crate::server::state_dir(), crate::server::instance_key(root));
    (dir.join(format!("{key}.start.lock")), dir.join(format!("{key}.start.json")))
}

/// What a server said about its last start on this PC.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// The process that said it still runs.
    pub alive: bool,
    /// `{"pid", "version", "port", "started", "state", "error"}`; `state` is
    /// `reading`, `serving`, `failed` or `stopped`.
    pub says: Value,
}

impl Seen {
    fn text(&self, field: &str) -> &str {
        self.says[field].as_str().unwrap_or("?")
    }

    /// It runs and does not answer yet.
    pub fn reading(&self) -> bool {
        self.alive && self.says["state"] == "reading"
    }

    /// Why it did not start; None when it did, or still tries.
    pub fn failure(&self) -> Option<String> {
        match self.says["state"].as_str() {
            _ if self.alive => None,
            Some("failed") => Some(self.text("error").to_string()),
            Some("reading") => Some("it ended while it read the folder and could not say why (stopped from outside, or out of memory)".into()),
            _ => None,
        }
    }
}

/// None: no server that says so was started here (0.4.0 and older do not).
pub fn seen(root: &Path) -> Option<Seen> {
    let (lock, file) = paths(root);
    // the lock first: a server that ends writes its last word and then lets go
    let alive = match std::fs::OpenOptions::new().read(true).write(true).open(lock) {
        Ok(f) => match f.try_lock_shared() {
            Ok(()) => {
                drop(Locked::of(f));
                false
            }
            Err(_) => true,
        },
        Err(_) => false,
    };
    let says = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).filter(Value::is_object)?;
    Some(Seen { alive, says })
}

/// A start of the server in this process.
pub(crate) struct Attempt {
    file: PathBuf,
    says: Value,
    /// Held until the process ends. None: it could not be taken for another
    /// reason than a server that runs, and serving matters more.
    _lock: Option<Locked>,
}

impl Attempt {
    /// An error when another server of this folder runs or starts.
    pub fn begin(root: &Path) -> Result<Attempt, String> {
        let (lock, file) = paths(root);
        // a command that looks holds the lock for a moment
        let lock = match crate::txn::lock_file(&lock, Duration::from_millis(500)) {
            Ok(l) => Some(l),
            Err(_) if seen(root).is_some_and(|s| s.alive) => return Err(crate::server::already_running(root)),
            Err(e) => {
                eprintln!("seogo: whether this server starts cannot be written down: {e}");
                None
            }
        };
        let says = json!({"pid": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "started": util::now_rfc3339(), "state": "reading"});
        let a = Attempt { file, says, _lock: lock };
        a.write();
        Ok(a)
    }

    fn write(&self) {
        if self._lock.is_some()
            && let Err(e) = util::replace_file(&self.file, self.says.to_string().as_bytes())
        {
            eprintln!("seogo: {e}");
        }
    }

    /// The port is open.
    pub fn serving(&mut self, port: u16) {
        self.says["state"] = json!("serving");
        self.says["port"] = json!(port);
        self.write();
    }

    /// The last word, before the lock goes. `secrets` never get into the file.
    pub fn end(mut self, result: &Result<(), String>, secrets: &[String]) {
        self.says["state"] = json!(if result.is_ok() { "stopped" } else { "failed" });
        self.says["ended"] = json!(util::now_rfc3339());
        if let Err(e) = result {
            self.says["error"] = json!(crate::calllog::scrub(e, secrets));
        }
        self.write();
    }
}

/// How long a command waits for a server it started.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    /// For its first word.
    pub first: Duration,
    /// Until it has read the folder. It goes on after that.
    pub reading: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Patience { first: Duration::from_secs(60), reading: Duration::from_secs(300) }
    }
}

/// Run `start` and wait until the server of `root` answers. Only a server that
/// ended has failed: one that still reads is slow, and is left alone.
pub fn start(root: &Path, start: &mut dyn FnMut() -> Result<(), String>, answers: &dyn Fn() -> Option<String>, p: Patience) -> Result<String, String> {
    let before = seen(root).map(|s| s.says);
    start()?;
    let begun = Instant::now();
    loop {
        if let Some(ok) = answers() {
            return Ok(ok);
        }
        let now = seen(root);
        // one that was there before and still runs counts too: it is the one that is waited for
        let ours = now.filter(|s| s.alive || Some(&s.says) != before.as_ref());
        match ours {
            Some(s) if !s.alive => {
                return Err(match s.failure() {
                    Some(why) => format!("the server started and ended: {why}"),
                    None => "the server started, and something stopped it".into(),
                });
            }
            Some(s) if begun.elapsed() >= p.reading => {
                return Ok(format!(
                    "it is still reading the folder (process {}, since {}) and answers when that is done; `seogo status` says when",
                    s.says["pid"],
                    s.text("started")
                ));
            }
            None if begun.elapsed() >= p.first => {
                return Err(format!(
                    "started, but nothing answers after {} s, and no server said that it starts. `seogo serve --http` in a terminal says why",
                    p.first.as_secs()
                ));
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// The folder another seogo server of this PC serves on `port`, when there is one.
pub fn folder_on(port: u16) -> Option<String> {
    let dir = crate::server::state_dir();
    std::fs::read_dir(&dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        let key = name.strip_suffix(".json").filter(|k| !k.contains('.'))?;
        let info: Value = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
        // the file of a server that was killed stays: only the lock says it runs
        let lock = std::fs::OpenOptions::new().read(true).write(true).open(dir.join(format!("{key}.lock"))).ok()?;
        let runs = lock.try_lock_shared().is_err();
        if !runs {
            drop(Locked::of(lock));
        }
        (runs && info["port"] == port).then(|| info["workspace"].as_str().unwrap_or("?").to_string())
    })
}

/// Why the server of `ws` cannot have `port`, when a program has it.
pub fn port_taken(ws: &Workspace, port: u16) -> Option<String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    let who = folder_on(port).filter(|f| *f != util::display_path(&ws.root));
    Some(format!(
        "port {port} is used by {}. The port is the same on every PC of this folder, so seogo does not change it by itself. Stop that program, or choose another port: `port` in seogo.toml and in {}, then `seogo setup --apply` on every PC",
        who.map_or("another program".into(), |f| format!("the seogo server of {f}")),
        crate::setup::SETUP_FILE
    ))
}

/// The `server start` item of `seogo doctor`: (status, detail).
pub(crate) fn doctor_item(root: &Path) -> Option<(&'static str, String)> {
    let s = seen(root)?;
    if s.reading() {
        return Some(("info", format!("a server reads the folder since {} (process {}); it answers when that is done", s.text("started"), s.says["pid"])));
    }
    let why = s.failure()?;
    Some(("warn", format!("the last start ({}, seogo {}) failed: {why}", s.text("started"), s.text("version"))))
}
