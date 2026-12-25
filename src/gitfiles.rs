//! The seogo-managed block in `.gitattributes`.
//!
//! Append-only logs (event logs, the resource registry) are merged with
//! `merge=union`: when two PCs append lines before a sync, git keeps both
//! instead of reporting a conflict, and replay orders them (see
//! `graph::replay`). The block is generated from the configuration; lines
//! outside it are never touched.
//!
//! The wiki log and index get the same rule in a block of their own: seogo
//! 0.3.1 and older make the first block again without them, and leave this one
//! alone. So PCs with an older and a newer version do not undo each other.

use crate::config::{Config, SourceDef};
use std::path::Path;

pub const BEGIN: &str = "# >>> seogo (generated from seogo.toml; edits here are replaced) >>>";
pub const END: &str = "# <<< seogo <<<";
const WIKI_BEGIN: &str = "# >>> seogo wiki (generated from seogo.toml; edits here are replaced) >>>";
const WIKI_END: &str = "# <<< seogo wiki <<<";
/// In `.gitignore`. A block of its own as well: seogo 0.4.0 and older would take the
/// lines out of the first one.
const PRIVATE_BEGIN: &str = "# >>> seogo private memory (generated from seogo.toml; edits here are replaced) >>>";
const PRIVATE_END: &str = "# <<< seogo private memory <<<";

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

/// The wiki files seogo writes on every change of a page. The index is not
/// right after a merge by lines; `seogo sync` makes it again.
pub fn wiki_files(cfg: &Config) -> Vec<String> {
    let w = cfg.wiki.as_ref().filter(|w| cfg.write.enabled && w.any_writable());
    w.map(|w| [&w.log, &w.index].into_iter().flatten().cloned().collect()).unwrap_or_default()
}

/// Whether a line of `.gitattributes` says how `file` (by its name, not by a
/// wider pattern) is merged.
fn says_merge(line: &str, file: &str) -> bool {
    let line = line.trim();
    let (name, rest) = match line.strip_prefix('"') {
        Some(p) => (unpattern(&format!("\"/{}", p.trim_start_matches('/'))), line.rsplit_once('"').map_or("", |(_, r)| r)),
        None => {
            let (p, r) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            (Some(p.trim_start_matches('/').to_string()), r)
        }
    };
    let merge = |a: &str| a == "binary" || a.trim_start_matches(['-', '!']).split('=').next() == Some("merge");
    name.as_deref() == Some(file) && rest.split_whitespace().any(merge)
}

/// `text` with both managed blocks. A wiki file whose merge rule a person has
/// written outside them is left to that rule.
pub fn with_blocks(text: &str, lines: &[String], wiki: &[String]) -> Result<String, String> {
    let text = with_block(text, lines)?;
    let others = block_in(&text, &[], WIKI_BEGIN, WIKI_END)?;
    let open = wiki.iter().filter(|f| !others.lines().any(|l| says_merge(l, f)));
    let lines: Vec<String> = open.map(|f| format!("{} merge=union", pattern(f))).collect();
    block_in(&text, &lines, WIKI_BEGIN, WIKI_END)
}

/// `text` of a `.gitignore` with these lines in the block for private memory.
pub(crate) fn with_private(text: &str, lines: &[String]) -> Result<String, String> {
    block_in(text, lines, PRIVATE_BEGIN, PRIVATE_END)
}

/// `text` with the managed block replaced (or appended, or removed when empty).
/// Everything outside the block is kept byte for byte (line endings, blank
/// lines); the block uses the file's line ending. A begin line without its
/// end line is an error: everything after it would otherwise be taken for
/// the block and replaced.
pub fn with_block(text: &str, lines: &[String]) -> Result<String, String> {
    block_in(text, lines, BEGIN, END)
}

fn block_in(text: &str, lines: &[String], begin: &str, end: &str) -> Result<String, String> {
    let begins = text.lines().filter(|l| l.trim() == begin).count();
    let ends = text.lines().filter(|l| l.trim() == end).count();
    if begins != ends || begins > 1 {
        return Err(format!("the seogo block markers are damaged ({begins} begin, {ends} end lines); fix them by hand (`{begin}` ... `{end}`)"));
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut block = String::new();
    if !lines.is_empty() {
        block.push_str(begin);
        block.push_str(nl);
        for l in lines {
            block.push_str(l);
            block.push_str(nl);
        }
        block.push_str(end);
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
    let b = (0..spans.len()).find(|&i| line(i) == begin);
    let e = (0..spans.len()).find(|&i| line(i) == end);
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

/// Bring the seogo blocks of `<root>/<file>` up to date: `edit` gives the text
/// with them. Returns the new content when it changed (or, with `dry_run`, would change). Only a
/// missing file counts as empty: a file that cannot be read (or is not
/// UTF-8, or is a link) is an error, so a person's rules are never replaced
/// by a block alone. The file is checked again just before the switch.
pub fn ensure(root: &Path, file: &str, edit: impl Fn(&str) -> Result<String, String>, dry_run: bool) -> Result<Option<String>, String> {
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
    let new = edit(&old).map_err(|e| format!("{file}: {e}"))?;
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
