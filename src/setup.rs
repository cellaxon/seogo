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

use crate::config::Config;
use crate::connect;
use crate::fail::{Fail, Kind};
use crate::store::Workspace;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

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

// ------------------------------------------------------------------ tracking

/// Every file under `root` (relative, '/'), skipping .git, per-PC state and
/// folders named in `skip`.
fn files(root: &Path, skip: &[String]) -> Vec<String> {
    walk(root, skip).0
}

/// [`files`], and apart from them those that seogo was still writing when it
/// was stopped.
fn walk(root: &Path, skip: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut out, mut half) = (Vec::new(), Vec::new());
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let rel = crate::util::rel(root, &e.path());
            if ft.is_symlink() || rel == ".git" || rel == ".seogo/local" {
                continue;
            }
            if ft.is_dir() && skip.iter().any(|s| e.file_name().to_string_lossy() == s.as_str()) {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') && name.ends_with(HALF) { half.push(rel) } else { out.push(rel) }
            }
        }
    }
    out.sort();
    (out, half)
}

/// The end of the name of a file that is not whole yet.
const HALF: &str = ".seogo-tmp";

/// Whether [`copy_new`] made this name: `.<name>.<8 hex digits>.seogo-tmp`.
fn is_half_copy(name: &str) -> bool {
    let id = name.strip_prefix('.').and_then(|n| n.strip_suffix(HALF)).and_then(|n| n.rsplit_once('.'));
    id.is_some_and(|(name, id)| !name.is_empty() && id.len() == 8 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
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
        // extensions match in any case, like the rules (also on case-sensitive file systems)
        let exts: Vec<String> = r.ext.iter().map(|e| any_case(e.trim_start_matches('.'))).collect();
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

/// The files that a rule excludes, and the others. `kinds`: registered path -> kind.
pub(crate) fn have_a_rule<'a>(root: &Path, kinds: std::collections::HashMap<String, String>, files: Vec<&'a str>) -> (Vec<&'a str>, Vec<&'a str>) {
    // a setup.toml that cannot be read is told by `seogo setup` and `doctor`
    let Ok(Some(setup)) = load(root) else { return (Vec::new(), files) };
    let rules = Rules::new(&setup.resources.tracking, kinds);
    let size = |rel: &str| std::fs::metadata(root.join(rel)).map_or(0, |m| m.len());
    files.into_iter().partition(|f| rules.store_of(f, size(f)).0 == "exclude")
}

/// Whether seogo's lines in the git files name single files: then every file of the
/// folder is looked at to make them.
pub(crate) fn lists_files(setup: &Setup) -> bool {
    let rules = Rules::new(&setup.resources.tracking, Default::default());
    (0..rules.rules.len()).any(|i| rules.patterns(i).is_none())
}

fn registered_kinds(ws: &Workspace) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    if let (Ok(s), Ok(cfg)) = (ws.snapshot(), ws.config())
        && let Some(rc) = &cfg.resources
    {
        for (_, n) in s.graph.of_type(&rc.node_type) {
            m.extend(crate::parts::paths_of(n).into_iter().map(|p| (p, n.get_str("kind"))));
        }
    }
    m
}

/// Folders the storage scan skips: `[settings] exclude` (build output,
/// caches), except folders a tracking rule's path starts with.
fn scan_skip(ws: &Workspace, setup: &Setup) -> Vec<String> {
    let named: Vec<&str> = setup.resources.tracking.iter().filter_map(|r| r.path.as_deref()).map(|p| p.split('/').next().unwrap_or("")).collect();
    ws.config().map(|c| c.settings.exclude.iter().filter(|e| !named.contains(&e.as_str())).cloned().collect()).unwrap_or_default()
}

/// How every file of the workspace should be stored: rel -> (store, rule).
pub fn classify(ws: &Workspace, setup: &Setup) -> Vec<(String, String, Option<usize>)> {
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    files(&ws.root, &scan_skip(ws, setup))
        .into_iter()
        .map(|rel| {
            let size = std::fs::metadata(ws.root.join(&rel)).map(|m| m.len()).unwrap_or(0);
            let (st, i) = rules.store_of(&rel, size);
            (rel, st.to_string(), i)
        })
        .collect()
}

/// A glob that matches `s` in any letter case ("mp4" -> "[mM][pP]4").
fn any_case(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { c.to_string() }).collect()
}

/// The managed blocks: (.gitignore lines, .gitattributes lines).
pub fn blocks(ws: &Workspace, cfg: &Config, setup: Option<&Setup>) -> (Vec<String>, Vec<String>) {
    let mut ignore = vec!["/.seogo/local/".to_string()];
    let mut attrs = crate::gitfiles::attribute_lines(cfg);
    // the database files last: no rule may bring them back
    let database = cfg.memory.as_ref().map(|m| m.database_patterns()).unwrap_or_default();
    let Some(setup) = setup else {
        ignore.extend(database);
        return (ignore, attrs);
    };
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    // gitignore: last match wins, so rules go in reverse order; git and lfs
    // rules re-include with '!' only when an exclude rule comes after them
    let listed = (0..rules.rules.len()).any(|i| rules.patterns(i).is_none());
    let classified = if listed { classify(ws, setup) } else { Vec::new() };
    // files other PCs listed: excluded files do not travel through git, so
    // a file listed elsewhere and missing here stays listed (the block must
    // be the same on every PC)
    let prior = if listed { listed_before(&ws.root) } else { Default::default() };
    for i in (0..rules.rules.len()).rev() {
        let r = &rules.rules[i];
        let list_id = rules.patterns(i).is_none().then(|| rule_id(r));
        let pats: Vec<String> = match (rules.patterns(i), &list_id) {
            (Some(p), _) => p,
            (None, id) => {
                let mut files: std::collections::BTreeSet<String> = classified.iter().filter(|(_, _, ri)| *ri == Some(i)).map(|(f, _, _)| f.clone()).collect();
                if let Some(old) = id.as_ref().and_then(|id| prior.get(id)) {
                    files.extend(old.iter().filter(|f| !ws.root.join(f.as_str()).exists()).cloned());
                }
                files.iter().map(|f| crate::gitfiles::pattern(f)).collect()
            }
        };
        let exclude_after = rules.rules[i + 1..].iter().any(|x| x.store == "exclude");
        let lfs_after = rules.rules[i + 1..].iter().any(|x| x.store == "lfs");
        let (ignore_at, attrs_at) = (ignore.len(), attrs.len());
        for p in pats {
            match r.store.as_str() {
                "exclude" => {
                    // git cannot re-include a file whose folder is ignored, so
                    // a folder pattern ignores the files and keeps the folders
                    let dir_glob = p.ends_with("/**");
                    ignore.push(p.clone());
                    if dir_glob {
                        ignore.push(format!("!{p}/"));
                    }
                }
                "git" => {
                    if exclude_after {
                        ignore.push(format!("!{p}"));
                    }
                    if lfs_after {
                        // undo the lfs attributes of a later rule (later lines win)
                        attrs.push(format!("{p} !filter !diff !merge !text"));
                    }
                }
                _ => {
                    if exclude_after {
                        ignore.push(format!("!{p}"));
                    }
                    attrs.push(format!("{p} filter=lfs diff=lfs merge=lfs -text"));
                }
            }
        }
        // a list of files is marked with its rule, so the next run (on any
        // PC) knows which rule listed it
        if let Some(id) = list_id {
            for (v, at) in [(&mut ignore, ignore_at), (&mut attrs, attrs_at)] {
                if v.len() > at {
                    v.insert(at, format!("{LIST_BEGIN}{id}"));
                    v.push(LIST_END.to_string());
                }
            }
        }
    }
    ignore.extend(database);
    (ignore, attrs)
}

const LIST_BEGIN: &str = "# seogo files of rule ";
const LIST_END: &str = "# seogo end of files";

/// A short id of a tracking rule: a changed rule gets a new id, and files
/// listed under the old one are dropped.
fn rule_id(r: &TrackRule) -> String {
    let key = serde_json::json!([r.kind, r.ext, r.path, r.min_size, r.store]).to_string();
    crate::txn::sha256(key.as_bytes())[..12].to_string()
}

/// Files listed in the current managed blocks, by rule id.
fn listed_before(root: &Path) -> std::collections::HashMap<String, Vec<String>> {
    let mut out: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for file in [".gitignore", ".gitattributes"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        let mut inside = false;
        let mut cur: Option<String> = None;
        for l in text.lines().map(str::trim) {
            if l == crate::gitfiles::BEGIN {
                inside = true;
            } else if l == crate::gitfiles::END {
                inside = false;
                cur = None;
            } else if !inside {
            } else if let Some(id) = l.strip_prefix(LIST_BEGIN) {
                cur = Some(id.trim().to_string());
            } else if l == LIST_END || l.starts_with('#') {
                cur = None;
            } else if let Some(id) = &cur
                && let Some(rel) = crate::gitfiles::unpattern(l.trim_start_matches('!'))
            {
                out.entry(id.clone()).or_default().push(rel);
            }
        }
    }
    out
}

/// What the blocks in these files would become, for a plan.
pub(crate) fn blocks_text(ws: &Workspace, files: &[String]) -> Result<String, String> {
    Ok(ensure_some(ws, true, Some(files))?.iter().map(|(f, t)| format!("{f}\0{t}\0")).collect())
}

/// Bring both managed blocks up to date; returns the files that changed (or would).
pub fn ensure_blocks(ws: &Workspace, dry_run: bool) -> Result<Vec<String>, String> {
    Ok(ensure_some(ws, dry_run, None)?.into_iter().map(|(f, _)| f).collect())
}

/// Like `ensure_blocks`, writing only `files` (".gitignore", ".gitattributes").
/// Returns each changed file with the content written.
pub fn ensure_blocks_in(ws: &Workspace, files: &[String]) -> Result<Vec<(String, String)>, String> {
    ensure_some(ws, false, Some(files))
}

fn ensure_some(ws: &Workspace, dry_run: bool, only: Option<&[String]>) -> Result<Vec<(String, String)>, String> {
    let cfg = ws.config()?;
    let setup = load(&ws.root)?;
    let (ignore, attrs) = blocks(ws, &cfg, setup.as_ref());
    // without setup.toml .gitignore is managed only for a sqlite memory store
    // (its database must not be committed) and private memory; else it keeps the init line
    let managed = setup.is_some() || cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite");
    let private = crate::private::ignore_lines(&cfg);
    let ignored = |t: &str| -> Result<String, String> {
        let t = if managed { crate::gitfiles::with_block(t, &ignore)? } else { t.to_string() };
        crate::gitfiles::with_private(&t, &private)
    };
    let want = |f: &str| only.is_none_or(|o| o.iter().any(|x| x == f));
    let wiki = crate::gitfiles::wiki_files(&cfg);
    let mut changed = Vec::new();
    if want(".gitignore")
        && let Some(t) = crate::gitfiles::ensure(&ws.root, ".gitignore", ignored, dry_run)?
    {
        changed.push((".gitignore".to_string(), t));
    }
    if want(".gitattributes")
        && let Some(t) = crate::gitfiles::ensure(&ws.root, ".gitattributes", |t| crate::gitfiles::with_blocks(t, &attrs, &wiki), dry_run)?
    {
        changed.push((".gitattributes".to_string(), t));
    }
    Ok(changed)
}

// ------------------------------------------------------------------ mirror

/// The per-PC mirror folder (local config `[mirror] path`).
pub fn mirror_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    Ok(crate::local::load(root)?.mirror.and_then(|m| m.path).map(|p| PathBuf::from(crate::perms::expand(&p))))
}

/// Copy excluded files to the mirror and missing ones back. Never deletes or
/// overwrites: a file that differs on both sides is reported. Files with the
/// same size and time count as the same ([`Seen`]) unless `compare` is set.
pub fn mirror(ws: &Workspace, dry_run: bool, compare: bool) -> Result<Value, String> {
    let r = mirror_now(ws, dry_run, compare);
    if !dry_run {
        note_mirror(&ws.root, &r);
    }
    r
}

const LAST_MIRROR: &str = "mirror-last.json";

/// Note how the last run ended, for `seogo doctor` and `seogo summary`: nobody
/// may be there to see it. Without a mirror on this PC there is nothing to note.
pub(crate) fn note_mirror(root: &Path, r: &Result<Value, String>) {
    let (error, left, differ) = match r {
        Ok(v) if v["compared"].is_null() => return,
        Ok(v) => (v["error"].clone(), v["left_count"].as_u64().unwrap_or(0), v["differ"].as_array().map_or(0, Vec::len)),
        Err(e) => (json!(e), 0, 0),
    };
    let text = json!({"time": crate::util::now_rfc3339(), "error": error, "left": left, "differ": differ}).to_string();
    let _ = crate::txn::local_folder(root, &[], true).and_then(|d| crate::util::replace_file(&d.join(LAST_MIRROR), text.as_bytes()));
}

/// {time, error, left, differ} of the last run, when the mirror is on and this PC has a folder for it.
pub(crate) fn last_mirror(root: &Path) -> Option<Value> {
    let on = load(root).ok()??.resources.mirror.is_some_and(|m| m.enabled) && !matches!(mirror_dir(root), Ok(None));
    on.then(|| std::fs::read(crate::txn::local_dir(root).join(LAST_MIRROR)).ok()).flatten().and_then(|t| serde_json::from_slice(&t).ok())
}

fn mirror_now(ws: &Workspace, dry_run: bool, compare: bool) -> Result<Value, String> {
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
    mirror_in(ws, &setup, &dir, dry_run, compare)
}

/// `seogo mirror --private yes|no`.
pub fn allow_private_mirror(ws: &Workspace, yes: bool) -> Result<Value, String> {
    crate::private::allow_mirror(ws, yes)
}

/// [`mirror`] with this folder.
pub fn mirror_in(ws: &Workspace, setup: &Setup, dir: &Path, dry_run: bool, compare: bool) -> Result<Value, String> {
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    if !dry_run {
        crate::moves::settle_mirror(&ws.root, &*ws.config()?, dir);
    }
    let behind = crate::moves::left_behind(&ws.root, &*ws.config()?);
    let mut up = Vec::new();
    let mut down = Vec::new();
    let mut differ = Vec::new();
    // a write that was answered meanwhile, and saved after this, decides what its file says
    let waiting = ws.unsaved();
    let waits = |rel: &str| crate::files::waits(&waiting, rel).is_some();
    // private memory needs a word of its own, whatever the rules say
    let cfg = ws.config()?;
    let places = crate::private::places(&cfg);
    let private = |rel: &str| places.iter().any(|p| crate::private::below(p, rel));
    let local: Vec<(String, String, Option<usize>)> =
        classify(ws, setup).into_iter().filter(|(rel, st, _)| st == "exclude" && !waits(rel) && !private(rel)).collect();
    let mut seen = Seen::load(&ws.root, dir);
    let mut compared = 0;
    // files that could not be read or copied, e.g. open in another program:
    // the others go on
    let mut left: Vec<Value> = Vec::new();
    let mut leave = |rel: &str, e: String, seen: &mut Seen| {
        left.push(json!({"path": rel, "why": e}));
        seen.keep(rel);
        // nothing works any more when the drive is gone
        if dir.is_dir() { Ok(()) } else { Err(format!("mirror folder {} is not reachable any more", crate::util::display_path(dir))) }
    };
    let mut gone = None;
    for (rel, _, _) in &local {
        let src = ws.root.join(rel);
        let dst = dir.join(rel);
        let one = || -> Result<Pair, String> {
            if !dst.exists() {
                return if dry_run { Ok(Pair::Missing(None)) } else { copy_new(&src, &dst).map(|s| Pair::Missing(Some(s))) };
            }
            let now = stamps(&src, &dst).ok_or("its size and time cannot be read")?;
            if !compare && let Some(same) = seen.known(rel, now) {
                return Ok(Pair::Both { same, read: false, stamps: Some(now) });
            }
            // another size is another content
            let read = now.0.0 == now.1.0;
            let hash = |p: &Path| crate::txn::sha256_file(p, u64::MAX).map(|(h, _)| h);
            let same = read && hash(&src)? == hash(&dst)?;
            // (not when one of them was changed while it was read)
            Ok(Pair::Both { same, read, stamps: (stamps(&src, &dst) == Some(now)).then_some(now) })
        };
        match one() {
            Ok(Pair::Missing(s)) => {
                up.push(rel.clone());
                seen.note(rel, true, s);
            }
            Ok(Pair::Both { same, read, stamps }) => {
                compared += usize::from(read);
                seen.note(rel, same, stamps);
                if !same {
                    differ.push(rel.clone());
                }
            }
            Err(e) => {
                if let Err(e) = leave(rel, e, &mut seen) {
                    gone = Some(e);
                    break;
                }
            }
        }
    }
    let protected = crate::write::protected_paths(ws, &cfg);
    let (there, half) = if gone.is_none() { walk(dir, &[]) } else { Default::default() };
    let cleared =
        if dry_run || gone.is_some() { 0 } else { clear_half_copies(&ws.root, dir, half, there.iter().chain(local.iter().map(|(rel, ..)| rel)), &mut seen) };
    for rel in there {
        let size = std::fs::metadata(dir.join(&rel)).map(|m| m.len()).unwrap_or(0);
        if rules.store_of(&rel, size).0 != "exclude" || ws.root.join(&rel).exists() || waits(&rel) || private(&rel) {
            continue;
        }
        // (its folder has another name by now, and the new place was not free)
        if crate::txn::protected(&rel, &protected).is_some() || behind.iter().any(|b| crate::config::in_folder(&rel, b)) {
            continue;
        }
        let copied = crate::txn::safe_path(&ws.root, &rel).and_then(|dst| if dry_run { Ok(None) } else { copy_new(&dir.join(&rel), &dst).map(Some) });
        match copied {
            Ok(s) => {
                seen.note(&rel, true, s.map(|(there, here)| (here, there)));
                down.push(rel);
            }
            Err(e) => {
                if let Err(e) = leave(&rel, e, &mut seen) {
                    gone = Some(e);
                    break;
                }
            }
        }
    }
    let n = left.len();
    let mut errors: Vec<String> = Vec::new();
    if n > 0 {
        errors.push(format!("{n} file(s) could not be copied or compared; the next run tries them again"));
        left.truncate(MOST_LEFT);
    }
    if let Some(e) = gone {
        seen.keep_all();
        errors.push(e);
    }
    if !dry_run && let Err(e) = seen.save(&ws.root) {
        errors.push(format!("what was compared could not be noted, so the next run reads it again: {e}"));
    }
    let mut v = json!({"enabled": true, "dry_run": dry_run, "to_mirror": up, "from_mirror": down, "differ": differ, "compared": compared});
    if n > 0 {
        v["left"] = json!(left);
        v["left_count"] = json!(n);
    }
    match crate::private::mirror(ws, dir, dry_run) {
        Ok(None) => {}
        Ok(Some(p)) => v["private"] = p,
        Err(e) => errors.push(format!("private memory: {e}")),
    }
    if cleared > 0 {
        v["half_copies_deleted"] = json!(cleared);
    }
    if !errors.is_empty() {
        v["error"] = json!(errors.join("; "));
    }
    Ok(v)
}

/// Delete what copies left behind that were cut off, on both sides: names that
/// [`copy_new`] made, a day after this PC first saw them, when they have not
/// grown. Another PC may be copying to the mirror right now, and neither the
/// time of such a file (a copy gets that of its source) nor the clock of a
/// network drive says since when.
fn clear_half_copies<'a>(root: &Path, dir: &Path, there: Vec<String>, files: impl Iterator<Item = &'a String>, seen: &mut Seen) -> usize {
    const DAY: i64 = 86_400;
    // here only next to the files that are copied
    let folders: std::collections::BTreeSet<&str> = files.map(|f| f.rsplit_once('/').map_or("", |(dir, _)| dir)).collect();
    let names = |folder: &&str| -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else { return Vec::new() };
        let files = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()));
        files.map(|e| crate::util::rel(root, &e.path())).collect()
    };
    let here = folders.iter().flat_map(names).map(|rel| ("here", root.join(&rel), rel));
    let there = there.into_iter().map(|rel| ("mirror", dir.join(&rel), rel));
    let now = crate::util::now_secs();
    let mut deleted = 0;
    for (side, path, rel) in here.chain(there).filter(|(.., rel)| is_half_copy(rel.rsplit('/').next().unwrap_or(rel))) {
        let Ok(size) = std::fs::symlink_metadata(&path).map(|m| m.len()) else { continue };
        let key = format!("{side}/{rel}");
        let first = seen.half_before.get(&key).filter(|(_, before)| *before == size).map_or(now, |(first, _)| (*first).min(now));
        if now - first >= DAY && std::fs::remove_file(&path).is_ok() {
            deleted += 1;
        } else {
            seen.half.insert(key, (first, size));
        }
    }
    deleted
}

/// Most files that [`mirror`] names with why they were left.
const MOST_LEFT: usize = 20;

/// What a file is on both sides, by [`mirror`].
enum Pair {
    /// Only here; copied, with the size and time of both.
    Missing(Option<(Stamp, Stamp)>),
    /// `read`: both were read. `stamps`: None when one changed meanwhile.
    Both { same: bool, read: bool, stamps: Option<(Stamp, Stamp)> },
}

/// Size and time (ms since 1970) of a file.
type Stamp = (u64, i64);

fn stamp(m: &std::fs::Metadata) -> Option<Stamp> {
    let ms = |d: Duration| d.as_millis() as i64;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(ms).unwrap_or_else(|e| -ms(e.duration()))))
}

fn stamps(a: &Path, b: &Path) -> Option<(Stamp, Stamp)> {
    let of = |p: &Path| std::fs::metadata(p).ok().as_ref().and_then(stamp);
    Some((of(a)?, of(b)?))
}

/// Network drives and FAT keep times in steps of up to two seconds.
const SAME_TIME_MS: i64 = 2000;

/// What was found out about pairs of files when they were last read or copied,
/// with the size and time of both: thousands of photos are not read again in
/// every sync, also where the mirror gives its files times of its own.
#[derive(Default)]
struct Seen {
    mirror: String,
    before: std::collections::HashMap<String, (Stamp, Stamp)>,
    now: std::collections::BTreeMap<String, (Stamp, Stamp)>,
    /// The same for pairs with different content: they are named in every run
    /// until somebody changes one of them.
    differed: std::collections::HashMap<String, (Stamp, Stamp)>,
    differ: std::collections::BTreeMap<String, (Stamp, Stamp)>,
    /// Half copies: when this PC first saw them (seconds since 1970), and their size.
    half_before: std::collections::HashMap<String, (i64, u64)>,
    half: std::collections::HashMap<String, (i64, u64)>,
}

impl Seen {
    const FILE: &str = "mirror-seen.json";

    fn load(root: &Path, mirror: &Path) -> Seen {
        let mirror = crate::util::display_path(mirror);
        let path = crate::txn::local_folder(root, &[], false).map(|d| d.join(Self::FILE));
        let v: Value = path.ok().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        if v["mirror"] != mirror.as_str() {
            return Seen { mirror, ..Default::default() };
        }
        let list = |name: &str| serde_json::from_value(v[name].clone()).unwrap_or_default();
        let half_before = serde_json::from_value(v["half"].clone()).unwrap_or_default();
        Seen { before: list("files"), differed: list("differ"), half_before, mirror, ..Default::default() }
    }

    /// Whether the two have the same content, if that is known without reading.
    fn known(&self, rel: &str, now: (Stamp, Stamp)) -> Option<bool> {
        match (self.before.get(rel), self.differed.get(rel)) {
            (Some(s), _) => (*s == now).then_some(true),
            (_, Some(s)) => (*s == now).then_some(false),
            // never seen: the time is what a copy keeps
            (None, None) => (now.0.0 == now.1.0 && (now.0.1 - now.1.1).abs() <= SAME_TIME_MS).then_some(true),
        }
    }

    fn note(&mut self, rel: &str, same: bool, stamps: Option<(Stamp, Stamp)>) {
        let list = if same { &mut self.now } else { &mut self.differ };
        list.extend(stamps.map(|s| (rel.to_string(), s)));
    }

    /// Not looked at this time: what was known stays known.
    fn keep(&mut self, rel: &str) {
        self.now.extend(self.before.get(rel).map(|s| (rel.to_string(), *s)));
        self.differ.extend(self.differed.get(rel).map(|s| (rel.to_string(), *s)));
    }

    /// The same for all that were not looked at.
    fn keep_all(&mut self) {
        self.half = std::mem::take(&mut self.half_before);
        let all: Vec<String> = self.before.keys().chain(self.differed.keys()).cloned().collect();
        for rel in all.iter().filter(|r| !self.now.contains_key(*r) && !self.differ.contains_key(*r)).collect::<Vec<_>>() {
            self.keep(rel);
        }
    }

    fn save(self, root: &Path) -> Result<(), String> {
        let text = json!({"mirror": self.mirror, "files": self.now, "differ": self.differ, "half": self.half}).to_string();
        crate::util::replace_file(&crate::txn::local_folder(root, &[], true)?.join(Self::FILE), text.as_bytes())
    }
}

/// Copy `src` to `dst`, where nothing is yet, with its time. For a file that is
/// not in git the copy may be the only one there is, so it gets its name only
/// when it is whole, on the disk, and of a file that nobody changed meanwhile.
/// Gives the size and time of both.
fn copy_new(src: &Path, dst: &Path) -> Result<(Stamp, Stamp), String> {
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", crate::util::display_path(p));
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(|e| at(d, e))?;
    }
    // a name of its own: two PCs may copy the same file to one mirror
    let name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dst.with_file_name(format!(".{name}.{}.seogo-tmp", &crate::util::random_hex()[..8]));
    let copy = || {
        let of = || std::fs::metadata(src).and_then(|m| Ok((m.len(), m.modified()?, stamp(&m)))).map_err(|e| at(src, e));
        let before = of()?;
        let bytes = std::fs::copy(src, &tmp).map_err(|e| at(src, e))?;
        crate::txn::fault::run("mirror_copied");
        if of()? != before || bytes != before.0 {
            return Err("it was changed while it was copied".to_string());
        }
        // (a read-only file has a read-only copy, which cannot be opened to write)
        let mode = std::fs::metadata(&tmp).map_err(|e| at(&tmp, e))?.permissions();
        let read_only = mode.readonly();
        if read_only {
            writable(&tmp, &mode).map_err(|e| at(&tmp, e))?;
        }
        let f = std::fs::File::options().write(true).open(&tmp).map_err(|e| at(&tmp, e))?;
        // the time is only a help for the next comparison
        let _ = f.set_modified(before.1);
        f.sync_all().map_err(|e| at(&tmp, e))?;
        drop(f);
        if read_only {
            let _ = std::fs::set_permissions(&tmp, mode);
        }
        if std::fs::symlink_metadata(dst).is_ok() {
            return Err("somebody else put it there meanwhile".to_string());
        }
        std::fs::rename(&tmp, dst).map_err(|e| at(dst, e))?;
        let there = std::fs::metadata(dst).ok().as_ref().and_then(stamp);
        before.2.zip(there).ok_or_else(|| "its size and time cannot be read".to_string())
    };
    copy().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Let the owner write to a copy.
fn writable(p: &Path, mode: &std::fs::Permissions) -> std::io::Result<()> {
    let mut mode = mode.clone();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        mode.set_mode(mode.mode() | 0o200);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    mode.set_readonly(false);
    std::fs::set_permissions(p, mode)
}

// ------------------------------------------------------------------ commands

struct Vars {
    exe: String,
    workspace: String,
    name: String,
    task: String,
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

/// Run argv in the workspace with a time limit.
/// A command may print its arguments, and `{url}` holds the server token: the
/// output is masked, and masked before it is cut.
fn run(root: &Path, argv: &[String], secrets: &[String]) -> Result<(i32, String), Fail> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args).current_dir(root);
    match crate::util::run_command(cmd, CMD_TIMEOUT) {
        Ok(out) => {
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            Ok((out.code.unwrap_or(-1), crate::calllog::scrub(text.trim(), secrets)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Kind::NotInstalled.with(format!("{prog}: not installed on this PC"))),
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
fn autostart(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    if cfg!(windows) {
        let task = WindowsTask { name: &v.task, exe: &v.exe, workspace: &v.workspace, args: &["serve", "--http"], trigger: WindowsTrigger::Logon };
        Some((task.check(), vec![task.install()]))
    } else {
        None
    }
}

/// Start the server now: at the next login it starts by itself.
fn server_action(ws: &Workspace, cfg: &Config, start: &[String], apply: bool, actions: &mut Vec<Value>) {
    let on = match crate::server::running(ws) {
        crate::server::Running::No => crate::service::seen(&ws.root).filter(|s| s.reading()).map(|_| "it is starting: it reads the folder"),
        _ => Some("running"),
    };
    let detail = on.map_or_else(|| format!("start it now: {}", start.join(" ")), String::from);
    act(actions, apply, "server", on.is_none(), detail, &mut || start_server(ws, cfg, start, Default::default()));
}

/// Why the server cannot start here: another program has its port. Looked at
/// before anything is registered, or it would fail again at every login.
fn port_problem(ws: &Workspace, cfg: &Config) -> Option<String> {
    let ours = !matches!(crate::server::running(ws), crate::server::Running::No) || answers(ws, cfg).is_some();
    if ours { None } else { crate::service::port_taken(ws, cfg.server.port) }
}

/// Linux and macOS: the file that starts the server at login. Gives the command
/// that starts it now; None: that is for the person to do.
fn unit_action(ws: &Workspace, v: &Vars, apply: bool, actions: &mut Vec<Value>) -> Option<Vec<String>> {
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
fn health(ws: &Workspace, cfg: &Config) -> Option<Value> {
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

fn os_schedule(v: &Vars) -> Option<(Vec<String>, Vec<Vec<String>>)> {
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

fn item(name: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"check": name, "status": status, "detail": detail.into()})
}

// ------------------------------------------------------------------ command steps
//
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

fn load_state(root: &Path) -> serde_json::Map<String, Value> {
    state_path(root, false)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save_state(root: &Path, state: &serde_json::Map<String, Value>) -> Result<(), String> {
    let p = state_path(root, true)?;
    crate::util::replace_file(&p, serde_json::to_string_pretty(state).unwrap_or_default().as_bytes())
}

/// A step that runs commands: check (exit 0 = already set up), then the
/// install commands when the check fails.
struct CmdStep {
    step: String,
    check: Vec<String>,
    install: Vec<Vec<String>>,
    /// Commands with the real token, used only when they run.
    install_secret: Vec<Vec<String>>,
    optional: bool,
}

impl CmdStep {
    /// Identifies the exact commands (as shown, without secrets).
    fn key(&self) -> String {
        let all: Vec<&Vec<String>> = std::iter::once(&self.check).chain(self.install.iter()).collect();
        format!("{:016x}", crate::util::fnv64(serde_json::to_string(&all).unwrap_or_default().as_bytes()))
    }

    fn shown(&self) -> Vec<String> {
        let mut out = vec![format!("check: {}", self.check.join(" "))];
        out.extend(self.install.iter().map(|a| format!("if the check fails: {}", a.join(" "))));
        out
    }

    /// What this PC recorded for these exact commands: (status, when).
    fn recorded(&self, state: &serde_json::Map<String, Value>) -> Option<(String, String)> {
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
fn fill_secret(step: &mut CmdStep, setup: &Setup, v: &Vars) -> Result<(), String> {
    if let Some(c) = setup.clients.iter().find(|c| format!("client {}", c.name) == step.step) {
        step.install_secret = vec![v.fill(&c.register, true)?];
    } else if step.step == "schedule"
        && let Some(sc) = setup.schedule.as_ref().filter(|s| s.runner == "command")
    {
        step.install_secret = vec![v.fill(&sc.register, true)?];
    }
    Ok(())
}

fn all_cmd_steps(setup: &Setup, v: &Vars) -> Result<Vec<CmdStep>, String> {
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
fn run_step(root: &Path, s: &CmdStep, secrets: &[String]) -> (&'static str, String) {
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

/// `seogo doctor`: look, never change, never run a command from setup.toml. What
/// it runs only looks: git for the storage check, and the OS whether the start at
/// login is there.
/// Status per item: ok, warn, error, info.
pub fn doctor(ws: &Workspace) -> Value {
    doctor_as(ws, None)
}

/// [`doctor`] that also looks at the connections of this PC ([`connect`]).
pub fn doctor_connected(ws: &Workspace, host: &connect::Host) -> Value {
    doctor_as(ws, Some(host))
}

fn doctor_as(ws: &Workspace, host: Option<&connect::Host>) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let cfg = match ws.config() {
        Ok(c) => c,
        Err(e) => return finish_doctor(vec![item("config", "error", e)]),
    };
    let setup = match load(&ws.root) {
        Ok(s) => s,
        Err(e) => return finish_doctor(vec![item("setup", "error", e)]),
    };
    match crate::tools::check(ws) {
        Ok(c) => {
            if c["ok"] == true {
                items.push(item("workspace", "ok", format!("{} nodes, check passes", c["nodes"])));
            } else {
                items.push(item("workspace", "error", format!("check: {}", c["errors"])));
            }
            // two sections with one id: the later one was kept apart under another id
            let dups: Vec<&str> = c["duplicate_ids"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if !dups.is_empty() {
                // (two files with one id say themselves what to do)
                let what = if dups.iter().any(|d| d.contains(" repeats the ")) { "; give each section its own anchor" } else { "" };
                items.push(item("duplicate ids", "warn", format!("{}{what}", dups.join("; "))));
            }
            for w in c["large_bundles"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("bundle size", "warn", w));
            }
            for w in c["large_members"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("member size", "warn", w));
            }
            for w in c["missing_docs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("missing documents", "warn", w));
            }
            for w in c["unlisted_rules"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("unlisted rules", "warn", w));
            }
            if let Some(w) = c["lost_memories"].as_str() {
                items.push(item("memory owners", "warn", w));
            }
            if let Some(w) = c["long_instructions"].as_str() {
                items.push(item("instructions", "warn", w));
            }
        }
        Err(e) => items.push(item("workspace", "error", e)),
    }
    if let Some(w) = crate::private::no_copy(ws, &cfg) {
        items.push(item("private memory", "warn", w));
    } else if let Some(w) = crate::private::not_here(ws, &cfg) {
        items.push(item("private memory", "info", w));
    }
    if let Some(w) = crate::persona::undecided(&cfg) {
        items.push(item("persona", "warn", w));
    }
    if let Ok(s) = ws.snapshot()
        && let Some(w) = crate::persona::no_basics(&s.cfg, &s.graph)
    {
        items.push(item("persona basics", "info", w));
    }
    if let Ok(s) = ws.snapshot()
        && let Some((status, w)) = crate::persona::keeper_problem(&s.cfg, &s.graph)
    {
        items.push(item("keeper", status, w));
    }
    if let Some(w) = crate::persona::guessed(&cfg) {
        items.push(item("persona", "info", w));
    }
    items.push(call_log_item(crate::calllog::default_dir().as_deref()));
    items.extend(server_items(&cfg));
    // (beside a server that runs, a second one that ended is no news)
    if matches!(crate::server::running(ws), crate::server::Running::No)
        && let Some((status, detail)) = crate::service::doctor_item(&ws.root)
    {
        items.push(item("server start", status, detail));
    }
    // a journal left by an interrupted write or a failed rollback: only one
    // seogo will not act on needs a person
    let protected = ws.config().map(|c| crate::write::protected_paths(ws, &c)).unwrap_or_default();
    for (d, status) in crate::txn::leftover_status(&ws.root, &protected) {
        use crate::txn::Leftover;
        items.push(match status {
            Leftover::CleanupPending => item("writes", "info", format!("{d}: a finished write left its journal folder; the next write removes it")),
            Leftover::Recoverable => item(
                "writes",
                "warn",
                format!("{d}: an interrupted write; the next write or server start rolls it back by itself, once no other program has its files open"),
            ),
            Leftover::NeedsPerson(why) => item(
                "writes",
                "error",
                format!(
                    "{d}: {why}; {}. Compare the backups (0, 1, ... in journal order) with the current files, restore what you need, then delete the folder",
                    crate::txn::BLOCKED
                ),
            ),
        });
    }
    outage_items(ws, &cfg, &mut items);
    if let Some((status, detail)) = crate::pcs::doctor_item(&ws.root, setup.as_ref().and_then(|s| s.min_seogo.as_deref())) {
        items.push(item("other PCs", status, detail));
    }
    items.extend(crate::receive::doctor(ws).into_iter().map(|(name, status, detail)| item(name, status, detail)));
    // agent instructions: the [agents] file, else an AGENTS.md that is there
    let (agents_file, managed) = match setup.as_ref().and_then(|s| s.agents.as_ref()) {
        Some(a) => (a.file.clone(), true),
        None => (crate::agents::DEFAULT_FILE.to_string(), false),
    };
    items.extend(crate::agents::doctor_items(&ws.root, &agents_file, managed, &crate::server::Seogo::tool_names()));
    // sqlite memory held in a server's memory: what is not in the file yet
    if let Some(m) = &cfg.memory
        && m.backend == "sqlite"
        && let Ok(path) = crate::txn::safe_path(&ws.root, m.path.trim_end_matches('/'))
    {
        for (status, msg) in crate::memory::sqlite_mem::doctor_items(&path) {
            items.push(item("memory sync", status, msg));
        }
        export_items(ws, &cfg, m, &mut items);
    }
    if let Some(host) = host {
        items.extend(connect::doctor_items(ws, &cfg, host));
        items.extend(crate::panel::install::doctor(ws, host));
    }
    let Some(setup) = setup else {
        items.push(item("setup", "info", format!("no {SETUP_FILE}; only the workspace was checked")));
        return finish_doctor(items);
    };
    let have = crate::util::version();
    if let Some(min) = &setup.min_seogo {
        items.push(match older_than(min) {
            Some(why) => item("version", "error", why),
            None => item("version", "ok", format!("seogo {have}, workspace needs {min} or newer")),
        });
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
            items.push(coded(item(&format!("room {r}"), "error", "not in [[permissions.rooms]]"), "room_unknown"));
        } else if have_rooms.values().any(|x| x == r) {
            items.push(coded(item(&format!("room {r}"), "ok", "token present on this PC"), "room_token"));
        } else {
            items.push(coded(item(&format!("room {r}"), "warn", "no token on this PC; `seogo setup --apply` creates it"), "room_token"));
        }
    }
    let v = Vars::of(ws, &cfg, &setup);
    if setup.server.autostart && autostart(&v).is_none() {
        let mut now = Vec::new();
        items.push(match crate::service::registered(&v.task) {
            Some(f) => {
                unit_action(ws, &v, false, &mut now);
                let f = crate::util::display_path(&f);
                if now.first().is_some_and(|a| a["status"] == "would") {
                    item(
                        "autostart",
                        "warn",
                        format!("{f} is there, but it is not started at login; `seogo doctor --fix` or `seogo setup --apply` turns it on"),
                    )
                } else {
                    item("autostart", "ok", format!("registered: {f}"))
                }
            }
            None => item("autostart", "info", "not registered on this PC; `seogo setup` shows what it would do, `seogo setup --apply` does it"),
        });
    }
    let state = load_state(&ws.root);
    match all_cmd_steps(&setup, &v) {
        Ok(steps) => {
            for s in steps {
                let i = match s.recorded(&state) {
                    Some((st, at)) if s.step == "autostart" && matches!(st.as_str(), "ok" | "done") && !is_there(ws, &s) => item(
                        "autostart",
                        "warn",
                        format!("set up on this PC {at}, but the task is not there any more; `seogo doctor --fix` or `seogo setup --apply` makes it again"),
                    ),
                    Some((st, at)) if st == "ok" || st == "done" => item(&s.step, "ok", format!("set up (recorded on this PC {at}; not re-run)")),
                    Some((st, at)) if st == "skipped" => item(&s.step, "info", format!("skipped on {at}: not installed on this PC")),
                    _ if s.optional => item(&s.step, "info", "not confirmed on this PC; `seogo setup` shows the commands, `seogo setup --apply` runs them"),
                    _ => item(&s.step, "warn", "not confirmed on this PC; `seogo setup` shows the commands, `seogo setup --apply` runs them"),
                };
                items.push(if s.step.starts_with("client ") { coded(i, "client") } else { i });
            }
        }
        Err(e) => items.push(item("commands", "error", e)),
    }
    // the rest is said by the item before
    let at_login = items.iter().any(|i| i["check"] == "autostart" && i["status"] == "ok");
    if at_login && server_is(ws) == Ok(ServerIs::Off) {
        let why = port_problem(ws, &cfg).unwrap_or_else(|| "it is registered to start at login; `seogo doctor --fix` starts it now".into());
        items.push(item("server off", "warn", format!("no server of this folder runs: {why}")));
    }
    if let Some(sc) = &setup.schedule {
        match sc.runner.as_str() {
            "server" => items.push(server_schedule(&cfg, sc)),
            "os" if os_schedule(&v).is_none() => items.push(item("schedule", "info", "use the templates in adapters/os-scheduler for this OS")),
            "command" => {
                if let (Some(host), Ok(argv)) = (host, v.fill(&sc.register, false)) {
                    items.extend(connect::job_of_settings(&argv, host));
                }
            }
            _ => {}
        }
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

/// Days after which a change that is not committed or pushed is a warning: a
/// daily run would have taken it twice.
const BACKUP_DAYS: i64 = 2;

/// What is only on this PC: changes of seogo that are not committed, and
/// commits that are not pushed, each with the age of the oldest. The remote is
/// not asked. Without git or an upstream branch there is nothing to say.
fn backup_items(ws: &Workspace, items: &mut Vec<Value>) {
    let git = |args: &[&str]| crate::git::git(&ws.root, args);
    if git(&["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        return;
    }
    match crate::commit::uncommitted(ws) {
        Ok(u) if u.files.is_empty() => {
            let mut i = waits("uncommitted", 0, None, u.note.as_deref().unwrap_or("every change of seogo is committed"));
            if u.note.is_some() {
                i["status"] = json!("info");
            }
            items.push(i);
        }
        Ok(crate::commit::Uncommitted { files, note, .. }) => {
            let oldest = files.values().flatten().filter_map(|t| crate::util::rfc3339_secs(t)).min();
            let names = files.keys().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if files.len() > 5 { ", ..." } else { "" };
            let n = files.len();
            let note = note.map_or(String::new(), |n| format!("; {n}"));
            items.push(waits(
                "uncommitted",
                n,
                oldest,
                &format!("{n} file(s) changed by seogo are not committed: {names}{more}; `seogo commit` commits them{note}"),
            ));
        }
        Err(e) => items.push(item("uncommitted", "warn", format!("could not be found out: {e}"))),
    }
    items.push(match crate::commit::last_failure(&ws.root) {
        None => item("commit failed", "ok", "the last commit of seogo did not fail"),
        Some(f) => {
            let text = |k: &str| crate::util::value_str(&f[k]);
            let times = if f["count"].as_u64().unwrap_or(1) > 1 { format!(", {} times since {}", text("count"), text("first")) } else { String::new() };
            item("commit failed", "warn", format!("the last commit of seogo failed ({}{times}): {}", text("last"), text("error")))
        }
    });
    items.push(match crate::commit::left_locks(&ws.root) {
        Ok(l) if !l.of_git.is_empty() => {
            let names = l.of_git.iter().map(|p| crate::util::display_path(p)).collect::<Vec<_>>().join(", ");
            item(
                "git locks",
                "warn",
                format!("left by a git that was ended? Nobody can commit while they are there: {names}. seogo does not touch them. When no git is running, look at `git status`. If it shows changes that nobody made: stop the seogo servers of this workspace, delete the locks, put those files back, start the servers again. If not: delete them"),
            )
        }
        Ok(l) if l.own > 0 => item(
            "git locks",
            "info",
            format!("{} file(s) commit-index* of a commit that was ended are in .seogo/local; they stop nothing, and a commit removes them after a day", l.own),
        ),
        Ok(_) => item("git locks", "ok", "no lock of git was left"),
        Err(e) => item("git locks", "warn", format!("could not be found out: {e}")),
    });
    let Ok(up) = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]) else { return };
    let seen = format!("as {up} was at the last fetch or push; the remote was not asked");
    // the author's date: a rebase makes every commit new
    match git(&["log", "--format=%at", "@{u}..HEAD"]) {
        Ok(t) => {
            let at: Vec<i64> = t.lines().filter_map(|l| l.trim().parse().ok()).collect();
            let what = match at.len() {
                0 => format!("every commit is pushed ({seen})"),
                n => format!("{n} commit(s) are not pushed ({seen}); `seogo sync --push` pushes them"),
            };
            items.push(waits("unpushed", at.len(), at.iter().min().copied(), &what));
        }
        Err(e) => items.push(item("unpushed", "warn", format!("could not be found out: {e}"))),
    }
    match crate::held::between(&ws.root, "@{u}", "HEAD") {
        Ok(v) => items.extend(v.iter().map(|(c, what)| item("held commit", "warn", crate::held::advice(c, what)))),
        Err(e) => items.push(item("held commit", "warn", format!("could not be found out: {e}"))),
    }
}

/// An item about `n` things that wait, the oldest since `oldest` (seconds since 1970).
fn waits(name: &str, n: usize, oldest: Option<i64>, detail: &str) -> Value {
    let age = oldest.map(|t| (crate::util::now_secs() - t).max(0));
    let status = match age {
        _ if n == 0 => "ok",
        Some(a) if a >= BACKUP_DAYS * 86_400 => "warn",
        _ => "info",
    };
    let old = age.map_or(String::new(), |a| match a {
        172_800.. => format!("; the oldest is {} days old", a / 86_400),
        7200.. => format!("; the oldest is {} hours old", a / 3600),
        _ => format!("; the oldest is {} minutes old", a / 60),
    });
    let mut v = item(name, status, format!("{detail}{old}"));
    v["count"] = json!(n);
    if let Some(a) = age {
        v["oldest_seconds"] = json!(a);
    }
    v
}

/// What a slow or stuck server left behind: memory entries waiting in the
/// pending queue, files `seogo commit` keeps leaving out, and calls clients
/// reported as timed out or failed (last 7 days).
fn outage_items(ws: &Workspace, cfg: &Config, items: &mut Vec<Value>) {
    items.extend(crate::saver::doctor_items(&ws.root).into_iter().map(|(status, detail)| item("answered writes", status, detail)));
    if cfg.memory.is_some() {
        let p = crate::pending::list(&ws.root);
        let n = p["pending"].as_u64().unwrap_or(0);
        let tried = p["items"].as_array().map_or(0, |a| a.iter().filter(|i| i["attempts"].as_u64().unwrap_or(0) > 0).count());
        items.push(match (n, tried) {
            (0, _) => item("pending memory", "ok", "no memory entries waiting"),
            (n, 0) => item(
                "pending memory",
                "warn",
                format!("{n} entr(ies) waiting in .seogo/local/pending/; `seogo memory pending --apply` or the next server start writes them"),
            ),
            (n, t) => item(
                "pending memory",
                "warn",
                format!("{n} entr(ies) waiting in .seogo/local/pending/, {t} failed again when applied; `seogo memory pending` shows the errors"),
            ),
        });
    }
    let mut skipped = crate::commit::commit_skipped(&ws.root);
    let all = skipped.len();
    skipped.retain(|_, v| v["why"] != crate::commit::KEPT_OUT);
    // left out on purpose: nobody has to commit or revert anything
    if skipped.len() < all
        && let Ok(s) = ws.snapshot()
    {
        let texts = crate::ingit::problems(&s, ws);
        if !texts.is_empty() {
            items.push(item(
                "kept out of git",
                "warn",
                format!("{}. If they belong in git, set `local_only = false` for their kind in seogo.toml", texts.join(". ")),
            ));
        }
    }
    if skipped.is_empty() {
        items.push(item("commit skipped", "ok", "the last commit left no file out"));
    } else {
        let last = skipped.values().filter_map(|v| v["last"].as_str()).max().unwrap_or("").chars().take(10).collect::<String>();
        let list: Vec<String> = skipped.iter().take(10).map(|(p, v)| format!("{p} ({})", v["why"].as_str().unwrap_or(""))).collect();
        items.push(item(
            "commit skipped",
            "warn",
            format!(
                "{} file(s) left out of commits, last on {last}: {}{}; commit or revert the other change, then `seogo commit`",
                skipped.len(),
                list.join(", "),
                if skipped.len() > 10 { ", ..." } else { "" }
            ),
        ));
    }
    backup_items(ws, items);
    let Some(dir) = crate::calllog::default_dir() else {
        items.push(item("incidents", "info", "the call log is off (SEOGO_LOG=off), so are incidents"));
        return;
    };
    let since = crate::incident::days_ago(7);
    let inc = crate::incident::recent(&dir, &ws.root, &since);
    if inc.is_empty() {
        items.push(item("incidents", "ok", "no client-reported timeouts or errors in the last 7 days"));
    } else {
        let timeouts = inc.iter().filter(|v| v["kind"] == "timeout").count();
        let last = inc.iter().filter_map(|v| v["ts"].as_str()).max().unwrap_or("");
        items.push(item(
            "incidents",
            "info",
            format!(
                "{} client-reported in the last 7 days ({timeouts} timeout(s), {} error(s)), last {last}; see {}",
                inc.len(),
                inc.len() - timeouts,
                crate::util::display_path(&dir)
            ),
        ));
    }
}

/// The committed copy of a sqlite memory store: what the next commit adds,
/// conflicts, and anything that keeps it out of git.
fn export_items(ws: &Workspace, cfg: &Config, m: &crate::config::MemoryConfig, items: &mut Vec<Value>) {
    const NAME: &str = "memory export";
    let Some(dir) = m.export_dir() else { return };
    let git = |args: &[&str]| crate::git::git(&ws.root, args);
    let in_git = git(&["rev-parse", "--git-dir"]).is_ok();
    let before = items.len();
    let mut entries = 0;
    match ws.memory().and_then(|s| s.map_or(Ok(None), |s| s.backend.export(true).map(|r| r.zip(s.backend.export_status())))) {
        Ok(Some((r, st))) => {
            entries = r.current.len();
            for c in &st.conflicts {
                items.push(item(
                    NAME,
                    "warn",
                    format!("{} ({}); if that is wrong, update {} with the right text", c.describe(), &c.at[..10.min(c.at.len())], c.id),
                ));
            }
            for p in &r.problems {
                items.push(item(NAME, "warn", format!("{dir}: {p}")));
            }
            for n in &r.notes {
                items.push(item(NAME, "warn", n.clone()));
            }
            if in_git && !r.written.is_empty() {
                items.push(item(
                    NAME,
                    "info",
                    format!("{} entr(ies) are not in {dir}/ yet; `seogo commit` or `seogo sync` writes and commits them", r.written.len()),
                ));
            }
        }
        Ok(None) => {}
        Err(e) => items.push(item(NAME, "error", e)),
    }
    if !in_git {
        return;
    }
    if crate::commit::export_ignored(&ws.root, &dir) {
        items.push(item(
            NAME,
            "warn",
            format!("git ignores {dir}/, so memory is not committed; change the ignore rule (`git check-ignore -v {dir}/x/x.md` shows it)"),
        ));
    }
    if git(&["ls-files", "--", &m.path]).is_ok_and(|o| !o.is_empty()) {
        items.push(item(
            NAME,
            "warn",
            format!("the database {} is tracked by git, which cannot merge it; run `seogo commit`, then `git rm --cached {}` and commit that", m.path, m.path),
        ));
    }
    if items.len() == before {
        items.push(item(NAME, "ok", format!("all {entries} entries are in {dir}/")));
    }
    if let Some(note) = crate::commit::export_auto_included(&ws.root, cfg, &dir) {
        items.push(item(NAME, "info", note));
    }
}

fn server_schedule(cfg: &Config, sc: &ScheduleSetup) -> Value {
    match &cfg.commit.schedule {
        Some(s) if s.enabled && s.at == sc.commit_at => item("schedule", "ok", format!("the HTTP server commits daily at {}, while it runs", sc.commit_at)),
        _ => item("schedule", "warn", format!("set [commit.schedule] enabled = true, at = \"{}\" in the workspace config", sc.commit_at)),
    }
}

fn storage_items(ws: &Workspace, setup: &Setup, items: &mut Vec<Value>) {
    let in_git = crate::git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    let classified = classify(ws, setup);
    if in_git {
        let tracked: std::collections::HashSet<String> =
            crate::git::git_names(&ws.root, &["ls-files", "-z"]).map(|v| v.into_iter().collect()).unwrap_or_default();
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
        if setup.resources.tracking.iter().any(|r| r.store == "lfs") {
            items.push(if lfs_hooked(&ws.root) {
                item("git lfs", "ok", "git lfs hooks are installed in this clone")
            } else {
                item("git lfs", "warn", "rules use lfs; `seogo setup --apply` runs `git lfs install --local` (git-lfs must be installed)")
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
            Ok(Some(d)) if d.is_dir() => {
                let last = last_mirror(&ws.root).unwrap_or_default();
                let mut wrong: Vec<String> = last["error"].as_str().map(|e| format!("it is not complete: {e}")).into_iter().collect();
                if let Some(n) = last["differ"].as_u64().filter(|n| *n > 0) {
                    wrong.push(format!("{n} file(s) differ on the two sides, and none is overwritten: delete the wrong one"));
                }
                let dir = crate::util::display_path(&d);
                if wrong.is_empty() {
                    item("mirror", "ok", dir)
                } else {
                    let time = last["time"].as_str().unwrap_or("?");
                    item("mirror", "warn", format!("{dir}, last run {time}: {}. `seogo mirror` runs it again and names the files", wrong.join("; ")))
                }
            }
            Ok(Some(d)) => item("mirror", "warn", format!("{} is not reachable", crate::util::display_path(&d))),
            Ok(None) => item("mirror", "info", format!("no [mirror] path in {}", crate::util::display_path(&crate::local::path(&ws.root)))),
            Err(e) => item("mirror", "error", e),
        });
    }
}

/// git lfs hooks in this clone (works in worktrees and subfolder workspaces).
fn lfs_hooked(root: &Path) -> bool {
    crate::git::git(root, &["rev-parse", "--git-path", "hooks/pre-push"])
        .map(|p| {
            let p = PathBuf::from(p);
            let p = if p.is_absolute() { p } else { root.join(p) };
            std::fs::read_to_string(p).is_ok_and(|t| t.contains("git lfs") || t.contains("git-lfs"))
        })
        .unwrap_or(false)
}

/// Where this PC logs tool calls and what the last 24 hours show: a warning
/// for server-side failures and for slow or unfinished calls.
pub fn call_log_item(dir: Option<&Path>) -> Value {
    let Some(dir) = dir else { return item("call log", "info", "off (SEOGO_LOG=off)") };
    let r = crate::calllog::recent(dir, 24);
    let mut detail = format!(
        "{}; last 24 h: {} calls, {} failed ({} not caused by the request), {} slow (10 s or more, or unfinished)",
        crate::util::display_path(dir),
        r.calls,
        r.failed,
        r.server_failed,
        r.slow
    );
    if let Some(l) = &r.last {
        detail.push_str(&format!("; newest: {l}"));
    }
    // no call waited on a slow watcher reload, so it is not a slow call; but
    // during a long one reads answered from old files, which is a warning
    if r.slow_applies > 0 {
        detail.push_str(&format!("; {} slow file reloads by the watcher (not calls)", r.slow_applies));
        if let Some(l) = &r.last_apply {
            detail.push_str(&format!(", newest: {l}"));
        }
    }
    if r.long_reloads > 0 {
        detail.push_str(&format!(
            "; {} reload(s) took {} s or more: reads missed outside changes meanwhile (see the `watch` item and the steps in the log)",
            r.long_reloads,
            crate::calllog::LONG_RELOAD_MS / 1000
        ));
    }
    item("call log", if r.server_failed > 0 || r.slow > 0 || r.long_reloads > 0 { "warn" } else { "ok" }, detail)
}

/// What the running HTTP server says of itself (from its /health). Its file
/// watcher: watching or checking every call, changes waiting, the last apply,
/// overflows and errors; a warning when it falls behind or runs at low
/// priority. And whether it cannot answer writes first yet. A stdio
/// server is not asked (its watcher is in the call log).
pub fn server_items(cfg: &crate::config::Config) -> Vec<Value> {
    let port = cfg.server.port;
    let Some(token) = crate::client::read_token(&cfg.server.token_file) else {
        return vec![item("watch", "info", "no server token on this PC; the watcher runs inside `seogo serve`")];
    };
    let health =
        crate::client::get_with_token(port, &token, &format!("/health/{token}"), std::time::Duration::from_millis(300), std::time::Duration::from_secs(10));
    let Ok((200, body)) = health else {
        return vec![item("watch", "info", format!("no server answers on port {port}; a stdio server records its applies in the call log"))];
    };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    let mut items = vec![watch_report(&v)];
    if v["writes"]["state"] == "starting" {
        let why = v["writes"]["last_error"].as_str().unwrap_or_default();
        items.push(item(
            "answered writes",
            "warn",
            format!("the server answers writes only when they are in the files, until it has their log; it goes on trying: {why}"),
        ));
    }
    items
}

/// The `watch` item for a server's /health answer.
pub fn watch_report(v: &Value) -> Value {
    let w = &v["watch"];
    if !w.is_object() {
        return item("watch", "info", "the running server has no file watcher (older seogo)");
    }
    let watching = w["mode"] == "watching";
    let mut detail = format!(
        "{}{}; {} changes waiting; last apply {} ({} ms); {} overflows, {} errors",
        w["mode"].as_str().unwrap_or("?"),
        w["fallback_reason"].as_str().map(|r| format!(" ({r})")).unwrap_or_default(),
        w["pending_changes"].as_u64().unwrap_or(0),
        w["last_apply"].as_str().unwrap_or("never"),
        w["last_apply_ms"].as_f64().unwrap_or(0.0),
        w["overflows"].as_u64().unwrap_or(0),
        w["errors"].as_u64().unwrap_or(0),
    );
    if let Some(e) = w["last_error"].as_str() {
        detail.push_str(&format!("; last error: {e}"));
    }
    let long = crate::calllog::LONG_RELOAD_MS;
    let mut behind = false;
    if let Some(ms) = w["oldest_waiting_ms"].as_u64().filter(|ms| *ms >= 2 * long) {
        detail.push_str(&format!("; a change has waited {} s", ms / 1000));
        behind = true;
    }
    if w["last_apply_ms"].as_f64().is_some_and(|ms| ms >= long as f64) {
        detail.push_str(&format!("; the last apply took {} s or more, and reads miss outside changes until it ends", long / 1000));
        behind = true;
    }
    if v["priority"].as_object().is_some_and(|p| p.values().any(|x| x == "low")) {
        detail.push_str("; the server runs at low priority (SEOGO_PRIORITY=inherit?), so it hardly runs while other programs are busy");
        behind = true;
    }
    let off = w["fallback_reason"].as_str().is_some_and(|r| r.starts_with("turned off"));
    item("watch", if (watching || off) && !behind { "ok" } else { "warn" }, detail)
}

/// The same item with a code of its own, where its name is not the same for every
/// folder and PC. The code stays what it is: programs and the sentences go by it.
fn coded(mut item: Value, code: &str) -> Value {
    item["code"] = json!(code);
    item
}

fn finish_doctor(mut items: Vec<Value>) -> Value {
    for i in items.iter_mut().filter(|i| i["code"].is_null()) {
        i["code"] = json!(crate::mend::code_of(&crate::util::value_str(&i["check"])));
    }
    // whoever reads this knows these four: another word is something to look at, never nothing
    for i in items.iter_mut().filter(|i| !matches!(i["status"].as_str(), Some("ok" | "info" | "warn" | "error"))) {
        i["status"] = json!("warn");
    }
    let ok = !items.iter().any(|i| i["status"] == "error");
    let warnings = items.iter().filter(|i| i["status"] == "warn").count();
    json!({"ok": ok, "warnings": warnings, "items": items})
}

/// Whether what this PC noted as set up is there: somebody may have deleted the
/// task since. The check of the step only looks. One that cannot be asked, or
/// not soon, says nothing against the note.
fn is_there(ws: &Workspace, s: &CmdStep) -> bool {
    let Some((prog, args)) = s.check.split_first() else { return true };
    let mut cmd = std::process::Command::new(prog);
    // with it a task that is not there has another code than a refusal
    cmd.args(args).arg("/HRESULT").current_dir(&ws.root);
    !crate::util::run_command(cmd, LOOK_TIMEOUT).is_ok_and(|out| out.code == Some(NO_SUCH_TASK))
}

/// Longest a look at the tasks of Windows may take: the daily summary waits for it.
const LOOK_TIMEOUT: Duration = Duration::from_secs(10);

/// 0x80070002, the file was not found.
const NO_SUCH_TASK: i32 = -2_147_024_894;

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
        && crate::agents::plan(&ws.root, &a.file)?.new_text.is_some()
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
    let (cfg, setup) = read(ws)?;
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
    if let Some(c) = conn.filter(|c| c.ask.only_receive()) {
        return Ok(answer(ws, receive_action(ws, c.ask, apply)?.into_iter().collect(), apply, recheck, conn));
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
        let what = if n.trim().is_empty() { "the other PCs see only a number".into() } else { format!("the other PCs see this one as {:?}", n.trim()) };
        let detail = format!("{what}, after the next `seogo sync` that sends something. In a public repository everybody sees it");
        act(&mut actions, apply, "PC name", now != n.trim(), detail, &mut || crate::pcs::set_name(&ws.root, n).map(|()| String::new()));
    }
    if let Some(c) = conn {
        actions.extend(receive_action(ws, c.ask, apply)?);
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
                    json!({"step": s.step, "status": "ok", "detail": format!("set up (recorded on this PC {at}; `seogo setup --recheck` checks again)")}),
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
/// The step of `--receive`; None: it was not asked for.
fn receive_action(ws: &Workspace, ask: &connect::Ask, apply: bool) -> Result<Option<Value>, String> {
    let Some(value) = ask.receive.as_deref() else { return Ok(None) };
    let (needed, detail) = crate::receive::step(ws, value)?;
    let mut out = Vec::new();
    act(&mut out, apply, "receive", needed, detail, &mut || crate::receive::set(&ws.root, value));
    Ok(out.pop())
}

fn answer(ws: &Workspace, actions: Vec<Value>, apply: bool, recheck: bool, conn: Option<Connect>) -> Value {
    let failed = actions.iter().any(|a| a["status"] == "failed");
    let code = if apply { None } else { plan_code(&ws.root, actions.iter()) };
    let mut out = json!({"ok": !failed, "applied": apply, "actions": actions});
    if let Some(code) = code {
        let again = format!("{}{}", if recheck { " --recheck" } else { "" }, conn.map(|c| c.plan.options(c.ask)).unwrap_or_default());
        out["plan"] = json!(code);
        out["next"] = json!(format!(
            "nothing has run yet; show the actions marked \"would\" to the person who owns this PC, and only after they agreed run `seogo setup --apply{again} --plan {code}`"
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
    let plan = match crate::agents::plan(&ws.root, file) {
        Ok(p) => p,
        Err(e) => {
            actions.push(json!({"step": file, "status": "failed", "detail": e}));
            return;
        }
    };
    let (status, detail) = match (&plan.new_text, apply) {
        (None, _) => ("ok", plan.summary()),
        (Some(_), false) => ("would", plan.summary()),
        (Some(_), true) => match crate::agents::apply(&ws.root, file) {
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
