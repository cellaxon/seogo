//! Markdown memory backend: one file per owner.
//!
//! ```text
//! # <owner>
//!
//! ## Active
//!
//! - 2026-01-02 The fact, first line
//!   continuation lines are indented by two spaces
//!   <!-- seogo {"id":"...","tags":[...],...} -->
//!
//! ## Archived
//!
//! - ...
//! ```
//! Files are rewritten in canonical form: entries sorted by (date, created, id),
//! Active before Archived, LF line endings, metadata JSON in fixed key order.
//! Content outside this structure is refused rather than silently dropped.

use super::{ACTIVE, ARCHIVED, Backend, Change, MemoryItem, apply_changes, safe_owner};
use crate::util;
use serde_json::{Map, Value};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

type Hook = Box<dyn Fn(&Path) + Send + Sync>;

pub struct MarkdownStore {
    dir: PathBuf,
    active: String,
    archived: String,
    /// Test hook run after the new file is staged and before it replaces the
    /// old one (used to simulate a concurrent edit).
    #[doc(hidden)]
    pub before_commit: Mutex<Option<Hook>>,
}

impl MarkdownStore {
    pub fn open(dir: &Path, active: &str, archived: &str) -> Result<Self, String> {
        if dir.exists() && std::fs::symlink_metadata(dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("{}: memory folder must not be a symlink", dir.display()));
        }
        // the folder is created on the first write, so reads and dry runs leave no trace
        Ok(MarkdownStore { dir: dir.to_path_buf(), active: active.into(), archived: archived.into(), before_commit: Mutex::new(None) })
    }

    fn file(&self, owner: &str) -> Result<PathBuf, String> {
        safe_owner(owner)?;
        let p = self.dir.join(format!("{owner}.md"));
        if std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(format!("{}: symlinks are refused", p.display()));
        }
        Ok(p)
    }

    fn lock(&self, owner: &str) -> Result<File, String> {
        let d = self.dir.join(".locks");
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        let f = OpenOptions::new().create(true).truncate(false).write(true).open(d.join(format!("{owner}.lock"))).map_err(|e| format!("lock: {e}"))?;
        f.lock().map_err(|e| format!("lock: {e}"))?;
        Ok(f)
    }

    fn owner_files(&self) -> Result<Vec<(String, PathBuf)>, String> {
        let mut out = Vec::new();
        if !self.dir.exists() {
            return Ok(out);
        }
        for e in std::fs::read_dir(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !name.ends_with(".md") || !e.path().is_file() {
                continue;
            }
            out.push((name.trim_end_matches(".md").to_string(), e.path()));
        }
        out.sort();
        Ok(out)
    }

    pub fn render(&self, owner: &str, items: &[MemoryItem]) -> String {
        let mut items: Vec<&MemoryItem> = items.iter().collect();
        items.sort_by_key(|m| m.sort_key());
        let mut out = format!("# {owner}\n");
        for (heading, status) in [(&self.active, ACTIVE), (&self.archived, ARCHIVED)] {
            out.push_str(&format!("\n## {heading}\n\n"));
            for m in items.iter().filter(|m| m.status == status) {
                out.push_str(&render_entry(m));
            }
        }
        out
    }

    pub fn parse(&self, owner: &str, text: &str) -> Result<Vec<MemoryItem>, String> {
        let text = util::normalize_newlines(text);
        let mut items = Vec::new();
        let mut section: Option<&str> = None;
        let mut entry: Option<Vec<String>> = None;
        let mut lines = text.lines().enumerate().peekable();
        let header = format!("# {owner}");
        while let Some((i, line)) = lines.next() {
            let at = || format!("{owner}.md:{}", i + 1);
            if let Some(cur) = &mut entry {
                if let Some(rest) = line.strip_prefix("  ") {
                    if let Some(meta) = rest.strip_prefix("<!-- seogo ").and_then(|r| r.strip_suffix(" -->")) {
                        let lines_of = entry.take().unwrap();
                        let status = section.ok_or_else(|| format!("{}: entry outside a section", at()))?;
                        items.push(parse_entry(owner, &lines_of, meta, status).map_err(|e| format!("{}: {e}", at()))?);
                    } else {
                        cur.push(rest.to_string());
                    }
                    continue;
                }
                return Err(format!("{}: entry without metadata comment", at()));
            }
            if line.is_empty() || (i == 0 && line == header) {
                continue;
            }
            if let Some(h) = line.strip_prefix("## ") {
                section = Some(if h == self.active {
                    ACTIVE
                } else if h == self.archived {
                    ARCHIVED
                } else {
                    return Err(format!("{}: unknown section {h:?}", at()));
                });
                continue;
            }
            if let Some(first) = line.strip_prefix("- ") {
                entry = Some(vec![first.to_string()]);
                continue;
            }
            return Err(format!("{}: unexpected content (seogo memory files are machine-maintained)", at()));
        }
        if entry.is_some() {
            return Err(format!("{owner}.md: last entry has no metadata comment"));
        }
        Ok(items)
    }

    fn read_owner(&self, path: &Path, owner: &str) -> Result<Vec<MemoryItem>, String> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        self.parse(owner, &util::read_text(path)?)
    }

    /// Write `text` to `path` atomically, refusing if the file changed since
    /// `before` was read.
    fn commit(&self, path: &Path, before: &Option<Vec<u8>>, text: &str) -> Result<(), String> {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let tmp = self.dir.join(format!(".{name}.tmp{}", std::process::id()));
        std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if let Some(h) = self.before_commit.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            h(path);
        }
        let now = std::fs::read(path).ok();
        if &now != before {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("conflict: {} was changed by someone else; nothing written", path.display()));
        }
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", path.display())
        })
    }

    fn write_owner(&self, owner: &str, f: impl FnOnce(&mut Vec<MemoryItem>) -> Result<(), String>) -> Result<(), String> {
        let path = self.file(owner)?;
        let _lock = self.lock(owner)?;
        let before = std::fs::read(&path).ok();
        let mut items = match &before {
            Some(b) => self.parse(owner, &String::from_utf8_lossy(b))?,
            None => Vec::new(),
        };
        f(&mut items)?;
        if items.is_empty() {
            if before.is_some() {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            return Ok(());
        }
        self.commit(&path, &before, &self.render(owner, &items))
    }
}

fn render_entry(m: &MemoryItem) -> String {
    let mut lines = m.text.split('\n');
    let first = lines.next().unwrap_or("");
    let mut s = if m.date.is_empty() { format!("- {first}\n") } else { format!("- {} {first}\n", m.date) };
    for l in lines {
        s.push_str(&format!("  {l}\n"));
    }
    let mut meta = Map::new();
    meta.insert("id".into(), Value::String(m.id.clone()));
    meta.insert("tags".into(), Value::Array(m.tags.iter().cloned().map(Value::String).collect()));
    meta.insert("date".into(), Value::String(m.date.clone()));
    meta.insert("created".into(), Value::String(m.created.clone()));
    meta.insert("updated".into(), Value::String(m.updated.clone()));
    meta.insert("source".into(), Value::String(m.source.clone()));
    meta.insert("reason".into(), Value::String(m.reason.clone()));
    if !m.expires.is_empty() {
        meta.insert("expires".into(), Value::String(m.expires.clone()));
    }
    let json = serde_json::to_string(&Value::Object(meta)).unwrap().replace("-->", "--\\u003e");
    s.push_str(&format!("  <!-- seogo {json} -->\n"));
    s
}

fn parse_entry(owner: &str, lines: &[String], meta: &str, status: &str) -> Result<MemoryItem, String> {
    let v: Map<String, Value> = serde_json::from_str(meta).map_err(|e| format!("metadata: {e}"))?;
    let get = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let date = get("date");
    let mut text_lines = lines.to_vec();
    if !date.is_empty() {
        let first = text_lines[0].strip_prefix(&format!("{date} ")).ok_or("line does not start with its date")?.to_string();
        text_lines[0] = first;
    }
    let tags = v.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
    let id = get("id");
    if id.is_empty() {
        return Err("metadata without id".into());
    }
    Ok(MemoryItem {
        id,
        owner: owner.to_string(),
        text: text_lines.join("\n"),
        tags,
        date,
        created: get("created"),
        updated: get("updated"),
        status: status.to_string(),
        source: get("source"),
        reason: get("reason"),
        expires: get("expires"),
    })
}

impl Backend for MarkdownStore {
    fn kind(&self) -> &'static str {
        "markdown"
    }
    fn location(&self) -> &Path {
        &self.dir
    }
    fn all(&self) -> Result<Vec<MemoryItem>, String> {
        let mut out = Vec::new();
        for (owner, path) in self.owner_files()? {
            out.extend(self.read_owner(&path, &owner)?);
        }
        Ok(out)
    }
    fn get(&self, id: &str) -> Result<Option<MemoryItem>, String> {
        Ok(self.all()?.into_iter().find(|m| m.id == id))
    }
    fn apply(&self, owner: &str, changes: &[Change]) -> Result<(), String> {
        self.write_owner(owner, |items| apply_changes(items, owner, changes))
    }
    fn replace_all(&self, items: &[MemoryItem]) -> Result<(), String> {
        let mut owners: Vec<String> = items.iter().map(|m| m.owner.clone()).collect();
        owners.sort();
        owners.dedup();
        for o in &owners {
            let mine: Vec<MemoryItem> = items.iter().filter(|m| &m.owner == o).cloned().collect();
            self.write_owner(o, |cur| {
                *cur = mine;
                Ok(())
            })?;
        }
        for (o, _) in self.owner_files()? {
            if !owners.contains(&o) {
                self.write_owner(&o, |cur| {
                    cur.clear();
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
    fn signature(&self) -> String {
        let mut s = String::new();
        if let Ok(files) = self.owner_files() {
            for (o, p) in files {
                let (t, l) = util::stamp(&p);
                s.push_str(&format!("{o}:{t}:{l};"));
            }
        }
        s
    }
}
