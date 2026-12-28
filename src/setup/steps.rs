//! What `seogo setup` runs on this PC: the server and the task that starts it, the tasks of
//! the system, and what was noted as done.

use super::{CMD_TIMEOUT, Setup, act, run_all};
use crate::config::Config;
use crate::fail::{Fail, Kind};
use crate::store::Workspace;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) struct Vars {
    exe: String,
    workspace: String,
    name: String,
    pub(super) task: String,
    port: u16,
    token_file: String,
    time: String,
}

impl Vars {
    pub(super) fn of(ws: &Workspace, cfg: &Config, setup: &Setup) -> Vars {
        let exe = std::env::current_exe().map(|p| crate::util::display_path(&p)).unwrap_or_else(|_| "seogo".into());
        let workspace = crate::util::display_path(&ws.root).trim_start_matches("//?/").to_string();
        let name = ws.root.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        Vars {
            exe,
            workspace,
            name,
            task: crate::util::task_name(&ws.root),
            port: cfg.server.port,
            token_file: cfg.server.token_file.clone(),
            time: setup.schedule.as_ref().map(|s| s.commit_at.clone()).unwrap_or_default(),
        }
    }

    /// Fill placeholders. `secret` decides whether {url} gets the real token.
    pub(super) fn fill(&self, argv: &[String], secret: bool) -> Result<Vec<String>, String> {
        argv.iter()
            .map(|a| {
                let mut out = a
                    .replace("{exe}", &self.exe)
                    .replace("{workspace}", &self.workspace)
                    .replace("{name}", &self.name)
                    .replace("{port}", &self.port.to_string())
                    .replace("{time}", &self.time);
                if out.contains("{url}") {
                    let token = if secret { crate::server::load_or_create_token(&self.token_file)? } else { "<token>".into() };
                    out = out.replace("{url}", &format!("http://127.0.0.1:{}/mcp/{token}", self.port));
                }
                Ok(out)
            })
            .collect()
    }
}

/// Run argv in the workspace with a time limit.
/// A command may print its arguments, and `{url}` holds the server token: the
/// output is masked, and masked before it is cut.
pub(super) fn run(root: &Path, argv: &[String], secrets: &[String]) -> Result<(i32, String), Fail> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args).current_dir(root);
    match crate::util::run_command(cmd, CMD_TIMEOUT) {
        Ok(out) => {
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            Ok((out.code.unwrap_or(-1), crate::calllog::scrub(text.trim(), secrets)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Kind::NotInstalled.with(format!("{prog}: not installed on this computer"))),
        Err(e) => Err(Fail::of_program(prog, &e)),
    }
}

/// The server token and the room tokens of this PC, never to be shown.
pub(crate) fn secrets(cfg: &Config) -> Vec<String> {
    let mut all: Vec<String> = crate::perms::room_tokens(cfg).unwrap_or_default().into_keys().collect();
    all.extend(crate::client::read_token(&cfg.server.token_file));
    all
}

/// Autostart commands for this OS: (check argv, install argvs). The task name
/// is derived from the workspace folder.
pub(super) fn autostart(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    if cfg!(windows) {
        let task = WindowsTask { name: &v.task, exe: &v.exe, workspace: &v.workspace, args: &["serve", "--http"], trigger: WindowsTrigger::Logon };
        Some((task.check(), vec![task.install()]))
    } else {
        None
    }
}

/// Start the server now: at the next login it starts by itself.
pub(super) fn server_action(ws: &Workspace, cfg: &Config, start: &[String], apply: bool, actions: &mut Vec<Value>) {
    let on = match crate::server::running(ws) {
        crate::server::Running::No => crate::service::seen(&ws.root).filter(|s| s.reading()).map(|_| "it is starting: it reads the folder"),
        _ => Some("running"),
    };
    let detail = on.map_or_else(|| format!("start it now: {}", start.join(" ")), String::from);
    act(actions, apply, "server", on.is_none(), detail, &mut || start_server(ws, cfg, start, Default::default()));
}

/// Why the server cannot start here: another program has its port. Looked at
/// before anything is registered, or it would fail again at every login.
pub(super) fn port_problem(ws: &Workspace, cfg: &Config) -> Option<String> {
    let ours = !matches!(crate::server::running(ws), crate::server::Running::No) || answers(ws, cfg).is_some();
    if ours { None } else { crate::service::port_taken(ws, cfg.server.port) }
}

/// Linux and macOS: the file that starts the server at login. Gives the command
/// that starts it now; None: that is for the person to do.
pub(super) fn unit_action(ws: &Workspace, v: &Vars, apply: bool, actions: &mut Vec<Value>) -> Option<Vec<String>> {
    use crate::service::There;
    let unit = crate::service::Unit { name: v.task.clone(), exe: v.exe.clone(), workspace: v.workspace.clone(), env: crate::service::folders() };
    let look = |argv: &[String]| match run(&ws.root, argv, &[])? {
        (0, out) => Ok(out),
        (code, out) => Err(format!("{} exited {code}: {out}", argv[0])),
    };
    let r = match crate::service::registration(&unit, &look) {
        Ok(r) => r,
        Err(why) => {
            let how =
                "run `seogo serve --http` in another window of this folder and leave it open; `seogo service install` prints what would start it at login";
            actions.push(json!({"step": "autostart", "status": "manual", "detail": format!("{why}: {how}")}));
            return None;
        }
    };
    let file = crate::util::display_path(&r.file);
    let commands: Vec<String> = r.commands.iter().map(|c| c.join(" ")).collect();
    let mut a = match r.there() {
        There::All => json!({"step": "autostart", "status": "ok", "detail": format!("registered: {file}")}),
        There::Other(diff) => {
            json!({"step": "autostart", "status": "ok", "detail": format!("{file} is not what seogo would write; it is kept as it is"), "diff": diff})
        }
        there if !apply => {
            let write = if there == There::Nothing { format!("write {file} and run the commands") } else { format!("{file} is there; run the commands") };
            json!({"step": "autostart", "status": "would", "detail": format!("{write}; {}", r.note), "file": file, "text": r.text, "commands": commands})
        }
        _ => match r.write().and_then(|()| run_all(&ws.root, &r.commands, &[])) {
            Ok(_) => json!({"step": "autostart", "status": "done", "detail": format!("registered: {file}; {}", r.note), "commands": commands}),
            Err(e) => json!({"step": "autostart", "status": "failed", "detail": e, "commands": commands}),
        },
    };
    let failed = a["status"] == "failed";
    if failed {
        a["file"] = json!(file);
    }
    actions.push(a);
    (!failed).then_some(r.start)
}

/// What the server of this workspace says about itself. One of another folder
/// may answer: the same port, and the same `token_file` in both.
pub(super) fn health(ws: &Workspace, cfg: &Config) -> Option<Value> {
    let (port, token) = (cfg.server.port, crate::client::read_token(&cfg.server.token_file)?);
    let r = crate::client::get_with_token(port, &token, &format!("/health/{token}"), Duration::from_millis(300), Duration::from_secs(10));
    let Ok((200, body)) = r else { return None };
    let v: Value = serde_json::from_str(&body).ok()?;
    v["workspace"].as_str().is_some_and(|w| crate::server::serves(ws, w)).then_some(v)
}

/// The server of this workspace, when it answers.
fn answers(ws: &Workspace, cfg: &Config) -> Option<String> {
    health(ws, cfg).map(|_| format!("answers on port {}", cfg.server.port))
}

/// Whether agents can reach the workspace now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ServerIs {
    On,
    /// One runs or starts, and does not answer yet.
    Reading,
    Off,
}

pub fn server_is(ws: &Workspace) -> Result<ServerIs, String> {
    use crate::server::Running;
    let mut cfg = (*ws.config()?).clone();
    let runs = crate::server::running(ws);
    if let Running::Port(p) = runs {
        cfg.server.port = p;
    }
    Ok(if answers(ws, &cfg).is_some() {
        ServerIs::On
    } else if !matches!(runs, Running::No) || crate::service::seen(&ws.root).is_some_and(|s| s.reading()) {
        ServerIs::Reading
    } else {
        ServerIs::Off
    })
}

/// The version of the server of this workspace that answers.
pub(crate) fn server_version(ws: &Workspace, cfg: &Config) -> Option<String> {
    health(ws, cfg)?["version"].as_str().map(String::from)
}

/// Run `start` and wait until the server of this workspace answers. A program
/// that already has the port is named instead: the server would end at once.
pub fn start_server(ws: &Workspace, cfg: &Config, start: &[String], patience: crate::service::Patience) -> Result<String, String> {
    if let Some(ok) = answers(ws, cfg) {
        return Ok(ok);
    }
    if let Some(why) = crate::service::port_taken(ws, cfg.server.port) {
        return Err(why);
    }
    let mut run = || run_all(&ws.root, &[start.to_vec()], &secrets(cfg)).map(|_| ());
    crate::service::start(&ws.root, &mut run, &|| answers(ws, cfg), patience)
}

pub(super) fn os_schedule(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    if cfg!(windows) {
        // with the hash of the path, as the task of the server: two folders may
        // have one name. Before 0.4.0 the name was the folder's alone
        let name = format!("seogo-commit-{}", v.task.trim_start_matches("seogo-"));
        let old = format!("seogo-commit-{}", v.name);
        let task = WindowsTask { name: &name, exe: &v.exe, workspace: &v.workspace, args: &["commit"], trigger: WindowsTrigger::Daily(&v.time) };
        Some((task.check_with(&old), vec![task.install()]))
    } else {
        None
    }
}

/// When a Windows task runs.
pub enum WindowsTrigger<'a> {
    /// When this user logs on (the server; no time limit).
    Logon,
    /// Every day at "HH:MM" (the commit; at most one hour).
    Daily(&'a str),
}

/// A Windows Task Scheduler task that runs `seogo --workspace <ws> <args>`
/// as the current user. It is registered through PowerShell's
/// `Register-ScheduledTask` with a trigger for this user only and the
/// `Limited` run level, which needs no administrator rights (`schtasks
/// /SC ONLOGON` creates a trigger for every user and is refused with
/// "Access is denied" for a standard user). A task that already has the
/// name is kept as it is. The program started is `seogow.exe` next to
/// seogo when it is there: it runs seogo without a console window.
pub struct WindowsTask<'a> {
    pub name: &'a str,
    /// Full path of seogo.exe.
    pub exe: &'a str,
    pub workspace: &'a str,
    pub args: &'a [&'a str],
    pub trigger: WindowsTrigger<'a>,
}

impl WindowsTask<'_> {
    /// The program the task starts: `seogow.exe` next to seogo (no console
    /// window), or seogo itself when there is none.
    pub fn program(&self) -> String {
        let p = Path::new(self.exe);
        match p.parent().map(|d| d.join("seogow.exe")) {
            Some(w) if w.is_file() => crate::util::display_path(&w),
            _ => self.exe.to_string(),
        }
    }

    /// `schtasks /Query`: exit 0 when a task with this name exists.
    pub fn check(&self) -> Vec<String> {
        ["schtasks", "/Query", "/TN", self.name].iter().map(|a| a.to_string()).collect()
    }

    /// Exit 0 when a task with this name exists, or one with the name `old` that
    /// does the same for this workspace: another folder may have that name too.
    pub fn check_with(&self, old: &str) -> Vec<String> {
        let ps = |s: &str| format!("([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))", crate::util::base64(s.as_bytes()));
        let script = [
            format!("$n = {}; $o = {}; $q = [char]34", ps(self.name), ps(old)),
            format!("$g = {}", self.arguments()),
            "if (Get-ScheduledTask -TaskPath '\\' -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -eq $n -or ($_.TaskName -eq $o -and @($_.Actions | Where-Object { $_.Arguments -eq $g }).Count) }) { exit 0 }".to_string(),
            "exit 1".to_string(),
        ];
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", &script.join("; ")].iter().map(|a| a.to_string()).collect()
    }

    /// The command line after the program, as a PowerShell expression (`$q` is a double quote).
    fn arguments(&self) -> String {
        let ps = |s: &str| format!("([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))", crate::util::base64(s.as_bytes()));
        // each argument in double quotes ($q, so no " reaches the command
        // line of powershell.exe); a trailing backslash is doubled so it
        // does not escape the closing quote
        let arg = |s: &str| {
            let trailing = s.len() - s.trim_end_matches('\\').len();
            format!("$q + {} + $q", ps(&format!("{s}{}", "\\".repeat(trailing))))
        };
        let mut argv = vec![arg("--workspace"), arg(self.workspace)];
        argv.extend(self.args.iter().map(|a| arg(a)));
        argv.join(" + ' ' + ")
    }

    /// The PowerShell script that registers the task (one line).
    pub fn script(&self) -> String {
        self.script_lines().join("; ")
    }

    /// The PowerShell statements that register the task.
    pub fn script_lines(&self) -> Vec<String> {
        // Every value (names, paths, the time from setup.toml) reaches the
        // script only as base64 of its UTF-8 bytes, decoded by PowerShell:
        // no character of it (' and the curly quotes PowerShell also ends a
        // string at, `$`, `;`, newlines) is ever part of the script text.
        let ps = |s: &str| format!("([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))", crate::util::base64(s.as_bytes()));
        let (trigger, limit) = match self.trigger {
            WindowsTrigger::Logon => ("-AtLogOn -User $u".to_string(), "([TimeSpan]::Zero)"),
            WindowsTrigger::Daily(at) => (format!("-Daily -At {}", ps(at)), "(New-TimeSpan -Hours 1)"),
        };
        // a readable note of what is registered, in a block comment it
        // cannot leave (no `#`, `>` or `"`, no control characters)
        let shown = |s: &str| s.chars().map(|c| if c == '#' || c == '>' || c == '"' || c.is_control() { '?' } else { c }).collect::<String>();
        let note = format!(
            "<# task {}: {} --workspace '{}' {}{} #>",
            shown(self.name),
            shown(&self.program()),
            shown(self.workspace),
            shown(&self.args.join(" ")),
            match self.trigger {
                WindowsTrigger::Logon => " (at logon)".to_string(),
                WindowsTrigger::Daily(at) => format!(" (daily at {})", shown(at)),
            }
        );
        [
            format!("{note} $ErrorActionPreference = 'Stop'"),
            format!("$n = {}", ps(self.name)),
            // an exact name match: -TaskName would read [ ] * ? as wildcards
            "if (Get-ScheduledTask -TaskPath '\\' -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -eq $n }) { Write-Output ('task ' + $n + ' already exists; kept as it is'); exit 0 }".to_string(),
            "$u = [Security.Principal.WindowsIdentity]::GetCurrent().Name".to_string(),
            "$q = [char]34".to_string(),
            format!(
                "$a = New-ScheduledTaskAction -Execute {} -Argument ({}) -WorkingDirectory {}",
                ps(&self.program()),
                self.arguments(),
                ps(self.workspace)
            ),
            format!("$t = New-ScheduledTaskTrigger {trigger}"),
            "$p = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited".to_string(),
            format!(
                "$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -MultipleInstances IgnoreNew -ExecutionTimeLimit {limit}"
            ),
            "Register-ScheduledTask -TaskName $n -TaskPath '\\' -Action $a -Trigger $t -Principal $p -Settings $s | Out-Null".to_string(),
            "Write-Output ('registered task ' + $n)".to_string(),
        ]
        .to_vec()
    }

    /// The install command: Windows PowerShell running [`Self::script`].
    pub fn install(&self) -> Vec<String> {
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", &self.script()].iter().map(|a| a.to_string()).collect()
    }
}

// Commands come from `.seogo/setup.toml` (a committed file: a clone or a
// pull can change them) or are seogo's own OS commands. `seogo doctor` and
// the `seogo setup` plan run none of them but seogo's own question whether the
// start at login is there. They run only in
// `seogo setup --apply`, after the person saw the exact commands in the plan
// and confirmed. What `--apply` set up is recorded on this PC
// (`.seogo/local/setup-state.json`, keyed by the commands), so later plans
// and `seogo doctor` can say "set up" without running anything; a changed
// command in setup.toml is a new step again.

const STATE_FILE: &str = "setup-state.json";

/// `.seogo/local/setup-state.json`; the folders on the way must be real
/// folders (`txn::local_folder`).
fn state_path(root: &Path, create: bool) -> Result<PathBuf, String> {
    crate::txn::local_folder(root, &[], create).map(|d| d.join(STATE_FILE))
}

pub(super) fn load_state(root: &Path) -> serde_json::Map<String, Value> {
    state_path(root, false)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub(super) fn save_state(root: &Path, state: &serde_json::Map<String, Value>) -> Result<(), String> {
    let p = state_path(root, true)?;
    crate::util::replace_file(&p, serde_json::to_string_pretty(state).unwrap_or_default().as_bytes())
}

/// A step that runs commands: check (exit 0 = already set up), then the
/// install commands when the check fails.
pub(super) struct CmdStep {
    pub(super) step: String,
    pub(super) check: Vec<String>,
    install: Vec<Vec<String>>,
    /// Commands with the real token, used only when they run.
    install_secret: Vec<Vec<String>>,
    pub(super) optional: bool,
}

impl CmdStep {
    /// Identifies the exact commands (as shown, without secrets).
    pub(super) fn key(&self) -> String {
        let all: Vec<&Vec<String>> = std::iter::once(&self.check).chain(self.install.iter()).collect();
        format!("{:016x}", crate::util::fnv64(serde_json::to_string(&all).unwrap_or_default().as_bytes()))
    }

    pub(super) fn shown(&self) -> Vec<String> {
        let mut out = vec![format!("check: {}", self.check.join(" "))];
        out.extend(self.install.iter().map(|a| format!("if the check fails: {}", a.join(" "))));
        out
    }

    /// What this PC recorded for these exact commands: (status, when).
    pub(super) fn recorded(&self, state: &serde_json::Map<String, Value>) -> Option<(String, String)> {
        let r = state.get(&self.step)?;
        (r["key"] == self.key()).then(|| (r["status"].as_str().unwrap_or("").to_string(), r["at"].as_str().unwrap_or("").to_string()))
    }
}

fn client_steps(setup: &Setup, v: &Vars) -> Result<Vec<CmdStep>, String> {
    let mut out = Vec::new();
    for c in &setup.clients {
        let install = vec![v.fill(&c.register, false)?];
        // the {url} token is filled in by fill_secret, only when the step runs
        out.push(CmdStep {
            step: format!("client {}", c.name),
            check: v.fill(&c.check, false)?,
            install_secret: install.clone(),
            install,
            optional: c.optional,
        });
    }
    Ok(out)
}

/// Steps whose secret form needs the server token are filled only here, when they run.
pub(super) fn fill_secret(step: &mut CmdStep, setup: &Setup, v: &Vars) -> Result<(), String> {
    if let Some(c) = setup.clients.iter().find(|c| format!("client {}", c.name) == step.step) {
        step.install_secret = vec![v.fill(&c.register, true)?];
    } else if step.step == "schedule"
        && let Some(sc) = setup.schedule.as_ref().filter(|s| s.runner == "command")
    {
        step.install_secret = vec![v.fill(&sc.register, true)?];
    }
    Ok(())
}

pub(super) fn all_cmd_steps(setup: &Setup, v: &Vars) -> Result<Vec<CmdStep>, String> {
    let mut steps = Vec::new();
    if setup.server.autostart
        && let Some((check, install)) = autostart(v)
    {
        steps.push(CmdStep { step: "autostart".into(), check, install_secret: install.clone(), install, optional: false });
    }
    steps.extend(client_steps(setup, v)?);
    if let Some(sc) = &setup.schedule {
        match sc.runner.as_str() {
            "os" => {
                if let Some((check, install)) = os_schedule(v) {
                    steps.push(CmdStep { step: "schedule".into(), check, install_secret: install.clone(), install, optional: false });
                }
            }
            "command" => {
                let install = vec![v.fill(&sc.register, false)?];
                steps.push(CmdStep { step: "schedule".into(), check: v.fill(&sc.check, false)?, install_secret: install.clone(), install, optional: false });
            }
            _ => {}
        }
    }
    Ok(steps)
}

/// Run one step (only from `--apply`). Returns (status, detail).
pub(super) fn run_step(root: &Path, s: &CmdStep, secrets: &[String]) -> (&'static str, String) {
    match run(root, &s.check, secrets) {
        Ok((0, _)) => ("ok", "already set up (check passed)".into()),
        Err(e) if e.is(Kind::NotInstalled) => (if s.optional { "skipped" } else { "failed" }, e.text),
        Err(e) if s.install.is_empty() => ("failed", e.text),
        _ => match run_all(root, &s.install_secret, secrets) {
            Ok(_) => ("done", s.install.iter().map(|a| a.join(" ")).collect::<Vec<_>>().join(" && ")),
            Err(e) => ("failed", e),
        },
    }
}
