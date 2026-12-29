//! A second copy of the files that git does not have.

use super::tracking::{Rules, classify, is_half_copy, registered_kinds, walk};
use super::{SETUP_FILE, Setup, load};
use crate::store::Workspace;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The per-PC mirror folder (local config `[mirror] path`).
pub fn mirror_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    Ok(crate::local::load(root)?.mirror.and_then(|m| m.path).map(|p| PathBuf::from(crate::perms::expand(&p))))
}

/// Copy excluded files to the mirror and missing ones back. Never deletes or
/// overwrites: a file that differs on both sides is reported. Files with the
/// same size and time count as the same ([`Seen`]) unless `compare` is set.
pub fn mirror(ws: &Workspace, dry_run: bool, compare: bool) -> Result<Value, String> {
    let r = mirror_now(ws, dry_run, compare);
    if !dry_run {
        note_mirror(&ws.root, &r);
    }
    r
}

const LAST_MIRROR: &str = "mirror-last.json";

/// Note how the last run ended, for `seogo doctor` and `seogo summary`: nobody
/// may be there to see it. Without a mirror on this PC there is nothing to note.
pub(crate) fn note_mirror(root: &Path, r: &Result<Value, String>) {
    let (error, left, differ) = match r {
        Ok(v) if v["compared"].is_null() => return,
        Ok(v) => (v["error"].clone(), v["left_count"].as_u64().unwrap_or(0), v["differ"].as_array().map_or(0, Vec::len)),
        Err(e) => (json!(e), 0, 0),
    };
    let text = json!({"time": crate::util::now_rfc3339(), "error": error, "left": left, "differ": differ}).to_string();
    let _ = crate::txn::local_folder(root, &[], true).and_then(|d| crate::util::replace_file(&d.join(LAST_MIRROR), text.as_bytes()));
}

/// {time, error, left, differ} of the last run, when the mirror is on and this PC has a folder for it.
pub(crate) fn last_mirror(root: &Path) -> Option<Value> {
    let on = load(root).ok()??.resources.mirror.is_some_and(|m| m.enabled) && !matches!(mirror_dir(root), Ok(None));
    on.then(|| std::fs::read(crate::txn::local_dir(root).join(LAST_MIRROR)).ok()).flatten().and_then(|t| serde_json::from_slice(&t).ok())
}

fn mirror_now(ws: &Workspace, dry_run: bool, compare: bool) -> Result<Value, String> {
    let setup = load(&ws.root)?.ok_or(format!("no {SETUP_FILE}"))?;
    if !setup.resources.mirror.as_ref().is_some_and(|m| m.enabled) {
        return Ok(json!({"enabled": false}));
    }
    let Some(dir) = mirror_dir(&ws.root)? else {
        return Ok(
            json!({"enabled": true, "note": format!("set [mirror] path in {} to use the mirror on this computer", crate::util::display_path(&crate::local::path(&ws.root)))}),
        );
    };
    if !dir.is_dir() {
        return Err(format!("mirror folder {} is not reachable", crate::util::display_path(&dir)));
    }
    mirror_in(ws, &setup, &dir, dry_run, compare)
}

/// `seogo mirror --private yes|no`.
pub fn allow_private_mirror(ws: &Workspace, yes: bool) -> Result<Value, String> {
    crate::private::allow_mirror(ws, yes)
}

/// [`mirror`] with this folder.
pub fn mirror_in(ws: &Workspace, setup: &Setup, dir: &Path, dry_run: bool, compare: bool) -> Result<Value, String> {
    let rules = Rules::new(&setup.resources.tracking, registered_kinds(ws));
    if !dry_run {
        crate::moves::settle_mirror(&ws.root, &*ws.config()?, dir);
    }
    let behind = crate::moves::left_behind(&ws.root, &*ws.config()?);
    let mut up = Vec::new();
    let mut down = Vec::new();
    let mut differ = Vec::new();
    // a write that was answered meanwhile, and saved after this, decides what its file says
    let waiting = ws.unsaved();
    let waits = |rel: &str| crate::files::waits(&waiting, rel).is_some();
    // private memory needs a word of its own, whatever the rules say
    let cfg = ws.config()?;
    let places = crate::private::places(&cfg);
    // (and the notes of the store beside it are of this PC: they may have such texts too)
    let private = |rel: &str| places.iter().any(|p| crate::private::below(p, rel)) || rel.split('/').any(|part| part == ".locks");
    let local: Vec<(String, String, Option<usize>)> =
        classify(ws, setup).into_iter().filter(|(rel, st, _)| st == "exclude" && !waits(rel) && !private(rel)).collect();
    let mut seen = Seen::load(&ws.root, dir);
    let mut compared = 0;
    // files that could not be read or copied, e.g. open in another program:
    // the others go on
    let mut left: Vec<Value> = Vec::new();
    let mut leave = |rel: &str, e: String, seen: &mut Seen| {
        left.push(json!({"path": rel, "why": e}));
        seen.keep(rel);
        // nothing works any more when the drive is gone
        if dir.is_dir() { Ok(()) } else { Err(format!("mirror folder {} is not reachable any more", crate::util::display_path(dir))) }
    };
    let mut gone = None;
    for (rel, _, _) in &local {
        let src = ws.root.join(rel);
        let dst = dir.join(rel);
        let one = || -> Result<Pair, String> {
            if !dst.exists() {
                return if dry_run { Ok(Pair::Missing(None)) } else { copy_new(&src, &dst).map(|s| Pair::Missing(Some(s))) };
            }
            let now = stamps(&src, &dst).ok_or("its size and time cannot be read")?;
            if !compare && let Some(same) = seen.known(rel, now) {
                return Ok(Pair::Both { same, read: false, stamps: Some(now) });
            }
            // another size is another content
            let read = now.0.0 == now.1.0;
            let hash = |p: &Path| crate::txn::sha256_file(p, u64::MAX).map(|(h, _)| h);
            let same = read && hash(&src)? == hash(&dst)?;
            // (not when one of them was changed while it was read)
            Ok(Pair::Both { same, read, stamps: (stamps(&src, &dst) == Some(now)).then_some(now) })
        };
        match one() {
            Ok(Pair::Missing(s)) => {
                up.push(rel.clone());
                seen.note(rel, true, s);
            }
            Ok(Pair::Both { same, read, stamps }) => {
                compared += usize::from(read);
                seen.note(rel, same, stamps);
                if !same {
                    differ.push(rel.clone());
                }
            }
            Err(e) => {
                if let Err(e) = leave(rel, e, &mut seen) {
                    gone = Some(e);
                    break;
                }
            }
        }
    }
    let protected = crate::write::protected_paths(ws, &cfg);
    let (there, half) = if gone.is_none() { walk(dir, &[]) } else { Default::default() };
    let cleared =
        if dry_run || gone.is_some() { 0 } else { clear_half_copies(&ws.root, dir, half, there.iter().chain(local.iter().map(|(rel, ..)| rel)), &mut seen) };
    for rel in there {
        let size = std::fs::metadata(dir.join(&rel)).map(|m| m.len()).unwrap_or(0);
        if rules.store_of(&rel, size).0 != "exclude" || ws.root.join(&rel).exists() || waits(&rel) || private(&rel) {
            continue;
        }
        // (its folder has another name by now, and the new place was not free)
        if crate::txn::protected(&rel, &protected).is_some() || behind.iter().any(|b| crate::config::in_folder(&rel, b)) {
            continue;
        }
        let copied = crate::txn::safe_path(&ws.root, &rel).and_then(|dst| if dry_run { Ok(None) } else { copy_new(&dir.join(&rel), &dst).map(Some) });
        match copied {
            Ok(s) => {
                seen.note(&rel, true, s.map(|(there, here)| (here, there)));
                down.push(rel);
            }
            Err(e) => {
                if let Err(e) = leave(&rel, e, &mut seen) {
                    gone = Some(e);
                    break;
                }
            }
        }
    }
    let n = left.len();
    let mut errors: Vec<String> = Vec::new();
    if n > 0 {
        errors.push(format!("{n} file(s) could not be copied or compared; the next run tries them again"));
        left.truncate(MOST_LEFT);
    }
    if let Some(e) = gone {
        seen.keep_all();
        errors.push(e);
    }
    if !dry_run && let Err(e) = seen.save(&ws.root) {
        errors.push(format!("what was compared could not be noted, so the next run reads it again: {e}"));
    }
    let mut v = json!({"enabled": true, "dry_run": dry_run, "to_mirror": up, "from_mirror": down, "differ": differ, "compared": compared});
    if n > 0 {
        v["left"] = json!(left);
        v["left_count"] = json!(n);
    }
    match crate::private::mirror(ws, dir, dry_run) {
        Ok(None) => {}
        Ok(Some(p)) => v["private"] = p,
        Err(e) => errors.push(format!("private memory: {e}")),
    }
    if cleared > 0 {
        v["half_copies_deleted"] = json!(cleared);
    }
    if !errors.is_empty() {
        v["error"] = json!(errors.join("; "));
    }
    Ok(v)
}

/// Delete what copies left behind that were cut off, on both sides: names that
/// [`copy_new`] made, a day after this PC first saw them, when they have not
/// grown. Another PC may be copying to the mirror right now, and neither the
/// time of such a file (a copy gets that of its source) nor the clock of a
/// network drive says since when.
fn clear_half_copies<'a>(root: &Path, dir: &Path, there: Vec<String>, files: impl Iterator<Item = &'a String>, seen: &mut Seen) -> usize {
    const DAY: i64 = 86_400;
    // here only next to the files that are copied
    let folders: std::collections::BTreeSet<&str> = files.map(|f| f.rsplit_once('/').map_or("", |(dir, _)| dir)).collect();
    let names = |folder: &&str| -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else { return Vec::new() };
        let files = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()));
        files.map(|e| crate::util::rel(root, &e.path())).collect()
    };
    let here = folders.iter().flat_map(names).map(|rel| ("here", root.join(&rel), rel));
    let there = there.into_iter().map(|rel| ("mirror", dir.join(&rel), rel));
    let now = crate::util::now_secs();
    let mut deleted = 0;
    for (side, path, rel) in here.chain(there).filter(|(.., rel)| is_half_copy(rel.rsplit('/').next().unwrap_or(rel))) {
        let Ok(size) = std::fs::symlink_metadata(&path).map(|m| m.len()) else { continue };
        let key = format!("{side}/{rel}");
        let first = seen.half_before.get(&key).filter(|(_, before)| *before == size).map_or(now, |(first, _)| (*first).min(now));
        if now - first >= DAY && std::fs::remove_file(&path).is_ok() {
            deleted += 1;
        } else {
            seen.half.insert(key, (first, size));
        }
    }
    deleted
}

/// Most files that [`mirror`] names with why they were left.
const MOST_LEFT: usize = 20;

/// What a file is on both sides, by [`mirror`].
enum Pair {
    /// Only here; copied, with the size and time of both.
    Missing(Option<(Stamp, Stamp)>),
    /// `read`: both were read. `stamps`: None when one changed meanwhile.
    Both { same: bool, read: bool, stamps: Option<(Stamp, Stamp)> },
}

/// Size and time (ms since 1970) of a file.
type Stamp = (u64, i64);

fn stamp(m: &std::fs::Metadata) -> Option<Stamp> {
    let ms = |d: Duration| d.as_millis() as i64;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(ms).unwrap_or_else(|e| -ms(e.duration()))))
}

fn stamps(a: &Path, b: &Path) -> Option<(Stamp, Stamp)> {
    let of = |p: &Path| std::fs::metadata(p).ok().as_ref().and_then(stamp);
    Some((of(a)?, of(b)?))
}

/// Network drives and FAT keep times in steps of up to two seconds.
const SAME_TIME_MS: i64 = 2000;

/// What was found out about pairs of files when they were last read or copied,
/// with the size and time of both: thousands of photos are not read again in
/// every sync, also where the mirror gives its files times of its own.
#[derive(Default)]
struct Seen {
    mirror: String,
    before: std::collections::HashMap<String, (Stamp, Stamp)>,
    now: std::collections::BTreeMap<String, (Stamp, Stamp)>,
    /// The same for pairs with different content: they are named in every run
    /// until somebody changes one of them.
    differed: std::collections::HashMap<String, (Stamp, Stamp)>,
    differ: std::collections::BTreeMap<String, (Stamp, Stamp)>,
    /// Half copies: when this PC first saw them (seconds since 1970), and their size.
    half_before: std::collections::HashMap<String, (i64, u64)>,
    half: std::collections::HashMap<String, (i64, u64)>,
}

impl Seen {
    const FILE: &str = "mirror-seen.json";

    fn load(root: &Path, mirror: &Path) -> Seen {
        let mirror = crate::util::display_path(mirror);
        let path = crate::txn::local_folder(root, &[], false).map(|d| d.join(Self::FILE));
        let v: Value = path.ok().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        if v["mirror"] != mirror.as_str() {
            return Seen { mirror, ..Default::default() };
        }
        let list = |name: &str| serde_json::from_value(v[name].clone()).unwrap_or_default();
        let half_before = serde_json::from_value(v["half"].clone()).unwrap_or_default();
        Seen { before: list("files"), differed: list("differ"), half_before, mirror, ..Default::default() }
    }

    /// Whether the two have the same content, if that is known without reading.
    fn known(&self, rel: &str, now: (Stamp, Stamp)) -> Option<bool> {
        match (self.before.get(rel), self.differed.get(rel)) {
            (Some(s), _) => (*s == now).then_some(true),
            (_, Some(s)) => (*s == now).then_some(false),
            // never seen: the time is what a copy keeps
            (None, None) => (now.0.0 == now.1.0 && (now.0.1 - now.1.1).abs() <= SAME_TIME_MS).then_some(true),
        }
    }

    fn note(&mut self, rel: &str, same: bool, stamps: Option<(Stamp, Stamp)>) {
        let list = if same { &mut self.now } else { &mut self.differ };
        list.extend(stamps.map(|s| (rel.to_string(), s)));
    }

    /// Not looked at this time: what was known stays known.
    pub(super) fn keep(&mut self, rel: &str) {
        self.now.extend(self.before.get(rel).map(|s| (rel.to_string(), *s)));
        self.differ.extend(self.differed.get(rel).map(|s| (rel.to_string(), *s)));
    }

    /// The same for all that were not looked at.
    fn keep_all(&mut self) {
        self.half = std::mem::take(&mut self.half_before);
        let all: Vec<String> = self.before.keys().chain(self.differed.keys()).cloned().collect();
        for rel in all.iter().filter(|r| !self.now.contains_key(*r) && !self.differ.contains_key(*r)).collect::<Vec<_>>() {
            self.keep(rel);
        }
    }

    fn save(self, root: &Path) -> Result<(), String> {
        let text = json!({"mirror": self.mirror, "files": self.now, "differ": self.differ, "half": self.half}).to_string();
        crate::util::replace_file(&crate::txn::local_folder(root, &[], true)?.join(Self::FILE), text.as_bytes())
    }
}

/// Copy `src` to `dst`, where nothing is yet, with its time. For a file that is
/// not in git the copy may be the only one there is, so it gets its name only
/// when it is whole, on the disk, and of a file that nobody changed meanwhile.
/// Gives the size and time of both.
fn copy_new(src: &Path, dst: &Path) -> Result<(Stamp, Stamp), String> {
    let at = |p: &Path, e: std::io::Error| format!("{}: {e}", crate::util::display_path(p));
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(|e| at(d, e))?;
    }
    // a name of its own: two PCs may copy the same file to one mirror
    let name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dst.with_file_name(format!(".{name}.{}.seogo-tmp", &crate::util::random_hex()[..8]));
    let copy = || {
        let of = || std::fs::metadata(src).and_then(|m| Ok((m.len(), m.modified()?, stamp(&m)))).map_err(|e| at(src, e));
        let before = of()?;
        let bytes = std::fs::copy(src, &tmp).map_err(|e| at(src, e))?;
        crate::txn::fault::run("mirror_copied");
        if of()? != before || bytes != before.0 {
            return Err("it was changed while it was copied".to_string());
        }
        // (a read-only file has a read-only copy, which cannot be opened to write)
        let mode = std::fs::metadata(&tmp).map_err(|e| at(&tmp, e))?.permissions();
        let read_only = mode.readonly();
        if read_only {
            writable(&tmp, &mode).map_err(|e| at(&tmp, e))?;
        }
        let f = std::fs::File::options().write(true).open(&tmp).map_err(|e| at(&tmp, e))?;
        // the time is only a help for the next comparison
        let _ = f.set_modified(before.1);
        f.sync_all().map_err(|e| at(&tmp, e))?;
        drop(f);
        if read_only {
            let _ = std::fs::set_permissions(&tmp, mode);
        }
        if std::fs::symlink_metadata(dst).is_ok() {
            return Err("somebody else put it there meanwhile".to_string());
        }
        std::fs::rename(&tmp, dst).map_err(|e| at(dst, e))?;
        let there = std::fs::metadata(dst).ok().as_ref().and_then(stamp);
        before.2.zip(there).ok_or_else(|| "its size and time cannot be read".to_string())
    };
    copy().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Let the owner write to a copy.
fn writable(p: &Path, mode: &std::fs::Permissions) -> std::io::Result<()> {
    let mut mode = mode.clone();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        mode.set_mode(mode.mode() | 0o200);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    mode.set_readonly(false);
    std::fs::set_permissions(p, mode)
}
