//! What the workspace files will say once the accepted writes are saved.
//!
//! A write is answered when it is in the accept log ([`crate::accept_log`]);
//! its files change later. Until then whoever looks at a file has to see it
//! with the waiting writes on top: a reload that forgets them makes an
//! answered write disappear, and the next write would take it for somebody
//! else's change. This is that layer, by file, whatever tool wrote.

use crate::accept_log::{Accept, FileOp};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

/// The layer as the workspace and its memory store share it.
pub type Shared = Arc<std::sync::Mutex<Arc<Waiting>>>;

#[derive(Debug, Default, Clone)]
pub struct Waiting {
    /// Oldest first.
    writes: Vec<Arc<Accept>>,
    /// What waits for each file, oldest first: a write and which of its files.
    files: BTreeMap<String, Vec<(Arc<Accept>, usize)>>,
    /// Lists being saved: the hash of what the file says as soon as it has the lines of
    /// these writes. They wait a moment longer, and must not be added twice.
    lists: BTreeMap<String, (String, HashSet<String>)>,
}

impl Waiting {
    pub fn add(&mut self, write: Arc<Accept>) {
        for (i, f) in write.files.iter().enumerate() {
            self.files.entry(f.path().to_string()).or_default().push((write.clone(), i));
        }
        self.writes.push(write);
    }

    /// These writes are in the files now, or were set aside.
    pub fn done(&mut self, ops: &[String]) {
        let ops: HashSet<&String> = ops.iter().collect();
        self.writes.retain(|w| !ops.contains(&w.op));
        self.files.retain(|_, steps| {
            steps.retain(|(w, _)| !ops.contains(&w.op));
            !steps.is_empty()
        });
        self.lists.retain(|_, (_, of)| !of.iter().all(|o| ops.contains(o)));
    }

    /// The file will have a text with this hash when it has the lines of these writes.
    pub fn saving(&mut self, path: &str, hash: String, ops: HashSet<String>) {
        self.lists.insert(path.into(), (hash, ops));
    }

    /// Whether the same waits in both, and the same of it is being saved.
    pub fn same(&self, other: &Waiting) -> bool {
        self.writes.iter().map(|w| &w.op).eq(other.writes.iter().map(|w| &w.op)) && self.lists == other.lists
    }

    /// Whether lines wait for this file: then its text depends on which of them
    /// are in it.
    pub fn is_list(&self, path: &str) -> bool {
        self.steps(path).any(|(_, f)| matches!(f, FileOp::Line { .. }))
    }

    pub fn writes(&self) -> &[Arc<Accept>] {
        &self.writes
    }

    /// Whether anything waits for this file.
    pub fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// When the last write that waits for this file was answered.
    pub fn last(&self, path: &str) -> Option<&str> {
        self.files.get(path)?.last().map(|(w, _)| w.at.as_str())
    }

    fn steps(&self, path: &str) -> impl DoubleEndedIterator<Item = (&str, &FileOp)> {
        self.files.get(path).into_iter().flatten().map(|(w, i)| (w.op.as_str(), &w.files[*i]))
    }

    /// Files that waiting writes change (seogo's own derived ones too).
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// What a file says with the waiting writes on top (None = no file). `disk`
    /// reads the file itself, and is asked only when it still counts.
    pub fn content<E>(&self, path: &str, disk: impl FnOnce() -> Result<Option<Vec<u8>>, E>) -> Result<Option<Vec<u8>>, E> {
        // what is before the last whole text does not matter
        let mut lines = Vec::new();
        let mut made = false;
        let mut whole = None;
        for (op, f) in self.steps(path).rev() {
            match f {
                FileOp::Put { after, .. } => whole = Some(Some(after.clone().into_bytes())),
                FileOp::Remove { .. } => whole = Some(None),
                FileOp::Line { line, replace, .. } => lines.push((op, line, replace)),
                FileOp::Derive { .. } => made = true,
            }
            if whole.is_some() {
                break;
            }
        }
        let mut text = match whole {
            Some(t) => t,
            None => {
                let now = disk()?;
                if let Some((_, there)) = self.lists.get(path).filter(|(h, _)| now.as_ref().is_some_and(|t| crate::txn::sha256(t) == *h)) {
                    lines.retain(|(op, ..)| !there.contains(*op));
                }
                now
            }
        };
        if made {
            // it will be there; a load says what is in it
            text.get_or_insert_default();
        }
        for (_, l, replace) in lines.into_iter().rev() {
            add_line(text.get_or_insert_default(), l, replace);
        }
        Ok(text)
    }

    /// Files that seogo makes from the others when it saves.
    pub fn derived(&self) -> impl Iterator<Item = &str> {
        self.files.iter().filter(|(_, steps)| steps.iter().any(|(w, i)| matches!(w.files[*i], FileOp::Derive { .. }))).map(|(p, _)| p.as_str())
    }

    /// What the oldest waiting write of the whole file started from (its inner
    /// None: no file). As long as the file says this, nobody else changed it.
    pub fn base(&self, path: &str) -> Option<Option<&str>> {
        self.steps(path).find_map(|(_, f)| match f {
            FileOp::Put { before, .. } => Some(before.as_deref()),
            FileOp::Remove { before, .. } => Some(Some(before.as_str())),
            FileOp::Line { .. } | FileOp::Derive { .. } => None,
        })
    }
}

impl Waiting {
    /// Whether someone else changed this file since the oldest waiting write of
    /// it started: it says neither what that began with nor what seogo put there.
    pub fn is_theirs(&self, path: &str, now: Option<&[u8]>) -> bool {
        let made = |f: &FileOp| match f {
            FileOp::Put { after, .. } => now == Some(after.as_bytes()),
            FileOp::Remove { .. } => now.is_none(),
            FileOp::Line { .. } | FileOp::Derive { .. } => false,
        };
        self.base(path).is_some_and(|base| base.map(str::as_bytes) != now) && !self.steps(path).any(|(_, f)| made(f))
    }
}

/// Add a line to a text file, which may lack its last line break, after
/// changing the lines in `replace`: (as they are, as they are to be). It ends as
/// the last one of the file does.
pub fn add_line(text: &mut Vec<u8>, line: &str, replace: &[(String, String)]) {
    if !replace.is_empty() {
        let mut new = Vec::with_capacity(text.len());
        for l in text.split_inclusive(|b| *b == b'\n') {
            let end = l.len() - l.iter().rev().take_while(|b| matches!(b, b'\n' | b'\r')).count();
            let to = replace.iter().find(|(from, _)| from.as_bytes() == &l[..end]);
            new.extend(to.map_or(&l[..end], |(_, to)| to.as_bytes()));
            new.extend(&l[end..]);
        }
        *text = new;
    }
    let end = crate::txn::line_end(text);
    if text.last().is_some_and(|b| *b != b'\n') {
        text.extend(end.as_bytes());
    }
    text.extend(line.replace('\n', end).as_bytes());
    text.extend(end.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::add_line;

    #[test]
    fn a_line_ends_like_the_last_one_of_the_file() {
        for (before, line, after) in [
            ("", "x", "x\n"),
            ("a", "x", "a\nx\n"),
            ("a\n", "x", "a\nx\n"),
            ("a\r\n", "x", "a\r\nx\r\n"),
            ("a\r\nb", "x", "a\r\nb\r\nx\r\n"),
            ("a\r\nb\n", "x", "a\r\nb\nx\n"),
            // two writes began the file, and a checkout wrote it anew in between
            ("a\r\n", "x\n\ny", "a\r\nx\r\n\r\ny\r\n"),
        ] {
            let mut text = before.as_bytes().to_vec();
            add_line(&mut text, line, &[]);
            assert_eq!(String::from_utf8(text).unwrap(), after, "{before:?}");
        }
    }
}
