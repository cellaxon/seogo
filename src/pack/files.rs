//! The files of a pack, from a folder or a zip, into memory. Every name is looked at before
//! anything is unpacked, and nothing is written to the disk.

use super::check::{Found, Rule};
use super::{manifest, zip};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// What a pack may have.
pub const MOST_ZIP: u64 = 50 << 20;
pub const MOST_ALL: u64 = 100 << 20;
pub const MOST_FILES: usize = 500;
const MOST_PATH: usize = 120;
const MOST_LEVELS: usize = 4;

pub struct File {
    pub path: String,
    pub data: Vec<u8>,
}

/// The files, and what is wrong with them. With something that is refused, not all are there.
pub struct Files {
    pub files: Vec<File>,
    pub found: Vec<Found>,
}

/// What a computer keeps for itself in a folder.
pub(crate) fn of_the_computer(rel: &str) -> bool {
    rel.split('/').any(|p| p.starts_with("._") || [".ds_store", "__macosx", "thumbs.db", "desktop.ini"].contains(&p.to_lowercase().as_str()))
}

/// What a computer puts beside the files of people. It is no part of a pack.
pub fn passed_over(rel: &str) -> bool {
    rel.split('/').any(|p| p.starts_with('.') || ["__macosx", "thumbs.db", "desktop.ini"].contains(&p.to_lowercase().as_str()))
}

/// The files and folders beginning with a dot that a person would miss: they are named, once each.
fn beside(names: &[Name], top: &str) -> Vec<Found> {
    let quiet = |p: &str| p.starts_with("._") || [".ds_store", ".gitignore", ".gitattributes"].contains(&p.to_lowercase().as_str());
    let mut all = BTreeSet::new();
    for path in names.iter().map(|n| inside(&n.path, top)) {
        let first = path.split('/').enumerate().find(|(_, p)| passed_over(p));
        if let Some((i, p)) = first.filter(|(_, p)| p.starts_with('.') && !quiet(p)) {
            let above: usize = path.split('/').take(i).map(|p| p.len() + 1).sum();
            all.insert(&path[..above + p.len()]);
        }
    }
    all.iter().map(|p| Found::new(Rule::UnknownFile, p, "it is passed over: a name that begins with a dot is no part of a pack")).collect()
}

/// Read them. An error is a place that cannot be read at all.
pub fn read(from: &Path) -> Result<Files, String> {
    // one that is part of seogo
    if let Some(files) = from.to_str().and_then(crate::starter::friends_pack) {
        return Ok(Files { files: files.into_iter().map(|(path, data)| File { path, data }).collect(), found: Vec::new() });
    }
    let about = std::fs::metadata(from).map_err(|e| format!("{}: {e}", crate::util::display_path(from)))?;
    if about.is_dir() { Ok(folder(from)) } else { file(from, about.len()) }
}

fn refused(found: Vec<Found>) -> Files {
    Files { files: Vec::new(), found }
}

fn too_large() -> Found {
    Found::new(Rule::Limit, "", format!("the files have more than {} MB together", MOST_ALL >> 20))
}

fn too_many() -> Found {
    Found::new(Rule::Limit, "", format!("there are more than {MOST_FILES} files"))
}

fn file(from: &Path, len: u64) -> Result<Files, String> {
    if len > MOST_ZIP {
        return Ok(refused(vec![Found::new(Rule::Limit, "", format!("the zip has more than {} MB", MOST_ZIP >> 20))]));
    }
    let f = std::fs::File::open(from).map_err(|e| format!("{}: {e}", crate::util::display_path(from)))?;
    Ok(from_zip(f))
}

/// The files of a zip.
pub fn from_zip(from: impl std::io::Read + std::io::Seek) -> Files {
    // (with folders, and with what a Mac adds for each file)
    let mut z = match zip::Zip::open(from, 4 * MOST_FILES) {
        Ok(z) => z,
        Err(f) => return refused(vec![f]),
    };
    // (`tar -a -cf a.zip .` writes `./` before every name, and that folder itself)
    let path = |name: &str| name.strip_prefix("./").unwrap_or(name).trim_end_matches('/').to_string();
    let itself = |e: &zip::Entry| !e.special && e.folder && e.name == "./";
    let all: Vec<(usize, Name)> = z
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !itself(e))
        .map(|(i, e)| (i, Name { path: path(&e.name), folder: e.folder, special: e.special }))
        .collect();
    let (at, names): (Vec<usize>, Vec<Name>) = all.into_iter().unzip();
    let (top, found) = look_at(&names, true);
    if !found.is_empty() {
        return refused(found);
    }
    let mut files = Vec::new();
    let mut left = MOST_ALL;
    for (i, n) in at.into_iter().zip(&names).filter(|(_, n)| !n.folder && !passed_over(&n.path)) {
        match z.read(i, left) {
            Ok(data) => {
                left -= data.len() as u64;
                files.push(File { path: inside(&n.path, &top).to_string(), data });
            }
            Err(f) => return refused(vec![f]),
        }
    }
    Files { files, found: beside(&names, &top) }
}

fn folder(root: &Path) -> Files {
    let mut names = Vec::new();
    let mut found = Vec::new();
    let mut todo = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        let mut inside: Vec<_> = match std::fs::read_dir(&dir).and_then(|d| d.collect::<Result<Vec<_>, _>>()) {
            Ok(d) => d,
            Err(e) => return refused(vec![Found::new(Rule::NotText, &rel, format!("it cannot be read ({e})"))]),
        };
        inside.sort_by_key(std::fs::DirEntry::file_name);
        for e in inside {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                found.push(Found::new(Rule::Name, &rel, "a name in this folder is no text in UTF-8"));
                continue;
            };
            // the repository that the pack lies in
            if rel.is_empty() && name == ".git" {
                continue;
            }
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let kind = match std::fs::symlink_metadata(e.path()) {
                Ok(m) => m.file_type(),
                Err(e) => return refused(vec![Found::new(Rule::NotText, &path, format!("it cannot be read ({e})"))]),
            };
            // (a link is not followed; one of the computer itself is no matter)
            if kind.is_dir() && !passed_over(&path) && path.split('/').count() <= MOST_LEVELS + 1 {
                todo.push((e.path(), path.clone()));
            }
            names.push(Name { path, folder: kind.is_dir(), special: !kind.is_dir() && !kind.is_file() });
            if names.len() > 4 * MOST_FILES {
                return refused(vec![too_many()]);
            }
        }
    }
    let (top, more) = look_at(&names, false);
    found.extend(more);
    if !found.is_empty() {
        return refused(found);
    }
    let mut files = Vec::new();
    let mut left = MOST_ALL;
    for n in names.iter().filter(|n| !n.folder && !passed_over(&n.path)) {
        let mut data = Vec::new();
        let read = std::fs::File::open(root.join(&n.path)).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, left + 1), &mut data));
        if let Err(e) = read {
            return refused(vec![Found::new(Rule::NotText, &n.path, format!("it cannot be read ({e})"))]);
        }
        if data.len() as u64 > left {
            return refused(vec![too_large()]);
        }
        left -= data.len() as u64;
        files.push(File { path: inside(&n.path, &top).to_string(), data });
    }
    Files { files, found: beside(&names, &top) }
}

struct Name {
    path: String,
    folder: bool,
    special: bool,
}

fn inside<'a>(path: &'a str, top: &str) -> &'a str {
    path.strip_prefix(top).unwrap_or(path)
}

/// Look at all names. The first answer is the one folder that everything is in, with a `/`, when the
/// list is not at the top. In a zip, everything counts as a file.
fn look_at(names: &[Name], zip: bool) -> (String, Vec<Found>) {
    let mut found = Vec::new();
    for n in names {
        if n.special {
            found.push(Found::new(Rule::Link, &n.path, "it is a link or another special file"));
        }
        if let Err(f) = plain(&n.path) {
            found.push(f);
        }
    }
    if !found.is_empty() {
        return (String::new(), found);
    }
    let ours = || names.iter().filter(|n| !passed_over(&n.path));
    let mut top = String::new();
    if !ours().any(|n| n.path == manifest::FILE) {
        let tops: BTreeSet<&str> = ours().map(|n| n.path.split('/').next().unwrap_or("")).collect();
        if let (Some(one), 1) = (tops.first(), tops.len())
            && ours().any(|n| n.path == format!("{one}/{}", manifest::FILE))
        {
            top = format!("{one}/");
        }
    }
    let within = |n: &Name| inside(&n.path, &top).to_string();
    // a backup says what it is, and nothing else about it matters
    if let Some(n) = ours().find(|n| ["backup.toml", "do-not-share.txt"].contains(&within(n).to_lowercase().as_str())) {
        return (top.clone(), vec![Found::new(Rule::Backup, &within(n), super::A_BACKUP)]);
    }
    if !ours().any(|n| within(n) == manifest::FILE) {
        let mut packs: Vec<&str> = ours().filter_map(|n| n.path.strip_suffix("/pack.toml")).collect();
        packs.sort_unstable();
        packs.truncate(10);
        let what = if packs.is_empty() {
            "there is no pack.toml".to_string()
        } else {
            format!("there is no pack.toml at the top, but there are packs in {}: give the folder of one of them", packs.join(", "))
        };
        return (top, vec![Found::new(Rule::Format, manifest::FILE, what)]);
    }
    if names.iter().filter(|n| !n.folder && (zip || !passed_over(&n.path))).count() > MOST_FILES {
        found.push(too_many());
    }
    let mut seen: HashMap<String, (String, bool)> = HashMap::new();
    // (the name of the one folder that everything is in says nothing)
    for n in names.iter().filter(|n| !n.folder || format!("{}/", n.path) != top) {
        let path = within(n);
        found.extend(what_is_it(&path, n.folder));
        if passed_over(&path) {
            continue;
        }
        if path.chars().count() > MOST_PATH || path.split('/').count() > MOST_LEVELS {
            found.push(Found::new(Rule::Limit, &path, format!("a path has at most {MOST_PATH} characters and {MOST_LEVELS} levels")));
        }
        // each folder above it is a name too, and the same folder may come again
        let mut upto = 0;
        for part in path.split('/') {
            upto += part.len();
            let (name, folder) = (&path[..upto], upto < path.len() || n.folder);
            upto += 1;
            match seen.get(&super::same_path(name)) {
                None => {
                    seen.insert(super::same_path(name), (name.to_string(), folder));
                }
                Some((other, was)) if other == name && folder && *was => {}
                Some((other, _)) => {
                    let what = if other == name { "it is there twice".to_string() } else { format!("{other} is the same name for some systems") };
                    found.push(Found::new(Rule::NameTwice, name, what));
                    break;
                }
            }
        }
    }
    (top, found)
}

/// Whether every system can have a file of this name, and only below the folder it is put into.
fn plain(path: &str) -> Result<(), Found> {
    let outside = |what: &str| Err(Found::new(Rule::Path, path, what));
    if path.contains('\\') {
        return outside(
            "its path is written with \\ and not with /. Compress-Archive of Windows PowerShell 5 does that: make the zip with Explorer or PowerShell 7",
        );
    }
    if path.starts_with('/') || path.contains(':') {
        return outside("a path has to begin in the pack and be written with /");
    }
    for part in path.split('/') {
        if matches!(part, "" | "." | "..") {
            return outside("a path must not lead out of the pack");
        }
        let why = crate::txn::portable_name(part).err().or_else(|| crate::txn::alias_name(part).map(Into::into)).or_else(|| crate::txn::not_on_windows(part));
        let unseen = part.chars().any(char::is_control) || !super::hidden::find(part).is_empty();
        if let Some(why) = why.or_else(|| unseen.then(|| "it has a character that cannot be seen".into())) {
            return Err(Found::new(Rule::Name, path, format!("not every system can have this name: {why}")));
        }
    }
    Ok(())
}

/// Folders and files that are made of what a pack never has.
const NOT_FOR_OTHERS: &[&str] = &[
    ".git",
    ".seogo",
    "memories",
    "memory",
    "rules",
    "seogo.toml",
    "agents.md",
    "rule.md",
    "rules.md",
    "memories.md",
    "memory.db",
    "people.jsonl",
    "rooms.jsonl",
    "resources.jsonl",
    "setup.toml",
];

/// Endings of what a system runs, by itself or at a double click.
const RUNS: &[&str] = &[
    "exe", "com", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "mjs", "cjs", "wsf", "wsh", "hta", "msi", "msix", "msp", "scr", "cpl", "dll",
    "sys", "so", "dylib", "sh", "bash", "zsh", "fish", "csh", "command", "app", "jar", "class", "py", "pyw", "pyc", "rb", "pl", "php", "lua", "lnk", "url",
    "desktop", "reg", "inf", "scf", "apk", "deb", "rpm", "dmg", "pkg", "iso", "appimage", "run", "wasm",
];

/// Whether a system runs a file of this name.
pub(crate) fn is_a_program(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    name.rsplit_once('.').is_some_and(|(_, ending)| RUNS.contains(&ending))
}

/// What a name alone says. `people/<key>/` is a name that the list gives.
fn what_is_it(path: &str, folder: bool) -> Option<Found> {
    let parts: Vec<String> = path.split('/').map(str::to_lowercase).collect();
    let key = |i: usize| i == 1 && parts[0] == "people" && (folder || parts.len() > 2) && manifest::is_key(&parts[1]);
    if parts.iter().enumerate().any(|(i, p)| !key(i) && NOT_FOR_OTHERS.contains(&p.as_str())) {
        return Some(Found::new(Rule::NotForOthers, path, "a pack has no memories, nothing about the user, no rules and no settings"));
    }
    if super::place(path).is_some() || (folder && key(parts.len() - 1)) {
        return None;
    }
    if crate::files::private(path) {
        return Some(Found::new(Rule::SecretFile, path, "files with this name usually hold a secret"));
    }
    if folder {
        return None;
    }
    let ending = parts.last().and_then(|p| p.rsplit_once('.')).map_or("", |(_, e)| e);
    (!passed_over(path) && RUNS.contains(&ending)).then(|| Found::new(Rule::Executable, path, "a pack has nothing that can be run"))
}

/// Whether the first bytes are those of a program or a script.
pub fn runs(b: &[u8]) -> bool {
    let binary = b.contains(&0);
    b.starts_with(b"#!")
        || b.starts_with(b"\x7FELF")
        || (b.starts_with(b"MZ") && binary)
        || [[0xFE, 0xED, 0xFA, 0xCE], [0xFE, 0xED, 0xFA, 0xCF], [0xCE, 0xFA, 0xED, 0xFE], [0xCF, 0xFA, 0xED, 0xFE], [0xCA, 0xFE, 0xBA, 0xBE]]
            .iter()
            .any(|m| b.starts_with(m))
}
