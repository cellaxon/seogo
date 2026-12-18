//! Per-PC settings that must never come from the repository.
//!
//! Commands that seogo runs on its own (notification hooks) are read only from
//! a file outside the workspace, so `git pull` can never add a command that
//! this PC executes. The file is
//! `<config dir>/workspaces/<folder name>-<hash>.toml`, where the config dir
//! is `$SEOGO_CONFIG_DIR` or `%APPDATA%/seogo` (`~/.config/seogo` elsewhere)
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
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct MirrorLocal {
    #[serde(default)]
    pub path: Option<String>,
}

/// Per-user seogo config folder.
pub fn config_dir() -> PathBuf {
    std::env::var("SEOGO_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(crate::perms::expand("%APPDATA%/seogo")))
}

/// This workspace's local config file (it may not exist).
pub fn path(root: &Path) -> PathBuf {
    let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let key = crate::util::display_path(&canon);
    let key = if cfg!(windows) { key.to_lowercase() } else { key };
    let name = canon.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "workspace".into());
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    config_dir().join("workspaces").join(format!("{name}-{}.toml", &crate::txn::sha256(key.as_bytes())[..12]))
}

/// Load the local config; a missing file is an empty config.
pub fn load(root: &Path) -> Result<LocalConfig, String> {
    let p = path(root);
    match std::fs::read_to_string(&p) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", crate::util::display_path(&p))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LocalConfig::default()),
        Err(e) => Err(format!("{}: {e}", crate::util::display_path(&p))),
    }
}
