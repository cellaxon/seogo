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
    }

    pub fn writes(&self) -> &[Arc<Accept>] {
        &self.writes
    }

    /// Whether anything waits for this file.
    pub fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    fn steps(&self, path: &str) -> impl DoubleEndedIterator<Item = &FileOp> {
        self.files.get(path).into_iter().flatten().map(|(w, i)| &w.files[*i])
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
        let mut whole = None;
        for f in self.steps(path).rev() {
            match f {
                FileOp::Put { after, .. } => whole = Some(Some(after.clone().into_bytes())),
                FileOp::Remove { .. } => whole = Some(None),
                FileOp::Line { line, .. } => lines.push(line),
                FileOp::Derive { .. } => {}
            }
            if whole.is_some() {
                break;
            }
        }
        let mut text = match whole {
            Some(t) => t,
            None => disk()?,
        };
        for l in lines.into_iter().rev() {
            add_line(text.get_or_insert_default(), l);
        }
        Ok(text)
    }

    /// What the oldest waiting write of the whole file started from (its inner
    /// None: no file). As long as the file says this, nobody else changed it.
    pub fn base(&self, path: &str) -> Option<Option<&str>> {
        self.steps(path).find_map(|f| match f {
            FileOp::Put { before, .. } => Some(before.as_deref()),
            FileOp::Remove { before, .. } => Some(Some(before.as_str())),
            FileOp::Line { .. } | FileOp::Derive { .. } => None,
        })
    }
}

/// Add a line to a text file, which may lack its last line break.
pub fn add_line(text: &mut Vec<u8>, line: &str) {
    if text.last().is_some_and(|b| *b != b'\n') {
        text.push(b'\n');
    }
    text.extend(line.as_bytes());
    text.push(b'\n');
}
