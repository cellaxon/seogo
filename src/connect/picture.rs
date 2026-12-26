//! The picture of a target. A new one has a drawing of the client; a person can give it the
//! portrait of the first person of its home room.
//!
//! The files of the client are only read, and the picture is put there by a person: seogo opens
//! the chat of the target, says what to select there and shows the path of the portrait.

use super::{Adapter, Connection, Host, Plan, adapters, in_home, record, safe_target};
use crate::panel::{self, VERSION};
use crate::store::Workspace;
use crate::util;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The targets whose user wants to keep the drawing.
const KEPT: &str = "pictures.json";
const OPEN: Duration = Duration::from_secs(10);
/// Longest file of a target that is read.
const MOST: u64 = 1 << 20;

/// What a target could have.
struct Portrait {
    a: Adapter,
    c: Connection,
    /// It still has a drawing of the client.
    drawing: bool,
    page: String,
    person: String,
    file: PathBuf,
}

/// None: the home room has nobody with a portrait, or the client does not say what the target has.
fn portrait(ws: &Workspace, host: &Host, a: &Adapter, c: &Connection) -> Option<Portrait> {
    if !safe_target(&c.target) {
        return None;
    }
    let path = in_home(host, &a.picture.file.replace("{target}", &c.target));
    std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= MOST)?;
    let of: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let (id, now) = (of[&a.picture.id].as_str()?, of[&a.picture.now].as_str()?);
    let s = ws.snapshot().ok()?;
    let (person, file) = panel::first_portrait(&ws.root, &s.cfg, &s.graph, c.home_room.as_deref()?)?;
    let page = a.picture.page.replace("{id}", id);
    Some(Portrait { a: a.clone(), c: c.clone(), drawing: now.starts_with(&a.picture.drawing), page, person, file })
}

/// Of every connection of this folder.
fn portraits(ws: &Workspace, host: &Host) -> Result<Vec<Portrait>, String> {
    let all = adapters();
    let of = |c: &Connection| portrait(ws, host, all.iter().find(|a| a.client == c.client)?, c);
    Ok(record(&ws.root)?.unwrap_or_default().connections.iter().filter_map(of).collect())
}

fn key(c: &Connection) -> String {
    format!("{} {}", c.client, c.target)
}

fn kept(root: &Path) -> Map<String, Value> {
    std::fs::read(crate::txn::local_dir(root).join(KEPT)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

fn keep(root: &Path, c: &Connection) -> Result<(), String> {
    let mut all = kept(root);
    all.insert(key(c), json!({"at": util::now_rfc3339()}));
    util::replace_file(&crate::txn::local_folder(root, &[], true)?.join(KEPT), Value::Object(all).to_string().as_bytes())
}

impl Portrait {
    /// Whether to speak of it without being asked.
    fn is_open(&self, root: &Path) -> bool {
        self.drawing && !kept(root).contains_key(&key(&self.c))
    }

    fn say(&self, lang: &str, sentence: &str) -> String {
        let values = [("client", self.a.title.clone()), ("target", self.c.target.clone()), ("person", self.person.clone())];
        panel::say(lang, sentence, &values)
    }

    /// The whole path, in the form that the programs of this system take.
    fn path(&self) -> String {
        let shown = util::display_path(&self.file);
        if cfg!(windows) { shown.replace('/', "\\") } else { shown }
    }

    /// This first, then what a person selects, and the path on a line of its own.
    fn how(&self, lang: &str, first: &str) -> String {
        format!("{first} {}\n{}", self.say(lang, "picture-by-hand"), self.path())
    }

    /// Open the chat of the target and say how it goes on.
    fn open(&self, host: &Host, lang: &str) -> (&'static str, String) {
        let opened = self.a.link.command(&self.page).is_some_and(|c| host.run(&c, OPEN).is_ok());
        let (state, said) = if opened { ("opened", "picture-opened") } else { ("not_opened", "picture-not-opened") };
        (state, self.how(lang, &self.say(lang, said)))
    }
}

/// `seogo setup --connect`: what an agent can tell the user. Nothing is opened here.
pub(super) fn step(out: &mut Plan, ws: &Workspace, host: &Host, a: &Adapter, c: &Connection) {
    let Some(p) = portrait(ws, host, a, c).filter(|p| p.is_open(&ws.root)) else { return };
    let first = format!(
        "this {} still has a drawing of {}. Ask the user whether it should have the picture of {} instead, and after a yes give them all of this. {}",
        a.target,
        a.title,
        p.person,
        p.say("en", "picture-in-terminal")
    );
    out.say(format!("{} {} picture", c.client, c.target), "info", p.how("en", &first));
    out.steps.last_mut().expect("just added").shown["picture"] = json!(p.path());
}

/// `seogo panel bot-picture`: open the chat of the target and say what to select. Without a
/// person at the terminal it only says that.
pub fn command(ws: &Workspace, host: &Host, lang: Option<&str>, person: bool) -> Result<Value, String> {
    let mut all = portraits(ws, host)?;
    // one at a time, first the one that has no picture yet
    all.sort_by_key(|p| !p.drawing);
    let lang = |of: &str| lang.unwrap_or(of).to_string();
    let answer = |state: &str, text: String| json!({"v": VERSION, "state": state, "text": text});
    let Some(p) = all.first() else {
        let of = record(&ws.root)?.unwrap_or_default().connections.first().map_or_else(|| "en".into(), |c| c.lang.clone());
        return Ok(answer("no_picture", panel::say(&lang(&of), "no-picture", &[])));
    };
    let lang = lang(&p.c.lang);
    if !person {
        let mut v = answer("by_hand", p.how(&lang, &p.say(&lang, "picture-in-terminal")));
        v["picture"] = json!(p.path());
        return Ok(v);
    }
    let (state, text) = p.open(host, &lang);
    Ok(answer(state, text))
}

/// After `seogo setup --apply` on a terminal: ask once for each target with a drawing. A no is remembered.
pub fn after_setup(ws: &Workspace, host: &Host, ask: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    for p in portraits(ws, host)?.iter().filter(|p| p.is_open(&ws.root)) {
        match panel::is_yes(&ask(&format!("{} ", p.say(&p.c.lang, "ask-picture")))?) {
            Some(true) => said.push(p.open(host, &p.c.lang).1),
            Some(false) => keep(&ws.root, &p.c)?,
            None => {}
        }
    }
    Ok(said)
}
