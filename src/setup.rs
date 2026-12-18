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

use crate::config::Config;
use crate::store::Workspace;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SETUP_FILE: &str = ".seogo/setup.toml";
pub const SETUP_SCHEMA_VERSION: u32 = 1;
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

/// Load `.seogo/setup.toml` (None when absent).
pub fn load(root: &Path) -> Result<Option<Setup>, String> {
    let p = root.join(SETUP_FILE);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{SETUP_FILE}: {e}")),
    };
    let s: Setup = toml::from_str(&text).map_err(|e| format!("{SETUP_FILE}: {e}"))?;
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
    for c in &s.clients {
        if c.check.is_empty() || c.register.is_empty() {
            return Err(format!("{SETUP_FILE}: client {} needs check and register", c.name));
        }
    }
    Ok(Some(s))
}

fn is_hhmm(s: &str) -> bool {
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
    num.trim().parse::<u64>().map(|n| n * mult).map_err(|_| format!("{s:?} is not a size like 20MB"))
}

/// "0.1.10" >= "0.1.9".
pub fn version_at_least(have: &str, want: &str) -> bool {
    let p = |v: &str| v.split(['.', '-', '+']).take(3).map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    p(have) >= p(want)
}

// ------------------------------------------------------------------ tracking

/// Every file of the workspace (relative, '/'), skipping .git and per-PC state.
fn files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let rel = crate::util::rel(root, &e.path());
            if ft.is_symlink() || rel == ".git" || rel == ".seogo/local" {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                out.push(rel);
            }
        }
    }
    out.sort();
    out
}

struct Rules<'a> {
    rules: &'a [TrackRule],
    globs: Vec<Option<regex::Regex>>,
    sizes: Vec<Option<u64>>,
    /// registered resource path -> kind
    kinds: std::collections::HashMap<String, String>,
}

impl<'a> Rules<'a> {
    fn new(rules: &'a [TrackRule], kinds: std::collections::HashMap<String, String>) -> Self {
        Rules {
            rules,
            globs: rules.iter().map(|r| r.path.as_deref().and_then(|p| crate::util::glob_regex(p).ok())).collect(),
            sizes: rules.iter().map(|r| r.min_size.as_deref().and_then(|m| parse_size(m).ok())).collect(),
            kinds,
        }
    }

    /// (store, rule index) for a file; no rule = git.
    fn store_of(&self, rel: &str, size: u64) -> (&str, Option<usize>) {
        let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        for (i, r) in self.rules.iter().enumerate() {
            if self.globs[i].as_ref().is_some_and(|g| !g.is_match(rel)) {
                continue;
            }
            if !r.ext.is_empty() && !r.ext.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext)) {
                continue;
            }
            if self.sizes[i].is_some_and(|m| size < m) {
                continue;
            }
            if r.kind.as_ref().is_some_and(|k| self.kinds.get(rel) != Some(k)) {
                continue;
            }
            return (r.store.as_str(), Some(i));
        }
        ("git", None)
    }

    /// Gitignore/gitattributes patterns equivalent to a rule, or None when
    /// the rule needs a list of files (kind, size, or a path that is not
    /// `<dir>/**` combined with extensions).
    fn patterns(&self, i: usize) -> Option<Vec<String>> {
        let r = &self.rules[i];
        if r.kind.is_some() || r.min_size.is_some() {
            return None;
        }
        let exts: Vec<&str> = r.ext.iter().map(|e| e.trim_start_matches('.')).collect();
        match (r.path.as_deref(), exts.is_empty()) {
            (Some(p), true) => Some(vec![format!("/{p}")]),
            (Some(p), false) => {
                let dir = p.strip_suffix("/**")?;
                Some(exts.iter().map(|e| format!("/{dir}/**/*.{e}")).collect())
            }
            (None, false) => Some(exts.iter().map(|e| format!("*.{e}")).collect()),
            (None, true) => None,
        }
    }
}

fn registered_kinds(ws: &Workspace) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    if let (Ok(s), Ok(cfg)) = (ws.snapshot(), ws.config())
        && let Some(rc) = &cfg.resources
    {
        for (_, n) in s.graph.of_type(&rc.node_type) {
            m.insert(n.get_str("path"), n.get_str("kind"));
        }
    }
    m
}

/// How every file of the workspace should be stored: rel -> (store, rule).
pub fn classify(ws: &Workspace, setup: &Setup) -> Vec<(String, String, Option<usize>)> {
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    files(&ws.root)
        .into_iter()
        .map(|rel| {
            let size = std::fs::metadata(ws.root.join(&rel)).map(|m| m.len()).unwrap_or(0);
            let (st, i) = rules.store_of(&rel, size);
            (rel, st.to_string(), i)
        })
        .collect()
}

/// The managed blocks: (.gitignore lines, .gitattributes lines).
pub fn blocks(ws: &Workspace, cfg: &Config, setup: Option<&Setup>) -> (Vec<String>, Vec<String>) {
    let mut ignore = vec!["/.seogo/local/".to_string()];
    let mut attrs = crate::gitfiles::attribute_lines(cfg);
    let Some(setup) = setup else { return (ignore, attrs) };
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    // gitignore: last match wins, so rules go in reverse order; git and lfs
    // rules re-include with '!' only when an exclude rule comes after them
    let classified = if (0..rules.rules.len()).any(|i| rules.patterns(i).is_none()) { classify(ws, setup) } else { Vec::new() };
    for i in (0..rules.rules.len()).rev() {
        let r = &rules.rules[i];
        let pats: Vec<String> = match rules.patterns(i) {
            Some(p) => p,
            None => classified.iter().filter(|(_, _, ri)| *ri == Some(i)).map(|(f, _, _)| crate::gitfiles::pattern(f)).collect(),
        };
        let exclude_after = rules.rules[i + 1..].iter().any(|x| x.store == "exclude");
        for p in pats {
            match r.store.as_str() {
                "exclude" => ignore.push(p),
                "git" if exclude_after => ignore.push(format!("!{p}")),
                "git" => {}
                _ => {
                    if exclude_after {
                        ignore.push(format!("!{p}"));
                    }
                    attrs.push(format!("{p} filter=lfs diff=lfs merge=lfs -text"));
                }
            }
        }
    }
    (ignore, attrs)
}

/// Bring both managed blocks up to date; returns the files that changed (or would).
pub fn ensure_blocks(ws: &Workspace, dry_run: bool) -> Result<Vec<String>, String> {
    let cfg = ws.config()?;
    let setup = load(&ws.root)?;
    let (ignore, attrs) = blocks(ws, &cfg, setup.as_ref());
    let mut changed = Vec::new();
    // without setup.toml only .gitattributes is managed (.gitignore keeps the init line)
    if setup.is_some() && crate::gitfiles::ensure(&ws.root, ".gitignore", &ignore, dry_run)? {
        changed.push(".gitignore".to_string());
    }
    if crate::gitfiles::ensure(&ws.root, ".gitattributes", &attrs, dry_run)? {
        changed.push(".gitattributes".to_string());
    }
    Ok(changed)
}

// ------------------------------------------------------------------ mirror

/// The per-PC mirror folder (local config `[mirror] path`).
pub fn mirror_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    Ok(crate::local::load(root)?.mirror.and_then(|m| m.path).map(|p| PathBuf::from(crate::perms::expand(&p))))
}

/// Copy excluded files to the mirror and missing ones back. Never deletes or
/// overwrites: a file that differs on both sides is reported.
pub fn mirror(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    let setup = load(&ws.root)?.ok_or(format!("no {SETUP_FILE}"))?;
    if !setup.resources.mirror.as_ref().is_some_and(|m| m.enabled) {
        return Ok(json!({"enabled": false}));
    }
    let Some(dir) = mirror_dir(&ws.root)? else {
        return Ok(
            json!({"enabled": true, "note": format!("set [mirror] path in {} to use the mirror on this PC", crate::util::display_path(&crate::local::path(&ws.root)))}),
        );
    };
    if !dir.is_dir() {
        return Err(format!("mirror folder {} is not reachable", crate::util::display_path(&dir)));
    }
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    let mut up = Vec::new();
    let mut down = Vec::new();
    let mut differ = Vec::new();
    let local: Vec<(String, String, Option<usize>)> = classify(ws, &setup).into_iter().filter(|(_, st, _)| st == "exclude").collect();
    let max = u64::MAX;
    for (rel, _, _) in &local {
        let src = ws.root.join(rel);
        let dst = dir.join(rel);
        if !dst.exists() {
            up.push(rel.clone());
            if !dry_run {
                copy_new(&src, &dst)?;
            }
        } else if crate::txn::sha256_file(&src, max)?.0 != crate::txn::sha256_file(&dst, max)?.0 {
            differ.push(rel.clone());
        }
    }
    for rel in files(&dir) {
        let size = std::fs::metadata(dir.join(&rel)).map(|m| m.len()).unwrap_or(0);
        if rules.store_of(&rel, size).0 != "exclude" || ws.root.join(&rel).exists() {
            continue;
        }
        if crate::txn::protected(&rel, &[]).is_some() {
            continue;
        }
        let dst = crate::txn::safe_path(&ws.root, &rel)?;
        down.push(rel.clone());
        if !dry_run {
            copy_new(&dir.join(&rel), &dst)?;
        }
    }
    Ok(json!({"enabled": true, "dry_run": dry_run, "to_mirror": up, "from_mirror": down, "differ": differ}))
}

fn copy_new(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = dst.with_extension("seogo-tmp");
    std::fs::copy(src, &tmp).map_err(|e| format!("{}: {e}", src.display()))?;
    std::fs::rename(&tmp, dst).map_err(|e| format!("{}: {e}", dst.display()))
}

// ------------------------------------------------------------------ commands

struct Vars {
    root: PathBuf,
    exe: String,
    workspace: String,
    name: String,
    port: u16,
    token_file: String,
    time: String,
}

impl Vars {
    fn of(ws: &Workspace, cfg: &Config, setup: &Setup) -> Vars {
        let exe = std::env::current_exe().map(|p| crate::util::display_path(&p)).unwrap_or_else(|_| "seogo".into());
        let workspace = crate::util::display_path(&ws.root).trim_start_matches("//?/").to_string();
        let name = ws.root.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        Vars {
            root: ws.root.clone(),
            exe,
            workspace,
            name,
            port: cfg.server.port,
            token_file: cfg.server.token_file.clone(),
            time: setup.schedule.as_ref().map(|s| s.commit_at.clone()).unwrap_or_default(),
        }
    }

    /// Fill placeholders. `secret` decides whether {url} gets the real token.
    fn fill(&self, argv: &[String], secret: bool) -> Result<Vec<String>, String> {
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

/// Run argv in the workspace with a time limit. Err("not installed") when the program is missing.
fn run(root: &Path, argv: &[String]) -> Result<(i32, String), String> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut child = match std::process::Command::new(prog)
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("{prog}: not installed on this PC")),
        Err(e) => return Err(format!("{prog}: {e}")),
    };
    let start = std::time::Instant::now();
    loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            let out = child.wait_with_output().map_err(|e| e.to_string())?;
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return Ok((st.code().unwrap_or(-1), text.trim().chars().take(400).collect()));
        }
        if start.elapsed() > CMD_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{prog}: stopped after {}s", CMD_TIMEOUT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Autostart commands for this OS: (check argv, install argvs). The task name
/// is derived from the workspace folder.
fn autostart(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let task = format!("seogo-{}", v.name);
    if cfg!(windows) {
        let tr = format!("\"{}\" --workspace \"{}\" serve --http", v.exe, v.workspace);
        let s = |x: &[&str]| x.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        Some((s(&["schtasks", "/Query", "/TN", &task]), vec![s(&["schtasks", "/Create", "/F", "/SC", "ONLOGON", "/RL", "LIMITED", "/TN", &task, "/TR", &tr])]))
    } else {
        None
    }
}

fn os_schedule(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let task = format!("seogo-commit-{}", v.name);
    if cfg!(windows) {
        let tr = format!("\"{}\" --workspace \"{}\" commit", v.exe, v.workspace);
        let s = |x: &[&str]| x.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        Some((s(&["schtasks", "/Query", "/TN", &task]), vec![s(&["schtasks", "/Create", "/F", "/SC", "DAILY", "/ST", &v.time, "/TN", &task, "/TR", &tr])]))
    } else {
        None
    }
}

fn item(name: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"check": name, "status": status, "detail": detail.into()})
}

/// `seogo doctor`: look, never change. Status per item: ok, warn, error, info.
pub fn doctor(ws: &Workspace) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let cfg = match ws.config() {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "items": [item("config", "error", e)]}),
    };
    let setup = match load(&ws.root) {
        Ok(s) => s,
        Err(e) => return json!({"ok": false, "items": [item("setup", "error", e)]}),
    };
    match crate::tools::check(ws) {
        Ok(c) if c["ok"] == true => items.push(item("workspace", "ok", format!("{} nodes, check passes", c["nodes"]))),
        Ok(c) => items.push(item("workspace", "error", format!("check: {}", c["errors"]))),
        Err(e) => items.push(item("workspace", "error", e)),
    }
    let Some(setup) = setup else {
        items.push(item("setup", "info", format!("no {SETUP_FILE}; only the workspace was checked")));
        return finish_doctor(items);
    };
    let have = env!("CARGO_PKG_VERSION");
    if let Some(min) = &setup.min_seogo {
        let ok = version_at_least(have, min);
        items.push(item("version", if ok { "ok" } else { "error" }, format!("seogo {have}, workspace needs {min} or newer")));
    }
    if let Some(p) = setup.server.port
        && p != cfg.server.port
    {
        items.push(item("port", "error", format!("setup port {p} differs from [server] port {}", cfg.server.port)));
    }
    // per-PC secrets: present or not, never their values
    let tok = crate::perms::expand(&cfg.server.token_file);
    items.push(if Path::new(&tok).is_file() {
        item("server token", "ok", "present on this PC")
    } else {
        item("server token", "warn", "missing; `seogo setup --apply` creates it")
    });
    let have_rooms = crate::perms::room_tokens(&cfg).unwrap_or_default();
    for r in &setup.rooms {
        if !cfg.permissions.rooms.iter().any(|g| &g.room == r) {
            items.push(item(&format!("room {r}"), "error", "not in [[permissions.rooms]]"));
        } else if have_rooms.values().any(|x| x == r) {
            items.push(item(&format!("room {r}"), "ok", "token present on this PC"));
        } else {
            items.push(item(&format!("room {r}"), "warn", "no token on this PC; `seogo setup --apply` creates it"));
        }
    }
    let v = Vars::of(ws, &cfg, &setup);
    if setup.server.autostart {
        items.push(match autostart(&v) {
            Some((check, _)) => match run(&ws.root, &check) {
                Ok((0, _)) => item("autostart", "ok", "registered"),
                Ok(_) => item("autostart", "warn", "not registered; `seogo setup --apply` registers it"),
                Err(e) => item("autostart", "warn", e),
            },
            None => item("autostart", "info", "see `seogo service install` for this OS"),
        });
    }
    for c in &setup.clients {
        let name = format!("client {}", c.name);
        items.push(match v.fill(&c.check, false).and_then(|a| run(&ws.root, &a)) {
            Ok((0, _)) => item(&name, "ok", "set up"),
            Ok((code, out)) => item(&name, "warn", format!("not set up (check exit {code}): {out}")),
            Err(e) if e.contains("not installed") => item(&name, if c.optional { "info" } else { "warn" }, e),
            Err(e) => item(&name, "warn", e),
        });
    }
    if let Some(sc) = &setup.schedule {
        items.push(schedule_status(&cfg, sc, &v));
    }
    // managed blocks and storage
    match ensure_blocks(ws, true) {
        Ok(ch) if ch.is_empty() => items.push(item("git files", "ok", ".gitignore and .gitattributes blocks are current")),
        Ok(ch) => items.push(item("git files", "warn", format!("{} out of date; `seogo setup --apply` or `seogo sync` updates them", ch.join(", ")))),
        Err(e) => items.push(item("git files", "error", e)),
    }
    storage_items(ws, &setup, &mut items);
    finish_doctor(items)
}

fn schedule_status(cfg: &Config, sc: &ScheduleSetup, v: &Vars) -> Value {
    match sc.runner.as_str() {
        "server" => match &cfg.commit.schedule {
            Some(s) if s.enabled && s.at == sc.commit_at => item("schedule", "ok", format!("the HTTP server commits daily at {}", sc.commit_at)),
            _ => item("schedule", "warn", format!("set [commit.schedule] enabled = true, at = \"{}\" in the workspace config", sc.commit_at)),
        },
        "os" => match os_schedule(v) {
            Some((check, _)) => match run(&v.root, &check) {
                Ok((0, _)) => item("schedule", "ok", "OS task registered"),
                Ok(_) => item("schedule", "warn", "OS task not registered; `seogo setup --apply` registers it"),
                Err(e) => item("schedule", "warn", e),
            },
            None => item("schedule", "info", "use the templates in adapters/os-scheduler for this OS"),
        },
        _ => match v.fill(&sc.check, false).and_then(|a| run(&v.root, &a)) {
            Ok((0, _)) => item("schedule", "ok", "registered"),
            Ok((code, out)) => item("schedule", "warn", format!("not registered (check exit {code}): {out}")),
            Err(e) => item("schedule", "warn", e),
        },
    }
}

fn storage_items(ws: &Workspace, setup: &Setup, items: &mut Vec<Value>) {
    let in_git = crate::write::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    let classified = classify(ws, setup);
    if in_git {
        let tracked: std::collections::HashSet<String> =
            crate::write::git(&ws.root, &["ls-files", "-z"]).map(|t| t.split('\0').filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default();
        let wrong: Vec<&str> = classified.iter().filter(|(f, st, _)| st == "exclude" && tracked.contains(f)).map(|(f, _, _)| f.as_str()).collect();
        if !wrong.is_empty() {
            items.push(item(
                "storage",
                "error",
                format!(
                    "{} file(s) are excluded by the rules but committed (git rm --cached keeps them on disk): {}",
                    wrong.len(),
                    wrong.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        let lfs = classified.iter().any(|(_, st, _)| st == "lfs") || setup.resources.tracking.iter().any(|r| r.store == "lfs");
        if lfs {
            items.push(match run(&ws.root, &["git".into(), "lfs".into(), "version".into()]) {
                Ok((0, _)) => item("git lfs", "ok", "installed"),
                _ => item("git lfs", "warn", "rules use lfs but git-lfs is not installed on this PC"),
            });
        }
    }
    let count = |s: &str| classified.iter().filter(|(_, st, _)| st == s).count();
    items.push(item("storage", "info", format!("files: {} in git, {} in lfs, {} excluded (this PC only)", count("git"), count("lfs"), count("exclude"))));
    // registered resources that are not on this PC
    if let (Ok(cfg), Ok(s)) = (ws.config(), ws.snapshot())
        && let Some(rc) = &cfg.resources
    {
        let missing: Vec<String> = s
            .graph
            .of_type(&rc.node_type)
            .filter(|(_, n)| n.get_str("status") == "active" && !ws.root.join(n.get_str("path")).is_file())
            .map(|(_, n)| format!("{} {}", n.id, n.get_str("path")))
            .collect();
        if !missing.is_empty() {
            items.push(item(
                "resources",
                "info",
                format!("{} registered file(s) missing on this PC: {}", missing.len(), missing.iter().take(10).cloned().collect::<Vec<_>>().join(", ")),
            ));
        }
    }
    if setup.resources.mirror.as_ref().is_some_and(|m| m.enabled) {
        items.push(match mirror_dir(&ws.root) {
            Ok(Some(d)) if d.is_dir() => item("mirror", "ok", crate::util::display_path(&d)),
            Ok(Some(d)) => item("mirror", "warn", format!("{} is not reachable", crate::util::display_path(&d))),
            Ok(None) => item("mirror", "info", format!("no [mirror] path in {}", crate::util::display_path(&crate::local::path(&ws.root)))),
            Err(e) => item("mirror", "error", e),
        });
    }
}

fn finish_doctor(items: Vec<Value>) -> Value {
    let ok = !items.iter().any(|i| i["status"] == "error");
    let warnings = items.iter().filter(|i| i["status"] == "warn").count();
    json!({"ok": ok, "warnings": warnings, "items": items})
}

/// `seogo setup`: the actions for this PC. With `apply`, carry them out.
pub fn setup(ws: &Workspace, apply: bool) -> Result<Value, String> {
    let cfg = ws.config()?;
    let setup = load(&ws.root)?.ok_or(format!("no {SETUP_FILE}; see docs/config.md"))?;
    let have = env!("CARGO_PKG_VERSION");
    if let Some(min) = &setup.min_seogo
        && !version_at_least(have, min)
    {
        return Err(format!("this workspace needs seogo {min} or newer (this is {have})"));
    }
    if let Some(p) = setup.server.port
        && p != cfg.server.port
    {
        return Err(format!("{SETUP_FILE} port {p} differs from [server] port {}", cfg.server.port));
    }
    let v = Vars::of(ws, &cfg, &setup);
    let mut actions: Vec<Value> = Vec::new();
    // managed blocks
    let ch = ensure_blocks(ws, true)?;
    act(
        &mut actions,
        apply,
        "git files",
        !ch.is_empty(),
        if ch.is_empty() { "current".into() } else { format!("update the seogo block in {}", ch.join(", ")) },
        &mut || ensure_blocks(ws, false).map(|c| format!("updated {}", c.join(", "))),
    );
    // server token
    let tok = crate::perms::expand(&cfg.server.token_file);
    let has = Path::new(&tok).is_file();
    act(&mut actions, apply, "server token", !has, if has { "present".into() } else { format!("create {}", tok) }, &mut || {
        crate::server::load_or_create_token(&cfg.server.token_file).map(|_| "created (value not shown)".into())
    });
    let have_rooms = crate::perms::room_tokens(&cfg)?;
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
            if has { "token present".into() } else { "create a room token on this PC (`seogo token --room` shows it)".into() },
            &mut || crate::perms::issue_room_token(&cfg, r).map(|_| "created (value not shown)".into()),
        );
    }
    if setup.server.autostart {
        match autostart(&v) {
            Some((check, install)) => {
                let registered = matches!(run(&ws.root, &check), Ok((0, _)));
                let shown = install.iter().map(|a| a.join(" ")).collect::<Vec<_>>().join(" && ");
                act(&mut actions, apply, "autostart", !registered, if registered { "registered".into() } else { shown }, &mut || run_all(&ws.root, &install));
            }
            None => actions.push(json!({"step": "autostart", "status": "manual", "detail": "run the commands from `seogo service install`"})),
        }
    }
    for c in &setup.clients {
        let step = format!("client {}", c.name);
        match v.fill(&c.check, false).and_then(|a| run(&ws.root, &a)) {
            Ok((0, _)) => actions.push(json!({"step": step, "status": "ok", "detail": "set up"})),
            Err(e) if e.contains("not installed") => actions.push(json!({"step": step, "status": if c.optional { "skipped" } else { "failed" }, "detail": e})),
            _ => {
                let shown = v.fill(&c.register, false)?.join(" ");
                act(&mut actions, apply, &step, true, shown, &mut || v.fill(&c.register, true).and_then(|a| run_all(&ws.root, &[a])));
            }
        }
    }
    if let Some(sc) = &setup.schedule {
        match sc.runner.as_str() {
            "server" => {
                let st = schedule_status(&cfg, sc, &v);
                actions.push(json!({"step": "schedule", "status": if st["status"] == "ok" { "ok" } else { "manual" }, "detail": st["detail"]}));
            }
            "os" => match os_schedule(&v) {
                Some((check, install)) => {
                    let registered = matches!(run(&ws.root, &check), Ok((0, _)));
                    let shown = install.iter().map(|a| a.join(" ")).collect::<Vec<_>>().join(" && ");
                    act(&mut actions, apply, "schedule", !registered, if registered { "registered".into() } else { shown }, &mut || {
                        run_all(&ws.root, &install)
                    });
                }
                None => actions.push(json!({"step": "schedule", "status": "manual", "detail": "use the templates in adapters/os-scheduler"})),
            },
            _ => {
                let registered = matches!(v.fill(&sc.check, false).and_then(|a| run(&ws.root, &a)), Ok((0, _)));
                let shown = v.fill(&sc.register, false)?.join(" ");
                act(&mut actions, apply, "schedule", !registered, if registered { "registered".into() } else { shown }, &mut || {
                    v.fill(&sc.register, true).and_then(|a| run_all(&ws.root, &[a]))
                });
            }
        }
    }
    if setup.resources.tracking.iter().any(|r| r.store == "lfs") {
        let ok = matches!(run(&ws.root, &["git".into(), "lfs".into(), "version".into()]), Ok((0, _)));
        if ok {
            let hooked = ws.root.join(".git/hooks/pre-push").is_file();
            act(&mut actions, apply, "git lfs", !hooked, if hooked { "hooks installed".into() } else { "git lfs install --local".into() }, &mut || {
                crate::write::git(&ws.root, &["lfs", "install", "--local"]).map(|_| String::new())
            });
        } else {
            actions.push(json!({"step": "git lfs", "status": "manual", "detail": "install git-lfs on this PC"}));
        }
    }
    let failed = actions.iter().any(|a| a["status"] == "failed");
    Ok(json!({"ok": !failed, "applied": apply, "actions": actions}))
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

fn run_all(root: &Path, cmds: &[Vec<String>]) -> Result<String, String> {
    for c in cmds {
        match run(root, c)? {
            (0, _) => {}
            (code, out) => return Err(format!("{} exited {code}: {out}", c.first().cloned().unwrap_or_default())),
        }
    }
    Ok(String::new())
}
