//! The text of one file, as one load read it. The snapshot, the next load and
//! the check before a write share it, with what was found out about it: a
//! load does not look at the text of an unchanged page again.
//!
//! The text in lower case, which only a search needs, is made when it is
//! asked for and dropped again after [`IDLE`] without a search.

use crate::store::Workspace;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What is only kept while it is used goes after this long.
pub const IDLE: Duration = Duration::from_secs(600);

/// A link in a wiki page: (line, target, whether it is a `[[wiki link]]`).
pub type Link = (usize, String, bool);

pub struct Page {
    text: Arc<str>,
    lower: Mutex<Option<(Arc<str>, Instant)>>,
    head: OnceLock<Head>,
    links: OnceLock<Vec<Link>>,
    targets: OnceLock<Vec<String>>,
}

/// What a wiki page says about itself.
#[derive(Debug)]
pub(crate) struct Head {
    pub title: Option<String>,
    pub updated: Option<String>,
    pub status: Option<String>,
}

/// While a server runs, drop what was not used for [`IDLE`].
pub(crate) fn let_go_when_idle(ws: &Arc<Workspace>) {
    let ws = Arc::downgrade(ws);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(IDLE / 10);
            let Some(ws) = ws.upgrade() else { return };
            ws.let_go(IDLE);
        }
    });
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Page {
    pub fn new(text: impl Into<Arc<str>>) -> Arc<Page> {
        Arc::new(Page { text: text.into(), lower: Mutex::new(None), head: OnceLock::new(), links: OnceLock::new(), targets: OnceLock::new() })
    }

    pub fn text(&self) -> Arc<str> {
        self.text.clone()
    }

    /// Length of the text in bytes.
    pub fn bytes(&self) -> usize {
        self.text.len()
    }

    pub fn lower(&self) -> Arc<str> {
        let mut l = lock(&self.lower);
        let text = l.take().map_or_else(|| self.text.to_lowercase().into(), |(t, _)| t);
        *l = Some((text.clone(), Instant::now()));
        text
    }

    /// Drop what was not used for this long. Returns the bytes let go.
    pub(crate) fn let_go(&self, idle: Duration) -> usize {
        let mut l = lock(&self.lower);
        match &*l {
            Some((t, used)) if used.elapsed() >= idle => {
                let n = t.len();
                *l = None;
                n
            }
            _ => 0,
        }
    }

    pub(crate) fn head(&self) -> &Head {
        self.head.get_or_init(|| crate::wiki::head_of(&self.text))
    }

    /// See [`crate::wiki::raw_links`].
    pub(crate) fn links(&self) -> &[Link] {
        self.links.get_or_init(|| crate::wiki::raw_links(&self.text))
    }

    /// Targets of the Markdown links, for relations made from links.
    pub(crate) fn targets(&self) -> &[String] {
        self.targets.get_or_init(|| crate::graph::link_targets(&self.text))
    }
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.text, f)
    }
}
