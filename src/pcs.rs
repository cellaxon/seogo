//! Which PCs work with a workspace and with which seogo: `.seogo/pcs/<number>.toml`,
//! one small file for each PC, committed with the workspace. Before a setting is
//! added that older versions cannot read, it says who has to upgrade first.
//!
//! Only `seogo sync` writes the file of this PC, and only when it sends other
//! commits anyway: so a PC that only receives never has a commit it cannot push,
//! and is not in the list. A version before 0.5.0 writes none either. So
//! nothing here says that every PC is new enough.
//!
//! What another PC wrote is text from others: a name is a few plain characters,
//! a version looks like one, or it is not shown.
use crate::git::git;
use crate::store::Workspace;
use crate::{txn, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const FORMAT: &str = "seogo-pc/1";
/// Longest name of a PC, in characters.
pub const MAX_NAME: usize = 32;
/// Largest file and most files that are read.
const MAX_FILE: u64 = 4096;
const MAX_PCS: usize = 200;
/// Most PCs noted in `.seogo/local/pc.json`; the one used longest ago goes first.
const MAX_NOTED: usize = 32;

/// `.seogo/local/pc.json`: which of the files is this PC's. The number is random
/// and another one in every workspace: one that said "the same PC" would tie a
/// public repository to a private one.
///
/// The number is only for the PC it was made on: the config folder has a random value
/// (`pc-id`), and `pc` is the same. It never gets into a file that is committed. When
/// they differ, the folder came from another PC, or the config folder was lost:
/// that cannot be told apart, so there is a new number. Then the list has a PC that is gone,
/// which does no harm; two PCs with one number would stop each other's sync.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Mine {
    id: String,
    /// None: made before there was one; nobody knows on which PC.
    #[serde(default)]
    pc: Option<String>,
    /// The folder it was made for: a copy of the folder is another workspace.
    path: String,
    #[serde(default)]
    name: Option<String>,
    /// The person was asked for a name.
    #[serde(default)]
    asked: bool,
}

/// The whole file: a folder may be used with more than one config folder in turn (a
/// terminal has `SEOGO_CONFIG_DIR` and a task has not; a disk goes from PC to PC).
/// Each keeps its number and its name.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Notes {
    /// The one that was used last.
    #[serde(flatten)]
    last: Mine,
    /// The ones before it, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    before: Vec<Mine>,
}

impl Notes {
    fn all(self) -> Vec<Mine> {
        std::iter::once(self.last).chain(self.before).filter(|m| is_id(&m.id)).collect()
    }
}

/// A PC as its file has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pc {
    pub id: String,
    pub name: Option<String>,
    pub seogo: Option<String>,
    /// The day it sent something with that version for the first time.
    pub since: Option<String>,
}

fn is_id(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A name that may be shown: one line of letters, digits, spaces, `-` and `_`.
pub fn name_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= MAX_NAME && s.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
}

fn version_ok(s: &str) -> bool {
    let core = s.split(['-', '+']).next().unwrap_or("");
    let numbers: Vec<&str> = core.split('.').collect();
    s.len() <= 32
        && numbers.len() == 3
        && numbers.iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

fn date_ok(s: &str) -> bool {
    s.len() == 10 && s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

/// The folder of the files; None when it, or `.seogo`, is a link or no folder.
fn folder(root: &Path) -> Option<PathBuf> {
    let mut d = root.to_path_buf();
    for part in [".seogo", "pcs"] {
        d.push(part);
        match d.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    Some(d)
}

fn read(file: &Path, id: &str) -> Option<Pc> {
    file.symlink_metadata().ok().filter(|m| m.is_file() && m.len() <= MAX_FILE)?;
    // (a table: a later version may write more)
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let text = |k: &str, ok: fn(&str) -> bool| t.get(k).and_then(|v| v.as_str()).filter(|s| ok(s)).map(String::from);
    t.get("format").and_then(|v| v.as_str()).filter(|f| f.starts_with("seogo-pc/"))?;
    Some(Pc { id: id.into(), name: text("name", name_ok), seogo: text("seogo", version_ok), since: text("since", date_ok) })
}

/// Every PC that has a file, by number.
pub fn all(root: &Path) -> Vec<Pc> {
    let entries = folder(root).and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten();
    let mut ids: Vec<(String, PathBuf)> =
        entries.filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".toml").filter(|i| is_id(i))?.to_string(), e.path()))).collect();
    ids.sort();
    ids.into_iter().take(MAX_PCS).filter_map(|(id, p)| read(&p, &id)).collect()
}

fn mine_file(root: &Path, create: bool) -> Result<PathBuf, String> {
    txn::local_folder(root, &[], create).map(|d| d.join("pc.json"))
}

fn load(file: &Path) -> Vec<Mine> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str::<Notes>(&text).map(Notes::all).unwrap_or_default()
}

/// Write `m` down as the one used last, in place of what there was for its PC.
fn save(file: &Path, m: &Mine) -> Result<(), String> {
    let before = load(file).into_iter().filter(|o| o.pc.is_some() && o.pc != m.pc).take(MAX_NOTED - 1).collect();
    let notes = Notes { last: m.clone(), before };
    util::replace_file(file, serde_json::to_string(&notes).expect("plain JSON").as_bytes())
}

fn pc_file() -> PathBuf {
    crate::local::config_dir().join("pc-id")
}

/// The value of this PC. None: it has none, or what is there is not one. An error:
/// there may be one, and it cannot be read now.
fn this_pc() -> Result<Option<String>, String> {
    let file = pc_file();
    match std::fs::read(&file) {
        Ok(b) => Ok(String::from_utf8(b).ok().map(|t| t.trim().to_string()).filter(|t| t.len() == 16 && t.bytes().all(|b| b.is_ascii_hexdigit()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", util::display_path(&file))),
    }
}

/// [`this_pc`], made when it has none.
fn make_this_pc() -> Result<String, String> {
    if let Some(v) = this_pc()? {
        return Ok(v);
    }
    // two folders may sync for the first time at once
    let _lock = txn::lock_file(&pc_file().with_extension("lock"), std::time::Duration::from_secs(10))?;
    if let Some(v) = this_pc()? {
        return Ok(v);
    }
    let v = util::random_hex();
    util::replace_file(&pc_file(), v.as_bytes())?;
    Ok(v)
}

/// What this PC noted here, when it was this PC.
fn known(root: &Path) -> Option<Mine> {
    let noted = load(&mine_file(root, false).ok()?);
    let pc = this_pc().ok()??;
    noted.into_iter().find(|m| m.pc.as_ref() == Some(&pc))
}

/// The number of this PC in this workspace, made when it has none.
fn mine(root: &Path) -> Result<Mine, String> {
    let file = mine_file(root, true)?;
    let here = root.to_string_lossy().to_string();
    let pc = make_this_pc()?;
    let fresh = || Mine { id: util::random_hex()[..8].to_string(), pc: Some(pc.clone()), path: here.clone(), ..Mine::default() };
    let noted = load(&file);
    let last = noted.first().map(|m| m.id.clone());
    let m = match noted.into_iter().find(|m| m.pc.as_ref() == Some(&pc)) {
        Some(m) if m.path == here && last.as_ref() == Some(&m.id) => return Ok(m),
        Some(m) if m.path == here => m,
        None => fresh(),
        Some(m) => {
            let old = txn::local_dir(Path::new(&m.path)).join("pc.json");
            let (id, now) = (m.id.clone(), Mine { path: here.clone(), ..m });
            save(&file, &now)?;
            // the other folder still has the number, and does not see the change
            // made here: this one is a copy. Else it was moved, or one folder has two names
            if load(&old).iter().any(|o| o.id == id && o.path != here) { fresh() } else { now }
        }
    };
    save(&file, &m)?;
    Ok(m)
}

/// The number of this PC here, when it has one.
pub fn own(root: &Path) -> Option<String> {
    known(root).map(|m| m.id)
}

/// The name this PC goes by; "" takes it away. It is sent with the next sync.
pub fn set_name(root: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    check_name(name)?;
    let m = mine(root)?;
    save(&mine_file(root, true)?, &Mine { name: (!name.is_empty()).then(|| name.to_string()), asked: true, ..m })
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name_ok(name.trim()) {
        return Ok(());
    }
    Err(format!("the name of a computer has at most {MAX_NAME} letters, digits, spaces, - and _"))
}

/// The name this PC goes by here.
pub fn name(root: &Path) -> Option<String> {
    known(root)?.name
}

/// Whether to ask the person for a name: once, and only where others can see it.
pub fn to_ask(root: &Path) -> bool {
    let asked = known(root).is_some_and(|m| m.asked);
    !asked && shared(root) && !ignored(root)
}

/// The repository has a remote.
fn shared(root: &Path) -> bool {
    git(root, &["remote"]).is_ok_and(|r| !r.trim().is_empty())
}

/// git does not take the files: somebody decided that.
fn ignored(root: &Path) -> bool {
    git(root, &["check-ignore", "-q", ".seogo/pcs/00000000.toml"]).is_ok()
}

/// The version that writes here: that of the server, when an older one still runs.
fn version(ws: &Workspace) -> String {
    let have = crate::util::version();
    let server = ws.config().ok().and_then(|cfg| crate::setup::server_version(ws, &cfg)).filter(|v| version_ok(v));
    server.filter(|v| !crate::setup::version_at_least(v, have)).unwrap_or_else(|| have.into())
}

/// Write down this PC and commit that, when something changed. For a sync that
/// sends other commits, with the writer lock held. None: nothing to write.
/// The second is a warning ([`crate::commit::behind`]).
pub(crate) fn note(ws: &Workspace) -> Result<Option<(Value, Option<String>)>, String> {
    let root = &ws.root;
    let Some(dir) = folder(root) else { return Err(".seogo/pcs is a link or not a folder; this computer is not written down there".into()) };
    if ignored(root) {
        return Ok(None);
    }
    let (me, seogo) = (mine(root)?, version(ws));
    let rel = format!(".seogo/pcs/{}.toml", me.id);
    let file = dir.join(format!("{}.toml", me.id));
    if read(&file, &me.id).is_some_and(|p| p.name == me.name && p.seogo.as_ref() == Some(&seogo)) {
        return Ok(None);
    }
    let mut t = toml::Table::new();
    t.insert("format".into(), FORMAT.into());
    me.name.iter().for_each(|n| drop(t.insert("name".into(), n.clone().into())));
    t.insert("seogo".into(), seogo.clone().into());
    t.insert("since".into(), util::today(0).into());
    let text = format!("# A computer that works with this folder; `seogo sync` writes it. See docs/config.md.\n{t}");
    let before = std::fs::read(&file).ok();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", util::display_path(&dir)))?;
    util::replace_file(&file, text.as_bytes())?;
    let done = crate::commit::commit_paths(root, &[(rel.clone(), Some(text.into_bytes()))], &format!("seogo: this computer has seogo {seogo}\n"));
    match done {
        Ok(c) => match c.held {
            Some(why) => Err(why),
            None => Ok(Some((json!({"commit": c.head, "file": rel}), crate::commit::behind(root, &c.index_kept)))),
        },
        Err(e) => {
            // as it was: a file in no commit would be in the way of the next steps
            let _ = match before {
                Some(b) => util::replace_file(&file, &b),
                None => std::fs::remove_file(&file).map_err(|e| e.to_string()),
            };
            let _ = std::fs::remove_dir(&dir);
            Err(e)
        }
    }
}

/// One PC in words: "study (0.4.1, since 2026-09-21, 95 days ago)".
fn shown(p: &Pc, today: &str) -> String {
    let who = p.name.clone().unwrap_or_else(|| p.id.clone());
    let days = |d: &str| {
        let n = |s: &str| -> Option<i64> {
            let mut i = s.split('-').map(|x| x.parse::<i64>().ok());
            Some(util::days_from_civil(i.next()??, i.next()??, i.next()??))
        };
        Some(n(today)? - n(d)?).filter(|n| *n >= 0)
    };
    let since = p.since.as_ref().map(|d| format!(", since {d}{}", days(d).map_or(String::new(), |n| format!(", {n} days ago")))).unwrap_or_default();
    format!("{who} ({}{since})", p.seogo.as_deref().unwrap_or("version unknown"))
}

/// The `other PCs` item of `seogo doctor`: (status, detail).
pub(crate) fn doctor_item(root: &Path, min: Option<&str>) -> Option<(&'static str, String)> {
    let own = own(root);
    let others: Vec<Pc> = all(root).into_iter().filter(|p| Some(&p.id) != own.as_ref()).collect();
    if others.is_empty() {
        return (shared(root) && ignored(root))
            .then(|| ("info", "git ignores .seogo/pcs, so nobody sees which seogo the other computers of this folder have".to_string()));
    }
    let today = util::today(0);
    let names = |v: Vec<&Pc>| v.iter().take(20).map(|p| shown(p, &today)).collect::<Vec<_>>().join("; ");
    const LIMITS: &str = "computers with 0.4.0 or older, and those that send nothing with `seogo sync`, are not in this list";
    let old: Vec<&Pc> = others.iter().filter(|p| min.zip(p.seogo.as_deref()).is_some_and(|(m, v)| !crate::setup::version_at_least(v, m))).collect();
    if !old.is_empty() {
        let min = min.unwrap_or_default();
        return Some(("warn", format!("older than this folder needs ({min}) when they last sent something: {}. Upgrade seogo there. {LIMITS}", names(old))));
    }
    Some(("info", format!("{}. {LIMITS}", names(others.iter().collect()))))
}
