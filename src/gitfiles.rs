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
/// Everything outside the block is kept byte for byte (line endings, blank
/// lines); the block uses the file's line ending. A begin line without its
/// end line is an error: everything after it would otherwise be taken for
/// the block and replaced.
pub fn with_block(text: &str, lines: &[String]) -> Result<String, String> {
    let begins = text.lines().filter(|l| l.trim() == BEGIN).count();
    let ends = text.lines().filter(|l| l.trim() == END).count();
    if begins != ends || begins > 1 {
        return Err(format!("the seogo block markers are damaged ({begins} begin, {ends} end lines); fix them by hand (`{BEGIN}` ... `{END}`)"));
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut block = String::new();
    if !lines.is_empty() {
        block.push_str(BEGIN);
        block.push_str(nl);
        for l in lines {
            block.push_str(l);
            block.push_str(nl);
        }
        block.push_str(END);
        block.push_str(nl);
    }
    // byte ranges of the lines, with their line ends
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    for piece in text.split_inclusive('\n') {
        spans.push((at, at + piece.len()));
        at += piece.len();
    }
    let line = |i: usize| text[spans[i].0..spans[i].1].trim();
    let b = (0..spans.len()).find(|&i| line(i) == BEGIN);
    let e = (0..spans.len()).find(|&i| line(i) == END);
    if let (Some(b), Some(e)) = (b, e) {
        let (from, to) = (spans[b].0, spans[e].1);
        let mut out = String::from(&text[..from]);
        if block.is_empty() {
            // drop the blank line that separated the block from the rest
            if out.ends_with(&format!("{nl}{nl}")) {
                out.truncate(out.len() - nl.len());
            }
        } else {
            out.push_str(&block);
        }
        out.push_str(&text[to..]);
        return Ok(out);
    }
    if block.is_empty() {
        return Ok(text.to_string());
    }
    let mut out = text.to_string();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push_str(nl);
        }
        if !out.ends_with(&format!("{nl}{nl}")) {
            out.push_str(nl);
        }
    }
    out.push_str(&block);
    Ok(out)
}

/// Bring the seogo block of `<root>/<file>` to `lines`. Returns the new
/// content when it changed (or, with `dry_run`, would change). Only a
/// missing file counts as empty: a file that cannot be read (or is not
/// UTF-8, or is a link) is an error, so a person's rules are never replaced
/// by a block alone. The file is checked again just before the switch.
pub fn ensure(root: &Path, file: &str, lines: &[String], dry_run: bool) -> Result<Option<String>, String> {
    let p = root.join(file);
    let read = || -> Result<String, String> {
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{file} is a link; seogo does not manage its block"));
        }
        match std::fs::read(&p) {
            Ok(b) => String::from_utf8(b).map_err(|_| format!("{file} is not UTF-8; seogo does not change it")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("{file}: {e}")),
        }
    };
    let old = read()?;
    let new = with_block(&old, lines).map_err(|e| format!("{file}: {e}"))?;
    if new == old {
        return Ok(None);
    }
    if !dry_run {
        let tmp = p.with_file_name(format!(".{file}.{}.seogo-tmp", &crate::server::random_token()[..16]));
        let write = || -> std::io::Result<()> {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            f.write_all(new.as_bytes())?;
            f.sync_all()
        };
        write().map_err(|e| format!("{}: {e}", tmp.display()))?;
        if read().ok().as_deref() != Some(old.as_str()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{file} changed while seogo was updating its block; nothing changed, try again"));
        }
        std::fs::rename(&tmp, &p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", p.display())
        })?;
    }
    Ok(Some(new))
}
