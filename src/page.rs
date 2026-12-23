//! The text of one file, as one load read it. The snapshot, the next load and
//! the check before a write share it, with what was found out about it: a
//! load does not look at the text of an unchanged file again.
//!
//! Of a wiki page only that light part stays in memory (title, links, hash).
//! Its text is read from the file when somebody asks, and dropped again after
//! [`IDLE`] without a question. [`Page::text`] is the only way to it. Not
//! dropped is what is not in the file, or may not be: writes that wait to be
//! saved, and pages made from others.
//!
//! The text in lower case, which only a search needs, is made when it is
//! asked for and dropped the same way.

use crate::store::Workspace;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What is only kept while it is used goes after this long.
pub const IDLE: Duration = Duration::from_secs(600);

/// A link in a wiki page: (line, target, whether it is a `[[wiki link]]`).
pub type Link = (usize, String, bool);

pub struct Page {
    bytes: usize,
    sha256: OnceLock<String>,
    /// The file the text can be read from again.
    file: OnceLock<PathBuf>,
    /// The text stays, whatever `file` says.
    keep: AtomicBool,
    body: Mutex<Body>,
    head: OnceLock<Head>,
    links: OnceLock<Vec<Link>>,
    targets: OnceLock<Vec<String>>,
}

struct Body {
    text: Option<Arc<str>>,
    lower: Option<Arc<str>>,
    used: Instant,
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

fn hash(text: &str) -> String {
    crate::txn::sha256(text.as_bytes())
}

impl Page {
    pub fn new(text: impl Into<Arc<str>>) -> Arc<Page> {
        let text = text.into();
        Arc::new(Page {
            bytes: text.len(),
            sha256: OnceLock::new(),
            file: OnceLock::new(),
            keep: AtomicBool::new(false),
            body: Mutex::new(Body { text: Some(text), lower: None, used: Instant::now() }),
            head: OnceLock::new(),
            links: OnceLock::new(),
            targets: OnceLock::new(),
        })
    }

    /// The text must stay in memory.
    pub(crate) fn keep(self: Arc<Self>) -> Arc<Self> {
        self.keep.store(true, Ordering::SeqCst);
        // dropped before, when the same load had it as a wiki page
        self.read();
        self
    }

    /// The text of a wiki page is in this file: find out what a load needs
    /// and drop it.
    pub(crate) fn only_index(&self, file: &Path) {
        if self.file.get().is_none() {
            let _ = self.file.set(file.to_path_buf());
            self.let_go(Duration::ZERO);
        }
    }

    /// The text, from the file when it is not in memory. Someone may have
    /// changed the file since it was loaded: then it is the new text, which is
    /// what the next load will have. None when the file is gone.
    pub fn read(&self) -> Option<Arc<str>> {
        let mut b = lock(&self.body);
        b.used = Instant::now();
        if let Some(t) = &b.text {
            return Some(t.clone());
        }
        let file = self.file.get()?;
        let text: Arc<str> = crate::inputs::decode(file, std::fs::read(file).ok()?).ok()?.into();
        if hash(&text) == self.sha256() {
            b.text = Some(text.clone());
        }
        Some(text)
    }

    /// [`Page::read`]; empty when the file is gone. Not for a write: that reads
    /// its files itself.
    pub fn text(&self) -> Arc<str> {
        self.read().unwrap_or_default()
    }

    /// The text in lower case.
    pub fn lower(&self) -> Arc<str> {
        let text = self.text();
        if let Some(t) = &lock(&self.body).lower {
            return t.clone();
        }
        let lower: Arc<str> = text.to_lowercase().into();
        let mut b = lock(&self.body);
        // not of a text that is not this page's
        if b.text.as_ref().is_some_and(|t| Arc::ptr_eq(t, &text)) {
            b.lower = Some(lower.clone());
        }
        lower
    }

    /// Length of the text in bytes.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn sha256(&self) -> &str {
        // the text is only dropped when this is known
        self.sha256.get_or_init(|| hash(&lock(&self.body).text.clone().unwrap_or_default()))
    }

    /// Whether this is the page's text, without reading the file.
    pub(crate) fn is(&self, text: &str) -> bool {
        self.bytes == text.len() && self.sha256() == hash(text)
    }

    /// Drop what was not used for this long. Returns the bytes let go.
    pub(crate) fn let_go(&self, idle: Duration) -> usize {
        let drops_text = self.file.get().is_some() && !self.keep.load(Ordering::SeqCst);
        if drops_text {
            // everything a load asks for, while the text is there
            self.sha256();
            self.head();
            self.links();
            self.targets();
        }
        let mut b = lock(&self.body);
        if b.used.elapsed() < idle {
            return 0;
        }
        let text = if drops_text { b.text.take() } else { None };
        [text, b.lower.take()].iter().flatten().map(|t| t.len()).sum()
    }

    pub(crate) fn head(&self) -> &Head {
        self.head.get_or_init(|| crate::wiki::head_of(&self.text()))
    }

    /// See [`crate::wiki::raw_links`].
    pub(crate) fn links(&self) -> &[Link] {
        self.links.get_or_init(|| crate::wiki::raw_links(&self.text()))
    }

    /// Targets of the Markdown links, for relations made from links.
    pub(crate) fn targets(&self) -> &[String] {
        self.targets.get_or_init(|| crate::graph::link_targets(&self.text()))
    }
}

/// Have the texts of these documents in memory, in lower case too: reading many
/// files one after another takes long.
pub(crate) fn warm<'a>(docs: impl IntoIterator<Item = &'a crate::graph::Doc>) {
    let cold: Vec<&Page> = docs.into_iter().map(|d| &*d.page).filter(|p| lock(&p.body).text.is_none()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        while let Some(p) = cold.get(next.fetch_add(1, Ordering::Relaxed)) {
            p.lower();
        }
    };
    std::thread::scope(|s| {
        for _ in 0..(cold.len() / 16).min(7) {
            s.spawn(work);
        }
        work();
    });
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.text(), f)
    }
}
