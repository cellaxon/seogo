//! The seogo-managed block in `.gitattributes`.
//!
//! Append-only logs (event logs, the resource registry) are merged with
//! `merge=union`: when two PCs append lines before a sync, git keeps both
//! instead of reporting a conflict, and replay orders them (see
//! `graph::replay`). The block is generated from the configuration; lines
//! outside it are never touched.

use crate::config::{Config, SourceDef};
use std::path::Path;

pub const BEGIN: &str = "# >>> seogo (generated from seogo.toml; edits here are replaced) >>>";
pub const END: &str = "# <<< seogo <<<";

/// A gitattributes pattern anchored at the workspace root.
pub fn pattern(rel: &str) -> String {
    let p = format!("/{}", rel.trim_start_matches("./").trim_start_matches('/'));
    if p.chars().any(|c| c.is_whitespace() || c == '"' || c == '\\') { format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\"")) } else { p }
}

/// The workspace-relative path of the first pattern on a line written by
/// [`pattern`] (the rest of a `.gitattributes` line is ignored).
pub fn unpattern(line: &str) -> Option<String> {
    let p = if let Some(rest) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        loop {
            match chars.next()? {
                '\\' => out.push(chars.next()?),
                '"' => break,
                c => out.push(c),
            }
        }
        out
    } else {
        line.split_whitespace().next()?.to_string()
    };
    let rel = p.strip_prefix('/')?.to_string();
    (!rel.is_empty()).then_some(rel)
}

/// Lines of the managed block for this configuration.
pub fn attribute_lines(cfg: &Config) -> Vec<String> {
    let mut logs: Vec<String> = Vec::new();
    for t in &cfg.types {
        for s in &t.sources {
            if let SourceDef::Events(e) = s {
                logs.push(e.path.clone());
            }
        }
    }
    if let Some(r) = &cfg.resources {
        logs.push(r.registry.clone());
    }
    logs.sort();
    logs.dedup();
    logs.iter().map(|p| format!("{} merge=union", pattern(p))).collect()
}

/// `text` with the managed block replaced (or appended, or removed when empty).
/// A begin line without its end line is an error: everything after it would
/// otherwise be taken for the block and replaced.
pub fn with_block(text: &str, lines: &[String]) -> Result<String, String> {
    let begins = text.lines().filter(|l| l.trim() == BEGIN).count();
    let ends = text.lines().filter(|l| l.trim() == END).count();
    if begins != ends || begins > 1 {
        return Err(format!("the seogo block markers are damaged ({begins} begin, {ends} end lines); fix them by hand (`{BEGIN}` ... `{END}`)"));
    }
    let mut out: Vec<&str> = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if l.trim() == BEGIN {
            inside = true;
            continue;
        }
        if inside {
            if l.trim() == END {
                inside = false;
            }
            continue;
        }
        out.push(l);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut s = out.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    if !lines.is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(BEGIN);
        s.push('\n');
        for l in lines {
            s.push_str(l);
            s.push('\n');
        }
        s.push_str(END);
        s.push('\n');
    }
    Ok(s)
}

/// Bring the seogo block of `<root>/<file>` to `lines`. Returns whether it
/// changed (or, with `dry_run`, would change).
pub fn ensure(root: &Path, file: &str, lines: &[String], dry_run: bool) -> Result<bool, String> {
    let p = root.join(file);
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let new = with_block(&old, lines).map_err(|e| format!("{file}: {e}"))?;
    if new == old.replace("\r\n", "\n") || (old.is_empty() && new.is_empty()) {
        return Ok(false);
    }
    if !dry_run {
        let tmp = p.with_extension("seogo-tmp");
        std::fs::write(&tmp, new.as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(true)
}
