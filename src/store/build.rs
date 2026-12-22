//! Making a snapshot: from the files, or from the last one in memory with some
//! files and memory entries changed. Which one the workspace shows is
//! [`super::publish`].

use super::{Snapshot, Workspace, lock};
use crate::config::{Config, SourceDef};
use crate::graph::Graph;
use crate::inputs::{self, Changes, Inputs};
use crate::memory::{self, MemoryItem};
use crate::util;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

impl Workspace {
    /// Cheap signature of every source the graph depends on.
    pub fn signature(&self, cfg: &Config) -> u64 {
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
        if let Ok(Some(m)) = self.memory() {
            s.push_str(&m.backend.signature());
        }
        util::fnv64(s.as_bytes())
    }

    /// `base` with these files as they are now.
    pub(crate) fn with_files(&self, base: &Arc<Snapshot>, files: Vec<(String, Option<Vec<u8>>)>) -> Result<Arc<Snapshot>, String> {
        self.view(base, &base.cfg, files.into_iter().map(|(p, c)| (self.root.join(p), c)).collect(), &[])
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
    /// waiting writes on top.
    pub(super) fn load(&self, cfg: &Arc<Config>) -> Result<Arc<Snapshot>, String> {
        let last = lock(&self.inputs).clone();
        let (r, read) = self.build(cfg, inputs::From::Disk(last, self.waiting_changes()), || {
            crate::calllog::phase("load.memory", || {
                Ok(Arc::new(match self.memory()? {
                    Some(m) => m.backend.all()?,
                    None => Vec::new(),
                }))
            })
        });
        if !inputs::expired() {
            *lock(&self.inputs) = read;
        }
        r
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
