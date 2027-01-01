//! "Keep this photo": one call puts a copy of a picture where the pictures of its
//! kind go, registers it and writes down what it shows. For kinds with
//! `mode = "link"` and a `store`; the original is neither moved nor changed.
//!
//! The pictures are read and converted before the write and without a lock
//! ([`crate::convert`]). What comes out lies in seogo's own folder until the write
//! only has to give it its name ([`crate::txn::Plan::place`]).
//!
//! A video is kept as it is, with a preview that others made of it ([`crate::parts`]).
//!
//! An SVG becomes a webp like the others, and lies beside it as its source. Kinds that copy their
//! files do the same when they are for pictures of people ([`draws`], [`drawn`]).

use crate::config::{Config, ResourceKind, ResourcesConfig};
use crate::convert::{self, Made};
use crate::graph::Node;
use crate::parts::Incoming;
use crate::resources::{self, File};
use crate::store::{Snapshot, Workspace};
use crate::util::{self, value_str};
use crate::write::{self, Opts};
use crate::{accept, bundle, faces, files, guide, media, parts, persona, pictures, txn};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

/// Most pictures of one call.
pub const MOST: usize = 20;

/// Longest name of a file without its date, in characters.
const MOST_NAME: usize = 60;

/// How old a file in seogo's own folder is when nobody works on it any more.
const LEFT_BEHIND: Duration = Duration::from_secs(3600);

/// The file a registered one was made from: its hash, and `of` which file that is
/// said. A program that changes the file without knowing this leaves it there.
pub(crate) const FROM: &str = "_from";

pub struct Picture<'a> {
    pub owner: &'a str,
    pub source: &'a str,
    /// For the name of the file; else that of the original.
    pub name: Option<&'a str>,
    pub description: &'a str,
    /// The writer looked at the picture and the description is of what it shows.
    pub checked: bool,
    pub fields: &'a Map<String, Value>,
    /// Of a video: a small picture of it, somewhere like `source`.
    pub preview: Option<&'a str>,
    /// The id of a registered one whose place it takes.
    pub instead: Option<&'a str>,
    /// How it was made ([`pictures::MADE`]).
    pub made: Option<&'a str>,
    /// The square that shows the face ([`faces::Square`]).
    pub face: Option<&'a [u32]>,
}

/// Whether a kind that copies its files is for pictures of people: there an SVG becomes a webp.
/// Every other kind, e.g. one for documents, has its files as they are.
pub(crate) fn draws(cfg: &Config, kind: &ResourceKind) -> bool {
    let named = ["portrait", "reference", "photo", ResourceKind::EXPRESSION].iter().any(|what| kind.is_for(what));
    kind.mode == "copy" && (named || persona::types(cfg).iter().any(|t| guide::portrait(cfg, t).is_some_and(|k| k.name == kind.name)))
}

/// What is kept of an SVG by a kind that copies its files.
pub(crate) struct Drawn {
    pub webp: Vec<u8>,
    pub made: Made,
    /// The SVG, as it was given.
    pub source: Vec<u8>,
    /// The name that the webp would have.
    pub name: String,
}

/// `Err`: a file that is called .svg (`source`) and is none.
fn called_svg(source: &str, svg: bool) -> Result<bool, String> {
    let named = Path::new(source).extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if named && !svg { Err(format!("{source} is called .svg, and is no SVG")) } else { Ok(svg) }
}

/// Draw the picture of this source. None: it is no SVG, or cannot be read, which is said where
/// it is registered.
pub(crate) fn drawn(ws: &Workspace, rc: &ResourcesConfig, source: &str) -> Result<Option<Drawn>, String> {
    let text = match write::import_file(ws, rc, source)? {
        Some((p, len)) => {
            if !called_svg(source, convert::is_svg_file(&p))? {
                return Ok(None);
            }
            crate::svg::small_enough(len).map_err(|e| format!("{source}: {e}"))?;
            write::read_import(ws, rc, source)?
        }
        // an answered write changes it: an agent may have written it just now
        None => match write::waiting_import(ws, rc, source)? {
            Some(b) if called_svg(source, convert::is_svg(&b))? => b,
            _ => return Ok(None),
        },
    };
    let (from, out) = (Incoming::new(ws)?, Incoming::new(ws)?);
    let io = |e: std::io::Error| e.to_string();
    util::write_new_file(&from.abs, &text).map_err(io)?;
    let made = convert::run(&from.abs, &out.abs, true, rc.max_bytes).map_err(|e| format!("{source}: {e}"))?;
    let webp = std::fs::read(&out.abs).map_err(io)?;
    if made.from != txn::sha256(&text) || made.sha256 != txn::sha256(&webp) {
        return Err(resources::CHANGED.into());
    }
    let stem = Path::new(source).file_stem().map(|s| s.to_string_lossy().into_owned()).ok_or("bad source")?;
    Ok(Some(Drawn { webp, made, source: text, name: format!("{stem}.webp") }))
}

/// Whether files are kept in this way for a kind.
pub(crate) fn takes(kind: &ResourceKind) -> bool {
    kind.mode == "link" && kind.store.is_some()
}

/// A file that only needs its name.
struct Copy {
    file: Incoming,
    made: Made,
    /// Where it goes.
    to: String,
}

impl Copy {
    /// Whether its name is free (true) or has this very file. `Err`: another file has it.
    fn is_free(&self, ws: &Workspace) -> Result<Result<bool, String>, String> {
        let there = txn::safe_path(&ws.root, &self.to)?;
        if std::fs::symlink_metadata(&there).is_ok() {
            // left there by a registration that is gone: the same file, or it stays
            let same = resources::read(&there, u64::MAX).map(|(h, ..)| h).as_ref() == Ok(&self.made.sha256);
            return Ok(if same { Ok(false) } else { Err(format!("{} is there already and is another file", self.to)) });
        }
        if !self.file.abs.is_file() {
            return Err(format!("the copy for {} is gone; call again", self.to));
        }
        Ok(Ok(true))
    }

    /// Give them their names. `Err`: another file has one of these, and none is put there.
    fn put(all: &[&Copy], ws: &Workspace, plan: &mut txn::Plan) -> Result<Result<(), String>, String> {
        let mut free: Vec<&Copy> = Vec::new();
        for c in all {
            match c.is_free(ws)? {
                Ok(is) => free.extend(is.then_some(c)),
                Err(why) => return Ok(Err(why)),
            }
        }
        free.iter().for_each(|c| plan.place(&c.file.rel, &c.to, &c.made.sha256));
        Ok(Ok(()))
    }
}

struct Ready {
    copy: Copy,
    /// Type and id.
    owner: (String, String),
    /// Of the original.
    was: u64,
    video: bool,
    /// What the head of a video says.
    media: Option<Value>,
    /// What belongs to it, by its use: the preview of a video, the source of a drawn picture.
    parts: Parts,
    face: Option<faces::Square>,
}

type Parts = Vec<(&'static str, Copy)>;

impl Ready {
    fn part(&self, what: &str) -> Option<&Copy> {
        self.parts.iter().find(|(k, _)| *k == what).map(|(_, c)| c)
    }
}

enum Outcome {
    Ready(Box<Ready>),
    /// There is one already, in use or taken out: what the answer says.
    Known(Value),
    /// It is registered, and its file is not on this PC: this is the very same one, and goes
    /// back to its place, and what belongs to it too when that is the same. (The number, the
    /// owner, the copy, what belongs to it.)
    Back(String, (String, String), Box<Copy>, Parts),
    Failed(String),
    /// There was no time for it.
    Left,
}

fn of_kind<'c>(s: &'c Snapshot, name: &str) -> Result<(&'c ResourcesConfig, &'c ResourceKind), String> {
    let rc = s.cfg.resources.as_ref().ok_or("no [resources] configured")?;
    let kind = rc.kinds.iter().find(|k| k.name == name).ok_or_else(|| format!("unknown resource kind {name}"))?;
    if kind.mode != "link" {
        return Err(format!("{name} copies its files as they are; register them one at a time (source)"));
    }
    let store = kind.store.as_deref().ok_or_else(|| {
        format!("{name} has no place for new files: give the path of one that is in the workspace, or set `store` of the kind in seogo.toml, e.g. \"photos/{{_name}}/{{file}}\"")
    })?;
    if !store.contains("{file}") {
        return Err(format!("the `store` of {name} needs {{file}}, so that every picture has a file of its own"));
    }
    Ok((rc, kind))
}

/// Where a kind keeps a file of this owner, and the pattern of all such places.
fn place(kind: &ResourceKind, owner: &Node, file: &str) -> Result<(String, String), String> {
    let store = kind.store.as_deref().unwrap_or_default();
    let missing = std::cell::RefCell::new(None);
    let value = |k: &str| {
        let v = owner.get(k).map(|v| value_str(&v)).filter(|v| !v.trim().is_empty());
        if v.is_none() {
            missing.borrow_mut().get_or_insert_with(|| k.to_string());
        }
        v
    };
    let to = util::render_template(store, |k| if k == "file" { Some(file.into()) } else { value(k) });
    let any = |v: String| v.rsplit_once('/').map_or("*".to_string(), |(up, _)| format!("{up}/*"));
    let pattern = util::render_template(store, |k| if k == "file" { Some("*".into()) } else { value(k).map(any) });
    if let Some(k) = missing.take() {
        // blank, it would be one folder for the pictures of everybody
        return Err(format!("the `store` of {} is {store:?}, and {} {} has no {k:?}; nothing was kept", kind.name, owner.ty, owner.id));
    }
    txn::plain_path(&to)?;
    Ok((to, pattern))
}

/// `<date>-<name>-<hash>.<ending>`: always a new one.
fn file_name(date: &str, name: &str, kind: &str, made: &Made) -> String {
    let plain = |name: &str| {
        let mut out = String::new();
        for c in util::nfc(name).chars() {
            let fine = c.is_alphanumeric()
                || "-_.+()".contains(c)
                || !(c.is_ascii() || c.is_whitespace() || c.is_control() || txn::alias_name(&c.to_string()).is_some());
            match fine {
                true => out.push(c),
                false if out.ends_with('-') => {}
                false => out.push('-'),
            }
        }
        let out: String = out.trim_matches(['-', '.']).chars().take(MOST_NAME).collect();
        out.trim_matches(['-', '.']).to_string()
    };
    let name = Some(plain(name)).filter(|n| !n.is_empty()).unwrap_or_else(|| plain(kind));
    format!("{date}-{name}-{}.{}", &made.sha256[..8], made.ext)
}

/// A picture of this owner and kind that is, or was made from, one of these files. When it
/// takes the place of one: not that one, unless it is here as it was kept or gets its own
/// file again, and none that was taken out and is not here any more.
fn known<'s>(
    ws: &Workspace,
    s: &'s Snapshot,
    (rc, kind): (&'s ResourcesConfig, &ResourceKind),
    p: &Picture,
    (ty, id): &(String, String),
    files: &[&str],
) -> Option<&'s Node> {
    let is = |hash: &str| files.contains(&hash);
    let from = |n: &Node| resources::of_now(n, FROM).and_then(|f| f.get("sha256")).is_some_and(|h| is(&value_str(h)));
    let same = |n: &Node| {
        n.get_str("kind") == kind.name
            && n.get_str("owner") == *id
            && n.get_str("owner_type") == *ty
            && n.get_str("status") != "purged"
            && (is(&n.get_str("sha256")) || from(n))
            && (p.instead.is_none_or(|id| id != n.id && n.get_str("status") == "active")
                || match there(ws, n) {
                    There::It => true,
                    There::Nothing => n.get_str("status") == "active" && is(&n.get_str("sha256")),
                    There::Other(_) => false,
                })
    };
    let all = || s.graph.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| same(n));
    all().find(|n| n.get_str("status") == "active").or_else(|| all().next())
}

/// It is in use, and its file is not on this PC.
fn is_gone(ws: &Workspace, n: &Node) -> bool {
    n.get_str("status") == "active" && std::fs::symlink_metadata(ws.root.join(n.get_str("path"))).is_err()
}

/// What is at the place of a registered file.
enum There {
    /// That file. (Also when the registry does not say which one it is.)
    It,
    Nothing,
    /// Another file, or one that cannot be read: why.
    Other(String),
}

/// Reads the file, unless it was read since it was last changed.
fn there(ws: &Workspace, n: &Node) -> There {
    let (abs, hash) = (ws.root.join(n.get_str("path")), n.get_str("sha256"));
    if std::fs::symlink_metadata(&abs).is_err() {
        return There::Nothing;
    }
    match resources::read_before(&abs).map_or_else(|| resources::read(&abs, u64::MAX), Ok) {
        Ok((now, ..)) if hash.is_empty() || now == hash => There::It,
        Ok(_) => There::Other("the file that is there now is another one: somebody changed it, or it is damaged".into()),
        Err(e) => There::Other(format!("the file that is there cannot be read ({e})")),
    }
}

/// The way that puts the picture of this call in the place of the one that is registered.
fn instead(n: &Node) -> String {
    format!("resource_update with id = \"{}\" and replace_with keeps this one in its place", n.id)
}

/// Its file is not here, and what was made now is not the same file: nothing here may
/// sound as if the picture were safe.
fn say_gone(n: &Node) -> String {
    format!(
        "NOT kept: this picture is registered already as {} ({}), but that file is NOT on this computer, and the copy made of it now is not the same file, so nothing was written. Tell the user, and that the original must not be deleted. The file is on the computer that kept it: get it from there (`seogo mirror`, or copy it to that path). When it is nowhere any more, {}",
        n.id,
        n.get_str("path"),
        instead(n)
    )
}

/// `Err`: what is there is not the file that was kept once.
fn say_known(ws: &Workspace, n: &Node) -> Result<Value, String> {
    let path = n.get_str("path");
    let (abs, there) = (ws.root.join(&path), there(ws, n));
    let mut one = json!({"id": n.id, "path": path, "absolute_path": util::slash_path(&abs), "exists": abs.is_file()});
    if n.get_str("status") == "active" {
        if let There::Other(why) = there {
            return Err(format!(
                "NOT kept: this picture is registered already as {} ({path}), but {why}. Nothing was written. Tell the user, and that the original must not be deleted. When the file there is to stay as it is, keep the original too; when it is damaged, get the right one from another computer or a backup, or {}",
                n.id,
                instead(n)
            ));
        }
        return Ok(json!({"already": one, "note": "this file is kept already; nothing was written, and its description is the one from before"}));
    }
    one["reason"] = json!(n.get_str("reason"));
    let gone = match there {
        There::It => String::new(),
        There::Nothing => ". Its file is NOT on this computer, so the original must not be deleted".into(),
        There::Other(why) => format!(". But {why}, so the original must not be deleted"),
    };
    let note = format!(
        "this file was kept before and then taken out; nothing was written. Tell the user the reason. resource_update with id = \"{}\" and status = \"active\" brings it back{gone}",
        n.id
    );
    Ok(json!({"removed_before": one, "note": note}))
}

/// Remove what a stopped seogo left in its folder.
pub(crate) fn sweep(root: &Path) {
    let Ok(dir) = txn::local_folder(root, &[txn::INCOMING], false) else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > LEFT_BEHIND)));
        let ours = e.file_name().to_str().is_some_and(txn::is_incoming_name);
        if old && ours {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// What git says of a place that a kind keeps out of it, once for each folder and ending.
type Asked = HashMap<(String, String), Result<(), String>>;

struct Work<'a> {
    ws: &'a Workspace,
    s: &'a Snapshot,
    rc: &'a ResourcesConfig,
    kind: &'a ResourceKind,
    date: String,
    asked: Asked,
}

impl Work<'_> {
    fn stays_out(&mut self, to: &str, pattern: &str) -> Result<(), String> {
        if self.kind.local_only != Some(true) {
            return Ok(());
        }
        let key = (to.rsplit_once('/').map_or("", |(d, _)| d).to_string(), to.rsplit_once('.').map_or("", |(_, e)| e).to_string());
        self.asked.entry(key).or_insert_with(|| crate::ingit::stays_out(self.ws, self.kind, to, pattern)).clone()
    }

    fn one(&mut self, p: &Picture, alone: bool) -> Result<Outcome, String> {
        let (ws, s, rc, kind) = (self.ws, self.s, self.rc, self.kind);
        resources::check_fields(kind, p.fields)?;
        if p.checked && p.description.trim().is_empty() {
            return Err(NO_TEXT.into());
        }
        // (the owner of the one before is an id, which a node of another type may have too)
        let before = p.instead.and_then(|id| Some(s.graph.nodes[s.graph.node(&rc.node_type, id)?].get_str("owner_type")));
        let types = before.map_or_else(|| kind.owner_types.clone(), |ty| vec![ty]);
        let owner = &s.graph.nodes[bundle::resolve_exact(&s.graph, p.owner, &types)?];
        let who = (owner.ty.clone(), owner.id.clone());
        let source = write::import_path(ws, rc, p.source)?;
        if let Some(rel) = source.strip_prefix(&ws.root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
            && crate::files::waits(&ws.unsaved(), &rel).is_some()
        {
            return Err("an answered write that is not in the file yet changes it; call workspace_flush, then again".into());
        }
        let name = p.name.map(String::from).unwrap_or_else(|| Path::new(p.source).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        if let Some(ext) = media::video(&source) {
            if !alone {
                return Err("a video is kept in a call of its own, with source".into());
            }
            return self.video(p, owner, &source, &name, ext);
        }
        if files::media(p.source) == Some("video") {
            return Err("this is no video that seogo knows; nothing was kept".into());
        }
        if p.preview.is_some() {
            return Err("preview is for a video; of a picture leave it out".into());
        }
        let (from, was, _) = resources::read(&source, rc.max_bytes)?;
        if let Some(n) = known(ws, s, (rc, kind), p, &who, &[&from]).filter(|n| !is_gone(ws, n)) {
            return Ok(Outcome::Known(say_known(ws, n)?));
        }
        // before the work: whether there is a place for it at all
        self.may_go(owner, &name, "webp")?;
        let svg = called_svg(p.source, convert::is_svg_file(&source))?;
        if svg {
            self.may_go(owner, &name, "svg")?;
        }
        pictures::made(p.made, svg)?;
        let file = Incoming::new(ws)?;
        let made = convert::run(&source, &file.abs, kind.local_only != Some(true), rc.max_bytes)?;
        if made.from != from {
            return Err(resources::CHANGED.into());
        }
        let mut more = Vec::new();
        if svg {
            let (file, sha256, bytes) = parts::copy_in(ws, &source, rc.max_bytes)?;
            if sha256 != from {
                return Err(resources::CHANGED.into());
            }
            more.push((parts::SOURCE, file, Made { from: sha256.clone(), sha256, bytes, ext: "svg".into(), converted: false, kept_metadata: true }));
        }
        if let Some(n) = known(ws, s, (rc, kind), p, &who, &[&made.sha256, &from]) {
            return self.again(n, p, who, file, made, more);
        }
        let face = p.face.map(|f| faces::square(f, Some(faces::shape(&file.abs).ok_or(faces::NO_SMALL)?))).transpose()?;
        let (to, pattern) = self.free(p, owner, &name, &made)?;
        self.stays_out(&to, &pattern)?;
        let mut beside = Vec::new();
        for (what, file, made) in more {
            let to = parts::source_path(&to);
            self.stays_out(&to, &pattern)?;
            beside.push((what, Copy { file, made, to }));
        }
        Ok(Outcome::Ready(Box::new(Ready { copy: Copy { file, made, to }, owner: who, was, video: false, media: None, parts: beside, face })))
    }

    /// What to do with a file that is registered already, now that there is a copy of it.
    fn again(
        &self,
        n: &Node,
        p: &Picture,
        who: (String, String),
        file: Incoming,
        made: Made,
        more: Vec<(&'static str, Incoming, Made)>,
    ) -> Result<Outcome, String> {
        // the very same ones, which are not here either
        let same = |(what, file, made): (&'static str, Incoming, Made)| {
            let (to, _) = parts::part_of(n, what).filter(|(to, hash)| *hash == made.sha256 && !self.ws.exists(to))?;
            Some((what, Copy { file, made, to: to.into() }))
        };
        let more: Parts = more.into_iter().filter_map(same).collect();
        Ok(match is_gone(self.ws, n) {
            false => return self.known_already(n, p),
            true if n.get_str("sha256") != made.sha256 => Outcome::Failed(say_gone(n)),
            true => Outcome::Back(n.id.clone(), who, Box::new(Copy { file, made, to: n.get_str("path") }), more),
        })
    }

    fn known_already(&self, n: &Node, p: &Picture) -> Result<Outcome, String> {
        let mut v = say_known(self.ws, n)?;
        say_preview(self.ws, n, p, &mut v);
        Ok(Outcome::Known(v))
    }

    /// Where it goes. One that takes the place of another may have the very name of that
    /// one, whose file stays.
    fn free(&self, p: &Picture, owner: &Node, name: &str, made: &Made) -> Result<(String, String), String> {
        let file = file_name(&self.date, name, &self.kind.name, made);
        let first = place(self.kind, owner, &file)?;
        let taken = |to: &str| std::fs::symlink_metadata(self.ws.root.join(to)).is_ok();
        if p.instead.is_none() || !taken(&first.0) {
            return Ok(first);
        }
        let stem = file.strip_suffix(&format!(".{}", made.ext)).unwrap_or(&file);
        for n in 2..100 {
            let next = place(self.kind, owner, &format!("{stem}-{n}.{}", made.ext))?;
            if !taken(&next.0) {
                return Ok(next);
            }
        }
        Err(format!("{} is there already and is another file", first.0))
    }

    /// Whether a file with this ending may go where the kind keeps those of the owner.
    fn may_go(&mut self, owner: &Node, name: &str, ext: &str) -> Result<(), String> {
        let guess = Made { from: String::new(), sha256: "0".repeat(64), bytes: 0, ext: ext.into(), converted: true, kept_metadata: false };
        let (to, pattern) = place(self.kind, owner, &file_name(&self.date, name, &self.kind.name, &guess))?;
        if let Some(p) = txn::protected(&to, &write::protected_paths(self.ws, &self.s.cfg)) {
            return Err(format!("{to} is inside protected path {p}"));
        }
        self.stays_out(&to, &pattern)
    }

    fn video(&mut self, p: &Picture, owner: &Node, source: &Path, name: &str, ext: String) -> Result<Outcome, String> {
        let (ws, s, rc, kind) = (self.ws, self.s, self.rc, self.kind);
        if kind.local_only != Some(true) {
            return Err(format!(
                "a video is kept as it is, and says where it was taken when the camera wrote that down. So it is only kept in a kind that stays out of git: {} has no local_only = true. One that is in the workspace can be registered where it lies (path)",
                kind.name
            ));
        }
        if p.face.is_some() {
            return Err(faces::NO_SMALL.into());
        }
        pictures::made(p.made, false)?;
        self.may_go(owner, name, &ext)?;
        let who = (owner.ty.clone(), owner.id.clone());
        let known = |hash: &str| known(ws, s, (rc, kind), p, &who, &[hash]);
        if let Some(n) = resources::read_before(source).and_then(|(hash, ..)| known(&hash)).filter(|n| !is_gone(ws, n)) {
            return self.known_already(n, p);
        }
        let preview = p.preview.filter(|p| !p.is_empty()).map(|p| self.preview(p, owner, name)).transpose().map_err(|e| format!("preview: {e}"))?;
        let (file, sha256, bytes) = parts::copy_in(ws, source, rc.max_bytes)?;
        let made = Made { from: sha256.clone(), sha256, bytes, ext, converted: false, kept_metadata: true };
        if let Some(n) = known(&made.sha256) {
            return self.again(n, p, who, file, made, preview.map(|(file, made)| (parts::PREVIEW, file, made)).into_iter().collect());
        }
        let media = media::probe(&file.abs).and_then(|m| m.note(&made.sha256));
        let (to, pattern) = self.free(p, owner, name, &made)?;
        self.stays_out(&to, &pattern)?;
        let preview = preview.map(|(file, made)| {
            let to = format!("{}.preview.{}", to.rsplit_once('.').map_or(to.as_str(), |(stem, _)| stem), made.ext);
            (parts::PREVIEW, Copy { file, made, to })
        });
        Ok(Outcome::Ready(Box::new(Ready {
            copy: Copy { file, made, to },
            owner: who,
            was: bytes,
            video: true,
            media,
            parts: preview.into_iter().collect(),
            face: None,
        })))
    }

    /// The preview of a video, smaller like every other picture.
    fn preview(&mut self, path: &str, owner: &Node, name: &str) -> Result<(Incoming, Made), String> {
        let source = write::import_path(self.ws, self.rc, path)?;
        let file = Incoming::new(self.ws)?;
        let made = convert::run(&source, &file.abs, false, self.rc.max_bytes)?;
        self.may_go(owner, name, &made.ext)?;
        Ok((file, made))
    }
}

pub(crate) const NO_TEXT: &str = "checked says that the description is of what the picture or video shows: give that as text";

/// Keep these pictures. `many`: the answer tells of each one, and one that fails
/// does not stop the others.
pub fn keep(ws: &Workspace, kind: &str, all: &[Picture], many: bool, o: &Opts, most: Duration) -> Result<Value, String> {
    if all.is_empty() || all.len() > MOST {
        return Err(format!("give 1 to {MOST} pictures"));
    }
    sweep(&ws.root);
    // the last one may begin right before the end
    let outcomes = accept::reading(most + convert::LONGEST, |stop| -> Result<Vec<Outcome>, String> {
        let s = ws.before_write()?;
        write::writable(&s.cfg)?;
        let (rc, kind) = of_kind(&s, kind)?;
        let mut w = Work { ws, s: &s, rc, kind, date: write::today(&s.cfg), asked: Asked::new() };
        let stop = stop.map(|_| Instant::now() + most);
        let mut out = Vec::new();
        for p in all {
            let over = !out.is_empty() && stop.is_some_and(|stop| Instant::now() >= stop);
            out.push(if over { Outcome::Left } else { w.one(p, all.len() == 1).unwrap_or_else(Outcome::Failed) });
        }
        Ok(out)
    })?;
    if let ([Outcome::Failed(e)], false) = (&outcomes[..], many) {
        return Err(e.clone());
    }
    let places: Vec<&str> = outcomes
        .iter()
        .flat_map(|o| match o {
            Outcome::Ready(r) => Some((&r.copy, &r.parts)),
            Outcome::Back(_, _, copy, parts) => Some((&**copy, parts)),
            _ => None,
        })
        .flat_map(|(copy, parts)| std::iter::once(copy).chain(parts.iter().map(|(_, c)| c)))
        .map(|c| c.to.as_str())
        .collect();
    let git = crate::ingit::note(ws, kind, &places);
    // (the write takes the files out of seogo's folder)
    let drawn: Vec<Option<Vec<u8>>> = outcomes
        .iter()
        .map(|o| match o {
            Outcome::Ready(r) if r.part(parts::SOURCE).is_some() => std::fs::read(&r.copy.file.abs).ok(),
            _ => None,
        })
        .collect();
    let mut v = accept::op_on_all(ws, || write_down(ws, kind, all, &outcomes, many, git.as_deref(), o))?;
    for (i, (o, drawn)) in outcomes.iter().zip(&drawn).enumerate() {
        let Outcome::Ready(r) = o else { continue };
        // (a repeated request has the answer of the first one)
        let one = if many { &mut v["pictures"][i] } else { &mut v };
        if (drawn.is_some() || r.face.is_some()) && one["path"] == r.copy.to.as_str() {
            let rel = if drawn.is_some() || ws.is_file(&r.copy.to) { &r.copy.to } else { all[i].source };
            faces::look_at(ws, one, rel, drawn.as_deref(), r.face, None);
        }
    }
    Ok(v)
}

fn shown(ws: &Workspace, preview: &Copy) -> Value {
    json!({"path": preview.to, "absolute_path": util::slash_path(&ws.root.join(&preview.to))})
}

/// What became of the preview of this call, when its file is registered already.
fn say_preview(ws: &Workspace, n: &Node, p: &Picture, v: &mut Value) {
    if let Some(note) = parts::of_known(ws, n, p.preview.is_some_and(|p| !p.is_empty())) {
        v["preview_note"] = json!(note);
    }
}

fn known_already(ws: &Workspace, n: &Node, p: &Picture) -> Value {
    match say_known(ws, n) {
        Ok(mut v) => {
            say_preview(ws, n, p, &mut v);
            (v["source"], v["ok"]) = (json!(p.source), json!(true));
            v
        }
        Err(why) => json!({"source": p.source, "ok": false, "error": why}),
    }
}

fn write_down(ws: &Workspace, kind: &str, all: &[Picture], outcomes: &[Outcome], many: bool, git: Option<&str>, o: &Opts) -> Result<Value, String> {
    let s = ws.snapshot()?;
    let cfg = &s.cfg;
    write::writable(cfg)?;
    write::current_records(ws, cfg)?;
    let (rc, kind) = of_kind(&s, kind)?;
    let mut plan = write::records_plan();
    let mut told: Vec<Value> = Vec::new();
    let (mut ids, mut lines, mut same) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen: HashSet<(&(String, String), &str)> = HashSet::new();
    let mut chosen: HashSet<&(String, String)> = HashSet::new();
    let mut archived: Vec<String> = Vec::new();
    let mut silent = false;
    // what goes back to its place, and the place of every file of this call
    let mut back = 0;
    let mut places: HashMap<String, String> = HashMap::new();
    for (p, outcome) in all.iter().zip(outcomes) {
        let failed = |why: &str| json!({"source": p.source, "ok": false, "error": why});
        let r = match outcome {
            Outcome::Ready(r) => r,
            Outcome::Known(v) => {
                let mut v = v.clone();
                (v["source"], v["ok"]) = (json!(p.source), json!(true));
                told.push(v);
                continue;
            }
            Outcome::Back(id, owner, copy, more) => {
                // (it may have come in since, or another one took its place)
                let n = known(ws, &s, (rc, kind), p, owner, &[&copy.made.sha256]).filter(|n| n.id == *id && n.get_str("path") == copy.to);
                let v = match n {
                    None => failed("what is registered was changed meanwhile; call again"),
                    Some(_) if txn::protected(&copy.to, &write::protected_paths(ws, cfg)).is_some() => {
                        failed(&format!("{} is inside a protected path", copy.to))
                    }
                    Some(n) if !is_gone(ws, n) => known_already(ws, n, p),
                    Some(_) if places.contains_key(&copy.to.to_lowercase()) => failed("the same picture is in this call twice"),
                    Some(n) => match Copy::put(&[&**copy], ws, &mut plan)? {
                        Err(why) => failed(&why),
                        Ok(()) => {
                            places.insert(copy.to.to_lowercase(), copy.made.sha256.clone());
                            back += 1;
                            let back_too: Vec<&(&str, Copy)> = more.iter().filter(|(_, p)| Copy::put(&[p], ws, &mut plan).is_ok_and(|r| r.is_ok())).collect();
                            places.extend(back_too.iter().map(|(_, p)| (p.to.to_lowercase(), p.made.sha256.clone())));
                            let preview = back_too.iter().find(|(what, _)| *what == parts::PREVIEW).map(|(_, p)| p);
                            let mut v = json!({
                                "source": p.source, "ok": true, "id": n.id, "path": copy.to, "absolute_path": util::slash_path(&ws.root.join(&copy.to)), "restored": true,
                                "note": "this was registered already, but its file was not on this computer: it is back at its place now. Nothing new was registered, and the description is the one from before"
                            });
                            match preview {
                                Some(p) => v[parts::PREVIEW] = shown(ws, p),
                                None => say_preview(ws, n, p, &mut v),
                            }
                            v
                        }
                    },
                };
                told.push(v);
                continue;
            }
            Outcome::Failed(e) => {
                told.push(failed(e));
                continue;
            }
            Outcome::Left => {
                told.push(json!({"source": p.source, "ok": false, "left": true}));
                continue;
            }
        };
        let Copy { made, to, .. } = &r.copy;
        // it may have come in since, and the owner may have another name
        if let Some(n) = known(ws, &s, (rc, kind), p, &r.owner, &[&made.from, &made.sha256]) {
            if is_gone(ws, n) {
                told.push(failed(&say_gone(n)));
                continue;
            }
            told.push(known_already(ws, n, p));
            continue;
        }
        if !seen.insert((&r.owner, &made.sha256)) {
            told.push(failed("the same picture is in this call twice"));
            continue;
        }
        if kind.single && !chosen.insert(&r.owner) {
            told.push(failed(&format!("an owner has one {}, and this call gives another one before it", kind.name)));
            continue;
        }
        let (ty, id) = &r.owner;
        let owner = &s.graph.nodes[s.graph.node(ty, id).ok_or_else(|| format!("{ty} {id} is not there any more"))?];
        let file = to.rsplit('/').next().unwrap_or_default();
        if place(kind, owner, file)?.0 != *to {
            told.push(failed("where it goes was changed meanwhile; call again"));
            continue;
        }
        // two people in one picture, where the place says nothing of the owner: one file
        // for both, as when they come one after the other
        let files = || std::iter::once(&r.copy).chain(r.parts.iter().map(|(_, c)| c));
        let before = |c: &Copy| places.get(&c.to.to_lowercase());
        if let Some(c) = files().find(|c| before(c).is_some_and(|sha256| *sha256 != c.made.sha256)) {
            told.push(failed(&format!("another picture of this call goes to {}; give one of them another name", c.to)));
            continue;
        }
        let new: Vec<&Copy> = files().filter(|c| before(c).is_none()).collect();
        if let Err(why) = Copy::put(&new, ws, &mut plan)? {
            told.push(failed(&why));
            continue;
        }
        places.extend(new.iter().map(|c| (c.to.to_lowercase(), c.made.sha256.clone())));
        let new = format!("r-{}", util::ulid());
        let mut old = resources::archive_others(&s, rc, (kind, kind.place(p.fields)), owner, std::slice::from_ref(&new));
        if let Some(id) = p.instead {
            let n = s.graph.node(&rc.node_type, id).map(|i| &s.graph.nodes[i]);
            let same = |n: &&Node| n.get_str("owner") == owner.id && n.get_str("owner_type") == owner.ty && n.get_str("kind") == kind.name;
            let n = n.filter(same).ok_or("what is registered was changed meanwhile; call again")?;
            still_used(&s, rc, n)?;
            if !old.contains(&n.id) {
                old.push(n.id.clone());
            }
        }
        let (date, recorded) = resources::after(&s, &old);
        let checked = p.checked.then(|| json!({"on": write::today(cfg), "by": o.caller.actor, "sha256": made.sha256, "bytes": made.bytes}));
        let from = made.converted.then(|| json!({"sha256": made.from, "of": made.sha256}));
        let file = File { rel: to, hash: &made.sha256, bytes: made.bytes };
        let parts =
            parts::new(r.parts.iter().map(|(what, c)| (*what, (c.to.as_str(), c.made.sha256.as_str(), c.made.bytes))), &(made.sha256.clone(), made.bytes));
        let how = pictures::made(p.made, r.part(parts::SOURCE).is_some())?.map(|m| pictures::note_of_made(m, &made.sha256));
        let face = r.face.map(|f| faces::note_of(f, &made.sha256));
        let more =
            [(pictures::CHECKED, &checked), (FROM, &from), (media::MEDIA, &r.media), (parts::PARTS, &parts), (pictures::MADE, &how), (faces::FACE, &face)];
        let more: Vec<(&str, &Value)> = more.into_iter().filter_map(|(k, v)| Some((k, v.as_ref()?))).collect();
        let line =
            |id: &str, recorded: &str| resources::register_event(kind, (&owner.ty, &owner.id), &file, p.description, (p.fields, &more), id, (&date, recorded));
        lines.push(line(&new, &recorded));
        same.push(line("", ""));
        for id in &old {
            let why = if p.instead == Some(id.as_str()) { TOOK } else { CHOSEN };
            let ev = |recorded: &str, new: &str| {
                write::event_line(
                    json!({"date": date, "recorded": recorded, "op": "archive", "id": id, "reason": format!("{new}{why}")}).as_object().expect("an object"),
                )
            };
            lines.push(ev(&recorded, &new));
            same.push(ev("", ""));
        }
        archived.extend(old);
        let mut v = json!({
            "source": p.source, "ok": true, "id": new, "owner": bundle::target_json(owner), "path": to, "absolute_path": util::slash_path(&ws.root.join(to)),
            "converted": made.converted, "metadata": if made.kept_metadata { "kept" } else { "removed" },
            "size": util::size_text(made.bytes), "size_of_original": util::size_text(r.was),
        });
        for (what, c) in &r.parts {
            v[*what] = shown(ws, c);
        }
        if r.video {
            v.as_object_mut().expect("an object").extend(pictures::of_new_video(r.media.as_ref(), r.part(parts::PREVIEW).is_some(), p.description));
        }
        silent |= !r.video && p.description.trim().is_empty();
        told.push(v);
        ids.push(new);
    }
    let left = told.iter().filter(|v| v["left"] == true).count();
    let kept = ids.len();
    let mut says = Map::new();
    if many {
        says.insert("kept".into(), json!(kept));
        says.insert("pictures".into(), json!(told));
        if left > 0 {
            says.insert("left".into(), json!(left));
            says.insert("next".into(), json!("there was no time for all of them: call again with those that say left"));
        }
    } else {
        let one = told.remove(0);
        if one["ok"] != true {
            return Err(value_str(&one["error"]));
        }
        says.extend(one.as_object().expect("an object").iter().filter(|(k, _)| !["ok", "source"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())));
    }
    if back > 0 && many {
        says.insert("restored".into(), json!(back));
    }
    if kept + back > 0 {
        says.insert(
            "originals".into(),
            json!("the original is where it was and unchanged; what is kept is a copy, smaller and with a little less detail where converted is true"),
        );
    }
    if silent && left == 0 {
        says.insert(
            "next".into(),
            json!("without a description nobody finds it again: open it and write what it shows (resource_update with text and checked=true)"),
        );
    }
    if !archived.is_empty() {
        says.insert("archived".into(), json!(archived));
    }
    if let Some(note) = git.filter(|_| kept + back > 0) {
        says.insert("git".into(), json!(note));
    }
    if kept + back == 0 {
        let mut v = json!({"ok": true, "changed": []});
        v.as_object_mut().expect("an object").extend(says);
        return Ok(v);
    }
    if !lines.is_empty() {
        write::add_timed_events(ws, &mut plan, &rc.registry, &lines, &same.join("\n"))?;
    }
    plan.says.extend(says);
    let tool = if all.iter().any(|p| p.instead.is_some()) { "resource_update" } else { "resource_register" };
    write::finish(ws, cfg, plan, o, tool, ids, None)
}

/// Only one that is in use has a place to take. The answer names the one that has it now.
fn still_used(s: &Snapshot, rc: &ResourcesConfig, n: &Node) -> Result<(), String> {
    if n.get_str("status") == "active" {
        return Ok(());
    }
    // the reason of an archived one begins with the id of the one that came after it
    let mut seen = vec![n.id.as_str()];
    let mut at = n;
    let now = loop {
        let reason = at.get_str("reason");
        let next = [TOOK, CHOSEN].iter().find_map(|end| reason.strip_suffix(end)).and_then(|id| s.graph.node(&rc.node_type, id));
        match next.map(|i| &s.graph.nodes[i]).filter(|n| !seen.contains(&n.id.as_str())) {
            Some(n) if n.get_str("status") == "active" => break Some(n),
            Some(n) => {
                seen.push(&n.id);
                at = n;
            }
            None => break None,
        }
    };
    Err(match now {
        Some(now) => format!(
            "{} is archived, and {} ({}) has its place now; nothing was written. To replace that one, call again with its id",
            n.id,
            now.id,
            now.get_str("path")
        ),
        None => format!(
            "{} is archived, so there is nothing to replace; nothing was written. Register the new file (resource_register with source), or bring this one back first (status = \"active\")",
            n.id
        ),
    })
}

/// How the reason of an archived file goes on behind the id of the one that came after it.
const TOOK: &str = " took its place";
const CHOSEN: &str = " was chosen";

/// [`crate::write::resource_change`] with `replace_with`, of a file that is kept in this way:
/// the new one is kept as every other, with a number of its own, and the old one is archived.
/// Its file stays. `None`: it is another kind of file.
pub(crate) fn replace(ws: &Workspace, c: &resources::Change, source: &str, o: &Opts) -> Result<Option<Value>, String> {
    let s = ws.before_write()?;
    let Some(rc) = &s.cfg.resources else { return Ok(None) };
    let [n] = resources::to_change(&s, rc, c)?[..] else { return Ok(None) };
    let Some(kind) = rc.kinds.iter().find(|k| k.name == n.get_str("kind") && takes(k)) else { return Ok(None) };
    if n.get_str("mode") != "link" {
        return Ok(None);
    }
    if n.get_str("status") == "purged" {
        return Err(format!("{}: its file was deleted; register the file again", n.id));
    }
    still_used(&s, rc, n)?;
    if c.add.is_some() || c.status.is_some() || c.expect_sha.is_some() {
        return Err("with replace_with give text, checked, fields, preview, made or face; the rest in a call of its own, with the id that this one gets".into());
    }
    if c.checked && c.description.is_none() {
        return Err(NO_TEXT.into());
    }
    let mut fields: Map<String, Value> = kind.fields.iter().filter_map(|k| Some((k.clone(), n.fields.get(k)?.clone()))).collect();
    fields.extend(c.fields.iter().map(|(k, v)| (k.clone(), v.clone())));
    fields.retain(|_, v| !v.is_null());
    let (before, owner) = (n.get_str("description"), n.get_str("owner"));
    let p = Picture {
        owner: &owner,
        source,
        name: None,
        description: c.description.unwrap_or(&before),
        checked: c.checked,
        fields: &fields,
        preview: c.preview.filter(|p| !p.is_empty()),
        instead: Some(&n.id),
        made: c.made.filter(|m| !m.is_empty()),
        face: c.face.filter(|f| !f.is_empty()),
    };
    let mut v = keep(ws, &kind.name, &[p], false, o, resources::READING)?;
    let there = [&v["already"], &v["removed_before"]].into_iter().find_map(|o| o["id"].as_str()).map(String::from);
    if let Some(there) = there.filter(|id| *id != n.id) {
        let before = v["note"].as_str().unwrap_or_default();
        v["note"] = json!(format!(
            "nothing was replaced: {} is in use as before. The file to put in its place is registered already as {there}. When {} is to go, resource_delete archives it. Of {there}: {before}",
            n.id, n.id
        ));
        v["still_used"] = json!(n.id);
    }
    if v["id"].is_string() && v["restored"].is_null() {
        v["note"] = json!(format!("this one is registered now, with an id of its own; {} is archived, and what lies at its place was not touched", n.id));
        let mut next: Vec<String> = v["next"].as_str().map(String::from).into_iter().collect();
        // ("" says that there is to be none)
        if c.preview.is_none() && v[parts::PREVIEW].is_null() && parts::preview_of(n).is_some() {
            v["preview_note"] = json!("the one before had a preview, and this one has none: the picture of that one may show something else");
        }
        if c.description.is_none() && !before.trim().is_empty() {
            next.push(
                "the description is the one from before: open the picture and look whether it is right (resource_update with text and checked=true)".into(),
            );
        }
        if !next.is_empty() {
            v["next"] = json!(next.join(" "));
        }
    }
    Ok(Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_a_name_that_every_system_takes() {
        let made = Made { from: String::new(), sha256: "0123456789abcdef".repeat(4), bytes: 1, ext: "webp".into(), converted: true, kept_metadata: false };
        let of = |name: &str| file_name("2026-01-02", name, "photo", &made);
        assert_eq!(of("cafe"), "2026-01-02-cafe-01234567.webp");
        assert_eq!(of("At the  cafe: 1/2 ~1?"), "2026-01-02-At-the-cafe-1-2-1-01234567.webp");
        assert_eq!(of("\u{ce74}\u{d398} \u{1112}\u{1161}"), "2026-01-02-\u{ce74}\u{d398}-\u{d558}-01234567.webp");
        for none in ["", "...", " / ", "\u{200b}"] {
            assert_eq!(of(none), "2026-01-02-photo-01234567.webp", "{none:?}");
        }
        let long = of(&"\u{ce74}".repeat(300));
        assert!(long.len() < 255 && txn::plain_path(&long).is_ok(), "{long}");
    }
}
