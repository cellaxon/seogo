//! Reproducible per-PC setup: `.seogo/setup.toml`, `seogo setup`, `seogo doctor`.
//!
//! `.seogo/setup.toml` is committed with the workspace and holds no secrets:
//! the seogo version it needs, the server port and autostart, the rooms that
//! need a token on every PC, the clients to register, the daily commit
//! schedule and the storage rules for heavy files. Commands in it are argv
//! lists with placeholders; seogo knows no client by name.
//!
//! `seogo doctor` only looks. `seogo setup` shows what it would do and changes
//! nothing unless `--apply` is given and confirmed. Per-PC values (tokens,
//! the mirror folder) live outside the repository.
//!
//! Trust: setup.toml arrives with a clone or a pull, so its commands are
//! never run by `seogo doctor` or the `seogo setup` plan. Only
//! `seogo setup --apply` runs them, after the plan listed every command and a
//! person confirmed (or passed `--yes`).

mod doctor;
mod mirror;
mod steps;
mod tracking;

use crate::config::Config;
use crate::connect;
use crate::saver;
use crate::store::Workspace;
pub use doctor::{call_log_item, doctor, doctor_connected, server_items, watch_report, writes_report};
use doctor::{is_there, lfs_hooked, server_schedule};
pub use mirror::{allow_private_mirror, mirror, mirror_dir, mirror_in};
pub(crate) use mirror::{last_mirror, note_mirror};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use steps::{CmdStep, Vars, all_cmd_steps, fill_secret, load_state, os_schedule, port_problem, run, run_step, save_state, server_action, unit_action};
pub use steps::{ServerIs, WindowsTask, WindowsTrigger, server_is, start_server};
pub(crate) use steps::{secrets, server_version};
use tracking::ensure_some;
pub use tracking::{blocks, classify, ensure_blocks, ensure_blocks_in};
pub(crate) use tracking::{blocks_text, have_a_rule, lists_files};

pub const SETUP_FILE: &str = ".seogo/setup.toml";
pub const SETUP_SCHEMA_VERSION: u32 = 1;
/// The oldest seogo that reads and writes a new workspace of this version
/// (docs/release-checklist.md, "Format versions"): raised together with a format,
/// not with every version, or a PC that has not been upgraded is locked out.
pub const OLDEST_SEOGO: &str = "0.4.0";
const CMD_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    pub schema_version: Option<u32>,
    /// Oldest seogo version this workspace works with ("0.1.0").
    #[serde(default)]
    pub min_seogo: Option<String>,
    #[serde(default)]
    pub server: SetupServer,
    /// Rooms that need a token on every PC (names from [[permissions.rooms]]).
    #[serde(default)]
    pub rooms: Vec<String>,
    #[serde(default)]
    pub clients: Vec<ClientSetup>,
    #[serde(default)]
    pub schedule: Option<ScheduleSetup>,
    #[serde(default)]
    pub resources: ResourcePolicy,
    /// Keep the seogo sections of the agent instructions file current.
    #[serde(default)]
    pub agents: Option<AgentsSetup>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct AgentsSetup {
    /// Workspace-relative file ("AGENTS.md").
    #[serde(default = "default_agents_file")]
    pub file: String,
}

fn default_agents_file() -> String {
    crate::agents::DEFAULT_FILE.into()
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct SetupServer {
    /// Must match [server] port in the workspace config when set.
    #[serde(default)]
    pub port: Option<u16>,
    /// Start the HTTP server at login.
    #[serde(default)]
    pub autostart: bool,
}

/// A client registration, as argv lists. Placeholders: {exe} {workspace}
/// {name} {port} {time} {url} ({time} is schedule.commit_at; {url} carries the server token; it is filled in only
/// when the command runs and is never printed).
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClientSetup {
    pub name: String,
    /// Exits 0 when the client is already set up.
    pub check: Vec<String>,
    /// Sets it up.
    pub register: Vec<String>,
    /// A PC without this client is fine.
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSetup {
    /// Local time "HH:MM" for the daily `seogo commit`.
    pub commit_at: String,
    /// "server" (the HTTP server's [commit.schedule]), "os" (the OS task
    /// scheduler) or "command" (check/register argv, e.g. a client's automation).
    #[serde(default = "default_runner")]
    pub runner: String,
    #[serde(default)]
    pub check: Vec<String>,
    #[serde(default)]
    pub register: Vec<String>,
}

fn default_runner() -> String {
    "server".into()
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResourcePolicy {
    /// First matching rule decides how a file is stored; no match = git.
    #[serde(default)]
    pub tracking: Vec<TrackRule>,
    #[serde(default)]
    pub mirror: Option<MirrorPolicy>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TrackRule {
    /// Registered resources of this kind.
    #[serde(default)]
    pub kind: Option<String>,
    /// File extensions (without the dot, any case).
    #[serde(default)]
    pub ext: Vec<String>,
    /// Workspace-relative glob ("resources/photos/**").
    #[serde(default)]
    pub path: Option<String>,
    /// Files at least this large ("20MB", "512KB", bytes).
    #[serde(default)]
    pub min_size: Option<String>,
    /// "git", "lfs" or "exclude".
    pub store: String,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct MirrorPolicy {
    /// Copy excluded files to and from the per-PC mirror folder during sync.
    #[serde(default)]
    pub enabled: bool,
}

impl Setup {
    /// Why this seogo is too old for the workspace, if it is.
    pub(crate) fn needs_newer(&self) -> Option<String> {
        self.min_seogo.as_deref().and_then(older_than)
    }
}

const HOW_TO_UPGRADE: &str = "upgrade seogo: install the latest release (https://github.com/cellaxon/seogo#quick-start), then restart its servers";

/// Why this seogo is too old for the workspace, from `min_seogo` alone: the
/// rest of setup.toml may hold settings only a newer version knows.
pub(crate) fn too_old(root: &Path) -> Option<String> {
    let t: toml::Table = std::fs::read_to_string(root.join(SETUP_FILE)).ok()?.parse().ok()?;
    older_than(t.get("min_seogo")?.as_str()?)
}

fn older_than(min: &str) -> Option<String> {
    let have = crate::util::version();
    (!version_at_least(have, min)).then(|| format!("this workspace needs seogo {min} or newer (this is {have}); {HOW_TO_UPGRADE}"))
}

/// The error for settings of the workspace `root` that this seogo refuses.
/// When the workspace asks for a newer seogo, that is said first.
pub(crate) fn refused(root: &Path, e: String) -> String {
    match too_old(root) {
        Some(why) => format!("{why}. {e}"),
        None => e,
    }
}

/// [`refused`] for a file that does not parse as the settings of this version.
pub(crate) fn unreadable(root: &Path, file: &str, e: &toml::de::Error) -> String {
    match too_old(root) {
        Some(why) => format!("{why}. {file}: {e}"),
        None => format!("{file}: {}", explain_unknown(e)),
    }
}

/// A TOML error, with a hint when it is about a name this version does not know.
pub(crate) fn explain_unknown(e: &toml::de::Error) -> String {
    let text = e.to_string();
    if e.message().starts_with("unknown field") || e.message().starts_with("unknown variant") {
        return format!("{}\nThis is a typo or a setting of a newer seogo (this is {}).", text.trim_end(), crate::util::version());
    }
    text
}

/// Load `.seogo/setup.toml` (None when absent).
pub fn load(root: &Path) -> Result<Option<Setup>, String> {
    let p = root.join(SETUP_FILE);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{SETUP_FILE}: {e}")),
    };
    let s: Setup = toml::from_str(&text).map_err(|e| unreadable(root, SETUP_FILE, &e))?;
    validate(&s).map_err(|e| refused(root, e))?;
    Ok(Some(s))
}

fn validate(s: &Setup) -> Result<(), String> {
    if s.schema_version == Some(0) {
        return Err(format!("{SETUP_FILE}: schema_version must be 1 or more"));
    }
    if let Some(v) = s.schema_version
        && v > SETUP_SCHEMA_VERSION
    {
        return Err(format!("{SETUP_FILE}: schema_version {v} is newer than this seogo understands ({SETUP_SCHEMA_VERSION}); upgrade seogo"));
    }
    for (i, r) in s.resources.tracking.iter().enumerate() {
        if !matches!(r.store.as_str(), "git" | "lfs" | "exclude") {
            return Err(format!("{SETUP_FILE}: resources.tracking[{i}].store must be git, lfs or exclude"));
        }
        if r.kind.is_none() && r.ext.is_empty() && r.path.is_none() && r.min_size.is_none() {
            return Err(format!("{SETUP_FILE}: resources.tracking[{i}] matches nothing (give kind, ext, path or min_size)"));
        }
        if let Some(m) = &r.min_size {
            parse_size(m).map_err(|e| format!("{SETUP_FILE}: resources.tracking[{i}].min_size: {e}"))?;
        }
        if let Some(p) = &r.path {
            if p.starts_with('/') || p.contains("..") || p.contains('\\') || Path::new(p).is_absolute() {
                return Err(format!("{SETUP_FILE}: resources.tracking[{i}].path must be workspace-relative with '/'"));
            }
            crate::util::glob_regex(p)?;
        }
    }
    if let Some(sc) = &s.schedule {
        if !matches!(sc.runner.as_str(), "server" | "os" | "command") {
            return Err(format!("{SETUP_FILE}: schedule.runner must be server, os or command"));
        }
        if !is_hhmm(&sc.commit_at) {
            return Err(format!("{SETUP_FILE}: schedule.commit_at must be HH:MM"));
        }
        if sc.runner == "command" && (sc.check.is_empty() || sc.register.is_empty()) {
            return Err(format!("{SETUP_FILE}: schedule with runner = \"command\" needs check and register"));
        }
    }
    if let Some(a) = &s.agents {
        crate::agents::check_file_name(&a.file).map_err(|e| format!("{SETUP_FILE}: {e}"))?;
    }
    for c in &s.clients {
        if c.check.is_empty() || c.register.is_empty() {
            return Err(format!("{SETUP_FILE}: client {} needs check and register", c.name));
        }
    }
    Ok(())
}

pub(crate) fn is_hhmm(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5 && b[2] == b':' && s[..2].parse::<u32>().is_ok_and(|h| h < 24) && s[3..].parse::<u32>().is_ok_and(|m| m < 60)
}

pub fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim().to_ascii_uppercase();
    let (num, mult) = if let Some(n) = t.strip_suffix("GB") {
        (n, 1u64 << 30)
    } else if let Some(n) = t.strip_suffix("MB") {
        (n, 1 << 20)
    } else if let Some(n) = t.strip_suffix("KB") {
        (n, 1 << 10)
    } else {
        (t.strip_suffix('B').unwrap_or(&t), 1)
    };
    let n = num.trim().parse::<u64>().map_err(|_| format!("{s:?} is not a size like 20MB"))?;
    n.checked_mul(mult).ok_or_else(|| format!("{s:?} is too large"))
}

/// "0.1.10" >= "0.1.9"; a pre-release is older than its release
/// ("0.1.0-alpha.1" < "0.1.0"), and its numbers count as numbers ("dev.10" is
/// newer than "dev.9"). Build metadata (`+...`) is ignored.
pub fn version_at_least(have: &str, want: &str) -> bool {
    let p = |v: &str| {
        let v = v.split('+').next().unwrap_or("");
        let (core, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)));
        let nums: Vec<u64> = core.split('.').take(3).map(|x| x.parse::<u64>().unwrap_or(0)).collect();
        // of a pre-release each part: a number comes before a word
        let parts: Vec<(bool, u64, String)> =
            pre.unwrap_or("").split('.').map(|x| x.parse().map_or_else(|_| (true, 0, x.to_string()), |n| (false, n, String::new()))).collect();
        // (numbers, is a release): a release sorts after its pre-releases
        (nums, pre.is_none(), parts)
    };
    p(have) >= p(want)
}

/// The steps of `seogo setup` that let the server start at login, and start it
/// now; with `apply` they are done. None when the folder does not ask for them;
/// what is there already has the status `ok`.
pub(crate) fn autostart_steps(ws: &Workspace, cfg: &Config, setup: &Setup, apply: bool) -> Result<Vec<Value>, String> {
    if !setup.server.autostart || setup.server.port.is_some_and(|p| p != cfg.server.port) {
        return Ok(Vec::new());
    }
    let v = Vars::of(ws, cfg, setup);
    let mut state = load_state(&ws.root);
    let step = all_cmd_steps(setup, &v)?.into_iter().find(|s| s.step == "autostart");
    if let Some(why) = port_problem(ws, cfg) {
        return Ok(vec![json!({"step": "server port", "status": "failed", "detail": why})]);
    }
    let mut actions = Vec::new();
    let start = match step {
        None => unit_action(ws, &v, apply, &mut actions),
        Some(s) => {
            if s.recorded(&state).is_some() && is_there(ws, &s) {
                actions.push(json!({"step": s.step, "status": "ok", "detail": "registered"}));
            } else {
                let (a, done) = cmd_action(ws, cfg, setup, &v, s, apply)?;
                actions.push(a);
                if let Some((step, what)) = done {
                    state.insert(step, what);
                    save_state(&ws.root, &state)?;
                }
            }
            Some(["schtasks", "/Run", "/TN", &v.task].map(String::from).to_vec())
        }
    };
    if let Some(start) = start.filter(|_| actions.iter().all(|a| a["status"] != "failed")) {
        server_action(ws, cfg, &start, apply, &mut actions);
    }
    Ok(actions)
}

/// One step that runs commands, not set up yet: shown, or with `apply` run.
/// Also what to note of it, when it is done.
fn cmd_action(ws: &Workspace, cfg: &Config, setup: &Setup, v: &Vars, mut s: CmdStep, apply: bool) -> Result<(Value, Option<(String, Value)>), String> {
    if !apply {
        return Ok((json!({"step": s.step, "status": "would", "detail": "runs these commands (nothing has run yet)", "commands": s.shown()}), None));
    }
    fill_secret(&mut s, setup, v)?;
    let (status, detail) = run_step(&ws.root, &s, &secrets(cfg));
    let note =
        matches!(status, "ok" | "done" | "skipped").then(|| (s.step.clone(), json!({"key": s.key(), "status": status, "at": crate::util::now_rfc3339()})));
    Ok((json!({"step": s.step, "status": status, "detail": detail, "commands": s.shown()}), note))
}

/// Whether `seogo setup` has something to do on this PC, from what is quick to
/// look at: tokens, the agents file, and commands never recorded as run. The
/// storage rules (a scan of every file) and the programs themselves are not.
pub fn undone(ws: &Workspace, cfg: &Config, setup: &Setup) -> Result<bool, String> {
    if !Path::new(&crate::perms::expand(&cfg.server.token_file)).is_file() {
        return Ok(true);
    }
    let have = crate::perms::room_tokens(cfg)?;
    if setup.rooms.iter().any(|r| !have.values().any(|x| x == r)) {
        return Ok(true);
    }
    if let Some(a) = &setup.agents
        && crate::agents::plan(ws, &a.file)?.new_text.is_some()
    {
        return Ok(true);
    }
    let state = load_state(&ws.root);
    Ok(all_cmd_steps(setup, &Vars::of(ws, cfg, setup))?.iter().any(|s| s.recorded(&state).is_none()))
}

/// `seogo setup`: the actions for this PC. Without `apply` nothing runs and
/// nothing changes; each command step lists the exact commands `--apply`
/// would run. With `apply`, carry out the steps the plan marked "would".
/// `recheck` treats steps this PC recorded as set up as new again.
pub fn setup(ws: &Workspace, apply: bool) -> Result<Value, String> {
    setup_with(ws, apply, false)
}

pub fn setup_with(ws: &Workspace, apply: bool, recheck: bool) -> Result<Value, String> {
    let (cfg, setup) = read(ws)?;
    setup_as(ws, &cfg, &setup, apply, recheck, None)
}

/// Whether and how `seogo setup` is to change something.
#[derive(Debug, Clone, Copy)]
pub enum Go<'a> {
    /// Only show the plan.
    Plan,
    Apply,
    /// Carry out the plan with this code, and no other.
    Code(&'a str),
}

/// `seogo setup` with the connections of this PC ([`connect`]) and the one `ask` wants.
pub fn setup_connected(ws: &Workspace, go: Go, recheck: bool, ask: &connect::Ask, host: &connect::Host) -> Result<Value, String> {
    let (cfg, setup) = match load(&ws.root)? {
        // a setting of the server on this computer needs no plan for the folder
        None if ask.only_server() => (ws.config()?, Setup::default()),
        _ => read(ws)?,
    };
    if let Some(why) = setup.min_seogo.as_deref().and_then(older_than) {
        return Err(why);
    }
    let plan = connect::plan(ws, &cfg, host, ask)?;
    carry(ws, &cfg, &setup, go, recheck, Some(Connect { plan: &plan, host, ask }))
}

/// The steps of the connections, made once for the plan and what is carried out.
#[derive(Clone, Copy)]
struct Connect<'a> {
    plan: &'a connect::Plan,
    host: &'a connect::Host<'a>,
    ask: &'a connect::Ask,
}

/// Show the plan, or carry it out. The config, setup.toml and the connections
/// were read once: the commands that run are the compared ones, even when a
/// file changes in between.
fn carry(ws: &Workspace, cfg: &Config, setup: &Setup, go: Go, recheck: bool, conn: Option<Connect>) -> Result<Value, String> {
    let code = match go {
        Go::Plan => return setup_as(ws, cfg, setup, false, recheck, conn),
        Go::Apply => return setup_as(ws, cfg, setup, true, recheck, conn),
        Go::Code(c) => c,
    };
    let mut plan = setup_as(ws, cfg, setup, false, recheck, conn)?;
    match plan["plan"].as_str() {
        None => Ok(plan),
        Some(now) if now == code => setup_as(ws, cfg, setup, true, recheck, conn),
        Some(_) => {
            plan["ok"] = json!(false);
            plan["error"] = json!("this is not the plan of that code: something changed since, or the code is wrong. Nothing has run; show the new plan");
            Ok(plan)
        }
    }
}

fn read(ws: &Workspace) -> Result<(std::sync::Arc<Config>, Setup), String> {
    Ok((ws.config()?, load(&ws.root)?.ok_or(format!("no {SETUP_FILE}; see docs/config.md"))?))
}

/// [`setup_with`] for a config and a setup.toml that were read already.
fn setup_as(ws: &Workspace, cfg: &Config, setup: &Setup, apply: bool, recheck: bool, conn: Option<Connect>) -> Result<Value, String> {
    if let Some(why) = setup.min_seogo.as_deref().and_then(older_than) {
        return Err(why);
    }
    if let Some(p) = setup.server.port
        && p != cfg.server.port
    {
        return Err(format!("{SETUP_FILE} port {p} differs from [server] port {}", cfg.server.port));
    }
    if let Some(c) = conn.filter(|c| c.plan.alone) {
        return Ok(answer(ws, c.plan.actions(ws, cfg, c.host, apply), apply, recheck, conn));
    }
    if let Some(c) = conn.filter(|c| c.ask.only_server()) {
        return Ok(answer(ws, server_settings(ws, c.ask, apply)?, apply, recheck, conn));
    }
    let v = Vars::of(ws, cfg, setup);
    let mut actions: Vec<Value> = Vec::new();
    // managed blocks
    let text = ensure_some(ws, true, None)?;
    let ch: Vec<&str> = text.iter().map(|(f, _)| f.as_str()).collect();
    act(
        &mut actions,
        apply,
        "git files",
        !ch.is_empty(),
        if ch.is_empty() { "current".into() } else { format!("update the seogo block in {}", ch.join(", ")) },
        &mut || {
            let _lock = ws.write_lock()?;
            ensure_blocks(ws, false).map(|c| format!("updated {}", c.join(", ")))
        },
    );
    if let Some(a) = actions.last_mut().filter(|a| a["status"] == "would") {
        a["result"] = json!(result_of(&text.iter().map(|(f, t)| format!("{f}\0{t}\0")).collect::<String>()));
    }
    if let Some(a) = &setup.agents {
        agents_action(ws, &a.file, apply, &mut actions);
    }
    // server token
    let tok = crate::perms::expand(&cfg.server.token_file);
    let has = Path::new(&tok).is_file();
    act(&mut actions, apply, "server token", !has, if has { "present".into() } else { format!("create {}", tok) }, &mut || {
        crate::server::load_or_create_token(&cfg.server.token_file).map(|_| "created (value not shown)".into())
    });
    let have_rooms = crate::perms::room_tokens(cfg)?;
    let rooms_file = crate::perms::expand(cfg.permissions.room_tokens_file.as_deref().unwrap_or(""));
    for r in &setup.rooms {
        if !cfg.permissions.rooms.iter().any(|g| &g.room == r) {
            actions.push(json!({"step": format!("room {r}"), "status": "failed", "detail": "not in [[permissions.rooms]]"}));
            continue;
        }
        let has = have_rooms.values().any(|x| x == r);
        act(
            &mut actions,
            apply,
            &format!("room {r}"),
            !has,
            if has { "token present".into() } else { format!("create a room token in {rooms_file} (`seogo token --room` shows it)") },
            &mut || crate::perms::issue_room_token(cfg, r).map(|_| "created (value not shown)".into()),
        );
    }
    if let Some(n) = conn.and_then(|c| c.ask.pc_name.as_deref()) {
        crate::pcs::check_name(n)?;
        let now = crate::pcs::name(&ws.root).unwrap_or_default();
        let what =
            if n.trim().is_empty() { "the other computers see only a number".into() } else { format!("the other computers see this one as {:?}", n.trim()) };
        let detail = format!("{what}, after the next `seogo sync` that sends something. In a public repository everybody sees it");
        act(&mut actions, apply, "PC name", now != n.trim(), detail, &mut || crate::pcs::set_name(&ws.root, n).map(|()| String::new()));
    }
    if let Some(c) = conn {
        actions.extend(server_settings(ws, c.ask, apply)?);
    }
    let taken = if setup.server.autostart { port_problem(ws, cfg) } else { None };
    // what starts the server now, once it is registered
    let mut start = None;
    if let Some(why) = &taken {
        actions.push(json!({"step": "server port", "status": "failed", "detail": format!("{why}. Until then nothing is registered")}));
    } else if setup.server.autostart {
        start = if cfg!(windows) { Some(["schtasks", "/Run", "/TN", &v.task].map(String::from).to_vec()) } else { unit_action(ws, &v, apply, &mut actions) };
    }
    // commands: shown in the plan, run only with --apply
    let mut state = load_state(&ws.root);
    let mut state_changed = false;
    for s in all_cmd_steps(setup, &v)?.into_iter().filter(|s| taken.is_none() || s.step != "autostart") {
        let rec = if recheck { None } else { s.recorded(&state).filter(|_| s.step != "autostart" || is_there(ws, &s)) };
        match rec {
            Some((st, at)) if st == "ok" || st == "done" => {
                actions.push(
                    json!({"step": s.step, "status": "ok", "detail": format!("set up (recorded on this computer {at}; `seogo setup --recheck` checks again)")}),
                );
            }
            Some((st, at)) if st == "skipped" => {
                actions.push(
                    json!({"step": s.step, "status": "skipped", "detail": format!("not installed when checked {at}; `seogo setup --recheck` checks again")}),
                );
            }
            _ => {
                let (a, done) = cmd_action(ws, cfg, setup, &v, s, apply)?;
                actions.push(a);
                if let Some((step, what)) = done {
                    state.insert(step, what);
                    state_changed = true;
                }
            }
        }
    }
    if state_changed {
        save_state(&ws.root, &state)?;
    }
    // after the step that registers its task
    if let Some(start) = &start {
        server_action(ws, cfg, start, apply, &mut actions);
    }
    // after the server: its address is what the client gets
    if let Some(c) = conn {
        actions.extend(c.plan.actions(ws, cfg, c.host, apply));
    }
    if let Some(sc) = &setup.schedule {
        match sc.runner.as_str() {
            "server" => {
                let st = server_schedule(cfg, sc);
                actions.push(json!({"step": "schedule", "status": if st["status"] == "ok" { "ok" } else { "manual" }, "detail": st["detail"]}));
            }
            "os" if os_schedule(&v).is_none() => {
                actions.push(json!({"step": "schedule", "status": "manual", "detail": "use the templates in adapters/os-scheduler"}));
            }
            _ => {}
        }
    }
    if setup.resources.tracking.iter().any(|r| r.store == "lfs") {
        let hooked = lfs_hooked(&ws.root);
        act(&mut actions, apply, "git lfs", !hooked, if hooked { "hooks installed".into() } else { "git lfs install --local".into() }, &mut || {
            crate::git::git(&ws.root, &["lfs", "install", "--local"]).map(|_| String::new()).map_err(|e| format!("{e} (is git-lfs installed?)"))
        });
    }
    Ok(answer(ws, actions, apply, recheck, conn))
}

/// The actions as the answer of `seogo setup`, with the code of the plan.
/// The steps of `--receive` and `--answer-first`, as far as they were asked for.
fn server_settings(ws: &Workspace, ask: &connect::Ask, apply: bool) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    // (both are looked at before one is done)
    let receive = ask.receive.as_deref().map(|v| Ok::<_, String>((v, crate::receive::step(ws, v)?))).transpose()?;
    let first = ask.answer_first.as_deref().map(|v| Ok::<_, String>((v, saver::step(ws, v)?))).transpose()?;
    if let Some((value, (needed, detail))) = receive {
        act(&mut out, apply, "receive", needed, detail, &mut || crate::receive::set(&ws.root, value));
    }
    if let Some((value, (needed, detail))) = first {
        act(&mut out, apply, "answer first", needed, detail, &mut || saver::set(ws, value));
    }
    Ok(out)
}

fn answer(ws: &Workspace, actions: Vec<Value>, apply: bool, recheck: bool, conn: Option<Connect>) -> Value {
    let failed = actions.iter().any(|a| a["status"] == "failed");
    let code = if apply { None } else { plan_code(&ws.root, actions.iter()) };
    let mut out = json!({"ok": !failed, "applied": apply, "actions": actions});
    if let Some(code) = code {
        let again = format!("{}{}", if recheck { " --recheck" } else { "" }, conn.map(|c| c.plan.options(c.ask)).unwrap_or_default());
        out["plan"] = json!(code);
        out["next"] = json!(format!(
            "nothing has run yet; show the actions marked \"would\" to the person who owns this computer, and only after they agreed run `seogo setup --apply{again} --plan {code}`"
        ));
    }
    out
}

/// What a file will hold, for [`plan_code`].
pub(crate) fn result_of(text: &str) -> String {
    crate::txn::sha256(text.as_bytes())[..32].to_string()
}

/// The code of a plan: everything `--apply` would do in this folder, with the
/// commands and the new contents of the files. None when there is nothing to do.
pub(crate) fn plan_code<'a>(root: &Path, actions: impl Iterator<Item = &'a Value>) -> Option<String> {
    let would: Vec<&Value> = actions.filter(|a| a["status"] == "would").collect();
    (!would.is_empty()).then(|| result_of(&json!([crate::util::display_path(root), would]).to_string()))
}

/// `seogo setup --apply --plan <code>`: carry out exactly the plan that was
/// shown. When it is another one by now, nothing runs and the new plan comes
/// back. The code says that both are the same, not that a person agreed.
pub fn apply_plan(ws: &Workspace, recheck: bool, code: &str) -> Result<Value, String> {
    let (cfg, setup) = read(ws)?;
    carry(ws, &cfg, &setup, Go::Code(code), recheck, None)
}

/// The seogo sections of the agent instructions file: missing and untouched
/// outdated sections are written with --apply; edited ones are only shown.
fn agents_action(ws: &Workspace, file: &str, apply: bool, actions: &mut Vec<Value>) {
    let plan = match crate::agents::plan(ws, file) {
        Ok(p) => p,
        Err(e) => {
            actions.push(json!({"step": file, "status": "failed", "detail": e}));
            return;
        }
    };
    let (status, detail) = match (&plan.new_text, apply) {
        (None, _) => ("ok", plan.summary()),
        (Some(_), false) => ("would", plan.summary()),
        (Some(_), true) => match crate::agents::apply(ws, file) {
            Ok(p) => ("done", p.summary()),
            Err(e) => ("failed", e),
        },
    };
    actions.push(json!({"step": file, "status": status, "detail": detail, "sections": plan.to_json()["sections"]}));
    if let (Some(text), false, Some(a)) = (&plan.new_text, apply, actions.last_mut()) {
        a["result"] = json!(result_of(text));
    }
    if plan.count(crate::agents::Status::Modified) > 0 {
        actions.push(json!({
            "step": format!("{file} edited sections"),
            "status": "manual",
            "detail": "sections edited by hand are never replaced; compare each section's `diff` (your text -> this seogo's template) and merge by hand",
        }));
    }
}

fn act(actions: &mut Vec<Value>, apply: bool, step: &str, needed: bool, detail: String, f: &mut dyn FnMut() -> Result<String, String>) {
    let (status, detail) = if !needed {
        ("ok", detail)
    } else if !apply {
        ("would", detail)
    } else {
        match f() {
            Ok(d) => ("done", if d.is_empty() { detail } else { d }),
            Err(e) => ("failed", e),
        }
    };
    actions.push(json!({"step": step, "status": status, "detail": detail}));
}

fn run_all(root: &Path, cmds: &[Vec<String>], secrets: &[String]) -> Result<String, String> {
    for c in cmds {
        match run(root, c, secrets)? {
            (0, _) => {}
            (code, out) => return Err(format!("{} exited {code}: {out}", c.first().cloned().unwrap_or_default())),
        }
    }
    Ok(String::new())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// What was noted as set up is not believed when Windows has no such task.
    /// (Only looked at: nothing is registered on this PC.)
    #[test]
    fn a_task_that_somebody_deleted_is_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir_all(root.join(".seogo")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let token = crate::util::display_path(&dir.path().join("token")).replace('\\', "/");
        std::fs::write(root.join("seogo.toml"), format!("schema_version = 1\n[server]\nport = {port}\ntoken_file = \"{token}\"\n")).unwrap();
        std::fs::write(root.join(SETUP_FILE), "schema_version = 1\n[server]\nautostart = true\n").unwrap();
        let ws = Workspace::open(&root, None).unwrap();
        let (cfg, setup) = read(&ws).unwrap();
        let v = Vars::of(&ws, &cfg, &setup);
        let step = all_cmd_steps(&setup, &v).unwrap().into_iter().find(|s| s.step == "autostart").unwrap();
        let mut state = load_state(&ws.root);
        state.insert(step.step.clone(), json!({"key": step.key(), "status": "done", "at": "2026-01-05T00:00:00.000Z"}));
        save_state(&ws.root, &state).unwrap();
        let codes = || crate::mend::quick(&ws, &cfg, Some(&setup)).iter().map(|f| crate::util::value_str(&f["code"])).collect::<Vec<_>>();
        assert!(codes().contains(&"autostart".to_string()), "{:?}", codes());
        let d = doctor(&ws);
        let item = d["items"].as_array().unwrap().iter().find(|i| i["code"] == "autostart").unwrap();
        assert!(item["status"] == "warn" && item["detail"].as_str().unwrap().contains("not there any more"), "{item}");
        let plan = setup_as(&ws, &cfg, &setup, false, false, None).unwrap();
        assert!(plan["actions"].as_array().unwrap().iter().any(|a| a["step"] == "autostart" && a["status"] == "would"), "{plan}");
    }
}
