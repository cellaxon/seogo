//! Which files git tracks, by the policy of the workspace: the managed blocks in
//! `.gitignore` and `.gitattributes`.

use super::{Setup, TrackRule, load, parse_size};
use crate::config::Config;
use crate::store::Workspace;
use std::path::Path;

/// Every file under `root` (relative, '/'), skipping .git, per-PC state and
/// folders named in `skip`.
pub(super) fn files(root: &Path, skip: &[String]) -> Vec<String> {
    walk(root, skip).0
}

/// [`files`], and apart from them those that seogo was still writing when it
/// was stopped.
pub(super) fn walk(root: &Path, skip: &[String]) -> (Vec<String>, Vec<String>) {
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
pub(super) fn is_half_copy(name: &str) -> bool {
    let id = name.strip_prefix('.').and_then(|n| n.strip_suffix(HALF)).and_then(|n| n.rsplit_once('.'));
    id.is_some_and(|(name, id)| !name.is_empty() && id.len() == 8 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

pub(super) struct Rules<'a> {
    rules: &'a [TrackRule],
    globs: Vec<Option<regex::Regex>>,
    sizes: Vec<Option<u64>>,
    /// registered resource path -> kind
    kinds: std::collections::HashMap<String, String>,
}

impl<'a> Rules<'a> {
    pub(super) fn new(rules: &'a [TrackRule], kinds: std::collections::HashMap<String, String>) -> Self {
        Rules {
            rules,
            globs: rules.iter().map(|r| r.path.as_deref().and_then(|p| crate::util::glob_regex(p).ok())).collect(),
            sizes: rules.iter().map(|r| r.min_size.as_deref().and_then(|m| parse_size(m).ok())).collect(),
            kinds,
        }
    }

    /// (store, rule index) for a file; no rule = git.
    pub(super) fn store_of(&self, rel: &str, size: u64) -> (&str, Option<usize>) {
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

pub(super) fn registered_kinds(ws: &Workspace) -> std::collections::HashMap<String, String> {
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

pub(super) fn ensure_some(ws: &Workspace, dry_run: bool, only: Option<&[String]>) -> Result<Vec<(String, String)>, String> {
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
