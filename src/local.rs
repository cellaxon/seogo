//! Per-PC settings that must never come from the repository.
//!
//! Commands that seogo runs on its own (notification hooks) are read only from
//! a file outside the workspace, so `git pull` can never add a command that
//! this PC executes. The file is
//! `<config dir>/workspaces/<folder name>-<hash>.toml`, where the config dir
//! is `$SEOGO_CONFIG_DIR`, else `%APPDATA%/seogo` on Windows, else
//! `$XDG_CONFIG_HOME/seogo` or `~/.config/seogo`
//! and the hash identifies the workspace folder.

use crate::config::HooksConfig;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub hooks: HooksConfig,
    /// Folder (e.g. a NAS share) that excluded files are mirrored to.
    #[serde(default)]
    pub mirror: Option<MirrorLocal>,
    /// When a server on this PC does background work ([`crate::idle`]).
    #[serde(default)]
    pub idle: Option<IdleLocal>,
    /// How long request numbers are remembered ([`crate::requests`]).
    #[serde(default)]
    pub requests: Option<RequestsLocal>,
    /// Whether the server answers writes before they are in the files ([`crate::saver`]).
    #[serde(default)]
    pub accept: Option<AcceptLocal>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct AcceptLocal {
    /// "sync" (default): the answer comes when the files are written. "async": it
    /// comes when the write is in the accept log; the files follow.
    #[serde(default)]
    pub mode: Option<String>,
    /// Folder of the accept log (default: in the state folder of this PC).
    #[serde(default)]
    pub dir: Option<String>,
    /// Save after this many minutes without a call (default 10).
    #[serde(default)]
    pub quiet_minutes: Option<u64>,
    /// Save at the latest this many minutes after the oldest waiting write (default 30).
    #[serde(default)]
    pub max_delay_minutes: Option<u64>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct RequestsLocal {
    /// Days a `request_id` is remembered (default 7).
    #[serde(default)]
    pub keep_days: Option<u64>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct IdleLocal {
    /// false: no file watcher; check every source on every call.
    #[serde(default)]
    pub watch: Option<bool>,
    /// Run waiting work after this many milliseconds without a call (default 2000).
    #[serde(default)]
    pub quiet_ms: Option<u64>,
    /// Run waiting work at the latest this many milliseconds after it arrived (default 30000).
    #[serde(default)]
    pub max_delay_ms: Option<u64>,
    /// Run every job (for the watcher: a full check) this often while idle, in minutes (default 10).
    #[serde(default)]
    pub full_check_minutes: Option<u64>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct MirrorLocal {
    #[serde(default)]
    pub path: Option<String>,
}

/// A folder that replaces every per-PC location of this process, set by
/// [`isolate_state`].
static STATE_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keep this process away from the PC's real seogo state: the config folder
/// (per-workspace local configs, setup records, approvals) becomes `dir`, and
/// the call log `dir/logs`, whatever `SEOGO_CONFIG_DIR`, `SEOGO_LOG_DIR`,
/// `SEOGO_LOG` or the OS defaults say. For tests, which run in parallel
/// threads and must not change the environment; the first call wins and
/// later calls return that folder.
pub fn isolate_state(dir: PathBuf) -> PathBuf {
    STATE_OVERRIDE.get_or_init(|| dir).clone()
}

/// The folder set by [`isolate_state`], if any.
pub fn state_override() -> Option<&'static Path> {
    STATE_OVERRIDE.get().map(PathBuf::as_path)
}

/// Per-user seogo config folder.
pub fn config_dir() -> PathBuf {
    if let Some(d) = state_override() {
        return d.to_path_buf();
    }
    std::env::var("SEOGO_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(crate::perms::expand("%APPDATA%/seogo")))
}

/// This workspace's local config file (it may not exist).
pub fn path(root: &Path) -> PathBuf {
    workspace_file(root, "toml")
}

/// A per-PC file of this workspace in the config folder:
/// `<config dir>/workspaces/<folder name>-<hash>.<ext>`. Two workspaces never
/// share one, even with the same folder name.
pub fn workspace_file(root: &Path, ext: &str) -> PathBuf {
    let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let key = crate::util::display_path(&canon);
    let key = if cfg!(windows) { key.to_lowercase() } else { key };
    let name = canon.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "workspace".into());
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    config_dir().join("workspaces").join(format!("{name}-{}.{ext}", &crate::txn::sha256(key.as_bytes())[..12]))
}

/// Load the local config; a missing file is an empty config.
pub fn load(root: &Path) -> Result<LocalConfig, String> {
    let p = path(root);
    match std::fs::read_to_string(&p) {
        Ok(t) => {
            let c: LocalConfig = toml::from_str(&t).map_err(|e| crate::setup::unreadable(root, &crate::util::display_path(&p), &e))?;
            if c.schema_version == Some(0) {
                return Err(format!("{}: schema_version must be 1 or more", crate::util::display_path(&p)));
            }
            if c.schema_version.is_some_and(|v| v > 1) {
                let e = format!(
                    "{}: schema_version {} is newer than this seogo understands (1); upgrade seogo",
                    crate::util::display_path(&p),
                    c.schema_version.unwrap_or(0)
                );
                return Err(crate::setup::refused(root, e));
            }
            Ok(c)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalConfig::default()),
        Err(e) => Err(format!("{}: {e}", crate::util::display_path(&p))),
    }
}
