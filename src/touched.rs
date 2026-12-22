//! What a file watcher said about the workspace files, as a reload uses it:
//! which paths it may take from the last load without looking at them.
//!
//! In doubt it says no, and the reload looks at the disk. A path that is
//! reported as a folder, or that is gone (it may have been one), stands for
//! everything below it. A path that was not a source file before stands for a
//! change of every listing it could be part of. When a report cannot be
//! matched with what was read, there is no [`Touched`] at all and everything
//! is checked.

use crate::inputs::Inputs;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// A path as text, the same for both kinds of separators.
pub(crate) fn name(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Like [`name`], and the same for every spelling a file system without upper
/// and lower case takes for one file. On others, two names may fall together:
/// then both are looked at.
fn fold(path: &Path) -> String {
    name(path).to_lowercase()
}

/// `path` and every folder above it.
fn up(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |p| p.rfind('/').map(|i| &p[..i]))
}

/// The folders under watch: (folder, with everything below it).
pub(crate) struct Watched(Vec<(String, bool)>);

impl Watched {
    /// None when a folder is reached through a link: its changes may be
    /// reported under another name.
    pub(crate) fn new(roots: &[(PathBuf, bool)]) -> Option<Watched> {
        let same = |p: &Path| p.canonicalize().is_ok_and(|c| fold(&c) == fold(p).trim_end_matches('/'));
        roots.iter().all(|(p, _)| same(p)).then(|| Watched(roots.iter().map(|(p, all)| (fold(p).trim_end_matches('/').to_string(), *all)).collect()))
    }

    /// A change of this path is reported.
    fn covers(&self, path: &str) -> bool {
        self.0.iter().any(|(dir, all)| path.strip_prefix(dir.as_str()).and_then(|r| r.strip_prefix('/')).is_some_and(|r| *all || !r.contains('/')))
    }
}

pub(crate) struct Touched {
    watched: Watched,
    /// Every path that changed.
    changed: HashSet<String>,
    /// Those that may change a listing, and every folder above them.
    moved: HashSet<String>,
    above_moved: HashSet<String>,
}

impl Touched {
    /// `reported` by the watcher since `last`, and what this process `wrote`.
    /// None: check everything.
    pub(crate) fn new<'a>(
        watched: Watched,
        last: &Inputs,
        reported: impl Iterator<Item = &'a PathBuf>,
        wrote: impl Iterator<Item = PathBuf>,
    ) -> Option<Touched> {
        let known = last.names();
        let mut t = Touched { watched, changed: HashSet::new(), moved: HashSet::new(), above_moved: HashSet::new() };
        for path in reported {
            let new = !known.contains(&name(path));
            let p = fold(path);
            let root = || t.watched.0.iter().any(|(dir, _)| *dir == p);
            if !(t.watched.covers(&p) || root()) || new && other_spelling(path) {
                return None;
            }
            t.add(path, p, new);
        }
        for path in wrote {
            let (p, new) = (fold(&path), !known.contains(&name(&path)));
            t.add(&path, p, new);
        }
        Some(t)
    }

    fn add(&mut self, path: &Path, p: String, new: bool) {
        // a file that was there before and still is changes no listing
        if new || !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file()) {
            up(&p).for_each(|d| {
                self.above_moved.insert(d.to_string());
            });
            self.moved.insert(p.clone());
        }
        self.changed.insert(p);
    }

    /// Nothing changed at this path.
    pub(crate) fn trusts(&self, path: &Path) -> bool {
        let p = fold(path);
        relevant(path) && self.watched.covers(&p) && !up(&p).any(|d| self.changed.contains(d))
    }

    /// No file or folder came or went where `glob` looks. `list` is what it
    /// found last time.
    pub(crate) fn trusts_list(&self, root: &Path, glob: &str, dirs: bool, list: &[PathBuf]) -> bool {
        let start = root.join(crate::util::glob_base(glob));
        let s = fold(&start);
        let s = s.trim_end_matches('/');
        // changes of ignored files are not reported: only a glob that finds none
        let ignored = |p: &PathBuf| !relevant(p);
        let plain = dirs || Path::new(glob).extension().is_some_and(|e| !e.to_string_lossy().contains(['*', '?', '['])) && relevant(Path::new(glob));
        let below = self.watched.0.iter().any(|(dir, all)| *all && (s == dir || s.strip_prefix(dir.as_str()).is_some_and(|r| r.starts_with('/'))));
        plain && below && !list.iter().any(ignored) && !self.above_moved.contains(s) && !up(s).any(|d| self.moved.contains(d))
    }

    /// Nothing changed in this folder or below it.
    pub(crate) fn trusts_folder(&self, dir: &Path) -> bool {
        let d = fold(dir);
        let below = self.watched.0.iter().any(|(w, all)| *all && (d == *w || d.strip_prefix(w.as_str()).is_some_and(|r| r.starts_with('/'))));
        below && !up(&d).any(|x| self.changed.contains(x)) && !self.changed.iter().any(|c| c.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('/')))
    }
}

/// The report may name a known file in another way: a short 8.3 name on
/// Windows, accents or Hangul in another Unicode form on macOS.
fn other_spelling(path: &Path) -> bool {
    let short = |n: &str| n.split('~').skip(1).any(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    let p = path.to_string_lossy();
    cfg!(windows) && short(&p) || cfg!(target_os = "macos") && !p.is_ascii()
}

/// False for paths that can never change the graph: git and seogo's own state,
/// lock folders, and media files.
pub(crate) fn relevant(path: &Path) -> bool {
    let parts: Vec<String> =
        path.components().filter_map(|c| if let Component::Normal(s) = c { Some(s.to_string_lossy().to_lowercase()) } else { None }).collect();
    if parts.iter().any(|p| p == ".git" || p == ".locks" || p == "node_modules" || p == "target") {
        return false;
    }
    if parts.windows(2).any(|w| w[0] == ".seogo" && w[1] == "local") {
        return false;
    }
    const MEDIA: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "heic", "avif", "tif", "tiff", "mp4", "mov", "webm", "m4v", "mkv", "avi", "mp3", "wav",
        "flac", "ogg", "m4a", "pdf", "zip", "7z", "gz", "tar", "psd", "tmp", "swp", "part",
    ];
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    !MEDIA.contains(&ext.as_str())
}
