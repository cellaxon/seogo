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

/// How long a server waits for the lock of one that has ended.
pub(crate) const LET_GO: Duration = Duration::from_secs(30);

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
    /// Whether there is a process with the number it wrote down.
    fn process_runs(&self) -> bool {
        self.says["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).is_some_and(crate::update::servers::alive)
    }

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
        let mut got = crate::txn::lock_file(&lock, Duration::from_millis(500));
        // the server that wrote its number there has ended: on a busy PC the lock goes
        // a little later, or a command that looks has it for longer
        let until = Instant::now() + LET_GO;
        let left = || seen(root).is_some_and(|s| s.alive && !s.process_runs());
        while got.is_err() && Instant::now() < until && left() {
            got = crate::txn::lock_file(&lock, Duration::from_millis(500));
        }
        if let Err(e) = &got
            && left()
        {
            // nobody else writes there any more: who waits for this server reads why
            let mut a =
                Attempt { file, says: json!({"pid": std::process::id(), "version": crate::util::version(), "started": util::now_rfc3339()}), _lock: None };
            let why = format!("the server before has ended, and its lock is still held: {e}");
            a.says["state"] = json!("failed");
            a.says["error"] = json!(why);
            let _ = util::replace_file(&a.file, a.says.to_string().as_bytes());
            return Err(why);
        }
        let lock = match got {
            Ok(l) => Some(l),
            Err(_) if seen(root).is_some_and(|s| s.alive) => return Err(crate::server::already_running(root)),
            Err(e) => {
                eprintln!("seogo: whether this server starts cannot be written down: {e}");
                None
            }
        };
        let says = json!({"pid": std::process::id(), "version": crate::util::version(), "started": util::now_rfc3339(), "state": "reading"});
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

/// The first port from `first` on that no program has and no server of another
/// folder of this PC had last.
pub fn free_port(first: u16) -> u16 {
    let said = std::fs::read_dir(crate::server::state_dir()).into_iter().flatten().flatten();
    let known: std::collections::BTreeSet<u64> = said
        .filter(|e| e.file_name().to_string_lossy().ends_with(".start.json"))
        .filter_map(|e| serde_json::from_str::<Value>(&std::fs::read_to_string(e.path()).ok()?).ok()?["port"].as_u64())
        .collect();
    let free = |p: &u16| !known.contains(&u64::from(*p)) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok();
    (first..=first.saturating_add(200)).find(free).unwrap_or(first)
}

/// Why the server of `ws` cannot have `port`, when a program has it.
pub fn port_taken(ws: &Workspace, port: u16) -> Option<String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    let who = folder_on(port).filter(|f| *f != util::display_path(&ws.root));
    Some(format!(
        "port {port} is used by {}. The port is the same on every computer of this folder, so seogo does not change it by itself. Stop that program, or choose another port: `port` in seogo.toml and in {}, then `seogo setup --apply` on every computer",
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

// ------------------------------------------------------------------ started at login

/// Settings of seogo's folders. A server that starts at login has none of the
/// variables of a terminal, and would look for its tokens somewhere else. Only
/// these are written down: others may hold secrets (`SEOGO_ROOM_TOKEN`).
pub(crate) const FOLDERS: [&str; 5] = ["SEOGO_CONFIG_DIR", "SEOGO_STATE_DIR", "SEOGO_LOG_DIR", "XDG_CONFIG_HOME", "XDG_STATE_HOME"];

/// The folder settings this process has, with full paths.
pub fn folders() -> Vec<(String, String)> {
    let full = |v: String| std::path::absolute(&v).map(|p| p.to_string_lossy().to_string()).unwrap_or(v);
    FOLDERS.iter().filter_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()).map(|v| (k.to_string(), full(v)))).collect()
}

/// The server of a folder as a file that systemd (Linux) or launchd (macOS)
/// starts it from. On Windows it is a task: [`crate::setup::WindowsTask`].
#[derive(Debug, Clone)]
pub struct Unit {
    /// [`util::task_name`]
    pub name: String,
    pub exe: String,
    pub workspace: String,
    pub env: Vec<(String, String)>,
}

impl Unit {
    /// A line break would end the line of the file it is in.
    fn check(&self) -> Result<(), String> {
        let all = [&self.exe, &self.workspace].into_iter().chain(self.env.iter().map(|(_, v)| v));
        match all.into_iter().find(|v| v.chars().any(char::is_control)) {
            Some(v) => Err(format!("a path with a control character cannot be started at login: {v:?}")),
            None => Ok(()),
        }
    }

    /// A user unit of systemd.
    pub fn systemd(&self) -> Result<String, String> {
        self.check()?;
        // whatever is written before them
        if self.exe.contains(['"', '\'', '\\']) {
            return Err(format!("systemd starts no program whose path has a quote or a backslash: {}. Install seogo in another folder", self.exe));
        }
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"));
        // only in the arguments of a command `$` begins a variable: the program
        // is taken as it is written
        let arg = |s: &str| quoted(s).replace('$', "$$");
        let env: String = self.env.iter().map(|(k, v)| format!("Environment={}\n", quoted(&format!("{k}={v}")))).collect();
        Ok(format!(
            "[Unit]\nDescription=seogo MCP server ({})\n\n[Service]\n{env}ExecStart={} --workspace {} serve --http\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
            self.workspace.replace('\\', "/").replace('%', "%%"),
            quoted(&self.exe),
            arg(&self.workspace),
        ))
    }

    pub fn label(&self) -> String {
        format!("dev.seogo.{}", self.name)
    }

    /// A launch agent of macOS. It is started again only when it failed: a server
    /// that was asked to end stays ended.
    pub fn launchd(&self) -> Result<String, String> {
        self.check()?;
        let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let args: String = [&self.exe, "--workspace", &self.workspace, "serve", "--http"].iter().map(|a| format!("<string>{}</string>", xml(a))).collect();
        let env: String = self.env.iter().map(|(k, v)| format!("<key>{k}</key><string>{}</string>", xml(v))).collect();
        let env = if env.is_empty() { env } else { format!("  <key>EnvironmentVariables</key><dict>{env}</dict>\n") };
        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>Label</key><string>{}</string>\n  <key>ProgramArguments</key><array>{args}</array>\n{env}  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n</dict></plist>\n",
            xml(&self.label()),
        ))
    }
}

/// How the server is registered on this PC: the file, and the commands after it.
#[derive(Debug, Clone)]
pub struct Registration {
    pub file: PathBuf,
    pub text: String,
    pub commands: Vec<Vec<String>>,
    /// Starts it now.
    pub start: Vec<String>,
    /// What the person should know about it.
    pub note: &'static str,
    /// There once it is registered (systemd: the link that starts it at login).
    link: Option<PathBuf>,
}

/// What is there of a [`Registration`].
#[derive(Debug, PartialEq)]
pub enum There {
    Nothing,
    /// The file is there and the same, but it is not started at login.
    NotEnabled,
    All,
    /// Somebody wrote or changed the file: it is kept.
    Other(String),
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

const LINGER: &str = "it runs while you are logged in; to keep it running without a login, run `loginctl enable-linger` yourself (seogo does not change that)";

impl Registration {
    /// systemd: `dir` is where the units of this user are.
    pub fn systemd(u: &Unit, dir: &Path) -> Result<Registration, String> {
        let unit = format!("{}.service", u.name);
        Ok(Registration {
            file: dir.join(&unit),
            text: u.systemd()?,
            commands: vec![argv(&["systemctl", "--user", "daemon-reload"]), argv(&["systemctl", "--user", "enable", &unit])],
            start: argv(&["systemctl", "--user", "start", &unit]),
            note: LINGER,
            link: Some(dir.join("default.target.wants").join(&unit)),
        })
    }

    /// launchd: `home` is the folder of the user with the number `uid`.
    pub fn launchd(u: &Unit, home: &Path, uid: &str) -> Result<Registration, String> {
        let file = home.join("Library/LaunchAgents").join(format!("{}.plist", u.label()));
        Ok(Registration {
            text: u.launchd()?,
            commands: vec![argv(&["launchctl", "bootstrap", &format!("gui/{uid}"), &file.to_string_lossy()])],
            start: argv(&["launchctl", "kickstart", &format!("gui/{uid}/{}", u.label())]),
            note: "not tested on macOS yet: look with `seogo status` afterwards",
            file,
            link: None,
        })
    }

    pub fn there(&self) -> There {
        match std::fs::read(&self.file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.file.symlink_metadata().is_err() => There::Nothing,
            Err(e) => There::Other(e.to_string()),
            Ok(b) if b != self.text.as_bytes() => There::Other(crate::txn::line_diff(Some(&b), Some(self.text.as_bytes())).text),
            Ok(_) if self.link.as_ref().is_some_and(|l| l.symlink_metadata().is_err()) => There::NotEnabled,
            Ok(_) => There::All,
        }
    }

    /// Write the file; one that is there is never written over.
    pub fn write(&self) -> Result<(), String> {
        match self.there() {
            There::Nothing => {}
            There::Other(_) => return Err(format!("{} is another one by now; it was kept", util::display_path(&self.file))),
            _ => return Ok(()),
        }
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
        }
        util::replace_file(&self.file, self.text.as_bytes())
    }
}

/// How to register `u` on this PC. The error says why that cannot be done here.
/// `run` runs a command that only looks and gives its output.
pub fn registration(u: &Unit, run: &dyn Fn(&[String]) -> Result<String, String>) -> Result<Registration, String> {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty()).map(PathBuf::from).ok_or("HOME is not set")?;
    if cfg!(target_os = "macos") {
        let uid = run(&argv(&["id", "-u"]))?;
        return Registration::launchd(u, &home, uid.trim());
    }
    // it names the folders it reads; without a systemd for this user (a container,
    // `su`, some WSL) there is no answer
    let paths = run(&argv(&["systemctl", "--user", "show", "--property=UnitPath"])).map_err(|e| format!("systemd does not answer for this user ({e})"))?;
    let xdg = std::env::var("XDG_CONFIG_HOME").ok().filter(|x| !x.is_empty()).map(PathBuf::from);
    let mine = [xdg, Some(home.join(".config"))].into_iter().flatten().map(|d| d.join("systemd/user"));
    let listed: Vec<&str> = paths.trim().trim_start_matches("UnitPath=").split_whitespace().collect();
    let dir = mine.into_iter().find(|d| listed.iter().any(|l| Path::new(l) == d)).ok_or("systemd reads no units from your config folder")?;
    Registration::systemd(u, &dir)
}

/// The file of [`registration`] when one is there, without asking any program.
pub fn registered(name: &str) -> Option<PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = var("HOME");
    let all = [
        var("XDG_CONFIG_HOME").map(|d| d.join(format!("systemd/user/{name}.service"))),
        home.as_ref().map(|h| h.join(format!(".config/systemd/user/{name}.service"))),
        home.as_ref().map(|h| h.join(format!("Library/LaunchAgents/dev.seogo.{name}.plist"))),
    ];
    all.into_iter().flatten().find(|p| p.is_file())
}

/// The commands `seogo service install` prints for this OS (not Windows).
pub fn by_hand(u: &Unit, install: bool) -> Result<String, String> {
    let (file, text, on, off) = if cfg!(target_os = "macos") {
        let file = format!("~/Library/LaunchAgents/{}.plist", u.label());
        let on = format!("launchctl bootstrap gui/$(id -u) {file}");
        (file, u.launchd()?, on, format!("launchctl bootout gui/$(id -u)/{}", u.label()))
    } else {
        let on = format!("systemctl --user daemon-reload && systemctl --user enable --now {}", u.name);
        (format!("~/.config/systemd/user/{}.service", u.name), u.systemd()?, on, format!("systemctl --user disable --now {}", u.name))
    };
    let dir = file.rsplit_once('/').map_or("~", |(d, _)| d);
    Ok(if install { format!("mkdir -p {dir} && cat > {file} <<'EOF'\n{text}EOF\n{on}") } else { format!("{off} && rm {file}") })
}
