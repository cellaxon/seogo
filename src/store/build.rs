//! Making a snapshot: from the files, or from the last one in memory with some
//! files and memory entries changed. Which one the workspace shows is
//! [`super::publish`].

use super::{Snapshot, Workspace, lock};
use crate::config::{Config, SourceDef};
use crate::graph::Graph;
use crate::inputs::{self, Changes, Inputs};
use crate::memory::{self, MemoryItem};
use crate::touched::Touched;
use crate::util;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// A good reload: what the next one may use again.
pub(super) struct Last {
    pub(super) cfg: Arc<Config>,
    pub(super) inputs: Arc<Inputs>,
    memories: Arc<Vec<MemoryItem>>,
    /// The memory store's signature from before it was read.
    memory: String,
    /// The answered writes that were not in the files then: the entries have them.
    waited: Vec<String>,
}

impl Last {
    pub(super) fn of(s: &Snapshot, memory: String, waited: Vec<String>) -> Last {
        Last { cfg: s.cfg.clone(), inputs: s.inputs.clone(), memories: s.memories.clone(), memory, waited }
    }
}

/// What a reload may use from the last one.
pub(super) struct Reuse {
    pub(super) touched: Touched,
    /// The memory entries, when nothing changed there: their folder, if they
    /// are files.
    memories: Option<(Arc<Vec<MemoryItem>>, std::path::PathBuf)>,
}

impl Workspace {
    /// The writes that are answered and not in the files yet.
    pub(super) fn waiting_ops(&self) -> Vec<String> {
        self.waiting().writes().iter().map(|w| w.op.clone()).collect()
    }

    /// The memory store's part of the signature.
    pub(super) fn memory_signature(&self) -> String {
        self.memory().ok().flatten().map(|m| m.backend.signature()).unwrap_or_default()
    }

    /// Look at the paths that changed since `last`: (whether any of it is not
    /// as it was read, the memory signature now, what a reload may use again).
    pub(super) fn look_at(&self, last: &Last, touched: Touched, waited: &[String]) -> (bool, String, Reuse) {
        let files = self.memory().ok().flatten().filter(|m| m.backend.kind() == "markdown");
        let dir = files.and(last.cfg.memory.as_ref()).map(|m| self.root.join(m.path.trim_end_matches('/')));
        let same = dir.filter(|d| touched.trusts_folder(d) && last.waited == waited);
        let memory = if same.is_some() { last.memory.clone() } else { self.memory_signature() };
        let changed = memory != last.memory || last.inputs.differs(&touched);
        (changed, memory, Reuse { touched, memories: same.map(|d| (last.memories.clone(), d)) })
    }

    /// Cheap signature of every source the graph depends on.
    pub fn signature(&self, cfg: &Config) -> u64 {
        self.signature_with(cfg, &self.memory_signature())
    }

    /// [`Workspace::signature`] with a known part for the memory store.
    pub(super) fn signature_with(&self, cfg: &Config, memory: &str) -> u64 {
        let mut s = String::new();
        let st = |p: &Path, s: &mut String| {
            let (t, l) = util::stamp(p);
            s.push_str(&format!("{}:{t}:{l};", p.display()));
        };
        st(&self.config_path, &mut s);
        let ex = &cfg.settings.exclude;
        for t in &cfg.types {
            for src in &t.sources {
                match src {
                    SourceDef::Files { pattern, .. } => {
                        for p in pattern.list() {
                            for f in util::walk_glob(&self.root, &p, ex, false).unwrap_or_default() {
                                st(&f, &mut s);
                            }
                        }
                    }
                    SourceDef::Dirs { pattern, docs, detail, .. } => {
                        for p in pattern.list() {
                            for d in util::walk_glob(&self.root, &p, ex, true).unwrap_or_default() {
                                st(&d, &mut s);
                                for doc in docs {
                                    st(&d.join(doc), &mut s);
                                }
                                for g in detail {
                                    for f in util::walk_glob(&d, g, ex, false).unwrap_or_default() {
                                        st(&f, &mut s);
                                    }
                                    // folder listing for new detail files
                                    let base = util::glob_base(g);
                                    if !base.is_empty() {
                                        st(&d.join(base), &mut s);
                                    }
                                }
                            }
                        }
                    }
                    SourceDef::Records { path, .. } | SourceDef::Sections { path, .. } => st(&self.root.join(path), &mut s),
                    SourceDef::Events(e) => st(&self.root.join(&e.path), &mut s),
                    SourceDef::Inline { .. } => {}
                }
            }
        }
        for b in &cfg.bundles {
            for c in &b.cases {
                for p in &c.pick_docs {
                    st(&self.root.join(p), &mut s);
                }
            }
        }
        if let Some(r) = &cfg.resources {
            st(&self.root.join(&r.registry), &mut s);
        }
        // wiki pages (edited by people or other tools)
        if let Some(w) = &cfg.wiki {
            for p in w.pages.list() {
                for f in util::walk_glob(&self.root, &p, ex, false).unwrap_or_default() {
                    st(&f, &mut s);
                }
            }
        }
        s.push_str(memory);
        util::fnv64(s.as_bytes())
    }

    /// `base` with these files as they are now.
    pub(crate) fn with_files(&self, base: &Arc<Snapshot>, files: Vec<(String, Option<Vec<u8>>)>) -> Result<Arc<Snapshot>, String> {
        self.view(base, &base.cfg, files.into_iter().map(|(p, c)| (self.root.join(p), c)).collect(), &[])
    }

    /// The workspace as its files are, without what waits (and without the
    /// memory entries). Nobody sees it.
    pub(crate) fn as_saved(&self, cfg: &Arc<Config>) -> Result<Arc<Snapshot>, String> {
        let last = lock(&self.inputs).clone();
        self.build(cfg, inputs::From::Disk(last, Changes::default(), None), || Ok(Default::default())).0
    }

    /// Build `base` again with changed files and memory entries, from memory.
    pub(super) fn view(&self, base: &Snapshot, cfg: &Arc<Config>, files: Changes, items: &[MemoryItem]) -> Result<Arc<Snapshot>, String> {
        let memories = match (items.is_empty(), self.memory()?) {
            // a database answers from its own memory or index
            (false, Some(m)) if m.backend.kind() != "markdown" => Arc::new(m.backend.all()?),
            (false, _) => {
                let mut all = base.memories.to_vec();
                items.iter().for_each(|m| memory::markdown::put_in_order(&mut all, m));
                Arc::new(all)
            }
            (true, _) => base.memories.clone(),
        };
        crate::calllog::phase("snapshot.in_memory", || self.build(cfg, inputs::From::Memory(base.inputs.clone(), files), || Ok(memories)).0)
    }

    /// Load everything from disk (unchanged files from the last load), with the
    /// waiting writes on top. With [`Reuse`] only what changed is looked at.
    /// Without it, when a file that was found is gone, the folders are read once more.
    /// A file of the settings that is not there may be one that is just being
    /// replaced: it is looked for a few times more.
    pub(super) fn load(&self, cfg: &Arc<Config>, reuse: Option<Reuse>) -> Result<Arc<Snapshot>, String> {
        let all = reuse.is_none();
        let (r, read) = self.load_once(cfg, reuse);
        let (r, read) = if all && r.is_err() && read.vanished && !inputs::expired() {
            inputs::look_again();
            self.load_once(cfg, None)
        } else {
            (r, read)
        };
        let (mut r, mut read) = (r, read);
        for pause in super::AWAY {
            if !all || inputs::expired() || !r.as_ref().is_err_and(|e| e.contains(crate::graph::NO_FILE)) {
                break;
            }
            std::thread::sleep(pause);
            inputs::look_again();
            (r, read) = self.load_once(cfg, None);
        }
        if !inputs::expired() {
            *lock(&self.inputs) = read;
        }
        r
    }

    fn load_once(&self, cfg: &Arc<Config>, reuse: Option<Reuse>) -> (Result<Arc<Snapshot>, String>, Arc<Inputs>) {
        let last = lock(&self.inputs).clone();
        let (touched, memories) = reuse.map_or((None, None), |r| (Some(r.touched), r.memories));
        crate::txn::fault::run("load_begin");
        let waiting = self.waiting_changes();
        self.build(cfg, inputs::From::Disk(last, waiting, touched), || {
            crate::calllog::phase("load.memory", || {
                if let Some((all, dir)) = memories
                    && inputs::keep(&dir)
                {
                    return Ok(all);
                }
                Ok(Arc::new(match self.memory()? {
                    Some(m) => m.backend.all()?,
                    None => Vec::new(),
                }))
            })
        })
    }

    fn build(
        &self,
        cfg: &Arc<Config>,
        from: inputs::From,
        memories: impl FnOnce() -> Result<Arc<Vec<MemoryItem>>, String>,
    ) -> (Result<Arc<Snapshot>, String>, Arc<Inputs>) {
        let start = Instant::now();
        let derived = lock(&self.waiting).derived().map(|p| self.root.join(p)).collect();
        let (r, read) = inputs::record(from, derived, || {
            let memories = memories()?;
            let graph = crate::calllog::phase("load.graph", || Graph::build(cfg, &self.root, &memories))?;
            Ok((graph, memories))
        });
        let inputs = Arc::new(read);
        let r = r.map(|(graph, memories)| {
            let (load_ms, loaded_at) = (start.elapsed().as_millis(), util::now_rfc3339());
            Arc::new(Snapshot { cfg: cfg.clone(), graph, load_ms, loaded_at, inputs: inputs.clone(), memories })
        });
        (r, inputs)
    }
}
