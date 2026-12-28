//! Memories that a rule in `.gitignore` keeps out of git while those of others are in it. Somebody
//! chose them, so they may be meant to be private although no owner is (`memory = "private"`,
//! [`crate::private`]). What gives memories away says so first. Only owners and numbers are named.

use crate::config::Config;
use crate::memory::MemoryItem;
use crate::private;
use crate::store::Workspace;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// What git says about the memories that are not private for seogo.
#[derive(Default)]
pub(crate) struct Hidden {
    seen: HashSet<String>,
    left_out: HashSet<String>,
    /// Why git could not say it.
    pub failed: Option<String>,
}

impl Hidden {
    pub fn of(root: &Path, cfg: &Config, items: &[MemoryItem]) -> Hidden {
        let mut h = Hidden::default();
        h.look(root, cfg, items);
        h
    }

    /// Ask git about those that it was not asked about yet, all at once. Without git there is
    /// nothing to say, nor for a store that is outside of the folder.
    pub fn look(&mut self, root: &Path, cfg: &Config, items: &[MemoryItem]) {
        let Some(base) = private::base(cfg).filter(|b| !Path::new(b).is_absolute() && !b.starts_with("..")) else { return };
        if self.failed.is_some() || !root.ancestors().any(|d| d.join(".git").exists()) {
            return;
        }
        let own = private::owners(cfg);
        let new: Vec<&MemoryItem> = items.iter().filter(|m| !private::is_owner(&own, &m.owner) && !self.seen.contains(&m.id)).collect();
        if new.is_empty() {
            return;
        }
        // (a database is asked about by the files it would be copied to, there or not)
        let files: Vec<String> = new.iter().map(|m| format!("{base}/{}/{}.md", m.owner, m.id)).collect();
        match private::not_ignored(root, &files) {
            Ok(open) => {
                let open: HashSet<String> = open.into_iter().collect();
                self.left_out.extend(new.iter().zip(&files).filter(|(_, f)| !open.contains(*f)).map(|(m, _)| m.id.clone()));
                self.seen.extend(new.into_iter().map(|m| m.id.clone()));
            }
            Err(e) => self.failed = Some(e),
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.left_out.contains(id)
    }

    /// This one, and not because the folder keeps no memory in git at all.
    pub fn chosen(&self, id: &str) -> bool {
        self.has(id) && !self.all()
    }

    /// The folder keeps no memory in git: nobody chose some of them.
    pub fn all(&self) -> bool {
        !self.left_out.is_empty() && self.left_out.len() == self.seen.len()
    }

    /// How many of these, by owner.
    pub fn owners<'a>(&self, items: impl IntoIterator<Item = &'a MemoryItem>) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        items.into_iter().filter(|m| self.has(&m.id)).for_each(|m| *out.entry(m.owner.clone()).or_default() += 1);
        out
    }
}

/// `12 memories of 0003, 0004`
pub(crate) fn counted(owners: &BTreeMap<String, usize>) -> String {
    let n: usize = owners.values().sum();
    let first: Vec<&str> = owners.keys().take(10).map(String::as_str).collect();
    let more = if owners.len() > first.len() { format!(" and {} more", owners.len() - first.len()) } else { String::new() };
    format!("{n} {} of {}{more}", if n == 1 { "memory" } else { "memories" }, first.join(", "))
}

/// The same for the folder, when git leaves some of the memories out and not all.
fn here(ws: &Workspace, cfg: &Config) -> Option<String> {
    let all = ws.memory().ok()??.backend.all().ok()?;
    let h = Hidden::of(&ws.root, cfg, &all);
    let owners = h.owners(&all);
    (!h.all() && !owners.is_empty()).then(|| counted(&owners))
}

/// For doctor.
pub(crate) fn warning(ws: &Workspace, cfg: &Config) -> Option<String> {
    here(ws, cfg).map(|n| {
        format!(
            "git leaves out {n}, but not the others. If they are private, keep them with an owner that has memory = \"private\" (docs/config.md#private-memory): only that keeps them out of backups and copies too. If not, take the rule out of .gitignore, or other computers do not get them"
        )
    })
}

/// For a copy of all memories.
pub(crate) fn note(ws: &Workspace, cfg: &Config) -> Option<String> {
    here(ws, cfg).map(|n| format!("git leaves out {n}, but not the others, so somebody may want them private; they are in this copy"))
}
