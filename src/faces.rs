//! The small picture of a person, and the line that puts it above their answer.
//!
//! The panel shows the picture; in a chat a person answers with it when the rules or the room
//! ask for that ([`MARK`], [`OFF`]). It is made on this PC from the portrait, and made again
//! when the portrait changes; git never gets it.

use crate::config::Config;
use crate::graph::Graph;
use crate::{convert, guide, persona, util};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// In a rule that every room gets, or in the document of a room: answers come with the face.
/// Comments, so an older seogo reads past them.
pub const MARK: &str = "<!-- seogo:faces -->";
/// The same place: they do not.
pub const OFF: &str = "<!-- seogo:no-faces -->";
/// The same places: answers have only the plain face, without the expressions of the one who speaks.
/// They are on where nobody says so.
pub const NO_EXPRESSIONS: &str = "<!-- seogo:no-expressions -->";
/// The same places: they have them, e.g. in one room when the rules say no.
pub const EXPRESSIONS: &str = "<!-- seogo:expressions -->";

/// The side of a small picture. A chat shows it as large as it is.
pub(crate) const SIDE: u32 = 160;

/// The square of a picture that shows the face: its left and upper edge and its side, in
/// thousandths. Left edge and side are of the width of the picture, the upper edge is of its height.
pub type Square = [u32; 3];

/// Smallest side of it.
const LEAST: u32 = 50;

/// What the name of an expression may be, for people.
pub(crate) const EXPRESSION_FORM: &str = "a name has up to 24 letters of any language, digits and `-`, and begins with a letter or a digit";

/// The name of an expression as it is in the card and in the name of a file.
pub fn expression(name: &str) -> Result<String, String> {
    let name = util::nfc(name);
    // (what has no shape of its own is a letter for Unicode, as the Hangul fillers are)
    let form = util::regex(r"^[\p{L}\p{Nd}&&[^\p{DI}]][\p{L}\p{M}\p{Nd}\-&&[^\p{DI}]]{0,23}$").expect("a pattern");
    if form.is_match(&name) { Ok(name.into_owned()) } else { Err(format!("expression {name:?}: {EXPRESSION_FORM}")) }
}

/// What the registry notes: the square (`square`), and of which file it is (`of`), for an older
/// seogo replaces a file and leaves the note.
pub(crate) const FACE: &str = "_face";

/// A square as it was given. `shape`: width and height of the picture, when they are known.
pub fn square(given: &[u32], shape: Option<(usize, usize)>) -> Result<Square, String> {
    let form = || {
        format!(
            "face {given:?}: give the square that shows the face as [x, y, side], in thousandths of the picture: where it begins from the left and from the top, and how wide it is"
        )
    };
    let all: Square = given.try_into().map_err(|_| form())?;
    let [x, y, side] = all;
    if x >= 1000 || y >= 1000 || side > 1000 {
        return Err(form());
    }
    if side < LEAST {
        return Err(format!("face {given:?}: its side is at least {LEAST} thousandths of the width"));
    }
    if x + side > 1000 {
        return Err(format!("face {given:?}: it goes over the right edge; x and side are {} together, and at most 1000", x + side));
    }
    // (a thousandth over the lower edge may come from rounding, and is moved into the picture)
    if let Some((w, h)) = shape {
        let high = side as f64 * w as f64 / h as f64;
        if f64::from(y) + high > 1001.0 {
            let most = (1000.0 - high).floor();
            return Err(if most < 0.0 {
                format!("face {given:?}: the picture is {w}x{h}, so a square has at most {} thousandths of its width", h * 1000 / w)
            } else {
                format!("face {given:?}: it goes over the lower edge; in this picture ({w}x{h}) y is at most {most} with this side")
            });
        }
    }
    Ok(all)
}

/// The note for the registry.
pub(crate) fn note_of(square: Square, sha256: &str) -> serde_json::Value {
    serde_json::json!({"square": square, "of": sha256})
}

/// The square of a registered picture, when somebody chose one for the file that is registered now.
pub(crate) fn square_of(n: &crate::graph::Node) -> Option<Square> {
    let all: Vec<u32> = crate::resources::of_now(n, FACE)?.get("square")?.as_array()?.iter().filter_map(|v| v.as_u64()?.try_into().ok()).collect();
    square(&all, None).ok()
}

/// The squares of all pictures that are in use, by path.
pub(crate) fn squares(cfg: &Config, g: &Graph) -> BTreeMap<String, Square> {
    let Some(rc) = &cfg.resources else { return BTreeMap::new() };
    let used = g.of_type(&rc.node_type).map(|(_, n)| n).filter(|n| n.get_str("status") == "active");
    used.filter_map(|n| Some((n.get_str("path"), square_of(n)?))).collect()
}

/// Why there can be no square.
pub(crate) const NO_SMALL: &str = "face: seogo can make no small picture of this file, so there is no square to choose (it can of WebP, JPEG, PNG and SVG)";

/// Width and height of the picture in a file, as it is looked at.
pub(crate) fn shape(p: &Path) -> Option<(usize, usize)> {
    (std::fs::metadata(p).ok()?.len() <= MOST_FILE).then(|| std::fs::read(p).ok()).flatten().and_then(|b| crate::convert::shape(&b))
}

/// The folder, on this PC, of pictures that were drawn and are not registered: whoever drew one looks
/// at it there. They go after a while, as chats may still show them.
const DRAFTS: &str = "drafts";
const DRAFT_FOR: Duration = Duration::from_secs(30 * 86_400);
const MOST_DRAFTS: usize = 200;

fn draft(root: &Path, webp: &[u8]) -> Option<String> {
    let dir = crate::txn::local_folder(root, &[DRAFTS], true).ok()?;
    let name = format!("{}.webp", &crate::txn::sha256(webp)[..16]);
    let ours = |f: &std::fs::DirEntry| f.file_name().to_str().and_then(|n| n.strip_suffix(".webp")).is_some_and(|n| is_hash(n, 16));
    let mut all: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().filter(ours).filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    all.sort();
    let over = (all.len() + 1).saturating_sub(MOST_DRAFTS);
    for (i, (at, p)) in all.iter().enumerate() {
        if i < over || at.elapsed().is_ok_and(|t| t > DRAFT_FOR) {
            let _ = std::fs::remove_file(p);
        }
    }
    // (the same one stays: its small face goes by the time of the file)
    if !std::fs::read(dir.join(&name)).is_ok_and(|b| b == webp) {
        util::replace_file(&dir.join(&name), webp).ok()?;
    }
    Some(format!(".seogo/local/{DRAFTS}/{name}"))
}

/// Say in an answer where the picture of this call and its small face are, to be looked at before
/// anybody is shown them. `rel`: its file, when it has one. `drawn`: what an SVG became, which has no
/// file yet in a dry run. `plain`: of an expression, the picture whose square it has ([`plain_of`]).
pub(crate) fn look_at(
    ws: &crate::store::Workspace,
    v: &mut serde_json::Value,
    rel: &str,
    drawn: Option<&[u8]>,
    face: Option<Square>,
    plain: Option<(PathBuf, Square)>,
) {
    let here = |b: &[u8]| {
        std::fs::metadata(ws.root.join(rel)).is_ok_and(|m| m.is_file() && m.len() == b.len() as u64) && std::fs::read(ws.root.join(rel)).is_ok_and(|f| f == b)
    };
    let rel = match drawn {
        Some(b) if rel.is_empty() || !here(b) => draft(&ws.root, b),
        _ => Some(rel.to_string()),
    };
    let Some((p, rel)) = rel.and_then(|rel| Some((file(&ws.root, &rel)?, rel))) else { return };
    let mut look = serde_json::json!({"picture": util::slash_path(&p)});
    let face = face.or_else(|| same_square(&p, plain.as_ref()));
    if let Some(small) = small(&ws.root, &rel, face) {
        look["small_face"] = serde_json::json!(util::slash_path(&small));
    }
    v["look_at"] = look;
}

/// Largest file that is made smaller.
const MOST_FILE: u64 = 64 << 20;

/// Most small pictures kept on this PC.
const MOST_KEPT: usize = 2_000;

/// How much of the hash is in the name of a small picture.
const TAIL: usize = 8;

/// After this time a file that could not be made smaller is tried again: the PC may only have been busy.
const AGAIN: Duration = Duration::from_secs(3600);

/// The small pictures that could not be made, and when: also where that cannot be written down as a file, a
/// text has the same faces each time it is made, and nobody waits again.
static FAILED: Mutex<BTreeMap<PathBuf, Instant>> = Mutex::new(BTreeMap::new());

/// Most people whose faces a text has.
const MOST: usize = 12;

/// Most expressions of one person that it names.
pub(crate) const MOST_EXPRESSIONS: usize = 12;

/// How many are made at once.
const AT_ONCE: usize = 4;

/// Whether answers in a room come with a face. What the room's own document says counts before the rules.
pub(crate) fn wanted(rules: &str, room: &str) -> bool {
    let says = |text: &str| {
        if text.contains(OFF) { Some(false) } else { text.contains(MARK).then_some(true) }
    };
    says(room).or_else(|| says(rules)).unwrap_or(false)
}

/// Whether the faces there are also those of the expressions. Without faces it counts for nothing.
pub(crate) fn expressions_wanted(rules: &str, room: &str) -> bool {
    let says = |text: &str| {
        if text.contains(NO_EXPRESSIONS) { Some(false) } else { text.contains(EXPRESSIONS).then_some(true) }
    };
    says(room).or_else(|| says(rules)).unwrap_or(true)
}

/// A registered expression of somebody.
pub(crate) struct Expression {
    pub name: String,
    pub path: String,
    face: Option<Square>,
}

/// The expressions of everybody, by type and id of the person, in the order of their names.
pub(crate) fn expressions(cfg: &Config, g: &Graph) -> BTreeMap<(String, String), Vec<Expression>> {
    let mut out: BTreeMap<_, Vec<Expression>> = BTreeMap::new();
    let Some(rc) = &cfg.resources else { return out };
    for t in persona::types(cfg) {
        let Some(kind) = guide::expression(cfg, &t) else { continue };
        for (_, n) in g.of_type(&rc.node_type) {
            if n.get_str("status") == "active"
                && n.get_str("kind") == kind.name
                && n.get_str("owner_type") == t
                && let Ok(name) = expression(&n.get_str(crate::config::ResourceKind::EXPRESSION))
            {
                out.entry((t.clone(), n.get_str("owner"))).or_default().push(Expression { name, path: n.get_str("path"), face: square_of(n) });
            }
        }
    }
    out.values_mut().for_each(|all| all.sort_by_key(|e| (e.name.to_lowercase(), e.path.clone())));
    out
}

/// The portrait of the owner and the square of its face, when this kind is for expressions and
/// somebody chose one: an expression of the same size is cut the same way.
pub(crate) fn plain_of(ws: &crate::store::Workspace, kind: &str, owner: &str) -> Option<(PathBuf, Square)> {
    let s = ws.snapshot().ok()?;
    let kind = s.cfg.resources.as_ref()?.kinds.iter().find(|k| k.name == kind && k.is_for(crate::config::ResourceKind::EXPRESSION))?;
    let n = &s.graph.nodes[crate::bundle::resolve_exact(&s.graph, owner, &kind.owner_types).ok()?];
    let pictures = Pictures::new(&ws.root, &s.cfg, &s.graph);
    let rel = pictures.of(n)?;
    Some((file(&ws.root, &rel)?, pictures.square(&rel)?))
}

/// The square of the plain picture, for one that is as large.
fn same_square(p: &Path, plain: Option<&(PathBuf, Square)>) -> Option<Square> {
    let (plain, square) = plain?;
    shape(p).filter(|one| shape(plain).as_ref() == Some(one)).map(|_| *square)
}

/// The registered portrait of everybody who has one, by type and id of the person.
pub(crate) fn portraits(cfg: &Config, g: &Graph) -> BTreeMap<(String, String), String> {
    let mut out = BTreeMap::new();
    let Some(rc) = &cfg.resources else { return out };
    for t in persona::types(cfg) {
        let Some(kind) = guide::portrait(cfg, &t) else { continue };
        for (_, n) in g.of_type(&rc.node_type) {
            if n.get_str("status") == "active" && n.get_str("kind") == kind.name && n.get_str("owner_type") == t {
                out.insert((t.clone(), n.get_str("owner")), n.get_str("path"));
            }
        }
    }
    out
}

/// The file of a picture, when it is a file of the workspace.
pub(crate) fn file(root: &Path, rel: &str) -> Option<PathBuf> {
    crate::catalog::inside(root, rel).filter(|p| p.is_file())
}

/// The small picture of a file of the workspace: a square webp of at most [`SIDE`] pixels, kept in the
/// state folder of this PC. `face`: what of it is shown, when somebody chose that. None: there is none
/// (no picture, broken, too large).
pub(crate) fn small(root: &Path, rel: &str, face: Option<Square>) -> Option<PathBuf> {
    small_in(root, rel, face, convert::SMALL_LIMIT)
}

/// The same with the time that it may take.
pub(crate) fn small_in(root: &Path, rel: &str, face: Option<Square>, limit: Duration) -> Option<PathBuf> {
    let (p, now) = as_it_is(root, rel, face)?;
    let dir = crate::txn::local_folder(root, &["faces"], true).ok()?;
    let kept = dir.join(format!("{}.webp", named(rel, &now)));
    made(&dir, kept, &p, limit, || face)
}

/// A picture and everything that makes its small one another one.
fn as_it_is(root: &Path, rel: &str, face: Option<Square>) -> Option<(PathBuf, String)> {
    let p = file(root, rel)?;
    let about = std::fs::metadata(&p).ok()?;
    if about.len() > MOST_FILE {
        return None;
    }
    let changed = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let chosen = face.map(|f| format!(" face {f:?}")).unwrap_or_default();
    Some((p, format!("{rel} {} {changed}{chosen}", about.len())))
}

/// The name of a small picture, without its ending. A chat shows it while it loads the picture, and
/// reads it aloud.
fn named(rel: &str, now: &str) -> String {
    format!("{}-{}", whose(rel), &crate::txn::sha256(format!("square {SIDE} {now}").as_bytes())[..TAIL])
}

/// A small picture that is to be there.
struct Want {
    source: PathBuf,
    kept: PathBuf,
    face: Option<Square>,
    /// Of an expression: the plain picture, for its square.
    plain: Option<(PathBuf, Square)>,
}

impl Want {
    fn made(&self, dir: &Path, limit: Duration) -> Option<PathBuf> {
        made(dir, self.kept.clone(), &self.source, limit, || self.face.or_else(|| same_square(&self.source, self.plain.as_ref())))
    }
}

/// Each of them, made when it is not there, some at once. What is there needs no thread: that is so in
/// nearly every card.
fn all_made(dir: &Path, all: &[&Want], limit: Duration) -> Vec<Option<PathBuf>> {
    let mut out: Vec<_> = all.iter().map(|w| known(&w.kept)).collect();
    let mut open: Vec<_> = out.iter_mut().zip(all).filter(|(o, _)| o.is_none()).collect();
    for some in open.chunks_mut(AT_ONCE) {
        std::thread::scope(|s| {
            let all: Vec<_> = some.iter_mut().map(|(o, w)| s.spawn(move || **o = Some(w.made(dir, limit)))).collect();
            all.into_iter().for_each(|t| drop(t.join()));
        });
    }
    out.into_iter().map(Option::flatten).collect()
}

/// The plain picture of somebody, and the others by the name of the expression.
type Set = (Want, Vec<(String, Want)>);

/// The small pictures of somebody, the plain one, and then with the name of each expression
/// before the ending. All of them have the same name in front, and another one when any of them
/// changes: no chat shows an old face because it has one with this name.
fn set(root: &Path, dir: &Path, rel: &str, face: Option<Square>, all: &[Expression]) -> Option<Set> {
    let (p, mut now) = as_it_is(root, rel, face)?;
    let all: Vec<_> = all.iter().filter_map(|e| Some((e, as_it_is(root, &e.path, e.face)?))).take(MOST_EXPRESSIONS).collect();
    all.iter().for_each(|(e, (_, its))| now += &format!("\n{} {its}", e.name));
    let name = named(rel, &now);
    let plain = face.map(|f| (p.clone(), f));
    let of = |e: &Expression, source| Want { source, kept: dir.join(format!("{name}.{}.webp", e.name)), face: e.face, plain: plain.clone() };
    let more = all.into_iter().map(|(e, (source, _))| (e.name.clone(), of(e, source))).collect();
    Some((Want { source: p, kept: dir.join(format!("{name}.webp")), face, plain: None }, more))
}

/// What is known of a small picture without making it: it is there, or it could not be made a short
/// time ago. None: nothing.
fn known(kept: &Path) -> Option<Option<PathBuf>> {
    if let Ok(m) = std::fs::metadata(kept)
        && m.is_file()
    {
        if m.len() > 0 {
            return Some(Some(kept.to_path_buf()));
        }
        // an empty one: this file cannot be made smaller, which need not be tried each time
        if m.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|t| t < AGAIN) {
            return Some(None);
        }
    }
    FAILED.lock().unwrap_or_else(PoisonError::into_inner).get(kept).is_some_and(|t| t.elapsed() < AGAIN).then_some(None)
}

/// The small picture of `p` at its place, made when it is not there.
fn made(dir: &Path, kept: PathBuf, p: &Path, limit: Duration, face: impl FnOnce() -> Option<Square>) -> Option<PathBuf> {
    let failed = || FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = known(&kept) {
        return known;
    }
    tidy(dir);
    let new = dir.join(format!("{}.new", util::ulid()));
    let made = convert::small(p, &new, SIDE, face(), MOST_FILE, limit).ok().and_then(|()| std::fs::read(&new).ok());
    let _ = std::fs::remove_file(&new);
    let b = made.unwrap_or_default();
    crate::txn::fault::run("faces_made");
    // somebody else may have made it meanwhile: what failed here takes the place of no picture
    let there = || std::fs::metadata(&kept).is_ok_and(|m| m.is_file() && m.len() > 0);
    if b.is_empty() && there() {
        return Some(kept);
    }
    let put = util::replace_file(&kept, &b).is_ok();
    // (a program that reads the one of somebody else can keep it from being replaced)
    if (put && !b.is_empty()) || there() {
        return Some(kept);
    }
    let mut failed = failed();
    failed.retain(|_, t| t.elapsed() < AGAIN);
    failed.insert(kept, Instant::now());
    None
}

/// A picture is deleted for good: so are its small ones. (Others with the same name in front, and the
/// expressions of the same person, are made again when they are needed.)
pub(crate) fn forget(root: &Path, rel: &str) {
    let Ok(dir) = crate::txn::local_folder(root, &["faces"], false) else { return };
    let start = format!("{}-", whose(rel));
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if is_ours(&name) && name.strip_prefix(&start).is_some_and(|tail| tail.find('.') == Some(TAIL)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// An expression of somebody is deleted for good: so are their small pictures.
pub(crate) fn forget_set(root: &Path, cfg: &Config, g: &Graph, owner: Option<&crate::graph::Node>) {
    if let Some(rel) = owner.and_then(|n| Pictures::new(root, cfg, g).of(n)) {
        forget(root, &rel);
    }
}

/// Folders that say what a picture is, not whose.
const KINDS: &[&str] = &["avatar", "expression", "face", "image", "media", "photo", "picture", "portrait", "reference", "resource"];

/// Whose picture a path is, for the name of a file: the innermost folder that is not named after a
/// kind of picture, else the picture. Letters of any language stay, all others become `-`.
fn whose(rel: &str) -> String {
    let kind = |name: &str| {
        let low = name.to_lowercase();
        KINDS.contains(&low.strip_suffix('s').unwrap_or(&low))
    };
    let (dirs, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let named = |skip: usize| dirs.split('/').skip(skip).filter(|d| !d.is_empty() && !kind(d)).last();
    // (the outermost folder is mostly the one for all people)
    let inner = named(1).or((!kind(stem)).then_some(stem)).or_else(|| named(0)).unwrap_or(stem);
    let plain: String = inner.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '-' }).take(40).collect();
    let name = plain.split('-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    if name.is_empty() { "face".into() } else { name }
}

pub(crate) fn is_hash(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether seogo gave a file this name: `<whose>-<hash>.webp`, `<whose>-<hash>.<expression>.webp`, and
/// before 0.6.0 the hash alone.
fn is_ours(name: &str) -> bool {
    let Some(s) = name.strip_suffix(".webp") else { return false };
    let front = s.split_once('.').map_or(s, |(front, _)| front);
    is_old(name) || front.rsplit_once('-').is_some_and(|(_, tail)| is_hash(tail, TAIL))
}

fn is_old(name: &str) -> bool {
    name.strip_suffix(".webp").is_some_and(|s| is_hash(s, 32))
}

/// Make room for another small picture: they can all be made again. Nothing uses the old names any more.
fn tidy(dir: &Path) {
    let files = || std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|f| is_ours(&f.file_name().to_string_lossy()));
    for f in files().filter(|f| is_old(&f.file_name().to_string_lossy())) {
        let _ = std::fs::remove_file(f.path());
    }
    if files().count() < MOST_KEPT {
        return;
    }
    let mut all: Vec<_> = files().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    all.sort();
    for (_, p) in all.iter().take(MOST_KEPT / 4) {
        let _ = std::fs::remove_file(p);
    }
}

/// The picture of somebody as a line of markdown. In the address of a picture a space or a bracket would end it, and
/// `#`, `?` and `%` mean something else, so they are written as their numbers.
pub(crate) fn line(name: &str, path: &Path) -> String {
    // (elsewhere a `\` is a letter of a name)
    let path = if cfg!(windows) { util::slash_path(path) } else { util::display_path(path) };
    let mut out = format!("![{}](", plain_name(name));
    for c in path.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/:-_.~".contains(c) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out + ")"
}

/// A name without what could end the brackets of a picture or mean something in markdown.
pub(crate) fn plain_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || " -.".contains(*c)).take(60).collect();
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the pictures of people are on this PC: the one that its panel shows, else the registered portrait.
pub(crate) struct Pictures {
    template: Option<String>,
    registered: BTreeMap<(String, String), String>,
    squares: BTreeMap<String, Square>,
}

impl Pictures {
    pub(crate) fn new(root: &Path, cfg: &Config, g: &Graph) -> Pictures {
        let template = crate::panel::picture_of(root);
        let registered = if template.is_none() { portraits(cfg, g) } else { BTreeMap::new() };
        Pictures { template, registered, squares: squares(cfg, g) }
    }

    /// The square that shows the face in the picture at this path.
    pub(crate) fn square(&self, rel: &str) -> Option<Square> {
        self.squares.get(rel).copied()
    }

    /// The path of somebody's picture in the workspace.
    pub(crate) fn of(&self, n: &crate::graph::Node) -> Option<String> {
        match &self.template {
            Some(t) => crate::panel::filled(t, n),
            None => self.registered.get(&(n.ty.clone(), n.id.clone())).cloned(),
        }
    }
}

/// Make the small pictures of somebody new, before the first answer asks for them: one that is late there
/// is left out for an hour ([`AGAIN`]).
pub(crate) fn prepare(root: &Path, cfg: &Config, g: &Graph, n: &crate::graph::Node) {
    let pictures = Pictures::new(root, cfg, g);
    let (Some(rel), Ok(dir)) = (pictures.of(n), crate::txn::local_folder(root, &["faces"], true)) else { return };
    let all = expressions(cfg, g).remove(&(n.ty.clone(), n.id.clone())).unwrap_or_default();
    let Some((plain, more)) = set(root, &dir, &rel, pictures.square(&rel), &all) else { return };
    let all: Vec<&Want> = std::iter::once(&plain).chain(more.iter().map(|(_, w)| w)).collect();
    all_made(&dir, &all, convert::SMALL_PATIENT);
}

/// What the card says about the faces of the speakers. None: nobody of them has one.
/// A picture that cannot be made is left out; it never fails the text.
/// `brief`: the conversation has the room, and with it the longer words.
/// `with_expressions`: of those who have some.
pub(crate) fn note(root: &Path, cfg: &Config, g: &Graph, speakers: &[usize], brief: bool, with_expressions: bool) -> Option<String> {
    let pictures = Pictures::new(root, cfg, g);
    let of = |i: &usize| Some((*i, pictures.of(&g.nodes[*i])?));
    let name = |n: &crate::graph::Node| Some(n.get_str("name")).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| n.label.clone());
    let files: Vec<(usize, String)> = speakers.iter().filter_map(of).take(MOST).collect();
    let of_all = if with_expressions { expressions(cfg, g) } else { BTreeMap::new() };
    let dir = (!files.is_empty()).then(|| crate::txn::local_folder(root, &["faces"], true).ok()).flatten()?;
    let sets: Vec<(usize, Set)> = files
        .iter()
        .filter_map(|(i, rel)| {
            let all = of_all.get(&(g.nodes[*i].ty.clone(), g.nodes[*i].id.clone())).map(Vec::as_slice).unwrap_or_default();
            Some((*i, set(root, &dir, rel, pictures.square(rel), all)?))
        })
        .collect();
    let plain = all_made(&dir, &sets.iter().map(|(_, (w, _))| w).collect::<Vec<_>>(), convert::SMALL_LIMIT);
    // (without the plain picture an expression is no use)
    let there: Vec<_> = sets.iter().zip(plain).filter_map(|((i, (_, more)), p)| Some((*i, p?, more))).collect();
    let mut others = all_made(&dir, &there.iter().flat_map(|(_, _, more)| more.iter().map(|(_, w)| w)).collect::<Vec<_>>(), convert::SMALL_LIMIT).into_iter();
    let (mut lines, mut first): (Vec<String>, Option<&str>) = (Vec::new(), None);
    for (i, p, more) in &there {
        let n = &g.nodes[*i];
        let names: Vec<&str> = more.iter().zip(others.by_ref()).filter_map(|((name, _), p)| p.map(|_| name.as_str())).collect();
        let behind = if names.is_empty() { String::new() } else { format!(" | {}", names.join(", ")) };
        lines.push(format!("  - {} ({}): {}{behind}", n.label, n.id, line(&name(n), p)));
        first = first.or(names.first().copied());
    }
    // for those who have some, once, and short: it is in every conversation
    let how = first.map(how_to_choose).unwrap_or_default();
    (!lines.is_empty()).then(|| {
        if brief {
            return format!(
                "Faces, only when your own instructions say that this chat shows pictures: copy the line of the one who speaks exactly, alone, directly above the name label of every answer.{how}\n{}",
                lines.join("\n")
            );
        }
        format!(
            "Faces, only when your own instructions say that this chat shows pictures (else leave them out): every answer begins with the picture of the one who speaks, copied exactly from here, alone on the line directly above the name label. The same for each one when several speak. When somebody has no picture here, do not mention that.{how}\n{}",
            lines.join("\n")
        )
    })
}

/// What the card says about the names behind a line. `e`: one of them.
fn how_to_choose(e: &str) -> String {
    format!(
        " What is behind `|` is no part of that line: these are the expressions of this person. When one of them clearly fits the mood of the answer, put `.` and its name before `.webp`, here `.{e}.webp`. Otherwise, and always for plain facts and for sad or grave matters, take the line as it is. There are no other names than those in the line."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_says_it_before_the_rules() {
        for (rules, room, want) in [("", "", false), (MARK, "", true), (OFF, "", false), (MARK, OFF, false), (OFF, MARK, true), ("", MARK, true)] {
            assert_eq!(wanted(&format!("- x {rules}\n"), &format!("# y\n{room}")), want, "{rules:?} {room:?}");
        }
    }

    /// Two make the same picture, and only the slower one fails.
    #[test]
    fn what_fails_takes_the_place_of_no_picture() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("people/0002-bori")).unwrap();
        std::fs::write(d.path().join("people/0002-bori/avatar.webp"), "broken").unwrap();
        let dir = d.path().join(".seogo/local/faces");
        // (its name is known when it was made once)
        assert_eq!(small(d.path(), "people/0002-bori/avatar.webp", None), None);
        let kept = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "webp")).unwrap();
        std::fs::remove_file(&kept).unwrap();
        FAILED.lock().unwrap().clear();
        let good = kept.clone();
        crate::txn::fault::on("faces_made", move || std::fs::write(&good, "good").unwrap());
        assert_eq!(small(d.path(), "people/0002-bori/avatar.webp", None), Some(kept.clone()));
        assert_eq!(std::fs::read(&kept).unwrap(), b"good");
    }

    #[test]
    fn any_path_is_one_address() {
        let sep = std::path::MAIN_SEPARATOR.to_string();
        let path = format!("{}:/my team (1)/100% #1?/\u{C11C}\u{ACE0}/a_b-c.webp", "C").replace('/', &sep);
        assert_eq!(line("Bori", Path::new(&path)).replacen("C:", "", 1), "![Bori](/my%20team%20%281%29/100%25%20%231%3F/\u{C11C}\u{ACE0}/a_b-c.webp)");
        #[cfg(unix)]
        assert_eq!(line("", Path::new("/a\\b/<c>.webp")), "![](/a%5Cb/%3Cc%3E.webp)");
    }

    #[cfg(windows)]
    #[test]
    fn a_shared_folder_is_an_address_too() {
        for path in [r"\\?\UNC\server\share\a.webp", r"\\server\share\a.webp"] {
            assert_eq!(line("", Path::new(path)), "![](//server/share/a.webp)");
        }
    }

    #[test]
    fn a_name_breaks_no_line() {
        for (name, want) in
            [("a]b\n(c)", "abc"), ("  Ada   Example ", "Ada Example"), ("\u{BCF4}\u{B9AC}", "\u{BCF4}\u{B9AC}"), ("[]", ""), ("![x](y)`*_", "xy")]
        {
            assert_eq!(line(name, Path::new("/p.webp")), format!("![{want}](/p.webp)"));
        }
    }

    #[test]
    fn the_file_says_whose_picture_it_is() {
        for (rel, want) in [
            ("people/0002-bori/avatar.webp", "0002-bori"),
            ("people/0002-bori/portrait/x1.png", "0002-bori"),
            ("people/my team (1)/\u{BCF4}\u{B9AC}/avatar.webp", "\u{BCF4}\u{B9AC}"),
            ("people/Ada (the 1st)/avatar.webp", "Ada-the-1st"),
            ("portraits/sora.png", "sora"),
            ("sora.png", "sora"),
            ("bori/avatar.webp", "bori"),
            ("avatar.webp", "avatar"),
            ("people/()/avatar.webp", "face"),
        ] {
            assert_eq!(whose(rel), want, "{rel}");
        }
        let old = "0123456789abcdef".repeat(2);
        for (name, ours) in [
            (format!("{old}.webp"), true),
            ("0002-bori-0123abcd.webp".into(), true),
            ("bori.webp".into(), false),
            (format!("{old}.png"), false),
            ("my-picture.webp".into(), false),
        ] {
            assert_eq!(is_ours(&name), ours, "{name}");
        }
    }

    /// The small pictures of a picture that was deleted for good, and no others.
    #[test]
    fn a_deleted_picture_leaves_no_small_one() {
        let d = tempfile::tempdir().unwrap();
        let dir = crate::txn::local_folder(d.path(), &["faces"], true).unwrap();
        let tail = "0a".repeat(TAIL / 2);
        let names = [format!("0002-sora-{tail}.webp"), format!("0002-sora-2-{tail}.webp"), format!("0003-ben-{tail}.webp"), "0002-sora-mine.webp".into()];
        names.iter().for_each(|n| std::fs::write(dir.join(n), "x").unwrap());
        forget(d.path(), "people/0002-sora/avatar.webp");
        assert_eq!(names.iter().map(|n| dir.join(n).exists()).collect::<Vec<_>>(), [false, true, true, true]);
    }
}
