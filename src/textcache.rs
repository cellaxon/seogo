//! Texts of source files kept between reloads, so a reload reads only the
//! files that changed.
//!
//! A reload builds the whole graph again. Reading every source file for that
//! is cheap while the operating system has the files cached, but takes
//! seconds to minutes on a busy hard disk, even when one file changed. While
//! a load runs ([`TextCache::during`]), [`crate::util::read_text`] on its
//! thread answers from here when the file still has the mtime and size it
//! had when it was read: the same test the workspace signature uses to decide
//! whether to reload at all. Files the load did not ask for are dropped after
//! it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A file changed this recently is read again next time: a second change
/// within the file system's time resolution would keep mtime and size.
const SETTLED: Duration = Duration::from_secs(2);

struct Entry {
    stamp: (u128, u64),
    text: String,
    /// The load that used it last.
    load: u64,
}

#[derive(Default)]
struct Texts {
    files: HashMap<PathBuf, Entry>,
    load: u64,
    /// Files read from disk by the current or last load.
    read: usize,
}

/// The kept texts of one workspace.
#[derive(Default)]
pub struct TextCache {
    texts: Mutex<Texts>,
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<TextCache>>> = const { RefCell::new(None) };
}

impl TextCache {
    /// Run a load with this cache. `reuse` false reads every file again (and
    /// keeps the new texts): after seogo's own write a file may have changed
    /// with the same mtime and size.
    pub fn during<T>(self: &Arc<Self>, reuse: bool, f: impl FnOnce() -> T) -> T {
        /// Ends the load also when `f` panics.
        struct End(Option<Arc<TextCache>>);
        impl Drop for End {
            fn drop(&mut self) {
                CURRENT.with(|c| *c.borrow_mut() = self.0.take());
            }
        }
        {
            let mut t = self.lock();
            t.load += 1;
            t.read = 0;
            if !reuse {
                t.files.clear();
            }
        }
        let end = End(CURRENT.with(|c| c.borrow_mut().replace(self.clone())));
        let r = f();
        drop(end);
        let mut t = self.lock();
        let load = t.load;
        t.files.retain(|_, e| e.load == load);
        r
    }

    /// Files the last load read from disk.
    pub fn last_read(&self) -> usize {
        self.lock().read
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Texts> {
        self.texts.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, path: &Path, read: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
        // the stamp before the read: a change in between is seen next time
        let stamp = crate::util::stamp(path);
        {
            let mut t = self.lock();
            let load = t.load;
            if let Some(e) = t.files.get_mut(path)
                && e.stamp == stamp
            {
                e.load = load;
                return Ok(e.text.clone());
            }
            t.read += 1;
        }
        let text = read()?;
        let mut t = self.lock();
        if settled(stamp.0) {
            let load = t.load;
            t.files.insert(path.to_path_buf(), Entry { stamp, text: text.clone(), load });
        } else {
            t.files.remove(path);
        }
        Ok(text)
    }
}

/// The mtime (nanoseconds since 1970) is known and [`SETTLED`] ago or more.
fn settled(mtime: u128) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    mtime > 0 && mtime + SETTLED.as_nanos() <= now
}

/// `read`, or the kept text of `path` when a load runs on this thread.
pub(crate) fn read_with(path: &Path, read: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    match CURRENT.with(|c| c.borrow().clone()) {
        Some(c) => c.get(path, read),
        None => read(),
    }
}
