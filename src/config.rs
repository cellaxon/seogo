//! Configuration file model (`seogo.toml`).
//!
//! Everything that is specific to one workspace (folder layout, file names,
//! node types, relations, roster rules, bundles) lives in the configuration.
//! The code only knows generic concepts.

use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

/// The `seogo.toml` format this build reads.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Format version of this file. seogo refuses files newer than it knows.
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub types: Vec<TypeDef>,
    #[serde(default)]
    pub relations: Vec<RelationDef>,
    #[serde(default)]
    pub bundles: Vec<BundleDef>,
    pub memory: Option<MemoryConfig>,
    /// Small lookup tables usable in templates as `{map.NAME[field]}`.
    #[serde(default)]
    pub maps: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub write: WriteConfig,
    #[serde(default)]
    pub resources: Option<ResourcesConfig>,
    #[serde(default)]
    pub wiki: Option<WikiConfig>,
    #[serde(default)]
    pub files: Option<FilesConfig>,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub commit: CommitConfig,
    #[serde(default)]
    pub hooks: HooksConfig,
    #[serde(default)]
    pub persona: PersonaConfig,
}

/// Workspaces with people: agents answer as one of them ([`crate::persona`]).
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct PersonaConfig {
    /// false: no rule in the server instructions, no card, no `prepare`.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Node types that are people. Empty: the bundle members that own memories.
    #[serde(default)]
    pub types: Vec<String>,
    /// Fields that say in a few words who somebody is, in this order.
    #[serde(default = "default_basics")]
    pub basics: Vec<String>,
    /// Replaces the rule in the server instructions. `{bundles}` is filled in.
    #[serde(default)]
    pub rule: Option<String>,
    /// Replaces the lines of the card (not its heading). `{room}`,
    /// `{speakers}` and `{next}` are filled in.
    #[serde(default)]
    pub card: Option<String>,
    /// The id of the person who answers questions about the workspace and
    /// changes it for the user. The rooms whose case has `keeper` say so.
    #[serde(default)]
    pub keeper: Option<String>,
}

fn default_basics() -> Vec<String> {
    ["role", "language", "voice"].map(String::from).to_vec()
}

/// `Default` for a table whose fields have serde defaults: the same values as
/// an empty table in seogo.toml (a derived `Default` would leave them empty).
macro_rules! default_from_empty_table {
    ($t:ty) => {
        impl Default for $t {
            fn default() -> Self {
                toml::from_str("").expect(concat!(stringify!($t), " has a default for every field"))
            }
        }
    };
}
default_from_empty_table!(Permissions);
default_from_empty_table!(WriteConfig);
default_from_empty_table!(ImportConfig);
default_from_empty_table!(PersonaConfig);

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Role used when a request carries no client token (stdio, or the shared URL token).
    #[serde(default = "default_reader")]
    pub default_role: String,
    #[serde(default)]
    pub roles: Vec<RoleDef>,
    /// Rooms (or other callers) that may elevate their role with a room token.
    #[serde(default)]
    pub rooms: Vec<RoomGrant>,
    /// File (outside the workspace) mapping room tokens to room names:
    /// one `token = "room"` line per room (TOML). Default: a file of this
    /// workspace only, `<config dir>/workspaces/<folder>-<hash>.rooms.toml`.
    #[serde(default)]
    pub room_tokens_file: Option<String>,
    /// Write tools must name the calling room.
    #[serde(default)]
    pub require_room: bool,
    /// Operations that need an explicit confirmation token from a dry run:
    /// a write tool's name or `tool:variant` (e.g. "node_update:replace",
    /// "node_end", "node_end:purge", "resource_delete:purge"; see `perms::GATES`).
    #[serde(default)]
    pub confirm: Vec<String>,
    /// How `confirm` operations are approved: "terminal" (default; a person
    /// runs `seogo approve <code>`) or "code" (resending the dry-run code is
    /// enough; for setups without a terminal).
    #[serde(default = "default_approval")]
    pub approval: String,
}

fn default_approval() -> String {
    "terminal".into()
}

fn default_reader() -> String {
    "reader".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RoleDef {
    pub name: String,
    /// Tool groups: read, memory, persona, resource, wiki, workspace.
    pub groups: Vec<String>,
    /// Node types this role may write (persona tools). Empty = all writable types.
    #[serde(default)]
    pub types: Vec<String>,
}

impl RoleDef {
    /// Whether this role may write with the tools of a group, where that is about a type: nodes of it.
    pub fn may_write(&self, group: &str, node_type: Option<&str>) -> bool {
        self.groups.iter().any(|g| g == group) && node_type.is_none_or(|t| self.types.is_empty() || self.types.iter().any(|x| x == t))
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RoomGrant {
    pub room: String,
    pub role: String,
    /// Tool groups this room may use without its token (with the default role).
    /// Empty (default): every write from this room needs the token.
    #[serde(default)]
    pub token_optional: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct WriteConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_audit")]
    pub audit_log: String,
    /// type -> docs that write tools may change.
    #[serde(default)]
    pub docs: std::collections::BTreeMap<String, Vec<String>>,
    /// type -> templates (doc name -> template path) used on create.
    #[serde(default)]
    pub templates: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// Types whose nodes may be purged (really deleted).
    #[serde(default)]
    pub purge: Vec<String>,
    /// Messages returned after writes to a type (e.g. "regenerate the index").
    #[serde(default)]
    pub notices: std::collections::BTreeMap<String, String>,
    /// Extra workspace-relative paths that write tools never change (whole
    /// segments). `.git`, `.seogo` and `seogo.toml` are always protected.
    #[serde(default)]
    pub protected: Vec<String>,
}

fn default_audit() -> String {
    ".seogo/local/audit.jsonl".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResourcesConfig {
    /// Append-only registry (JSONL), workspace-relative.
    pub registry: String,
    #[serde(default)]
    pub kinds: Vec<ResourceKind>,
    #[serde(default = "default_res_type")]
    pub node_type: String,
    /// Folders outside the workspace that `copy` resources may read from.
    /// Empty (default) = sources must be inside the workspace. Symlinks are never followed.
    #[serde(default)]
    pub import_roots: Vec<String>,
    /// Largest file a `copy` resource may import (bytes, default 100 MiB).
    #[serde(default = "default_max_bytes")]
    pub max_bytes: u64,
    /// Lists of files that something else keeps ([`crate::catalog`]).
    #[serde(default)]
    pub catalogs: Vec<Catalog>,
}

/// A JSON file that lists files, e.g. an index of photos.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    /// The `kind` that `resource_list` takes for it.
    pub name: String,
    /// The JSON file, workspace-relative.
    pub file: String,
    /// Where its entries are, e.g. "people[].photos[]".
    pub items: String,
    /// Field with the path of the file (absolute or workspace-relative). All
    /// fields may also be those of an object around the entry.
    #[serde(default = "default_catalog_path")]
    pub path: String,
    /// Field with the node id of the owner; random picks take turns over the owners.
    #[serde(default)]
    pub owner: Option<String>,
    /// Field with the text that belongs under the file.
    #[serde(default)]
    pub label: Option<String>,
    /// Other fields an answer shows and `where` takes.
    #[serde(default)]
    pub fields: Vec<String>,
    /// Fields whose values have a second name: field -> key of the table
    /// {value: name} at the top of the JSON file.
    #[serde(default)]
    pub names: std::collections::BTreeMap<String, String>,
}

fn default_catalog_path() -> String {
    "path".into()
}

fn default_max_bytes() -> u64 {
    100 * 1024 * 1024
}

fn default_res_type() -> String {
    "resource".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ResourceKind {
    pub name: String,
    /// "link" (register an existing file) or "copy" (copy into `store`).
    #[serde(default = "default_link")]
    pub mode: String,
    /// Destination template for copies, e.g. "people/{_name}/files/{file}".
    #[serde(default)]
    pub store: Option<String>,
    #[serde(default)]
    pub owner_types: Vec<String>,
    /// true: the files stay out of git; false: they belong in it; None: nobody
    /// said ([`crate::ingit`] tells when git does something else).
    #[serde(default)]
    pub local_only: Option<bool>,
    /// An owner has one of these at a time, e.g. a portrait: a new one archives
    /// the one before.
    #[serde(default)]
    pub single: bool,
    /// Values that are kept with each file, e.g. the scene of a photo.
    #[serde(default)]
    pub fields: Vec<String>,
    /// Fields of the owner that `where` takes and an answer shows.
    #[serde(default)]
    pub owner_fields: Vec<String>,
    /// What the guide for the pictures of people uses it for: one of
    /// [`Self::USES`]. Without it the name says so.
    #[serde(default, rename = "use")]
    pub used_for: Option<String>,
}

impl ResourceKind {
    /// Values of `use`.
    pub const USES: &[&str] = &["portrait", "reference", "photo"];

    /// The name of the kind for expressions, and of its field. (No value of `use`: a seogo before 0.7.0
    /// could not read the settings with it.)
    pub const EXPRESSION: &str = "expression";

    /// Whether the kind can do this: an owner has one portrait, the other
    /// photos stay where they are, and an expression says which it is.
    fn fits(&self, what: &str) -> bool {
        self.single == (what == "portrait")
            && (what != "photo" || self.mode == "link")
            && (what != Self::EXPRESSION || (self.mode == "copy" && self.fields.iter().any(|f| f == Self::EXPRESSION)))
    }

    /// Whether an owner has one file at a time, or one for each expression.
    pub(crate) fn one_each(&self) -> bool {
        self.single || self.is_for(Self::EXPRESSION)
    }

    /// Which of these a file with these values is: there is one active file for each. None: there may
    /// be any number.
    pub(crate) fn place(&self, values: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
        if self.single {
            return Some(String::new());
        }
        let name = values.get(Self::EXPRESSION).filter(|_| self.is_for(Self::EXPRESSION))?;
        Some(crate::faces::expression(name.as_str()?).ok()?.to_lowercase())
    }

    /// Whether this is the kind for `what`, by its `use` or else its name.
    pub fn is_for(&self, what: &str) -> bool {
        self.used_for.as_deref().unwrap_or(&self.name) == what && self.fits(what)
    }

    /// What the registry itself says of a file. The values of `fields` lie next
    /// to these, so a name that seogo adds later begins with `_`, which no field
    /// may: it can never be one that somebody uses already.
    pub const OWN: &[&str] = &[
        "id",
        "op",
        "date",
        "recorded",
        "registered",
        "status",
        "reason",
        "owner",
        "owner_type",
        "kind",
        "path",
        "sha256",
        "bytes",
        "mime",
        "mode",
        "description",
        "absolute_path",
        "exists",
        "note",
    ];

    fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for f in self.fields.iter().chain(&self.owner_fields) {
            let what = format!("resources.kinds {:?}: the field {f:?}", self.name);
            if f.is_empty() || f.starts_with('_') || Self::OWN.contains(&f.as_str()) {
                return Err(format!("{what} is a name that seogo uses itself; choose another"));
            }
            if !seen.insert(f) {
                return Err(format!("{what} is named twice in fields and owner_fields"));
            }
        }
        if let Some(what) = &self.used_for {
            let kind = format!("resources.kinds {:?}: use = {what:?}", self.name);
            if !Self::USES.contains(&what.as_str()) {
                return Err(format!("{kind} is not one of: {}", Self::USES.join(", ")));
            }
            if !self.fits(what) {
                let needs = match what.as_str() {
                    "portrait" => "single = true",
                    "photo" => "mode = \"link\" and not `single`",
                    _ => "a kind without `single`",
                };
                return Err(format!("{kind} needs {needs}"));
            }
        }
        if self.single && self.mode == "copy" && !self.store.as_ref().is_some_and(|s| s.contains("{file}")) {
            return Err(format!("resources.kinds {:?}: with `single` the `store` needs {{file}}, so that every file gets a name of its own", self.name));
        }
        Ok(())
    }
}

fn default_link() -> String {
    "link".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct WikiConfig {
    /// Globs of wiki pages.
    pub pages: Patterns,
    /// Folder for new pages (slug.md). None = pages cannot be created.
    #[serde(default)]
    pub page_dir: Option<String>,
    /// Folder for ingested raw sources. None = ingest disabled.
    #[serde(default)]
    pub raw_dir: Option<String>,
    /// Generated index page. None = not maintained.
    #[serde(default)]
    pub index: Option<String>,
    /// Append-only log page. None = not maintained.
    #[serde(default)]
    pub log: Option<String>,
    #[serde(default = "default_true")]
    pub read_only: bool,
    /// Pages older than this many days (by frontmatter `updated` or file mtime) are stale.
    #[serde(default = "default_stale")]
    pub stale_days: u64,
    /// Node type used for pages.
    #[serde(default = "default_page_type")]
    pub node_type: String,
    /// Pages that are entry points (never reported as orphans).
    #[serde(default)]
    pub roots: Vec<String>,
    /// Lint for unsourced numbers: lines with digits and no link/footnote.
    #[serde(default = "default_true")]
    pub lint_unsourced: bool,
    /// Per-folder rules (`[[wiki.areas]]`). A page follows the area with the
    /// longest `path` that contains it; keys an area leaves out come from
    /// `[wiki]`. Pages outside every area follow `[wiki]`.
    #[serde(default)]
    pub areas: Vec<WikiArea>,
}

/// One `[[wiki.areas]]` entry: rules for the pages under a folder.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct WikiArea {
    /// Workspace-relative folder, e.g. `"decisions"` or `"wiki/business"`.
    pub path: String,
    /// Default: `[wiki] read_only`.
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Folder for pages created in this area (`wiki_page_create` with
    /// `area`). Default: the area's `path`. Must be inside `path`.
    #[serde(default)]
    pub page_dir: Option<String>,
    /// Default: `[wiki] lint_unsourced`.
    #[serde(default)]
    pub lint_unsourced: Option<bool>,
    /// Default: `[wiki] stale_days`.
    #[serde(default)]
    pub stale_days: Option<u64>,
}

/// The rules that apply to one wiki path (its area, else `[wiki]`).
#[derive(Debug, Clone, PartialEq)]
pub struct WikiRules {
    /// The area's path; None = the path is in no area.
    pub area: Option<String>,
    pub read_only: bool,
    pub page_dir: Option<String>,
    pub lint_unsourced: bool,
    pub stale_days: u64,
}

impl WikiConfig {
    /// The area a workspace-relative path is in (longest folder match).
    pub fn area_of(&self, path: &str) -> Option<&WikiArea> {
        self.areas.iter().filter(|a| in_folder(path, &a.path)).max_by_key(|a| a.path.len())
    }

    /// The rules for a path: its area's keys, then `[wiki]`'s.
    pub fn rules(&self, path: &str) -> WikiRules {
        match self.area_of(path) {
            Some(a) => WikiRules {
                area: Some(a.path.clone()),
                read_only: a.read_only.unwrap_or(self.read_only),
                page_dir: Some(a.page_dir.clone().unwrap_or_else(|| a.path.clone())),
                lint_unsourced: a.lint_unsourced.unwrap_or(self.lint_unsourced),
                stale_days: a.stale_days.unwrap_or(self.stale_days),
            },
            None => WikiRules {
                area: None,
                read_only: self.read_only,
                page_dir: self.page_dir.clone(),
                lint_unsourced: self.lint_unsourced,
                stale_days: self.stale_days,
            },
        }
    }

    /// Whether any part of the wiki takes writes.
    pub fn any_writable(&self) -> bool {
        !self.read_only || self.areas.iter().any(|a| !a.read_only.unwrap_or(self.read_only))
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for a in &self.areas {
            check_rel_dir(&format!("wiki.areas path {:?}", a.path), &a.path)?;
            if !seen.insert(a.path.as_str()) {
                return Err(format!("wiki.areas: duplicate path {:?}", a.path));
            }
            if let Some(d) = &a.page_dir {
                check_rel_dir(&format!("wiki.areas page_dir {d:?}"), d)?;
                if !in_folder(d, &a.path) {
                    return Err(format!("wiki.areas: page_dir {d:?} is not inside the area's path {:?}", a.path));
                }
            }
        }
        Ok(())
    }
}

/// `path` is `dir` or inside it (whole path segments).
pub fn in_folder(path: &str, dir: &str) -> bool {
    path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// A workspace-relative folder written plainly: `a/b`, no `.`/`..`, no
/// leading or trailing slash, no backslash, drive or glob characters.
pub fn check_rel_dir(what: &str, d: &str) -> Result<(), String> {
    let bad = d.is_empty() || d.contains(['\\', '*', '?', '[', ']', ':']) || d.split('/').any(|s| s.is_empty() || s == "." || s == "..");
    if bad { Err(format!("{what}: use a plain relative folder like \"wiki/business\" (no leading or trailing /, no . or .., no glob)")) } else { Ok(()) }
}

fn default_stale() -> u64 {
    365
}
fn default_page_type() -> String {
    "page".into()
}

fn default_max_file_mb() -> u64 {
    2
}

/// Folders agents may read files from by path ([`crate::files`]).
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct FilesConfig {
    /// Open folders, workspace-relative. Empty (default) = no file tool. They
    /// go before `settings.exclude`: a root may lie in a folder named there.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Folders inside the roots that stay closed.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// `file_find` does not look into larger files (MiB).
    #[serde(default = "default_max_file_mb")]
    pub max_file_mb: u64,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_port")]
    pub port: u16,
    /// Token file; `%APPDATA%`, `$HOME`-style variables are expanded (`%APPDATA%`
    /// is `$XDG_CONFIG_HOME` or `~/.config` on Linux and macOS). Default: a
    /// file of this workspace only, `<config dir>/workspaces/<folder>-<hash>.token`
    /// (filled in when the workspace is opened).
    #[serde(default = "default_token_file")]
    pub token_file: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig { port: default_port(), token_file: default_token_file() }
    }
}

fn default_port() -> u16 {
    47821
}
fn default_token_file() -> String {
    String::new()
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct CommitConfig {
    /// Lines appended to the commit message (e.g. co-author trailers).
    #[serde(default)]
    pub trailer: Vec<String>,
    /// Paths (globs) that `seogo commit` may commit.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Built-in daily commit run by the HTTP server (off unless set and enabled).
    #[serde(default)]
    pub schedule: Option<CommitSchedule>,
}

/// Notification commands (argv) run by the HTTP server. Read only from the
/// per-PC local config (see `local`); a `[hooks]` table in the repository
/// config is ignored with a warning.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct HooksConfig {
    /// After a scheduled commit; result JSON in SEOGO_COMMIT_RESULT.
    #[serde(default)]
    pub on_commit: Vec<String>,
    /// After any successful write tool; summary JSON in SEOGO_CHANGE.
    #[serde(default)]
    pub on_change: Vec<String>,
    /// When an answered write was kept aside; summary JSON in SEOGO_CONFLICT.
    #[serde(default)]
    pub on_conflict: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CommitSchedule {
    #[serde(default)]
    pub enabled: bool,
    /// Local time "HH:MM".
    pub at: String,
    /// Time zone as a UTC offset; defaults to settings.utc_offset_hours.
    #[serde(default)]
    pub utc_offset_hours: Option<i32>,
    /// A run missed by more than this many minutes (server was down) is skipped.
    #[serde(default = "default_window")]
    pub window_minutes: u32,
}

fn default_window() -> u32 {
    120
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Offset used to compute "today" (event logs reject future-dated events).
    #[serde(default)]
    pub utc_offset_hours: i32,
    /// Directory names never walked.
    #[serde(default = "default_exclude")]
    pub exclude: Vec<String>,
    /// Extra regexes for text that must never be stored (e.g. the word for
    /// "password" in your language). Built-in patterns cover common keys.
    #[serde(default)]
    pub secret_patterns: Vec<String>,
    /// Use the built-in secret patterns (keys, tokens, card numbers). Turn
    /// off only when they refuse ordinary text you need to store.
    #[serde(default = "default_true")]
    pub secret_builtin: bool,
    /// Paths no store may live in (folders owned by other tools).
    #[serde(default)]
    pub protected_paths: Vec<String>,
    /// Max characters of a search snippet.
    #[serde(default = "default_snippet")]
    pub snippet_chars: usize,
    /// Text shown to the client as server instructions.
    #[serde(default)]
    pub instructions: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            utc_offset_hours: 0,
            exclude: default_exclude(),
            secret_patterns: Vec::new(),
            secret_builtin: true,
            protected_paths: Vec::new(),
            snippet_chars: default_snippet(),
            instructions: String::new(),
        }
    }
}

fn default_exclude() -> Vec<String> {
    // .seogo holds seogo's own state and setup, never workspace content
    vec![".git".into(), ".seogo".into(), "target".into(), "node_modules".into()]
}
fn default_snippet() -> usize {
    240
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TypeDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub sources: Vec<SourceDef>,
    /// Label template, e.g. "{tag}". Default "{id}".
    #[serde(default)]
    pub label: Option<String>,
    /// Fields whose values are aliases for lookup.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Regex used to split alias values into extra alias parts.
    #[serde(default)]
    pub alias_split: Option<String>,
    #[serde(default)]
    pub derive: Vec<DeriveDef>,
    #[serde(default)]
    pub checks: Vec<CheckDef>,
    /// Every node must be produced by every source (e.g. record + folder).
    #[serde(default)]
    pub require_all_sources: bool,
    /// Docs returned by `get` when the caller does not ask for specific docs.
    #[serde(default)]
    pub default_docs: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceDef {
    /// One node per matching file. Markdown frontmatter, TOML, YAML and JSON
    /// documents become fields; the file text becomes the doc `doc`.
    Files {
        pattern: Patterns,
        #[serde(default)]
        id: IdRule,
        #[serde(default = "default_body")]
        doc: String,
        #[serde(default)]
        extract: Vec<ExtractDef>,
    },
    /// One node per matching directory; listed files become docs.
    Dirs {
        pattern: Patterns,
        #[serde(default)]
        id: IdRule,
        #[serde(default)]
        docs: Vec<String>,
        /// Extra docs (globs relative to the directory), e.g. "memory/*.md".
        #[serde(default)]
        detail: Vec<String>,
        /// Fields read from docs with a regex.
        #[serde(default)]
        extract: Vec<ExtractDef>,
    },
    /// One node per record in a JSONL / JSON / TOML / YAML file.
    Records {
        path: String,
        /// Field name, or a template such as "{scope}:{season}".
        key: String,
        /// JSON pointer to the array of records (not used for JSONL).
        #[serde(default)]
        pointer: Option<String>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
    },
    /// Records written in the config itself.
    Inline {
        #[serde(default = "default_id")]
        key: String,
        records: Vec<Value>,
    },
    /// One node per heading section of a Markdown file.
    Sections {
        path: String,
        /// Heading levels that start a section (default [2]).
        #[serde(default = "default_levels")]
        levels: Vec<usize>,
        /// Ids of sections with an anchor that no bundle shows on purpose
        /// (`check` does not name them).
        #[serde(default)]
        not_in_bundles: Vec<String>,
    },
    /// Append-only event log (JSONL). Events are replayed in order.
    Events(Box<EventsDef>),
}

fn default_body() -> String {
    "body".into()
}
fn default_levels() -> Vec<usize> {
    vec![2]
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EventsDef {
    pub path: String,
    pub key: String,
    #[serde(default = "default_op")]
    pub op: String,
    /// Field holding the effective date (YYYY-MM-DD). Replay sorts by it (then
    /// by `recorded`, `event_id` and line), so lines may be out of order.
    #[serde(default)]
    pub order: Option<String>,
    /// Reject events dated after today.
    #[serde(default)]
    pub no_future: bool,
    #[serde(default)]
    pub create: Vec<String>,
    #[serde(default)]
    pub update: Vec<String>,
    #[serde(default)]
    pub end: Vec<String>,
    #[serde(default)]
    pub reopen: Vec<String>,
    /// Ops that put an active node to sleep (status = dormant_value).
    #[serde(default)]
    pub suspend: Vec<String>,
    /// Ops that wake a dormant node.
    #[serde(default)]
    pub resume: Vec<String>,
    #[serde(default = "default_dormant")]
    pub dormant_value: String,
    /// How write tools append events.
    #[serde(default)]
    pub write: Option<EventWrite>,
    /// Ops that do not touch nodes (they are only validated as objects).
    #[serde(default)]
    pub skip: Vec<String>,
    #[serde(default = "default_status_field")]
    pub status_field: String,
    #[serde(default = "default_active")]
    pub active_value: String,
    #[serde(default = "default_ended")]
    pub ended_value: String,
    /// A field set to this value is removed together with `<field>_*` fields.
    #[serde(default)]
    pub clear_value: Option<String>,
    /// Event fields that are not copied onto the node.
    #[serde(default)]
    pub exclude_fields: Vec<String>,
    /// Field holding a unique event id (ULID), written by seogo. Events with
    /// the same effective date replay in (recorded time, event id) order, so
    /// lines merged from several PCs give the same result everywhere.
    #[serde(default)]
    pub event_id: Option<String>,
    /// Field holding the time seogo recorded the event (RFC 3339, UTC).
    #[serde(default)]
    pub recorded: Option<String>,
}

fn default_op() -> String {
    "op".into()
}
fn default_status_field() -> String {
    "status".into()
}
fn default_active() -> String {
    "active".into()
}
fn default_ended() -> String {
    "ended".into()
}
fn default_dormant() -> String {
    "dormant".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct EventWrite {
    pub create: String,
    pub update: String,
    pub end: String,
    pub reopen: String,
    #[serde(default)]
    pub suspend: Option<String>,
    #[serde(default)]
    pub resume: Option<String>,
    /// New ids are zero-padded numbers: max existing + 1.
    #[serde(default)]
    pub id_width: Option<usize>,
    /// Folder field and template for new nodes, e.g. ("folder", "{id}-{slug}").
    #[serde(default)]
    pub folder_field: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    /// Parent directory of new folders (workspace-relative).
    #[serde(default)]
    pub folder_root: Option<String>,
    /// Fields required on create.
    #[serde(default)]
    pub required: Vec<String>,
    /// Field schema for write tools. When present, only these fields (and
    /// `reason`) are accepted, and each value is checked against its spec.
    #[serde(default)]
    pub fields: std::collections::BTreeMap<String, FieldSpec>,
}

/// One writable event field.
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct FieldSpec {
    /// string (default), bool, integer or date (YYYY-MM-DD).
    #[serde(rename = "type", default)]
    pub kind: FieldKind,
    /// The value is a list; the type and the limits below are those of each
    /// item. A write gives the whole list.
    #[serde(default)]
    pub list: bool,
    /// Allowed values (strings compare as written).
    #[serde(default)]
    pub values: Vec<String>,
    /// Regex a string value must match.
    #[serde(default)]
    pub pattern: Option<String>,
    /// Maximum length in characters (default 500).
    #[serde(default)]
    pub max_len: Option<usize>,
}

#[derive(Debug, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    String,
    Bool,
    Integer,
    Date,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum Patterns {
    One(String),
    Many(Vec<String>),
}

impl Patterns {
    pub fn list(&self) -> Vec<String> {
        match self {
            Patterns::One(s) => vec![s.clone()],
            Patterns::Many(v) => v.clone(),
        }
    }
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct IdRule {
    /// "name" (file or folder name, default), "stem", or "path".
    #[serde(default)]
    pub from: Option<String>,
    /// Regex; capture group 1 (or the whole match) becomes the id.
    #[serde(default)]
    pub pattern: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ExtractDef {
    pub field: String,
    /// Doc to read (dirs sources); files sources read their own text.
    #[serde(default)]
    pub doc: Option<String>,
    /// Multi-line regex applied to the file text; group 1 is the value.
    pub pattern: String,
    /// Collect every match into an array.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct DeriveDef {
    pub field: String,
    pub from: String,
    pub pattern: String,
    /// Replacement with `$1` style groups.
    pub replace: String,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckDef {
    /// Field must match the regex (or the rendered `template` regex) for
    /// every node selected by `where`.
    Pattern {
        field: String,
        #[serde(default)]
        pattern: String,
        #[serde(default)]
        template: Option<String>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
    },
    /// Field values must be unique among nodes selected by `where`.
    Unique {
        field: String,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
    },
    /// For each distinct `group` value among nodes selected by `scope`,
    /// exactly `count` of them must also match `where`.
    CountPerGroup {
        group: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
        count: usize,
    },
    /// All listed fields must be equal.
    EqualFields {
        fields: Vec<String>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
    },
    /// Files (relative to the node folder `_path`) must exist.
    RequireFiles {
        files: Vec<String>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
    },
    /// Warn when a doc grows beyond a size.
    DocSize {
        doc: String,
        #[serde(default)]
        max_lines: Option<usize>,
        #[serde(default)]
        max_bytes: Option<usize>,
        #[serde(default, rename = "where")]
        filter: Option<Value>,
        /// Report as a warning instead of failing the load.
        #[serde(default)]
        warn: bool,
    },
}

#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelationDef {
    /// from.field value(s) point at the `to` node whose `target_field` equals them.
    Field {
        name: String,
        from: String,
        to: String,
        field: String,
        #[serde(default = "default_id")]
        target_field: String,
        #[serde(default)]
        from_where: Option<Value>,
        #[serde(default)]
        to_where: Option<Value>,
    },
    /// Nodes sharing the same `field` value.
    SameField {
        name: String,
        from: String,
        to: String,
        field: String,
        #[serde(default)]
        from_where: Option<Value>,
        #[serde(default)]
        to_where: Option<Value>,
    },
    /// Rows of Markdown tables in a doc of the `from` node.
    Table(TableRelation),
    /// Markdown links `[text](relative/path)` from docs of the `from` node.
    Links {
        name: String,
        from: String,
        to: String,
        #[serde(default)]
        doc: Option<String>,
    },
    /// The nearest ancestor folder that is a `to` node.
    Parent { name: String, from: String, to: String },
    /// Every filtered `from` node to every filtered `to` node.
    Cross {
        name: String,
        from: String,
        to: String,
        #[serde(default)]
        from_where: Option<Value>,
        #[serde(default)]
        to_where: Option<Value>,
    },
}

fn default_id() -> String {
    "id".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TableRelation {
    pub name: String,
    pub from: String,
    pub to: String,
    #[serde(default = "default_body")]
    pub doc: String,
    #[serde(default)]
    pub from_where: Option<Value>,
    #[serde(default)]
    pub to_where: Option<Value>,
    /// Lines starting with any of these prefixes are not data rows.
    #[serde(default = "default_skip_rows")]
    pub skip_rows: Vec<String>,
    /// Cell (0-based) holding the reference.
    #[serde(default)]
    pub cell: usize,
    /// Regex applied to the cell; group 1 is the reference value.
    pub pattern: String,
    #[serde(default = "default_id")]
    pub target_field: String,
    /// Strict mode: every data row must resolve, be unique, have `cells`
    /// cells and a non-empty last cell, and pass `verify`.
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub cells: Option<usize>,
    #[serde(default)]
    pub verify: Vec<CellVerify>,
}

fn default_skip_rows() -> Vec<String> {
    vec!["|---".into(), "| ---".into()]
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CellVerify {
    pub cell: usize,
    /// Templates rendered against the target node; the cell must equal one.
    pub any_of: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct BundleDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Type of the bundle target (e.g. "room").
    pub target: String,
    /// Another bundle rendered after this bundle's rule sections.
    #[serde(default)]
    pub wrap: Option<String>,
    /// `check` and `doctor` warn about a target whose text is larger than
    /// this many bytes (none = never).
    #[serde(default)]
    pub warn_bytes: Option<usize>,
    /// `check` and `doctor` name the members whose docs and memories are
    /// larger than this many bytes (none = never).
    #[serde(default)]
    pub warn_member_bytes: Option<usize>,
    /// "card" (default): with people as members the text starts with a card,
    /// then the target's doc, the rules, the members and long lists. "plain":
    /// rules, target, members, without a card. The bundle that is asked for
    /// decides, not the ones it wraps.
    #[serde(default)]
    pub layout: Option<String>,
    pub cases: Vec<CaseDef>,
}

/// A rule section or member doc a bundle only names: written as `"name"` or
/// as `{ name = "...", about = "..." }`.
#[derive(Debug, Clone)]
pub struct OnDemand {
    pub name: String,
    /// One line that says when to read it (default: the text's first line).
    pub about: Option<String>,
}

impl<'de> Deserialize<'de> for OnDemand {
    // not an untagged enum: its errors would not name the unknown key
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<OnDemand, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            name: String,
            #[serde(default)]
            about: Option<String>,
        }
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = OnDemand;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a name or a table { name, about }")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<OnDemand, E> {
                Ok(OnDemand { name: s.to_string(), about: None })
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, m: A) -> Result<OnDemand, A::Error> {
                let t = Table::deserialize(serde::de::value::MapAccessDeserializer::new(m))?;
                Ok(OnDemand { name: t.name, about: t.about })
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CaseDef {
    /// Filter on the target node; the first matching case is used.
    #[serde(default)]
    pub when: Option<Value>,
    /// Relations followed from the target. "name" = outgoing, "<-name" = incoming.
    #[serde(default)]
    pub members: Vec<String>,
    /// Use every node of this type as candidate members.
    #[serde(default)]
    pub members_all: Option<String>,
    /// Fixed member ids.
    #[serde(default)]
    pub members_ids: Vec<String>,
    /// The target itself is the (only extra) member.
    #[serde(default)]
    pub self_member: bool,
    /// Member node type for `members_ids`.
    #[serde(default)]
    pub members_type: Option<String>,
    /// Section nodes (by id, anchor or heading) prepended to the output of a
    /// bundle that wraps another one (`wrap`).
    #[serde(default)]
    pub rules: Vec<String>,
    /// Section nodes only named after `rules`, with the call that reads them.
    #[serde(default)]
    pub rules_on_demand: Vec<OnDemand>,
    /// Field of the target that names more rules, shown after `rules`.
    #[serde(default)]
    pub rules_from: Option<String>,
    #[serde(default = "default_rule_type")]
    pub rule_type: String,
    /// Filter applied to members.
    #[serde(default)]
    pub member_where: Option<Value>,
    /// Members must be named by the caller (`ids`); otherwise only the
    /// target doc and `pick_docs` are returned.
    #[serde(default)]
    pub pick: bool,
    /// Workspace files shown in pick mode (e.g. a generated directory index).
    #[serde(default)]
    pub pick_docs: Vec<String>,
    #[serde(default = "default_body")]
    pub target_doc: String,
    /// Member docs, in order.
    #[serde(default)]
    pub docs: Vec<String>,
    /// Member docs only named in the member's part, with the call that reads
    /// them. `include` loads them in full.
    #[serde(default)]
    pub docs_on_demand: Vec<OnDemand>,
    /// Docs the caller may add with `include`.
    #[serde(default)]
    pub optional_docs: Vec<String>,
    #[serde(default)]
    pub intro: String,
    #[serde(default = "default_item_heading")]
    pub item_heading: String,
    #[serde(default = "default_doc_heading")]
    pub doc_heading: String,
    #[serde(default)]
    pub footer: String,
    /// Add a member summary table (label, id, docs, details).
    #[serde(default)]
    pub summary: bool,
    /// Fail if a member doc is missing or blank.
    #[serde(default)]
    pub require_docs: bool,
    #[serde(default)]
    pub min_members: usize,
    /// Substring that must appear in the target doc; `{n}` = member count.
    #[serde(default)]
    pub count_pattern: Option<String>,
    /// The member set must equal the set reached through these relations.
    #[serde(default)]
    pub consistent_with: Vec<String>,
    /// Append active memories of each member.
    #[serde(default)]
    pub memories: bool,
    /// Only the latest N of them; `memories_always` do not count.
    #[serde(default)]
    pub recent_memories: Option<usize>,
    /// Memories with one of these tags are always shown.
    #[serde(default)]
    pub memories_always: Option<Vec<String>>,
    /// Memories with one of these tags are only counted.
    #[serde(default)]
    pub memories_on_demand: Vec<String>,
    /// With a card and nobody named: "basic" (default) gives a line about
    /// each member, "full" the texts of all of them.
    #[serde(default)]
    pub people: Option<String>,
    /// With more members than this only those of `lead_where` get a line
    /// (default [`crate::persona::MAX_BASICS`]).
    #[serde(default)]
    pub max_basics: Option<usize>,
    /// For a message that calls nobody: this many members at random speak.
    #[serde(default)]
    pub pick_random: Option<usize>,
    /// The members who lead the room.
    #[serde(default)]
    pub lead_where: Option<Value>,
    /// Field of the target that names who leads it (ids or aliases), in this
    /// order. It wins over `lead_where` when one of them is there to answer.
    #[serde(default)]
    pub lead_from: Option<String>,
    /// The card says who keeps the workspace (`[persona] keeper`).
    #[serde(default)]
    pub keeper: bool,
    /// Replaces the bundle's `warn_bytes` for the targets of this case.
    #[serde(default)]
    pub warn_bytes: Option<usize>,
    /// Replaces the bundle's `warn_member_bytes` for the targets of this case.
    #[serde(default)]
    pub warn_member_bytes: Option<usize>,
}

fn default_rule_type() -> String {
    "rule".into()
}
fn default_item_heading() -> String {
    "# {id}".into()
}
fn default_doc_heading() -> String {
    "## {doc}".into()
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct MemoryConfig {
    /// "markdown" or "sqlite".
    pub backend: String,
    /// Directory (markdown) or database file (sqlite), relative to the workspace.
    pub path: String,
    /// Writes are disabled unless this is explicitly false.
    #[serde(default = "default_true")]
    pub read_only: bool,
    /// Node types that may own memories.
    pub owner_types: Vec<String>,
    /// Node type name used to expose memories in the graph.
    #[serde(default = "default_memory_type")]
    pub node_type: String,
    /// Relation name from a memory to its owner.
    #[serde(default = "default_owner_rel")]
    pub owner_relation: String,
    /// "append": an update archives the old entry and adds a new one.
    /// "replace": the entry text is changed in place.
    #[serde(default = "default_update_mode")]
    pub update_mode: String,
    /// If set, tags must come from this list.
    #[serde(default)]
    pub allowed_tags: Vec<String>,
    #[serde(default = "default_max_chars")]
    pub max_chars: usize,
    #[serde(default = "default_active_heading")]
    pub active_heading: String,
    #[serde(default = "default_archived_heading")]
    pub archived_heading: String,
    #[serde(default)]
    pub import: ImportConfig,
    /// sqlite backend in a server. "idle" (default): the server works on a
    /// copy in memory and writes its changes to the file when idle (the
    /// workspace's idle scheduler, [`crate::idle`]) and at shutdown.
    /// "immediate": every read and write uses the file.
    #[serde(default = "default_sqlite_sync")]
    pub sqlite_sync: String,
}

impl MemoryConfig {
    /// Workspace-relative folder of the entry files `seogo commit` writes for
    /// a sqlite store; None for a Markdown store, whose own files are committed.
    pub fn export_dir(&self) -> Option<String> {
        (self.backend == "sqlite").then(|| crate::memory::export::dir_of(&self.path.replace('\\', "/")))
    }

    /// Git patterns of the database files of a sqlite store (per PC, never
    /// committed).
    pub fn database_patterns(&self) -> Vec<String> {
        if self.backend != "sqlite" {
            return Vec::new();
        }
        let p = self.path.replace('\\', "/");
        let p = p.trim_end_matches('/');
        ["", "-wal", "-shm", "-journal"].iter().map(|s| crate::gitfiles::pattern(&format!("{p}{s}"))).collect()
    }
}

/// How legacy Markdown memory files (bullet entries under `##` sections)
/// are read by `memory import`.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ImportConfig {
    /// Owner docs read by default (e.g. ["MEMORY.md"]).
    #[serde(default)]
    pub docs: Vec<String>,
    /// If an owner has any of these docs, they are read instead of `docs`
    /// (a summary file that was split into detail files).
    #[serde(default)]
    pub split_docs: Vec<String>,
    /// Section heading -> tag.
    #[serde(default)]
    pub sections: std::collections::BTreeMap<String, String>,
    /// Doc name -> tag used when the entry has no mapped section.
    #[serde(default)]
    pub doc_tags: std::collections::BTreeMap<String, String>,
    /// Bullet texts matching any of these regexes are placeholders, not entries.
    #[serde(default)]
    pub skip: Vec<String>,
    /// Regex for a dated bullet; group 1 = date, group 2 = text.
    #[serde(default = "default_dated")]
    pub dated: String,
}

fn default_dated() -> String {
    r"^(\d{4}-\d{2}-\d{2})\s+(.+)$".into()
}

fn default_true() -> bool {
    true
}
fn default_memory_type() -> String {
    "memory".into()
}
fn default_owner_rel() -> String {
    "about".into()
}
fn default_update_mode() -> String {
    "append".into()
}
fn default_sqlite_sync() -> String {
    "idle".into()
}
fn default_max_chars() -> usize {
    500
}
fn default_active_heading() -> String {
    "Active".into()
}
fn default_archived_heading() -> String {
    "Archived".into()
}

/// Why there is no config, and what to do: the workspace may be a folder
/// above or below the one that was named, or there is none yet.
fn no_config(root: &Path, path: &Path) -> String {
    let show = crate::util::display_path;
    let has = |d: &Path| d.join("seogo.toml").is_file();
    if path.parent() != Some(root) || !path.ends_with("seogo.toml") {
        return format!("config {}: there is no such file; correct --config", show(path));
    }
    let mut near: Vec<_> = root.ancestors().skip(1).find(|d| has(d)).map(Path::to_path_buf).into_iter().collect();
    if near.is_empty() {
        near = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| has(d)).collect();
        near.sort();
    }
    let start = format!("config {}: there is no seogo.toml in this folder", show(path));
    let named = "name the workspace with --workspace <folder> or SEOGO_WORKSPACE";
    match near.as_slice() {
        [] => format!("{start}; for a new workspace run `seogo init` there first, for an existing one {named}"),
        list => {
            let more = if list.len() > 3 { format!(" and {} more", list.len() - 3) } else { String::new() };
            let list: Vec<String> = list.iter().take(3).map(|d| show(d)).collect();
            format!("{start}, but there is one in {}{more}; {named} (for a new workspace here run `seogo init`)", list.join(", "))
        }
    }
}

impl Config {
    /// Load the config of the workspace folder it is in.
    pub fn load(path: &Path) -> Result<Config, String> {
        Config::load_for(path.parent().unwrap_or(Path::new("")), path)
    }

    /// Load a config file for the workspace `root` (it may be elsewhere).
    pub fn load_for(root: &Path, path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => no_config(root, path),
            _ => format!("config {}: {e}", path.display()),
        })?;
        let cfg: Config = toml::from_str(&text).map_err(|e| crate::setup::unreadable(root, &format!("config {}", path.display()), &e))?;
        cfg.validate().map_err(|e| crate::setup::refused(root, e))?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        match self.schema_version {
            Some(0) => return Err("schema_version must be 1 or more".into()),
            Some(v) if v > SCHEMA_VERSION => {
                return Err(format!("this config has schema_version {v}; this seogo ({}) knows up to {SCHEMA_VERSION}: upgrade seogo", crate::util::version()));
            }
            _ => {}
        }
        let mut names = std::collections::HashSet::new();
        for t in &self.types {
            if !names.insert(t.name.as_str()) {
                return Err(format!("duplicate type {}", t.name));
            }
            if t.sources.is_empty() {
                return Err(format!("type {} has no sources", t.name));
            }
            for w in t.sources.iter().filter_map(|s| if let SourceDef::Events(e) = s { e.write.as_ref() } else { None }) {
                let in_name = |k: &str| w.folder.as_ref().is_some_and(|f| f.contains(&format!("{{{k}}}")));
                if let Some((k, _)) = w.fields.iter().find(|(k, s)| s.list && in_name(k)) {
                    return Err(format!("type {}: the list {k} cannot be part of `folder`", t.name));
                }
            }
        }
        if let Some(m) = &self.memory {
            if !matches!(m.backend.as_str(), "markdown" | "sqlite") {
                return Err(format!("memory.backend must be markdown or sqlite, got {}", m.backend));
            }
            if !matches!(m.update_mode.as_str(), "append" | "replace") {
                return Err("memory.update_mode must be append or replace".into());
            }
            if !matches!(m.sqlite_sync.as_str(), "idle" | "immediate") {
                return Err(format!("memory.sqlite_sync must be idle or immediate, got {}", m.sqlite_sync));
            }
            if names.contains(m.node_type.as_str()) {
                return Err(format!("memory.node_type {} clashes with a type", m.node_type));
            }
            for o in &m.owner_types {
                if !names.contains(o.as_str()) {
                    return Err(format!("memory.owner_types: unknown type {o}"));
                }
            }
        }
        let known = |n: &str| {
            names.contains(n)
                || self.memory.as_ref().is_some_and(|m| m.node_type == n)
                || self.resources.as_ref().is_some_and(|r| r.node_type == n)
                || self.wiki.as_ref().is_some_and(|w| w.node_type == n)
        };
        if let Some(t) = self.persona.types.iter().find(|t| !names.contains(t.as_str())) {
            return Err(format!("persona.types: unknown type {t}"));
        }
        for r in &self.relations {
            let (f, t) = r.ends();
            if !known(f) || !known(t) {
                return Err(format!("relation {}: unknown type", r.name()));
            }
        }
        if let Some(sc) = &self.commit.schedule {
            crate::schedule::parse_hhmm(&sc.at)?;
        }
        for b in &self.bundles {
            if !known(&b.target) {
                return Err(format!("bundle {}: unknown target type", b.name));
            }
            if b.warn_bytes.iter().chain(b.cases.iter().filter_map(|c| c.warn_bytes.as_ref())).any(|n| *n == 0) {
                return Err(format!("bundle {}: warn_bytes must be more than 0 (leave it out for no warning)", b.name));
            }
            if let Some(l) = b.layout.as_ref().filter(|l| !matches!(l.as_str(), "card" | "plain")) {
                return Err(format!("bundle {}: layout must be card or plain, got {l}", b.name));
            }
            if let Some(p) = b.cases.iter().filter_map(|c| c.people.as_ref()).find(|p| !matches!(p.as_str(), "basic" | "full")) {
                return Err(format!("bundle {}: people must be basic or full, got {p}", b.name));
            }
            if b.warn_member_bytes.iter().chain(b.cases.iter().filter_map(|c| c.warn_member_bytes.as_ref())).any(|n| *n == 0) {
                return Err(format!("bundle {}: warn_member_bytes must be more than 0 (leave it out for no warning)", b.name));
            }
            for c in &b.cases {
                if c.pick_random.is_some_and(|n| !(1..=crate::speaker::MAX_PICK).contains(&n)) {
                    return Err(format!("bundle {}: pick_random is 1 to {}", b.name, crate::speaker::MAX_PICK));
                }
                if c.recent_memories.is_some() && c.memories_always.is_none() {
                    return Err(format!(
                        "bundle {}: recent_memories needs memories_always, the tags of the memories that must never be left out, e.g. [\"decisions\"] ([] when there are none)",
                        b.name
                    ));
                }
                let allowed = self.memory.as_ref().map(|m| m.allowed_tags.as_slice()).unwrap_or_default();
                let mut tags = c.memories_always.iter().flatten().chain(&c.memories_on_demand);
                if let Some(t) = tags.find(|t| !allowed.is_empty() && !allowed.contains(t)) {
                    return Err(format!("bundle {}: {t:?} is not in memory.allowed_tags", b.name));
                }
                // read only when the room is large: a mistake would show up late
                crate::filter::Filter::parse(c.lead_where.as_ref()).map_err(|e| format!("bundle {}: lead_where: {e}", b.name))?;
                for (key, full, named) in [("rules", &c.rules, &c.rules_on_demand), ("docs", &c.docs, &c.docs_on_demand)] {
                    if let Some(x) = named.iter().find(|x| full.contains(&x.name)) {
                        return Err(format!("bundle {}: {:?} is in both {key} and {key}_on_demand", b.name, x.name));
                    }
                }
            }
        }
        let all: Vec<&str> = self
            .types
            .iter()
            .map(|t| t.name.as_str())
            .chain(self.memory.as_ref().map(|m| m.node_type.as_str()))
            .chain(self.resources.as_ref().map(|r| r.node_type.as_str()))
            .chain(self.wiki.as_ref().map(|w| w.node_type.as_str()))
            .collect();
        if let Some(w) = &self.wiki {
            w.validate()?;
        }
        if let Some(r) = &self.resources {
            for (i, k) in r.kinds.iter().enumerate() {
                k.validate()?;
                let shared = |o: &ResourceKind| k.owner_types.is_empty() || o.owner_types.is_empty() || k.owner_types.iter().any(|t| o.owner_types.contains(t));
                if let Some(o) = r.kinds[..i].iter().find(|o| k.used_for.is_some() && o.used_for == k.used_for && shared(o)) {
                    return Err(format!("resources.kinds {:?} and {:?} have the same `use`; only one of them can", o.name, k.name));
                }
            }
            for (i, c) in r.catalogs.iter().enumerate() {
                let what = format!("resources.catalogs {:?}", c.name);
                if c.name.is_empty() || r.kinds.iter().any(|k| k.name == c.name) || r.catalogs[..i].iter().any(|o| o.name == c.name) {
                    return Err(format!("{what}: the name must be there and not be used by another catalog or a kind"));
                }
                check_rel_dir(&format!("{what}: file {:?}", c.file), &c.file)?;
                if !c.items.contains("[]") || c.items.split('.').any(|s| s.strip_suffix("[]").unwrap_or(s).contains(['[', ']'])) {
                    return Err(format!("{what}: items {:?}: use keys and [] for each array, like \"people[].photos[]\"", c.items));
                }
            }
        }
        if let Some(f) = &self.files {
            crate::files::validate(f)?;
        }
        crate::perms::validate(&self.permissions, &all)?;
        crate::bundle::check_wrap(&self.bundles)?;
        for p in &self.settings.secret_patterns {
            regex::Regex::new(p).map_err(|e| format!("settings.secret_patterns: {p:?}: {e}"))?;
        }
        Ok(())
    }
}

impl RelationDef {
    pub fn name(&self) -> &str {
        match self {
            RelationDef::Field { name, .. }
            | RelationDef::SameField { name, .. }
            | RelationDef::Links { name, .. }
            | RelationDef::Parent { name, .. }
            | RelationDef::Cross { name, .. } => name,
            RelationDef::Table(t) => &t.name,
        }
    }
    pub fn ends(&self) -> (&str, &str) {
        match self {
            RelationDef::Field { from, to, .. }
            | RelationDef::SameField { from, to, .. }
            | RelationDef::Links { from, to, .. }
            | RelationDef::Parent { from, to, .. }
            | RelationDef::Cross { from, to, .. } => (from, to),
            RelationDef::Table(t) => (&t.from, &t.to),
        }
    }
}
