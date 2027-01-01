//! What belongs to a registered file and is no file of its own in the lists: its
//! `preview`, a small picture of it, e.g. of a video, and its `source`, the SVG that
//! a picture was drawn from. Others make a preview, seogo only keeps where it is; the
//! source is a copy that seogo put there itself.
//!
//! Whoever asks for the paths of registered files asks [`paths_of`]: what belongs to a
//! file goes where its file goes, and stays out of git with it.

use crate::config::ResourcesConfig;
use crate::graph::Node;
use crate::media::{MEDIA, SHOWN};
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::waiting::Waiting;
use crate::{files, resources, txn, write};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::path::Path;
use std::time::SystemTime;

/// The files of a registered one, by their use ([`PREVIEW`], [`SOURCE`]): `path`,
/// `sha256`, `bytes`, and `of` which file it is, its hash and `of_bytes`.
pub(crate) const PARTS: &str = "_parts";

pub(crate) const PREVIEW: &str = "preview";

/// The SVG of a drawn picture. It is never shown: the picture is.
pub(crate) const SOURCE: &str = "source";

/// Where the source of a picture lies: next to it, with its name.
pub(crate) fn source_path(rel: &str) -> String {
    let (dir, file) = rel.rsplit_once('/').map_or(("", rel), |(d, f)| (&rel[..d.len() + 1], f));
    format!("{dir}{}.svg", file.rsplit_once('.').map_or(file, |(stem, _)| stem))
}

/// The parts by their use and path, as far as they have one.
fn parts(n: &Node) -> impl Iterator<Item = (&str, &Map<String, Value>, &str)> {
    let all = n.fields.get(PARTS).and_then(Value::as_object);
    all.into_iter().flatten().filter_map(|(k, p)| Some((k.as_str(), p.as_object()?, p.get("path")?.as_str()?)))
}

/// A file and what is registered of it.
pub(crate) struct Entry {
    pub path: String,
    pub sha256: String,
    pub bytes: String,
}

/// The registered file and those that belong to it.
pub(crate) fn entries_of(n: &Node) -> Vec<Entry> {
    let own = Entry { path: n.get_str("path"), sha256: n.get_str("sha256"), bytes: n.get_str("bytes") };
    let get = |p: &Map<String, Value>, k: &str| p.get(k).map(value_str).unwrap_or_default();
    std::iter::once(own).chain(parts(n).map(|(_, p, path)| Entry { path: path.into(), sha256: get(p, "sha256"), bytes: get(p, "bytes") })).collect()
}

pub(crate) fn paths_of(n: &Node) -> Vec<String> {
    std::iter::once(n.get_str("path")).chain(previews(n)).collect()
}

/// The paths of what only belongs to this file.
pub(crate) fn previews(n: &Node) -> impl Iterator<Item = String> + '_ {
    parts(n).map(|(_, _, path)| path.to_string())
}

/// What belongs to it for this use: path and hash.
pub(crate) fn part_of<'n>(n: &'n Node, what: &str) -> Option<(&'n str, String)> {
    parts(n).find(|(k, ..)| *k == what).map(|(_, p, path)| (path, p.get("sha256").map(value_str).unwrap_or_default()))
}

/// Its preview: path and hash.
pub(crate) fn preview_of(n: &Node) -> Option<(&str, String)> {
    part_of(n, PREVIEW)
}

/// A registered file, other than the one with this id, that this path belongs to. (Two PCs may have
/// registered one path each.)
pub(crate) fn of_another<'s>(s: &'s Snapshot, rc: &'s ResourcesConfig, id: &str, rel: &str) -> Option<&'s Node> {
    let same = |p: &str| util::nfc(p).to_lowercase() == util::nfc(rel).to_lowercase();
    s.graph.of_type(&rc.node_type).map(|(_, n)| n).find(|n| n.id != id && n.get_str("status") != "purged" && paths_of(n).iter().any(|p| same(p)))
}

/// The source of a picture that is deleted or gets another one. None: it has none. `Err`: why that
/// file stays as it is.
pub(crate) fn own_source(ws: &Workspace, s: &Snapshot, rc: &ResourcesConfig, n: &Node) -> Result<Option<String>, String> {
    let Some((path, hash)) = part_of(n, SOURCE) else { return Ok(None) };
    if let Some(other) = of_another(s, rc, &n.id, path) {
        return Err(format!("the SVG {path} stays: {} uses it too", other.id));
    }
    // (git may have written it with other line ends)
    let is_it = |b: &[u8]| {
        let text = String::from_utf8_lossy(b).replace("\r\n", "\n");
        [b, text.as_bytes(), text.replace('\n', "\r\n").as_bytes()].into_iter().any(|b| txn::sha256(b) == hash)
    };
    match crate::accept::read(ws, path)? {
        Some(b) if !is_it(&b) => Err(format!("the SVG {path} stays: somebody changed it")),
        _ => Ok(Some(path.into())),
    }
}

/// The paths of all sources: whatever is in them, they stay as they were drawn from.
pub(crate) fn sources(s: &Snapshot) -> std::collections::HashSet<String> {
    let Some(rc) = &s.cfg.resources else { return Default::default() };
    s.graph.of_type(&rc.node_type).filter_map(|(_, n)| Some(part_of(n, SOURCE)?.0.replace('\\', "/"))).collect()
}

/// What a call that keeps a file says of its preview when the file is registered already.
/// `given`: the call has one, which was not used.
pub(crate) fn of_known(ws: &Workspace, n: &Node, given: bool) -> Option<String> {
    let there = preview_of(n).map(|(path, _)| ws.is_file(path));
    let said = match (given, there) {
        (true, Some(true)) => "it has its preview already, so the one of this call was not used",
        (true, Some(false)) => "the preview of this call was not used, and the registered one is not on this computer",
        (true, None) => "the preview of this call was not used, and it has none",
        (false, Some(false)) => "its preview is not on this computer",
        (false, _) => return None,
    };
    Some(format!("{said}. To give it one, call resource_update with id = \"{}\" and preview = <the path of a picture in the workspace>", n.id))
}

/// `_parts` with other paths, where `to` has one. None: nothing changes.
pub(crate) fn moved(n: &Node, to: impl Fn(&str) -> Option<String>) -> Option<Value> {
    let mut all = n.fields.get(PARTS)?.clone();
    let mut any = false;
    for (k, _, path) in parts(n) {
        if let Some(new) = to(path).filter(|t| t != path) {
            all[k]["path"] = json!(new);
            any = true;
        }
    }
    any.then_some(all)
}

/// A preview that was looked at before the write.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    rel: String,
    hash: String,
    bytes: u64,
    changed: SystemTime,
}

impl Seen {
    pub fn rel(&self) -> &str {
        &self.rel
    }

    /// Whether it is still that file.
    pub fn still(&self, ws: &Workspace) -> bool {
        resources::stamp(&ws.root.join(&self.rel)).is_ok_and(|now| now == (self.bytes, self.changed))
    }
}

/// Where the preview of this file is, by a pattern: `{dir}` is the folder of the
/// file, `{stem}` its name without the ending, `{file}` the whole name.
fn place(pattern: &str, path: &str) -> String {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let at = util::render_template(&pattern.replace('\\', "/"), |k| match k {
        "dir" => Some(dir.into()),
        "stem" => Some(stem.into()),
        "file" => Some(file.into()),
        _ => Some(format!("{{{k}}}")),
    });
    if dir.is_empty() && pattern.starts_with("{dir}") { at.trim_start_matches('/').to_string() } else { at }
}

/// For more than one file it has to be a pattern, or all would have the same one.
pub(crate) fn for_many(pattern: &str) -> Result<(), String> {
    if pattern.contains("{stem}") || pattern.contains("{file}") {
        return Ok(());
    }
    Err("preview for many files needs {stem} (the name of each file without its ending), e.g. \"{dir}/thumbs/{stem}.webp\"".into())
}

/// Look at the preview of the file `path`.
pub(crate) fn look(ws: &Workspace, rc: &ResourcesConfig, (waiting, protected): (&Waiting, &[String]), pattern: &str, path: &str) -> Result<Seen, String> {
    let rel = resources::settled(ws, &place(pattern, path));
    let wrong = |why: &str| format!("preview {rel}: {why}");
    let p = resources::allowed(ws, waiting, &rel, protected).map_err(|e: Cow<str>| wrong(&e))?;
    if util::nfc(&rel) == util::nfc(path) {
        return Err(wrong("that is the file itself"));
    }
    if files::media(&rel) != Some("image") {
        return Err(wrong("not a picture"));
    }
    let read = resources::read_before(&p).map_or_else(|| resources::read(&p, rc.max_bytes), Ok);
    let (hash, bytes, changed) = read.map_err(|e| wrong(&e))?;
    Ok(Seen { rel, hash, bytes, changed })
}

/// Which file it is the preview of: its hash and size.
pub(crate) type Of = (String, u64);

fn part((path, hash, bytes): (&str, &str, u64), of: &Of) -> Value {
    json!({"path": path, "sha256": hash, "bytes": bytes, "of": of.0, "of_bytes": of.1})
}

/// `_parts` of a new file: what belongs to it, by its use. None: nothing.
pub(crate) fn new<'a>(files: impl IntoIterator<Item = (&'a str, (&'a str, &'a str, u64))>, of: &Of) -> Option<Value> {
    let all: Map<String, Value> = files.into_iter().map(|(what, file)| (what.to_string(), part(file, of))).collect();
    (!all.is_empty()).then(|| all.into())
}

/// `_parts` of a registered file that is another one from now on: with this source, or without one.
pub(crate) fn with_source(n: &Node, file: Option<(&str, &str, u64)>, of: &Of) -> Value {
    let mut all = n.fields.get(PARTS).and_then(Value::as_object).cloned().unwrap_or_default();
    all.remove(SOURCE);
    if let Some(file) = file {
        all.insert(SOURCE.into(), part(file, of));
    }
    if all.is_empty() { Value::Null } else { Value::Object(all) }
}

impl Seen {
    /// For [`new`].
    pub fn entry(&self) -> (&'static str, (&str, &str, u64)) {
        (PREVIEW, (&self.rel, &self.hash, self.bytes))
    }

    /// `_parts` of a file that is registered. None: it is that already.
    pub fn parts(&self, n: &Node, of: &Of) -> Option<Value> {
        let mut all = n.fields.get(PARTS).filter(|p| p.is_object()).cloned().unwrap_or_else(|| json!({}));
        let new = part((&self.rel, &self.hash, self.bytes), of);
        (all.get(PREVIEW) != Some(&new)).then(|| {
            all[PREVIEW] = new;
            all
        })
    }
}

/// `_parts` without a preview. None: there is none.
pub(crate) fn without(n: &Node) -> Option<Value> {
    let mut all = n.fields.get(PARTS)?.as_object()?.clone();
    all.remove(PREVIEW)?;
    Some(if all.is_empty() { Value::Null } else { Value::Object(all) })
}

/// The file as it is now, as far as that is known without reading it: one of the
/// size it was registered with is taken for that one. `Err`: only its size.
fn now(ws: &Workspace, n: &Node) -> Option<Result<Of, u64>> {
    let p = ws.root.join(n.get_str("path"));
    if let Some((hash, bytes, _)) = resources::read_before(&p) {
        return Some(Ok((hash, bytes)));
    }
    let bytes = std::fs::metadata(&p).ok().filter(|m| m.is_file())?.len();
    Some(if bytes.to_string() == n.get_str("bytes") { Ok((n.get_str("sha256"), bytes)) } else { Err(bytes) })
}

/// The file that a preview is of from now on; it is read when it is not the one
/// that was registered.
pub(crate) fn of(ws: &Workspace, n: &Node) -> Of {
    let registered = || (n.get_str("sha256"), n.get_str("bytes").parse().unwrap_or(0));
    match now(ws, n) {
        Some(Ok(of)) => of,
        Some(Err(_)) => resources::read(&ws.root.join(n.get_str("path")), u64::MAX).map_or_else(|_| registered(), |(hash, bytes, _)| (hash, bytes)),
        None => registered(),
    }
}

/// Whether the file is another one than the preview is of.
fn old(ws: &Workspace, n: &Node, p: &Map<String, Value>) -> bool {
    let of = p.get("of").map(value_str).unwrap_or_default();
    match now(ws, n) {
        Some(Ok((hash, _))) => hash != of,
        Some(Err(bytes)) => p.get("of_bytes").is_none_or(|b| value_str(b) != bytes.to_string()),
        // not on this PC: only a copied file has the hash that it has now
        None => n.get_str("mode") == "copy" && of != n.get_str("sha256"),
    }
}

/// What the head of the file says, when that is of the file that is registered or,
/// after a change, of the one that somebody looked at.
fn media(n: &Node) -> Option<&Map<String, Value>> {
    let m = n.fields.get(MEDIA)?.as_object()?;
    let of = value_str(m.get("of")?);
    let looked = n.fields.get(crate::pictures::CHECKED).and_then(|c| c.get("sha256")).map(value_str);
    (of == n.get_str("sha256") || Some(of) == looked).then_some(m)
}

/// The same, when the file on this PC may still be that one, as far as that is known
/// without reading it.
fn media_now<'n>(ws: &Workspace, n: &'n Node) -> Option<&'n Map<String, Value>> {
    let m = media(n)?;
    let of = value_str(m.get("of")?);
    let looked = n.fields.get(crate::pictures::CHECKED);
    let is = match now(ws, n) {
        Some(Ok((hash, _))) if hash == of => true,
        // the one that somebody looked at has another size than the registered one
        Some(now) => {
            let bytes = now.map_or_else(|bytes| bytes, |(_, bytes)| bytes).to_string();
            let read = resources::read_before(&ws.root.join(n.get_str("path"))).is_some();
            !read && looked.is_some_and(|c| c["sha256"] == of.as_str() && value_str(&c["bytes"]) == bytes)
        }
        None => true,
    };
    is.then_some(m)
}

/// `media.seconds` and the others, as a condition has them.
pub(crate) fn media_fields(n: &Node) -> impl Iterator<Item = (String, Value)> + '_ {
    SHOWN.into_iter().filter_map(|k| Some((format!("media.{k}"), media(n)?.get(k)?.clone())))
}

/// The names that these conditions have.
pub(crate) fn is_media_field(k: &str) -> bool {
    k.strip_prefix("media.").is_some_and(|k| SHOWN.contains(&k))
}

/// Say in an answer about this file how long it is and where its preview is. A
/// field of the kind with one of these names wins.
pub(crate) fn tell(ws: &Workspace, n: &Node, v: &mut Value) {
    let free = |v: &Value, k: &str| v.get(k).is_none() && v["fields"].get(k).is_none();
    if let Some(m) = media_now(ws, n).filter(|_| free(v, "media")) {
        v["media"] = m.iter().filter(|(k, _)| SHOWN.contains(&k.as_str())).map(|(k, x)| (k.clone(), x.clone())).collect::<Map<_, _>>().into();
    }
    for (k, p, path) in parts(n).filter(|(k, ..)| [PREVIEW, SOURCE].contains(k)) {
        if !free(v, k) {
            continue;
        }
        let mut one = json!({"absolute_path": util::slash_path(&ws.root.join(path)), "exists": ws.is_file(path)});
        if old(ws, n, p) {
            one["old"] = json!(true);
        }
        v[k] = one;
    }
    if let Some(made) = crate::pictures::made_of(n).filter(|_| free(v, "made")) {
        v["made"] = json!(made);
    }
    if let Some(face) = crate::faces::square_of(n).filter(|_| free(v, "face")) {
        v["face"] = json!(face);
    }
}

/// The registered file that this one belongs to, and as what.
pub(crate) fn owner_of<'s>(s: &'s Snapshot, rc: &'s ResourcesConfig, rel: &str) -> Option<(&'s Node, &'s str)> {
    let rel = util::nfc(rel);
    let active = s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") == "active");
    active.flat_map(|n| parts(n).map(move |(what, _, path)| (n, what, path))).find(|(_, _, path)| util::nfc(path) == rel).map(|(n, what, _)| (n, what))
}

/// Copy a file into seogo's own folder without having it in memory. What it is
/// then: name there, hash and size.
pub(crate) fn copy_in(ws: &Workspace, source: &Path, most: u64) -> Result<(Incoming, String, u64), String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read as _, Write as _};
    let err = |e: std::io::Error| e.to_string();
    let to = Incoming::new(ws)?;
    let before = resources::stamp(source)?;
    let mut from = std::fs::File::open(source).map_err(err)?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&to.abs).map_err(err)?;
    let (mut h, mut total) = (Sha256::new(), 0u64);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = from.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > most {
            return Err(write::too_big(total, most));
        }
        h.update(&buf[..n]);
        f.write_all(&buf[..n]).map_err(err)?;
        txn::fault::run("copy_in");
    }
    crate::calllog::disk_sync(|| f.sync_all()).map_err(err)?;
    if resources::stamp(source)? != before || total != before.0 {
        return Err(resources::CHANGED.into());
    }
    Ok((to, h.finalize().iter().map(|b| format!("{b:02x}")).collect(), total))
}

/// A file in seogo's own folder ([`txn::Plan::place`]). What is still there in the
/// end goes.
pub(crate) struct Incoming {
    pub rel: String,
    pub abs: std::path::PathBuf,
}

impl Incoming {
    /// A name for one, nothing is there yet.
    pub fn new(ws: &Workspace) -> Result<Incoming, String> {
        let rel = txn::incoming_name();
        txn::local_folder(&ws.root, &[txn::INCOMING], true)?;
        Ok(Incoming { abs: ws.root.join(&rel), rel })
    }

    /// Whether it is still there: a copy that is left for long is tidied away. (No write
    /// that waits is about a file of seogo's own folder, so the disk is asked.)
    pub fn is_here(&self) -> bool {
        self.abs.is_file()
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.abs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_preview_is() {
        for (pattern, path, is) in [
            ("{dir}/thumbs/{stem}.webp", "videos/ada/sea.trip.mp4", "videos/ada/thumbs/sea.trip.webp"),
            ("{dir}/{file}.jpg", "sea.mp4", "sea.mp4.jpg"),
            ("thumbs\\{stem}.webp", "videos/sea.mp4", "thumbs/sea.webp"),
            ("thumbs/one.webp", "videos/sea.mp4", "thumbs/one.webp"),
            ("{name}.webp", "videos/sea.mp4", "{name}.webp"),
        ] {
            assert_eq!(place(pattern, path), is);
        }
        assert!(for_many("{dir}/a.webp").is_err() && for_many("{dir}/{stem}.webp").is_ok());
    }
}
