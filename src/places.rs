//! Where the pictures of people lie, by those that are registered: where to
//! look for more, where to put new ones, and which rules keep them out of git.
//!
//! A rule on a folder is one line in `.gitignore`, but takes everything in it.
//! So one is only given for folders that hold nothing except such files;
//! otherwise it is a rule on the kind, which takes the registered files alone.

use crate::persona;
use crate::store::{Snapshot, Workspace};
use crate::util;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

/// Most rules for single folders. With more of them one on the kind is shorter.
const MOST_RULES: usize = 5;

/// Where somebody's pictures go.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub(crate) enum Place {
    /// A folder of folders, one for each person: `photos` of `photos/ada`.
    Shared(String),
    /// A folder in that of each person: `people` and `photos` of `people/0001-ada/photos`.
    Own(String, String),
}

pub(crate) struct Places {
    /// Where to look for pictures that are not registered.
    pub folders: Vec<String>,
    /// `path` of the rules for them. Empty: only a rule on the kind is safe.
    pub rules: Vec<String>,
    /// Where most of them are.
    pub put: Place,
}

struct People {
    folders: BTreeSet<String>,
    /// What a folder of theirs may be called.
    names: HashSet<String>,
}

fn plain(name: &str) -> String {
    util::nfc(name).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Whether `path` is `folder` or lies in it.
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

impl People {
    fn new(s: &Snapshot) -> People {
        let mut p = People { folders: BTreeSet::new(), names: HashSet::new() };
        for t in persona::people_types(&s.cfg) {
            for (_, n) in s.graph.of_type(&t) {
                let path = n.get_str("_path");
                let folder = path.rsplit('/').next().unwrap_or_default();
                // 0001-ada: also ada
                let short = folder.split_once('-').map_or("", |(_, rest)| rest);
                let names = [n.id.as_str(), &n.get_str("name"), &n.get_str("slug"), folder, short].map(plain);
                p.names.extend(names.into_iter().filter(|x| !x.is_empty()));
                if !path.is_empty() {
                    p.folders.insert(path);
                }
            }
        }
        p
    }

    /// The person's folder that `dir` is, or lies in.
    fn folder_of<'a>(&self, dir: &'a str) -> Option<&'a str> {
        let mut up = Some(dir).filter(|d| !d.is_empty());
        while let Some(d) = up {
            if self.folders.contains(d) {
                return Some(d);
            }
            up = d.rsplit_once('/').map(|(p, _)| p);
        }
        None
    }

    /// The folder in which `dir` has a folder of somebody's name.
    fn above(&self, dir: &str) -> Option<String> {
        let parts: Vec<&str> = dir.split('/').collect();
        let i = parts.iter().position(|p| self.names.contains(&plain(p)))?;
        Some(parts[..i].join("/"))
    }
}

/// Whether a rule on these folders takes nothing else with it.
struct Pure<'a> {
    root: &'a Path,
    people: &'a People,
    /// Files that belong in git.
    wanted: Vec<String>,
    /// What answered writes put there that are not saved yet.
    unsaved: std::sync::Arc<crate::waiting::Waiting>,
}

/// Whether a file with this name may go with the pictures.
fn goes_along(name: &str) -> bool {
    name.starts_with('.') || ["Thumbs.db", "desktop.ini"].contains(&name) || crate::files::media(name).is_some()
}

impl Pure<'_> {
    fn is(&self, folder: &str) -> bool {
        // a rule is a pattern: such a name would be read as one
        !folder.is_empty()
            && !folder.contains(['*', '?', '[', ']', '{', '}', '\\', '!', '#'])
            && !self.wanted.iter().any(|f| within(f, folder))
            && self.unsaved.paths().all(|f| !within(f, folder) || goes_along(f.rsplit('/').next().unwrap_or(f)))
            && {
                let mut dirs = vec![self.root.join(folder)];
                while let Some(d) = dirs.pop() {
                    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let Ok(ty) = e.file_type() else { return false };
                        if ty.is_dir() {
                            dirs.push(e.path());
                        } else if !goes_along(&name) {
                            return false;
                        }
                    }
                }
                true
            }
    }

    /// The same for a folder that many people share.
    fn shared(&self, folder: &str) -> bool {
        !self.people.folders.iter().any(|p| within(p, folder) || within(folder, p)) && self.is(folder)
    }
}

/// `files`: registered pictures, or some that are about to be.
pub(crate) fn of(s: &Snapshot, ws: &Workspace, files: &[&str]) -> Places {
    let root = ws.root.as_path();
    let people = People::new(s);
    let rc = s.cfg.resources.as_ref();
    let in_git = |kind: &str| rc.is_some_and(|r| r.kinds.iter().any(|k| k.name == kind && k.local_only == Some(false)));
    let registered = rc.into_iter().flat_map(|r| s.graph.of_type(&r.node_type)).map(|(_, n)| n);
    let wanted = registered.filter(|n| n.get_str("status") == "active" && in_git(&n.get_str("kind"))).flat_map(crate::parts::paths_of).collect();
    let pure = Pure { root, people: &people, wanted, unsaved: ws.unsaved() };

    let mut dirs: BTreeMap<&str, usize> = BTreeMap::new();
    for f in files {
        *dirs.entry(parent(f)).or_default() += 1;
    }
    // the folders of each place, and how many files are there
    let mut places: BTreeMap<Place, (Vec<&str>, usize)> = BTreeMap::new();
    let mut unknown = Vec::new();
    let mut loose = false;
    for (dir, n) in dirs {
        let place = match people.folder_of(dir) {
            // next to the documents of a person: no rule fits there
            Some(own) if own == dir => None,
            Some(own) => Some(Place::Own(parent(own).to_string(), dir[own.len() + 1..].split('/').next().unwrap_or_default().to_string())),
            None if dir.is_empty() => None,
            None => match people.above(dir) {
                Some(above) => Some(Place::Shared(above)),
                None => {
                    unknown.push((dir, n));
                    continue;
                }
            },
        };
        let Some(place) = place else {
            loose = true;
            continue;
        };
        let e = places.entry(place).or_default();
        e.0.push(dir);
        e.1 += n;
    }
    for (dir, n) in unknown {
        let there = places.keys().filter_map(|p| if let Place::Shared(b) = p { Some(b) } else { None }).find(|b| !b.is_empty() && within(dir, b)).cloned();
        let up = Some(parent(dir)).filter(|p| !p.is_empty()).unwrap_or(dir);
        let e = places.entry(Place::Shared(there.unwrap_or_else(|| up.to_string()))).or_default();
        e.0.push(dir);
        e.1 += n;
    }

    let (mut folders, mut rules) = (BTreeSet::new(), BTreeSet::new());
    for (place, (dirs, _)) in &places {
        match place {
            Place::Own(above, name) => {
                let each: Vec<String> = people.folders.iter().filter(|p| parent(p) == above).map(|p| format!("{p}/{name}")).collect();
                if !above.is_empty() && each.iter().all(|f| pure.is(f)) {
                    rules.insert(format!("{above}/*/{name}/**"));
                } else {
                    loose = true;
                }
                folders.extend(each.into_iter().filter(|f| root.join(f).is_dir()));
            }
            Place::Shared(above) => {
                // the folder of each person in it
                let first = |d: &&str| if *d == above { None } else { d[above.len()..].trim_start_matches('/').split('/').next().map(|x| join(above, x)) };
                let each: BTreeSet<String> = dirs.iter().filter_map(first).collect();
                let shared = !above.is_empty() && !people.folders.iter().any(|p| within(p, above) || within(above, p));
                if (dirs.contains(&above.as_str()) || each.len() > 1 || people.above(dirs[0]).is_some()) && pure.shared(above) {
                    rules.insert(format!("{above}/**"));
                } else if !dirs.contains(&above.as_str()) && each.len() <= MOST_RULES && each.iter().all(|f| pure.shared(f)) {
                    rules.extend(each.iter().map(|f| format!("{f}/**")));
                } else {
                    loose = true;
                }
                if shared { folders.extend([above.clone()]) } else { folders.extend(each) }
            }
        }
    }
    let put = places.into_iter().max_by_key(|(_, (_, n))| *n).map_or_else(|| Place::Shared("photos".into()), |(p, _)| p);
    if files.is_empty() {
        folders.insert("photos".to_string());
        rules.insert("photos/**".to_string());
    }
    if loose || rules.len() > MOST_RULES {
        rules.clear();
    }
    Places { folders: folders.into_iter().collect(), rules: rules.into_iter().collect(), put }
}
