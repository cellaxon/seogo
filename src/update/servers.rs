//! The servers of this PC that `seogo update` stops and starts again, and the
//! seogo processes it leaves alone.
//!
//! Only a server that a task (Windows) or a unit (systemd) runs is stopped: that
//! can start it again. It is ended by force while this process has the writer
//! lock of its workspace, so nothing is in the middle of a write, and what was
//! answered is in a log on the disk. (Asking it to end is no way for 0.4.0: it
//! waits for its clients without a limit.)
use crate::txn::fault;
use crate::{setup, util};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Settings that decide where a server keeps its tokens and its state.
const FOLDERS: [&str; 5] = crate::service::FOLDERS;

/// A server that is started at login.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Server {
    /// Of the task, the unit or the launch agent.
    pub name: String,
    /// The folder of the task ("\\"); empty elsewhere.
    pub at: String,
    pub workspace: String,
    pub config: Option<String>,
    /// The [`FOLDERS`] it has; the others are not set.
    pub env: BTreeMap<String, String>,
    pub running: bool,
    /// Somebody turned the task off: it cannot be started, and one that runs still
    /// does not come back.
    #[serde(default)]
    pub disabled: bool,
    /// Why this user cannot stop it.
    pub others: Option<String>,
}

impl Server {
    pub fn root(&self) -> PathBuf {
        let p = PathBuf::from(&self.workspace);
        p.canonicalize().unwrap_or(p)
    }

    /// The name of the folder, for a person.
    pub fn title(&self) -> String {
        Path::new(&self.workspace).file_name().map_or_else(|| self.workspace.clone(), |n| n.to_string_lossy().into_owned())
    }

    /// Run `exe` for this workspace, with the settings the server has.
    pub fn seogo(&self, exe: &Path, args: &[&str], timeout: Duration) -> Result<(i32, String, String), String> {
        let mut c = Command::new(exe);
        c.arg("--workspace").arg(&self.workspace);
        if let Some(f) = &self.config {
            c.arg("--config").arg(f);
        }
        c.args(args);
        FOLDERS.iter().for_each(|k| {
            c.env_remove(k);
        });
        c.envs(&self.env);
        let o = util::run_command(c, timeout).map_err(|e| format!("{}: {e}", util::display_path(exe)))?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        Ok((o.code.unwrap_or(-1), text(&o.stdout), text(&o.stderr)))
    }

    /// What it says about itself, or about its last start when it does not answer.
    pub fn health(&self, exe: &Path) -> Health {
        let v = self.seogo(exe, &["status"], Duration::from_secs(30)).ok().and_then(|(_, out, _)| serde_json::from_str::<Value>(&out).ok()).unwrap_or_default();
        Health(v)
    }
}

/// The answer of `seogo status`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health(pub Value);

impl Health {
    pub fn answers(&self) -> bool {
        self.0["pid"].is_u64()
    }
    pub fn pid(&self) -> Option<u64> {
        self.0["pid"].as_u64()
    }
    pub fn version(&self) -> &str {
        self.0["version"].as_str().or(self.0["last_start"]["version"].as_str()).unwrap_or_default()
    }
    /// It reads the folder and does not answer yet.
    pub fn reading(&self) -> bool {
        self.0["starting"] == true
    }
    /// When it was started: `started` is from the start file when it does not answer.
    pub fn started(&self) -> &str {
        self.0["started"].as_str().or(self.0["last_start"]["started"].as_str()).unwrap_or_default()
    }
    /// Why the start that began at `since` or later ended.
    pub fn failure(&self, since: &str) -> Option<String> {
        let last = &self.0["last_start"];
        if self.answers() || self.reading() || last["started"].as_str().is_none_or(|t| t < since) {
            return None;
        }
        match last["state"].as_str() {
            Some("failed") => Some(last["error"].as_str().unwrap_or("?").to_string()),
            Some("reading") => Some("it ended while it read the folder and could not say why".into()),
            _ => None,
        }
    }
}

/// A process of seogo that no task or unit of this program runs.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Other {
    pub pid: u32,
    /// `http` or `stdio`.
    pub kind: &'static str,
    pub workspace: Option<String>,
    /// The program, when it is not the one that is updated.
    pub elsewhere: Option<String>,
}

pub struct Seen {
    pub servers: Vec<Server>,
    pub others: Vec<Other>,
    /// The server this process was started by, e.g. from one of its `[hooks]`:
    /// it would end with it.
    pub inside: Option<u32>,
}

#[derive(Debug)]
struct Process {
    pid: u32,
    parent: u32,
    /// When it began, in the count of the system (only Windows needs it: [`above`]).
    started: Option<u64>,
    exe: Option<PathBuf>,
    argv: Vec<String>,
}

/// `serve` in the arguments of a seogo.
#[derive(Debug, PartialEq)]
struct Serve {
    http: bool,
    workspace: Option<String>,
    config: Option<String>,
}

/// `args`: without the program. None: another command.
fn serve(args: &[String]) -> Option<Serve> {
    let (mut workspace, mut config, mut command) = (None, None, None);
    let mut http = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (name, value) = a.split_once('=').map_or((a.as_str(), None), |(n, v)| (n, Some(v.to_string())));
        match name {
            "--workspace" => workspace = value.or_else(|| it.next().cloned()),
            "--config" => config = value.or_else(|| it.next().cloned()),
            "--http" => http = true,
            _ if !a.starts_with('-') && command.is_none() => command = Some(a.as_str()),
            _ => {}
        }
    }
    // without a command seogo is a stdio server; `seogo --help` ends at once
    matches!(command, None | Some("serve")).then_some(Serve { http, workspace, config })
}

fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => util::display_path(a).to_lowercase() == util::display_path(b).to_lowercase(),
    }
}

fn is_seogo(exe: &Path) -> bool {
    exe.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("seogo") || n.eq_ignore_ascii_case("seogow"))
}

fn is_inside(exe: &Path, dir: &Path) -> bool {
    is_seogo(exe) && exe.parent().is_some_and(|d| same(d, dir))
}

/// Why a server is not known to have ended.
#[derive(Debug)]
pub enum NotEnded {
    /// Nothing told it to end.
    Untouched(String),
    /// It was told to end: it may be off, or go off later.
    Told(String),
}

/// How long a server that was told to end may take.
fn end_wait() -> Duration {
    Duration::from_secs(fault::number("SEOGO_TEST_UPDATE_END").unwrap_or(120))
}

/// What runs the servers of this PC.
#[derive(Debug, Clone)]
pub enum Manager {
    Tasks,
    Systemd,
    /// Its servers are only listed.
    Launchd,
    #[cfg(feature = "fault-injection")]
    Test(PathBuf),
}

impl Manager {
    pub fn here() -> Manager {
        #[cfg(feature = "fault-injection")]
        if let Some(d) = std::env::var_os("SEOGO_TEST_MANAGER") {
            return Manager::Test(d.into());
        }
        if cfg!(windows) {
            Manager::Tasks
        } else if cfg!(target_os = "macos") {
            Manager::Launchd
        } else {
            Manager::Systemd
        }
    }

    /// Whether `seogo update` stops and starts servers here.
    pub fn restarts(&self) -> bool {
        !matches!(self, Manager::Launchd)
    }

    /// The servers whose program is in `bin`, and the seogo processes beside them.
    pub fn look(&self, bin: &Path) -> Result<Seen, String> {
        let (mut servers, all) = match self {
            Manager::Tasks => tasks(bin)?,
            Manager::Systemd => (units(bin)?, processes()?),
            Manager::Launchd => (agents(bin), processes()?),
            #[cfg(feature = "fault-injection")]
            Manager::Test(d) => (test::servers(d, bin), processes()?),
        };
        servers.sort_by(|a, b| (&a.name, &a.at).cmp(&(&b.name, &b.at)));
        let serving = |p: &Process| p.exe.as_deref().filter(|e| is_seogo(e)).and_then(|_| serve(&p.argv));
        // who started this process, and who ran the hook that did: a hook that took too long was
        // stopped, and what it started runs on with nobody above it
        let hook = std::env::var(crate::schedule::HOOK_OF).ok().and_then(|p| p.parse::<u32>().ok());
        let started = above(&all, std::process::id()).into_iter().chain(all.iter().filter(|p| hook == Some(p.pid)));
        let inside = started.into_iter().find(|p| serving(p).is_some_and(|s| s.http)).map(|p| p.pid);
        let known = folders_by_pid();
        let mut others = Vec::new();
        for p in all.iter().filter(|p| p.pid != std::process::id()) {
            let (Some(exe), Some(s)) = (&p.exe, serving(p)) else { continue };
            // seogow only starts seogo, which is in the list too
            if exe.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("seogow")) {
                continue;
            }
            let here = is_inside(exe, bin);
            let ours = |w: &str| servers.iter().any(|m| m.running && same(Path::new(w), Path::new(&m.workspace)));
            if here && s.http && s.workspace.as_deref().is_some_and(ours) {
                continue;
            }
            others.push(Other {
                pid: p.pid,
                kind: if s.http { "http" } else { "stdio" },
                workspace: s.workspace.or_else(|| known.get(&p.pid).cloned()),
                elsewhere: (!here).then(|| util::display_path(exe)),
            });
        }
        Ok(Seen { servers, others, inside })
    }

    pub fn running(&self, s: &Server) -> Result<bool, String> {
        match self {
            Manager::Tasks => Ok(powershell(&task(s, "[string][int]$t.State"))?.trim() == "4"),
            Manager::Systemd => Ok(matches!(show(s, "ActiveState")?.as_str(), "active" | "activating" | "reloading" | "deactivating")),
            Manager::Launchd => Ok(s.running),
            #[cfg(feature = "fault-injection")]
            Manager::Test(d) => test::running(d, s),
        }
    }

    pub fn start(&self, s: &Server) -> Result<(), String> {
        match self {
            Manager::Tasks => powershell(&task(s, "$null = $t.Run($null)")).map(|_| ()),
            Manager::Systemd => {
                // it was ended by force, which counts as a failure
                let _ = systemctl(&["reset-failed", &s.name]);
                systemctl(&["start", &s.name]).map(|_| ())
            }
            Manager::Launchd => Err("seogo does not start servers on macOS".into()),
            #[cfg(feature = "fault-injection")]
            Manager::Test(d) => test::start(d, s),
        }
    }

    /// End it by force and wait until it is gone. The caller has the writer
    /// lock of the workspace.
    pub fn end(&self, s: &Server) -> Result<(), NotEnded> {
        let pids: Vec<u32> = match self {
            #[cfg(feature = "fault-injection")]
            Manager::Test(d) => test::pid(d, s).into_iter().collect(),
            Manager::Systemd => show(s, "MainPID").map_err(NotEnded::Untouched)?.parse().ok().filter(|p| *p != 0).into_iter().collect(),
            _ => self.pids(s).map_err(NotEnded::Untouched)?,
        };
        let told = match self {
            // seogow ends, and the job it holds ends the server
            Manager::Tasks => powershell(&task(s, "$t.Stop(0)")).map(|_| ()),
            // first the wish that it stays ended, or `Restart=` starts it again
            Manager::Systemd => systemctl(&["stop", "--no-block", &s.name]).map(|_| {
                let _ = systemctl(&["kill", "-s", "KILL", &s.name]);
            }),
            Manager::Launchd => return Err(NotEnded::Untouched("seogo does not stop servers on macOS".into())),
            #[cfg(feature = "fault-injection")]
            Manager::Test(d) => {
                test::end(d, s, &pids);
                Ok(())
            }
        };
        // from here on an error does not say that the server runs on: the word may
        // have reached it, and one question that fails says nothing
        let until = std::time::Instant::now() + if told.is_ok() { end_wait() } else { end_wait().min(Duration::from_secs(20)) };
        loop {
            let left: Vec<u32> = pids.iter().copied().filter(|p| alive(*p)).collect();
            let runs = if left.is_empty() { self.running(s) } else { Ok(true) };
            if matches!(runs, Ok(false)) {
                return Ok(());
            }
            if std::time::Instant::now() >= until {
                let why = told.err().or(runs.err()).unwrap_or(format!("process {left:?} is still there after {} s", end_wait().as_secs()));
                return Err(NotEnded::Told(format!("{} was told to end, and it is not known that it did: {why}", s.name)));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The processes of the server of a task.
    fn pids(&self, s: &Server) -> Result<Vec<u32>, String> {
        let of = |p: &Process| serve(&p.argv).is_some_and(|x| x.http && x.workspace.is_some_and(|w| same(Path::new(&w), Path::new(&s.workspace))));
        Ok(processes()?.iter().filter(|p| p.exe.as_deref().is_some_and(is_seogo) && of(p)).map(|p| p.pid).collect())
    }

    /// What a person runs to start it again.
    pub fn by_hand(&self, s: &Server) -> String {
        match self {
            Manager::Tasks => format!("Stop-ScheduledTask -TaskPath '{0}' -TaskName '{1}'; Start-ScheduledTask -TaskPath '{0}' -TaskName '{1}'", s.at, s.name),
            Manager::Launchd => format!("launchctl kickstart -k gui/$(id -u)/{}", s.name),
            _ => format!("systemctl --user restart {}", s.name),
        }
    }
}

/// The process `me`, who started it, and so on.
///
/// On Windows a process keeps the number of the one that started it when that one has ended,
/// and the number is given out again: whoever has it now is not above this one when it began
/// later. (Unix gives such a process another parent.) A time that cannot be read is no reason to
/// say that: an update that is refused changed nothing, one that ends its own server stops halfway.
fn above(all: &[Process], me: u32) -> Vec<&Process> {
    let mut out: Vec<&Process> = Vec::new();
    let mut at = me;
    while let Some(p) = all.iter().find(|p| p.pid == at) {
        let later = |below: &&Process| p.started.zip(below.started).is_some_and(|(up, down)| up > down);
        if out.iter().any(|o| o.pid == p.pid) || out.last().is_some_and(later) {
            break;
        }
        out.push(p);
        at = p.parent;
    }
    out
}

/// The workspaces of the servers that wrote down their process number.
fn folders_by_pid() -> BTreeMap<u32, String> {
    let files = std::fs::read_dir(crate::server::state_dir()).into_iter().flatten().flatten();
    files
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".json").filter(|k| !k.contains('.'))?;
            let v: Value = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            Some((u32::try_from(v["pid"].as_u64()?).ok()?, v["workspace"].as_str()?.to_string()))
        })
        .collect()
}

// ------------------------------------------------------------------ Windows

/// Run a script and give its output.
fn powershell(script: &str) -> Result<String, String> {
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-Command"]);
    c.arg(format!("$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}"));
    let o = util::run_command(c, Duration::from_secs(300)).map_err(|e| format!("powershell.exe: {e}"))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.code == Some(0) { Ok(text(&o.stdout)) } else { Err(format!("powershell.exe: {}", text(&o.stderr))) }
}

/// `then` for the task `$t` of a server. The names reach the script as base64.
fn task(s: &Server, then: &str) -> String {
    let ps = |s: &str| format!("([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))", util::base64(s.as_bytes()));
    format!("$s = New-Object -ComObject Schedule.Service; $s.Connect(); $t = $s.GetFolder({}).GetTask({}); {then}", ps(&s.at), ps(&s.name))
}

/// Every task that runs a seogo, and every process. The tasks come from the COM
/// interface as XML: `Get-ScheduledTask` takes half a minute for the actions of all.
const LOOK: &str = r#"
$who = [Security.Principal.WindowsIdentity]::GetCurrent()
$tasks = New-Object Collections.ArrayList
$s = New-Object -ComObject Schedule.Service; $s.Connect()
$todo = New-Object Collections.Queue; $todo.Enqueue($s.GetFolder('\'))
while ($todo.Count) {
  $f = $todo.Dequeue()
  foreach ($d in $f.GetFolders(0)) { if ($d.Path -ne '\Microsoft') { $todo.Enqueue($d) } }
  foreach ($t in $f.GetTasks(1)) {
    $xml = $t.Xml
    if ($xml -notmatch 'seogo') { continue }
    $x = [xml]$xml
    $p = $x.Task.Principals.Principal
    foreach ($a in @($x.Task.Actions.Exec)) {
      if (-not $a) { continue }
      $null = $tasks.Add(@{ name = $t.Name; at = $f.Path; state = [int]$t.State; enabled = [bool]$t.Enabled; exe = [Environment]::ExpandEnvironmentVariables([string]$a.Command)
        args = [Environment]::ExpandEnvironmentVariables([string]$a.Arguments); user = [string]$p.UserId; level = [string]$p.RunLevel })
    }
  }
}
$env5 = @{}
foreach ($k in @('SEOGO_CONFIG_DIR', 'SEOGO_STATE_DIR', 'SEOGO_LOG_DIR', 'XDG_CONFIG_HOME', 'XDG_STATE_HOME')) {
  $v = [Environment]::GetEnvironmentVariable($k, 'User'); if (-not $v) { $v = [Environment]::GetEnvironmentVariable($k, 'Machine') }
  if ($v) { $env5[$k] = $v }
}
"#;

const PROCESSES: &str = r#"
$procs = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, CreationDate, Name, ExecutablePath, CommandLine | ForEach-Object {
  $m = $_.Name -like 'seogo*'
  @{ pid = $_.ProcessId; parent = $_.ParentProcessId; started = $(if ($_.CreationDate) { $_.CreationDate.ToFileTimeUtc() }); exe = $(if ($m) { $_.ExecutablePath }); line = $(if ($m) { $_.CommandLine }) } })
"#;

fn tasks(bin: &Path) -> Result<(Vec<Server>, Vec<Process>), String> {
    let out = powershell(&format!(
        "{LOOK}{PROCESSES}\n@{{ me = $who.Name; sid = $who.User.Value; tasks = @($tasks); env = $env5; procs = $procs }} | ConvertTo-Json -Compress -Depth 5"
    ))?;
    let v: Value = serde_json::from_str(&out).map_err(|e| format!("the list of tasks: {e}"))?;
    let env: BTreeMap<String, String> = serde_json::from_value(v["env"].clone()).unwrap_or_default();
    let text = |t: &Value, k: &str| t[k].as_str().unwrap_or_default().to_string();
    let name = |s: &str| s.rsplit('\\').next().unwrap_or_default().to_lowercase();
    let me = [name(&text(&v, "me")), text(&v, "sid").to_lowercase(), String::new()];
    let servers = v["tasks"].as_array().into_iter().flatten().filter_map(|t| {
        let s = serve(&split(&text(t, "args"))).filter(|s| s.http)?;
        let exe = text(t, "exe");
        is_inside(Path::new(exe.trim_matches('"')), bin).then_some(())?;
        let others = if !me.contains(&name(&text(t, "user"))) {
            Some("it is a task of another user".to_string())
        } else if text(t, "level") == "HighestAvailable" {
            Some("it is a task with administrator rights".to_string())
        } else {
            None
        };
        Some(Server {
            name: text(t, "name"),
            at: text(t, "at"),
            workspace: s.workspace?,
            config: s.config,
            env: env.clone(),
            running: t["state"] == 4,
            disabled: t["enabled"] == false,
            others,
        })
    });
    Ok((servers.collect(), windows_processes(&v["procs"])))
}

fn windows_processes(v: &Value) -> Vec<Process> {
    let number = |p: &Value, k: &str| p[k].as_u64().and_then(|n| u32::try_from(n).ok());
    let one = |p: &Value| {
        let mut argv = split(p["line"].as_str().unwrap_or_default());
        if !argv.is_empty() {
            argv.remove(0);
        }
        Some(Process {
            pid: number(p, "pid")?,
            parent: number(p, "parent").unwrap_or(0),
            started: p["started"].as_u64(),
            exe: p["exe"].as_str().map(PathBuf::from),
            argv,
        })
    };
    v.as_array().into_iter().flatten().filter_map(one).collect()
}

/// A Windows command line as its arguments: a quote groups, and a backslash
/// means something only before a quote.
fn split(line: &str) -> Vec<String> {
    let (mut out, mut now, mut quoted) = (Vec::new(), None::<String>, false);
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                let mut n = 1;
                while it.next_if_eq(&'\\').is_some() {
                    n += 1;
                }
                let before_quote = it.peek() == Some(&'"');
                let s = now.get_or_insert_default();
                s.push_str(&"\\".repeat(if before_quote { n / 2 } else { n }));
                if before_quote && n % 2 == 1 {
                    s.push('"');
                    it.next();
                }
            }
            '"' => {
                now.get_or_insert_default();
                quoted = !quoted;
            }
            ' ' | '\t' if !quoted => out.extend(now.take()),
            c => now.get_or_insert_default().push(c),
        }
    }
    out.extend(now);
    out
}

// ------------------------------------------------------------------ systemd

fn systemctl(args: &[&str]) -> Result<String, String> {
    let mut c = Command::new("systemctl");
    c.arg("--user").args(args);
    let o = util::run_command(c, Duration::from_secs(120)).map_err(|e| format!("systemctl: {e}"))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.code == Some(0) { Ok(text(&o.stdout)) } else { Err(format!("systemctl --user {}: {}", args.join(" "), text(&o.stderr))) }
}

fn show(s: &Server, what: &str) -> Result<String, String> {
    systemctl(&["show", &s.name, &format!("--property={what}"), "--value"])
}

/// The units of this user that start a seogo in `bin`. Without a systemd that
/// answers there are none to restart.
fn units(bin: &Path) -> Result<Vec<Server>, String> {
    let Ok(all) = systemctl(&["show-environment"]) else { return Ok(Vec::new()) };
    let given: BTreeMap<String, String> =
        all.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| FOLDERS.contains(k)).map(|(k, v)| (k.into(), v.into())).collect();
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
    let dirs = [var("XDG_CONFIG_HOME"), var("HOME").map(|h| h.join(".config"))].into_iter().flatten().map(|d| d.join("systemd/user"));
    let names = dirs.flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten());
    let names: BTreeSet<String> = names.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".service")).collect();
    // as systemd reads it: the file and what `systemctl edit` put beside it. (`show`
    // gives the command without its quotes, so the text is read)
    let mut out: Vec<Server> = names.iter().filter_map(|n| unit(n, &systemctl(&["cat", n]).ok()?, bin)).collect();
    for s in &mut out {
        s.env = environment(&show(s, "Environment")?, &given);
        s.running = matches!(show(s, "ActiveState")?.as_str(), "active" | "activating" | "reloading");
    }
    Ok(out)
}

/// The [`FOLDERS`] of a unit: `shown` is its `Environment` as `systemctl show` has it,
/// with every file and `%h` worked in.
fn environment(shown: &str, given: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let set = words(&shown.replace('%', "%%"), false);
    let set = set.iter().filter_map(|w| w.split_once('=')).filter(|(k, _)| FOLDERS.contains(k)).map(|(k, v)| (k.to_string(), v.to_string()));
    given.clone().into_iter().chain(set).collect()
}

/// A unit as [`crate::service::Unit::systemd`] writes it, with the files that change
/// it behind it: a later `ExecStart` wins, and an empty one takes back those before.
fn unit(name: &str, text: &str, bin: &Path) -> Option<Server> {
    // (a comment inside of a long line does not end it)
    let text: String = text.lines().filter(|l| !l.trim_start().starts_with(['#', ';'])).map(|l| format!("{l}\n")).collect();
    let text = text.replace("\\\n", " ");
    let command = text.lines().filter_map(|l| l.trim().split_once('=')).rfind(|(k, _)| k.trim() == "ExecStart")?.1;
    let argv = words(command, true);
    let (exe, args) = argv.split_first()?;
    let s = serve(args).filter(|s| s.http && is_inside(Path::new(exe), bin))?;
    let env = BTreeMap::new();
    Some(Server { name: name.into(), at: String::new(), workspace: s.workspace?, config: s.config, env, running: false, disabled: false, others: None })
}

/// The words of a line of a unit. In a command `$$` is a `$`.
fn words(line: &str, command: bool) -> Vec<String> {
    let (mut out, mut now, mut quote) = (Vec::new(), None::<String>, None);
    let mut it = line.trim().chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => now.get_or_insert_default().extend(it.next()),
            '%' if it.next_if_eq(&'%').is_some() => now.get_or_insert_default().push('%'),
            '$' if command && it.next_if_eq(&'$').is_some() => now.get_or_insert_default().push('$'),
            '"' | '\'' if quote == Some(c) => quote = None,
            '"' | '\'' if quote.is_none() => {
                now.get_or_insert_default();
                quote = Some(c);
            }
            c if c.is_whitespace() && quote.is_none() => out.extend(now.take()),
            c => now.get_or_insert_default().push(c),
        }
    }
    out.extend(now);
    out
}

// ------------------------------------------------------------------ launchd

/// The launch agents that seogo wrote. `running` is what they are meant to be.
fn agents(bin: &Path) -> Vec<Server> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let files = std::fs::read_dir(Path::new(&home).join("Library/LaunchAgents")).into_iter().flatten().flatten();
    files
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().strip_suffix(".plist").filter(|n| n.starts_with("dev.seogo."))?.to_string();
            agent(&name, &std::fs::read_to_string(e.path()).ok()?, bin)
        })
        .collect()
}

/// A launch agent as [`crate::service::Unit::launchd`] writes it.
fn agent(name: &str, text: &str, bin: &Path) -> Option<Server> {
    let strings = |s: &str| -> Vec<String> {
        let plain = |s: &str| s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        s.split("<string>").skip(1).filter_map(|p| p.split_once("</string>")).map(|(v, _)| plain(v)).collect()
    };
    let part = |from: &str, to: &str| text.split_once(from).and_then(|(_, r)| r.split_once(to)).map(|(p, _)| p);
    let argv = strings(part("<key>ProgramArguments</key><array>", "</array>")?);
    let vars = part("<key>EnvironmentVariables</key><dict>", "</dict>").unwrap_or_default();
    let names = vars.split("<key>").skip(1).filter_map(|p| p.split_once("</key>")).map(|(k, _)| k.to_string());
    let env = names.zip(strings(vars)).filter(|(k, _)| FOLDERS.contains(&k.as_str())).collect();
    let (exe, args) = argv.split_first()?;
    let s = serve(args).filter(|s| s.http && is_inside(Path::new(exe), bin))?;
    Some(Server { name: name.into(), at: String::new(), workspace: s.workspace?, config: s.config, env, running: true, disabled: false, others: None })
}

// ------------------------------------------------------------------ processes

#[cfg(windows)]
fn processes() -> Result<Vec<Process>, String> {
    let out = powershell(&format!("{PROCESSES}\n@{{ procs = $procs }} | ConvertTo-Json -Compress -Depth 4"))?;
    let v: Value = serde_json::from_str(&out).map_err(|e| format!("the list of processes: {e}"))?;
    Ok(windows_processes(&v["procs"]))
}

#[cfg(unix)]
fn processes() -> Result<Vec<Process>, String> {
    if !Path::new("/proc/self/stat").exists() {
        return from_ps();
    }
    let ids = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    Ok(ids
        .filter_map(|pid| {
            let stat = String::from_utf8_lossy(&std::fs::read(format!("/proc/{pid}/stat")).ok()?).into_owned();
            let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
            // a program that was replaced has this behind its name
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|e| match e.to_string_lossy().strip_suffix(" (deleted)") {
                Some(p) => PathBuf::from(p),
                None => e,
            });
            let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let argv = line.split(|b| *b == 0).skip(1).map(|a| String::from_utf8_lossy(a).into_owned()).filter(|a| !a.is_empty()).collect();
            Some(Process { pid, parent, started: None, exe, argv })
        })
        .collect())
}

/// macOS. A path with a space is cut there: these processes are only told.
#[cfg(unix)]
fn from_ps() -> Result<Vec<Process>, String> {
    let mut c = Command::new("ps");
    c.args(["-axww", "-o", "pid=,ppid=,command="]);
    let o = util::run_command(c, Duration::from_secs(30)).map_err(|e| format!("ps: {e}"))?;
    let one = |l: &str| {
        let mut w = l.split_whitespace();
        let (pid, parent) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
        Some(Process { pid, parent, started: None, exe: w.next().map(PathBuf::from), argv: w.map(String::from).collect() })
    };
    Ok(String::from_utf8_lossy(&o.stdout).lines().filter_map(one).collect())
}

#[cfg(windows)]
pub(crate) fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: plain Win32 calls; the handle is checked and closed
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let runs = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
        CloseHandle(h);
        runs
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // SAFETY: signal 0 only asks
    i32::try_from(pid).is_ok_and(|p| unsafe { kill(p, 0) } == 0)
}

#[cfg(target_os = "linux")]
pub(crate) fn alive(pid: u32) -> bool {
    match std::fs::read(format!("/proc/{pid}/stat")) {
        // one that ended and that nobody has asked for yet
        Ok(b) => String::from_utf8_lossy(&b).rsplit_once(')').is_none_or(|(_, r)| !matches!(r.split_whitespace().next(), Some("Z" | "X"))),
        Err(_) => false,
    }
}

#[cfg(all(feature = "fault-injection", windows))]
fn kill(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: plain Win32 calls; the handle is checked and closed
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

#[cfg(all(feature = "fault-injection", unix))]
fn kill(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
}

/// A folder that stands for the tasks of a PC: `<name>.toml` is a server,
/// `<name>.pid` the process it has. `disabled`: somebody turned it off. `ends_after_ms`: how long that takes to end.
/// `asks_fail`: so many questions whether it runs fail after it was told to.
#[cfg(feature = "fault-injection")]
pub mod test {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    static FAIL: AtomicI64 = AtomicI64::new(0);

    pub fn running(dir: &Path, s: &Server) -> Result<bool, String> {
        if FAIL.fetch_sub(1, Ordering::SeqCst) > 0 {
            return Err("the question failed".into());
        }
        Ok(pid(dir, s).is_some_and(alive))
    }

    pub fn end(dir: &Path, s: &Server, pids: &[u32]) {
        let number = |k: &str| read(dir, &s.name).and_then(|t| t.get(k)?.as_integer()).unwrap_or(0);
        FAIL.store(number("asks_fail"), Ordering::SeqCst);
        let (pids, after) = (pids.to_vec(), u64::try_from(number("ends_after_ms")).unwrap_or(0));
        let kill_all = move || pids.iter().for_each(|p| kill(*p));
        if after == 0 {
            return kill_all();
        }
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(after));
            kill_all();
        });
    }

    fn read(dir: &Path, name: &str) -> Option<toml::Table> {
        std::fs::read_to_string(dir.join(format!("{name}.toml"))).ok()?.parse().ok()
    }

    pub fn pid(dir: &Path, s: &Server) -> Option<u32> {
        noted(&dir.join(format!("{}.pid", s.name)))
    }

    /// The process whose number is in `file`, unless that is a later one.
    pub fn noted(file: &Path) -> Option<u32> {
        let pid = std::fs::read_to_string(file).ok()?.trim().parse().ok()?;
        #[cfg(windows)]
        if began_after(pid, std::fs::metadata(file).ok()?.modified().ok()?) {
            return None;
        }
        Some(pid)
    }

    /// Whether the process with this number is a later one: Windows soon gives the
    /// number of one that ended to another, here often a server of another test.
    #[cfg(windows)]
    fn began_after(pid: u32, noted: std::time::SystemTime) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
        use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // from 1601 to 1970, in units of 100 ns
        const EPOCH: u64 = 116_444_736_000_000_000;
        let none = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut began, mut ended, mut kernel, mut user) = (none, none, none, none);
        // SAFETY: plain Win32 calls that fill these four; the handle is checked and closed
        let known = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            !h.is_null() && {
                let ok = GetProcessTimes(h, &mut began, &mut ended, &mut kernel, &mut user) != 0;
                CloseHandle(h);
                ok
            }
        };
        let began = u64::from(began.dwHighDateTime) << 32 | u64::from(began.dwLowDateTime);
        let noted = noted.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| (d.as_nanos() / 100) as u64);
        known && began.saturating_sub(EPOCH) > noted + 10_000_000
    }

    /// The number of a process that ended belongs to another one by now.
    #[cfg(all(test, windows))]
    #[test]
    fn a_number_that_another_process_has_is_not_the_server() {
        let d = tempfile::tempdir().unwrap();
        let text = |k: &str| k.to_string();
        let s =
            Server { name: text("one"), at: text(""), workspace: text(""), config: None, env: BTreeMap::new(), running: false, disabled: false, others: None };
        let file = d.path().join("one.pid");
        std::fs::write(&file, std::process::id().to_string()).unwrap();
        assert_eq!(pid(d.path(), &s), Some(std::process::id()));
        let f = std::fs::File::options().write(true).open(&file).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(86_400)).unwrap();
        assert_eq!(pid(d.path(), &s), None);
    }

    pub fn servers(dir: &Path, bin: &Path) -> Vec<Server> {
        let names = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let names = names.filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".toml").map(String::from));
        names
            .filter_map(|name| {
                let t = read(dir, &name)?;
                let text = |k: &str| t.get(k).and_then(|v| v.as_str()).map(String::from);
                is_inside(Path::new(&text("exe")?), bin).then_some(())?;
                let env = t.get("env")?.as_table()?.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect();
                let mut s = Server {
                    name,
                    at: String::new(),
                    workspace: text("workspace")?,
                    config: text("config"),
                    env,
                    running: false,
                    disabled: turned_off(&t),
                    others: text("others"),
                };
                s.running = pid(dir, &s).is_some_and(alive);
                Some(s)
            })
            .collect()
    }

    fn turned_off(t: &toml::Table) -> bool {
        t.get("disabled").and_then(|v| v.as_bool()) == Some(true)
    }

    pub fn start(dir: &Path, s: &Server) -> Result<(), String> {
        if read(dir, &s.name).is_some_and(|t| turned_off(&t)) {
            return Err("it is turned off".into());
        }
        // as a task that runs already
        if pid(dir, s).is_some_and(alive) {
            return Ok(());
        }
        let exe = read(dir, &s.name).and_then(|t| t.get("exe")?.as_str().map(PathBuf::from)).ok_or("no such server")?;
        let mut c = Command::new(exe);
        c.args(["--workspace", &s.workspace, "serve", "--http"]).envs(&s.env);
        let child = super::super::apart::spawn(c).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{}.pid", s.name)), child.id().to_string()).map_err(|e| e.to_string())
    }
}

/// Whether this seogo has `seogo update`.
pub fn can_update(version: &str) -> bool {
    setup::version_at_least(version, "0.5.0")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_server_is_known_by_its_arguments() {
        let http = serve(&args(&["--workspace", "/srv/a b", "serve", "--http"])).unwrap();
        assert_eq!(http, Serve { http: true, workspace: Some("/srv/a b".into()), config: None });
        assert!(!serve(&args(&["serve"])).unwrap().http);
        assert!(!serve(&args(&["--workspace=x", "--config", "c.toml"])).unwrap().http);
        assert!(serve(&args(&["--workspace", "serve", "commit"])).is_none());
        assert!(serve(&args(&["update"])).is_none());
    }

    #[test]
    fn a_windows_command_line_has_its_arguments() {
        assert_eq!(
            split(r#""\\pc\a b\seogo.exe" --workspace "\\pc\my team\\" serve  --http"#),
            [r"\\pc\a b\seogo.exe", "--workspace", r"\\pc\my team\", "serve", "--http"]
        );
        assert_eq!(split(r#"a "" b\"c \\srv\x"#), ["a", "", "b\"c", r"\\srv\x"]);
        assert!(split("").is_empty());
    }

    /// What `seogo setup` writes is read back, with every character of a path.
    #[test]
    fn units_and_agents_are_read_back() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("seogo");
        let u = crate::service::Unit {
            name: "seogo-x".into(),
            // (systemd takes no path with a backslash)
            exe: if cfg!(windows) { exe.to_string_lossy().replace('\\', "/") } else { exe.to_string_lossy().into() },
            workspace: "/srv/a \"b\" $HOME 5% <&>\\".into(),
            env: vec![("SEOGO_STATE_DIR".into(), "/s/1 $2 3%".into())],
        };
        let given = BTreeMap::from([("SEOGO_STATE_DIR".to_string(), "/other".to_string()), ("SEOGO_LOG_DIR".to_string(), "/logs".to_string())]);
        let text = u.systemd().unwrap();
        assert_eq!(unit("seogo-x.service", &text, d.path()).unwrap().workspace, u.workspace);
        assert!(unit("seogo-x.service", &text, Path::new("/elsewhere")).is_none());
        // what `systemctl edit` adds
        let changed = |edit: &str| unit("seogo-x.service", &format!("{text}\n# override.conf\n{edit}"), d.path());
        assert_eq!(changed("[Service]\nEnvironment=SEOGO_LOG_DIR=/x\n").unwrap().workspace, u.workspace);
        let other = format!("[Service]\nExecStart=\nExecStart=\"{}\" --workspace \\\n  # why\n  /srv/two serve --http\n", u.exe);
        assert_eq!(changed(&other).unwrap().workspace, "/srv/two");
        assert!(changed("[Service]\nExecStart=\n").is_none());
        let env = environment(r#""SEOGO_STATE_DIR=/s/1 \$2 3%" OTHER=x"#, &given);
        assert_eq!((env["SEOGO_STATE_DIR"].as_str(), env["SEOGO_LOG_DIR"].as_str(), env.len()), ("/s/1 $2 3%", "/logs", 2));
        let a = agent("dev.seogo.x", &u.launchd().unwrap(), d.path()).unwrap();
        assert_eq!((a.workspace.as_str(), a.env["SEOGO_STATE_DIR"].as_str()), (u.workspace.as_str(), "/s/1 $2 3%"));
        assert_eq!(Manager::Launchd.by_hand(&a), "launchctl kickstart -k gui/$(id -u)/dev.seogo.x");
    }

    /// The process that runs this test is in the list, below the one that started it.
    #[test]
    fn processes_have_their_parents() {
        let all = processes().unwrap();
        let up = above(&all, std::process::id());
        assert!(up.len() > 1, "{up:?}");
        assert!(!cfg!(windows) || up[..2].iter().all(|p| p.started.is_some()), "{up:?}");
        assert!(alive(std::process::id()));
    }

    /// The process that started this one has ended, and a server that began later has its number:
    /// this does not run inside of that server. With one that began before, it does.
    #[test]
    fn a_number_that_was_given_out_again_is_no_parent() {
        use serde_json::json;
        let of = |started: Value| {
            windows_processes(&json!([
                {"pid": 40, "parent": 30, "started": 1000, "exe": "seogo.exe", "line": "seogo.exe update --yes"},
                {"pid": 30, "parent": 20, "started": started, "exe": "seogo.exe", "line": "seogo.exe serve --http"},
                {"pid": 20, "parent": 0, "started": 1, "exe": null, "line": null},
            ]))
        };
        let up = |started: Value| above(&of(started), 40).iter().map(|p| p.pid).collect::<Vec<_>>();
        assert_eq!(up(json!(1001)), [40]);
        assert_eq!(up(json!(1000)), [40, 30, 20]);
        assert_eq!(up(json!(999)), [40, 30, 20]);
        assert_eq!(up(Value::Null), [40, 30, 20], "not known: it counts as the parent");
    }
}
