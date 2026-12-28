//! The panel on this PC: what a person chose, and the files that the client loads.
//!
//! The files are part of the program and are written to the config folder of this PC,
//! never into the workspace: what a `git pull` brings must not run here. Which folder
//! and which seogo they belong to is in `target.json` beside them. A person approves
//! the panel in the client itself; what the client says about that is not passed on.

use super::{LABELS, Want, say, working};
use crate::config::Config;
use crate::connect::{self, Adapter, Ask, Host, PanelAct, Plan};
use crate::fail::Kind;
use crate::store::Workspace;
use crate::summary::text;
use crate::{local, txn, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest name: the tab is narrow.
const MOST_NAME: usize = 24;

/// Which seogo and which folder; the only file with something of this PC in it.
const TARGET: &str = "target.json";

const LIST: Duration = Duration::from_secs(10);
const LOAD: Duration = Duration::from_secs(60);

/// `<config dir>/workspaces/<folder>-<hash>.panel.toml`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub schema_version: u32,
    /// The user wants none; `seogo setup` does not ask again.
    #[serde(default)]
    pub none: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// The hash of every file as seogo wrote it: another one was edited.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// The same of a file that is being written: whoever is stopped here left it or the one before.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub writing: BTreeMap<String, String>,
}

impl Record {
    pub(crate) fn want(&self) -> Want {
        Want { group: self.group.clone(), picture: self.picture.clone() }
    }

    pub(crate) fn language(&self) -> String {
        let set = std::env::var("SEOGO_LANG").ok();
        text::language(Some(self.lang.as_str()).filter(|l| !l.is_empty()).or(set.as_deref())).to_string()
    }

    /// Whether seogo wrote the file with this hash.
    fn wrote(&self, name: &str, sha: &str) -> bool {
        [&self.files, &self.writing].iter().any(|m| m.get(name).is_some_and(|s| s == sha))
    }

    /// Whether this is what it says of the file, and nothing else.
    fn knows(&self, name: &str, text: &str) -> bool {
        self.files.get(name) == Some(&txn::sha256(text.as_bytes())) && !self.writing.contains_key(name)
    }
}

pub fn record_path(root: &Path) -> PathBuf {
    local::workspace_file(root, "panel.toml")
}

/// What was chosen on this PC; None before anything was.
pub fn record(root: &Path) -> Result<Option<Record>, String> {
    let p = record_path(root);
    let wrong = |e: String| format!("{}: {e}", util::display_path(&p));
    let t = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(wrong(e.to_string())),
    };
    let r: Record = toml::from_str(&t).map_err(|e| wrong(e.message().to_string()))?;
    if r.schema_version != 1 {
        return Err(wrong(format!("schema_version {} is not one this seogo understands (1); upgrade seogo", r.schema_version)));
    }
    Ok(Some(r))
}

/// The same for whoever shows the panel: without a language of its own it has the one
/// of the connection.
pub(crate) fn chosen(root: &Path) -> Result<Record, String> {
    let mut r = record(root)?.unwrap_or_default();
    if r.lang.is_empty() {
        r.lang = connect::record(root)?.unwrap_or_default().connections.into_iter().next().map(|c| c.lang).unwrap_or_default();
    }
    Ok(r)
}

fn write_record(root: &Path, r: &Record) -> Result<(), String> {
    crate::perms::write_private(&record_path(root), toml::to_string(r).map_err(|e| e.to_string())?.as_bytes())
}

/// The folder of the files: `<config dir>/panels/<folder>-<hash>`.
pub fn folder(root: &Path) -> PathBuf {
    let own = local::workspace_file(root, "x");
    local::config_dir().join("panels").join(own.file_stem().unwrap_or_default())
}

/// The id of the panel in the client: each workspace has its own.
pub fn id(root: &Path) -> String {
    let own = folder(root).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    format!("seogo-people-{}", own.rsplit('-').next().unwrap_or_default())
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The files with everything in its place; the one that the client reads first is the last.
fn files(ws: &Workspace, a: &Adapter, r: &Record) -> Result<Vec<(String, String)>, String> {
    let quoted = |s: &str| Value::String(s.into()).to_string();
    let about = say(&r.lang, "about", &[]);
    // for what the page says when no seogo answers
    let words: serde_json::Map<String, Value> =
        LABELS.iter().chain(&["old-seogo", "no-seogo", "other-version", "unknown", "failed"]).map(|l| (l.to_string(), json!(say(&r.lang, l, &[])))).collect();
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, text) in a.panel_files() {
        let text = text.replace("\r\n", "\n");
        let text = match name.rsplit('.').next() {
            Some("json") => {
                text.replace("\"__ID__\"", &quoted(&id(&ws.root))).replace("\"__NAME__\"", &quoted(&r.name)).replace("\"__ABOUT__\"", &quoted(&about))
            }
            Some("html") => text
                .replace("__WORDS__", &html(&Value::Object(words.clone()).to_string()))
                .replace("__LANG__", &html(&r.lang))
                .replace("__NAME__", &html(&r.name)),
            _ => text,
        };
        out.push((name.to_string(), text));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut options: Vec<String> = Vec::new();
    if ws.config_path != ws.root.join("seogo.toml") {
        options = vec!["--config".into(), util::display_path(&ws.config_path)];
    }
    // the client starts the panel without the variables of a shell
    let env: BTreeMap<&str, String> = ["SEOGO_CONFIG_DIR", "SEOGO_STATE_DIR", "SEOGO_LOG_DIR"]
        .into_iter()
        .filter_map(|k| Some((k, std::env::var(k).ok().filter(|v| !v.is_empty())?)))
        .collect();
    let target = json!({"seogo": util::display_path(&exe), "workspace": util::display_path(&ws.root), "options": options, "env": env});
    out.insert(0, (TARGET.into(), serde_json::to_string_pretty(&target).map_err(|e| e.to_string())? + "\n"));
    Ok(out)
}

/// How a file on this PC is to the one of this seogo.
#[derive(Debug, PartialEq)]
enum Is {
    Same,
    /// Not there, or as seogo wrote it before.
    Ours,
    Edited,
}

fn is(dir: &Path, r: &Record, name: &str, text: &str) -> Is {
    match std::fs::read(dir.join(name)) {
        Err(_) => Is::Ours,
        Ok(b) if b == text.as_bytes() => Is::Same,
        Ok(b) if r.wrote(name, &txn::sha256(&b)) => Is::Ours,
        Ok(_) => Is::Edited,
    }
}

/// Write a file, and in the record before and after it, so that at every moment seogo knows
/// the file that lies there as its own.
fn put(root: &Path, r: &mut Record, name: &str, text: &str) -> Result<(), String> {
    r.writing.insert(name.into(), txn::sha256(text.as_bytes()));
    write_record(root, r)?;
    let p = folder(root).join(name);
    let dir = p.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", util::display_path(dir)))?;
    util::replace_file(&p, text.as_bytes())?;
    noted(root, r, name, text)
}

/// The file is there with this text.
fn noted(root: &Path, r: &mut Record, name: &str, text: &str) -> Result<(), String> {
    r.files.insert(name.into(), txn::sha256(text.as_bytes()));
    r.writing.remove(name);
    write_record(root, r)
}

// ------------------------------------------------------------------ setup

/// What a name may be: one line, and short enough for a tab.
pub fn check_name(name: &str) -> Result<(), String> {
    let n = name.chars().count();
    if n == 0 || n > MOST_NAME || name.trim() != name || name.chars().any(|c| c.is_control() || matches!(c, '"' | '`' | '$')) {
        return Err(format!("the name of the panel has 1 to {MOST_NAME} characters in one line, without quotes"));
    }
    Ok(())
}

fn check_picture(template: &str) -> Result<(), String> {
    let up = template.split(['/', '\\']).any(|s| s == "..");
    let plain = !template.chars().any(|c| c.is_control() || matches!(c, '"' | '`' | '$'));
    if up || !plain || template.starts_with(['/', '\\']) || template.contains(':') {
        return Err("--panel-picture takes a path in this folder, e.g. \"{_path}/avatar.webp\"".into());
    }
    Ok(())
}

fn check_group(field: &str) -> Result<(), String> {
    let plain = field.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if plain { Ok(()) } else { Err("--panel-group takes the name of a field of the people, e.g. team".into()) }
}

/// What the client says about its panels.
enum Client {
    /// The state of ours, when it is there.
    Panels(Option<String>),
    /// The person turned all of them off.
    Off,
    Silent,
}

/// What the client calls the panel of this workspace.
fn key(a: &Adapter, root: &Path) -> String {
    format!("{}{}", a.panel.prefix, id(root))
}

fn client(host: &Host, a: &Adapter, root: &Path) -> Client {
    match connect::panels(host, a, LIST) {
        Ok(all) => {
            let key = key(a, root);
            Client::Panels(all.iter().find(|p| p[&a.panel.key] == key.as_str()).map(|p| util::value_str(&p[&a.panel.state])))
        }
        Err(e) if e.contains(&a.panel.off) => Client::Off,
        Err(_) => Client::Silent,
    }
}

fn step(r: &Record) -> String {
    format!("panel {}", r.name)
}

/// What is to be done for the panel: `a` is the client that is connected.
pub(crate) fn plan(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: Option<&Adapter>, ask: &Ask) -> Result<(), String> {
    let old = record(&ws.root)?;
    let asked = ask.panel.is_some() || ask.panel_group.is_some() || ask.panel_picture.is_some();
    let gone = ask.panel.as_deref() == Some("none") || ask.connect.as_deref() == Some("none");
    if gone {
        away(out, ws, host, a, old, ask.panel.is_some());
        return Ok(());
    }
    let before = old.clone().unwrap_or_default();
    if !asked && (old.is_none() || before.none) {
        return Ok(());
    }
    let Some(a) = a else {
        if asked {
            return Err("the panel shows who answers in the chats of a client; connect one first with --connect <client>=<name>".into());
        }
        return Ok(());
    };
    let named = ask.panel.clone().or_else(|| Some(before.name.clone()).filter(|n| !n.is_empty()));
    let name = named.ok_or("there is no panel yet; make it with --panel \"<name>\"")?;
    check_name(&name)?;
    // "" goes back to what seogo takes by itself
    let or = |new: &Option<String>, old: &Option<String>| new.clone().or_else(|| old.clone()).filter(|v| !v.is_empty());
    let connection = connect::record(&ws.root)?.unwrap_or_default().connections.into_iter().next().map(|c| c.lang);
    let lang = ask.lang.clone().or(connection).or(Some(before.lang.clone()).filter(|l| !l.is_empty()));
    let new = Record {
        schema_version: 1,
        none: false,
        name,
        lang: Record { lang: lang.unwrap_or_default(), ..Record::default() }.language(),
        group: or(&ask.panel_group, &before.group),
        picture: or(&ask.panel_picture, &before.picture),
        files: before.files.clone(),
        writing: before.writing.clone(),
    };
    new.group.as_deref().map_or(Ok(()), check_group)?;
    new.picture.as_deref().map_or(Ok(()), check_picture)?;
    if asked && before.name.is_empty() && working(cfg, &ws.snapshot()?.graph).is_empty() {
        return Err("there is nobody in this folder yet whom a panel could show".into());
    }
    let dir = folder(&ws.root);
    let mut write = Vec::new();
    let mut edited = Vec::new();
    for (name, text) in files(ws, a, &new)? {
        match is(&dir, &new, &name, &text) {
            Is::Same if new.knows(&name, &text) => {}
            Is::Same | Is::Ours => write.push((name, text)),
            Is::Edited => edited.push(name),
        }
    }
    if write.is_empty() && Some(&new) == old.as_ref() {
        out.say(step(&new), "ok", format!("the files are in {}", util::display_path(&dir)));
    } else {
        let names: Vec<&String> = write.iter().map(|(n, _)| n).collect();
        let shown = json!({"files": names});
        let detail = format!("remember the panel {:?} on this computer and write its files to {}", new.name, util::display_path(&dir));
        out.would(step(&new), detail, shown, connect::Act::Panel(PanelAct::Put(new.clone(), write.clone())));
    }
    if !edited.is_empty() {
        let list = edited.join(", ");
        out.say(
            step(&new),
            "manual",
            format!(
                "somebody edited {list} in {}, so seogo leaves it. To get the file of seogo back, delete it and run `seogo setup --apply` again",
                util::display_path(&dir)
            ),
        );
    }
    let load = format!("{} in {}", step(&new), a.title);
    match client(host, a, &ws.root) {
        Client::Panels(None) => out.would(
            load,
            format!("tell {} about this folder. It runs nothing before you turn the panel on there", a.title),
            json!({"command": a.panel.load.iter().map(|w| w.replace("{dir}", &util::display_path(&dir))).collect::<Vec<_>>()}),
            connect::Act::Panel(PanelAct::Load),
        ),
        Client::Panels(Some(state)) => {
            let (status, detail) = told(a, &new, &state);
            // (the files of a broken one may have been put right just now)
            out.say(load, if status == "warn" { "manual" } else { status }, detail);
        }
        Client::Off => out.say(load, "manual", off(a)),
        Client::Silent => out.say(load, "manual", silent(a)),
    }
    Ok(())
}

fn off(a: &Adapter) -> String {
    format!("the plugins of {} are turned off; turn them on in its Settings, under Plugins, then run `seogo setup --apply` again", a.title)
}

fn silent(a: &Adapter) -> String {
    format!(
        "{} did not list its plugins: it may not run now, or be older than {}, the first with panels like this. Start or update it, then run `seogo setup --apply` again",
        a.title, a.panel.since
    )
}

/// What the state of the panel in the client means.
fn told(a: &Adapter, r: &Record, state: &str) -> (&'static str, String) {
    match state {
        s if is_on(s) => ("ok", "turned on; `seogo panel settings` shows it".into()),
        "disabled" => ("ok", format!("turned off in {}", a.title)),
        "pending" => ("manual", turn_on(a, r)),
        s => ("warn", format!("{} says {s:?} about it; its log says why, and `seogo setup --apply` writes missing files again", a.title)),
    }
}

fn turn_on(a: &Adapter, r: &Record) -> String {
    format!(
        "one thing is left for you: in {}, open Settings, then Plugins, select {:?}, read what it asks for and turn it on. `seogo panel settings` opens that page; an agent asks you before it runs that, and never turns the panel on itself. It runs code of its own as you, and this one only runs seogo. Everything else works without it too",
        a.title, r.name
    )
}

fn away(out: &mut Plan, ws: &Workspace, host: &Host, a: Option<&Adapter>, old: Option<Record>, asked: bool) {
    let r = match old {
        Some(r) if !r.files.is_empty() || !r.writing.is_empty() => r,
        old => {
            if asked && old.as_ref().is_none_or(|r| !r.none) {
                out.would("panel", "no panel; `seogo setup` does not ask again", Value::Null, connect::Act::Panel(PanelAct::Away { unload: false }));
            } else if asked {
                out.say("panel", "ok", "no panel, as chosen before");
            }
            return;
        }
    };
    let listed = a.is_some_and(|a| !matches!(client(host, a, &ws.root), Client::Panels(None)));
    let detail = format!(
        "take the panel out of {} and delete the files that seogo wrote in {}; `seogo setup` does not ask again",
        a.map_or("its client", |a| &a.title),
        util::display_path(&folder(&ws.root))
    );
    out.would(step(&r), detail, Value::Null, connect::Act::Panel(PanelAct::Away { unload: listed }));
}

/// Do one step of [`plan`]. No answer of the client is passed on: it says how to
/// approve the panel without looking at it, and only a person may do that.
pub(crate) fn carry_out(ws: &Workspace, host: &Host, a: Option<&Adapter>, act: &PanelAct) -> Result<String, String> {
    let root = &ws.root;
    let dir = folder(root);
    let run = |words: &[String]| {
        let words: Vec<String> = words.iter().map(|w| w.replace("{dir}", &util::display_path(&dir))).collect();
        host.run(&words, LOAD)
    };
    match act {
        PanelAct::Put(r, write) => {
            let mut r = r.clone();
            for (name, text) in write {
                if is(&dir, &r, name, text) == Is::Edited {
                    return Err(format!("{name} changed since the plan; run `seogo setup` again"));
                }
            }
            for (name, text) in write {
                put(root, &mut r, name, text)?;
            }
            write_record(root, &r)?;
            Ok(format!("{} file(s) written", write.len()))
        }
        PanelAct::Load => {
            let a = a.ok_or("no adapter")?;
            let r = record(root)?.unwrap_or_default();
            match run(&a.panel.load) {
                Ok(_) => Ok(format!("{} knows it", a.title)),
                Err(e) if e.text.contains(&a.panel.off) => Err(off(a)),
                Err(e) if e.text.contains(&format!(" exited {}:", a.panel.waits)) => Ok(turn_on(a, &r)),
                Err(_) => Err(silent(a)),
            }
        }
        PanelAct::Away { unload } => {
            let r = record(root)?.unwrap_or_default();
            if let Some(a) = a.filter(|_| *unload) {
                match run(&a.panel.unload) {
                    Ok(_) => {}
                    // the client is gone, and the files are all that is left of it
                    Err(e) if e.is(Kind::NotInstalled) => {}
                    Err(_) => return Err(format!("{} did not take the panel out; start it and run this again", a.title)),
                }
            }
            let mut left = Vec::new();
            let names: std::collections::BTreeSet<&String> = r.files.keys().chain(r.writing.keys()).collect();
            for name in names {
                let p = dir.join(name);
                match std::fs::read(&p) {
                    Ok(b) if r.wrote(name, &txn::sha256(&b)) => std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", util::display_path(&p)))?,
                    Ok(_) => left.push(name.clone()),
                    Err(_) => {}
                }
            }
            // (only empty ones go)
            let _ = std::fs::remove_dir(dir.join("src"));
            let _ = std::fs::remove_dir(&dir);
            write_record(root, &Record { schema_version: 1, none: true, ..Record::default() })?;
            Ok(match left.is_empty() {
                true => "no panel; `seogo setup` does not ask again".into(),
                false => format!("no panel. Somebody edited {}, so it stays in {}", left.join(", "), util::display_path(&dir)),
            })
        }
    }
}

/// Files of another version of seogo become those of this one, when a server starts:
/// so an update brings the new panel too. What somebody edited stays, and so does
/// the seogo that the panel runs while that is there. Returns what was written.
pub fn refresh(ws: &Workspace) -> Result<Vec<String>, String> {
    let Some(mut r) = record(&ws.root)?.filter(|r| !r.none && !(r.files.is_empty() && r.writing.is_empty())) else { return Ok(vec![]) };
    let connections = connect::record(&ws.root)?.unwrap_or_default().connections;
    let all = connect::adapters();
    let Some(a) = connections.first().and_then(|c| all.iter().find(|a| a.client == c.client)) else { return Ok(vec![]) };
    let dir = folder(&ws.root);
    let runs = |dir: &Path| {
        let v: Value = std::fs::read(dir.join(TARGET)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        v["seogo"].as_str().is_some_and(|p| Path::new(p).is_file())
    };
    let mut written = Vec::new();
    for (name, text) in files(ws, a, &r)? {
        match is(&dir, &r, &name, &text) {
            Is::Same if !r.knows(&name, &text) => noted(&ws.root, &mut r, &name, &text)?,
            Is::Ours if name != TARGET || !runs(&dir) => {
                put(&ws.root, &mut r, &name, &text)?;
                written.push(name);
            }
            _ => {}
        }
    }
    Ok(written)
}

/// The item of `seogo doctor`, on a PC with a panel.
pub(crate) fn doctor(ws: &Workspace, host: &Host) -> Option<Value> {
    let item = |status: &str, detail: String| Some(json!({"check": "panel", "code": "panel", "status": status, "detail": detail}));
    let r = match record(&ws.root) {
        Ok(r) => r.filter(|r| !r.none && !r.name.is_empty())?,
        Err(e) => return item("warn", e),
    };
    let connections = connect::record(&ws.root).ok().flatten().unwrap_or_default().connections;
    let a = connect::adapters().into_iter().find(|a| connections.first().is_some_and(|c| c.client == a.client));
    let Some(a) = a else {
        return item("warn", "there is a panel, and no client is connected that could show it; `seogo setup --panel none --apply` takes it away".into());
    };
    let dir = folder(&ws.root);
    let texts = files(ws, &a, &r).unwrap_or_default();
    let with = |want: Is| {
        texts.iter().filter(|(n, t)| (n != TARGET || !dir.join(n).is_file()) && is(&dir, &r, n, t) == want).map(|(n, _)| n.as_str()).collect::<Vec<_>>()
    };
    let (old, edited) = (with(Is::Ours), with(Is::Edited));
    if !old.is_empty() {
        return item("warn", format!("missing or of another version: {}; run `seogo setup --apply`", old.join(", ")));
    }
    let (status, mut detail) = match client(host, &a, &ws.root) {
        Client::Panels(Some(state)) => told(&a, &r, &state),
        Client::Panels(None) => ("warn", format!("{} does not know it; run `seogo setup --apply`", a.title)),
        Client::Off => ("warn", off(&a)),
        Client::Silent => ("warn", silent(&a)),
    };
    if !edited.is_empty() {
        detail += &format!(". Somebody edited {}, so an update leaves it as it is", edited.join(", "));
    }
    item(if status == "manual" { "warn" } else { status }, detail)
}

// ------------------------------------------------------------------ turning it on

/// `seogo panel settings`: the page of the client where a person turns the panel on. When it is
/// on already, the panel itself. Nothing is turned on here.
pub fn settings(ws: &Workspace, host: &Host, lang: Option<&str>) -> Result<Value, String> {
    let r = chosen(&ws.root)?;
    let lang = lang.map_or_else(|| r.language(), |l| text::language(Some(l)).to_string());
    let answer = |state: &str, text: String| Ok(json!({"v": super::VERSION, "state": state, "text": text}));
    let Some(a) = shown_by(ws)?.filter(|_| !r.none && !r.name.is_empty()) else { return answer("no_panel", say(&lang, "no-panel", &[])) };
    let says = |sentence: &str| say(&lang, sentence, &[("client", a.title.clone()), ("name", r.name.clone())]);
    match client(host, &a, &ws.root) {
        Client::Panels(None) => answer("no_panel", says("not-loaded")),
        Client::Panels(Some(s)) if is_on(&s) => match host.run(&with_key(&a, ws), LOAD) {
            Ok(said) if !super::call::refused(&said) => answer("shown", says("panel-shown")),
            _ => answer("not_shown", says("panel-not-shown")),
        },
        Client::Panels(Some(_)) => {
            let link = a.panel.settings.replace("{key}", &key(&a, &ws.root));
            match a.link.command(&link).map(|c| host.run(&c, LIST)) {
                Some(Ok(_)) => answer("settings", says("settings-opened")),
                _ => answer("not_opened", says("settings-by-hand")),
            }
        }
        Client::Off => answer("off", off(&a)),
        Client::Silent => answer("no_client", silent(&a)),
    }
}

fn is_on(state: &str) -> bool {
    matches!(state, "running" | "idle")
}

/// The command that shows the panel.
fn with_key(a: &Adapter, ws: &Workspace) -> Vec<String> {
    a.panel.show.iter().map(|w| w.replace("{key}", &key(a, &ws.root))).collect()
}

/// The client that shows the panel: the first one that is connected.
fn shown_by(ws: &Workspace) -> Result<Option<Adapter>, String> {
    let first = connect::record(&ws.root)?.unwrap_or_default().connections.into_iter().next();
    Ok(first.and_then(|c| connect::adapters().into_iter().find(|a| a.client == c.client)))
}

/// At the end of `seogo setup --apply` on a terminal: when the panel still waits to be turned on,
/// ask whether to open that page; when it is on, show it. None: there is nothing to say.
pub fn after_setup(ws: &Workspace, host: &Host, ask: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Option<String>, String> {
    let r = chosen(&ws.root)?;
    let Some(a) = shown_by(ws)?.filter(|_| !r.none && !r.name.is_empty()) else { return Ok(None) };
    match client(host, &a, &ws.root) {
        Client::Panels(Some(s)) if is_on(&s) => {}
        Client::Panels(Some(s)) if s == "pending" => {
            let line = ask(&format!("{} ", say(&r.language(), "ask-settings", &[("client", a.title.clone()), ("name", r.name.clone())])))?;
            if super::is_yes(&line) != Some(true) {
                return Ok(None);
            }
        }
        _ => return Ok(None),
    }
    Ok(settings(ws, host, None)?["text"].as_str().map(str::to_string))
}

// ------------------------------------------------------------------ on a terminal

/// Whether an answer to a question for a number is a name for the panel: no number, no yes or no.
fn own_name(answer: &str) -> bool {
    let no_name = ["y", "yes", "n", "no", "\u{C608}", "\u{B124}", "\u{C544}\u{B2C8}\u{C624}"];
    check_name(answer).is_ok() && !answer.chars().all(|c| c.is_ascii_digit() || c.is_ascii_punctuation()) && !no_name.contains(&answer.to_lowercase().as_str())
}

/// Ask once which name the panel gets. None: there is nothing to ask, or the input is over.
pub fn question(ws: &Workspace, cfg: &Config, host: &Host, asked: &Ask, ask: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Option<String>, String> {
    if asked.panel.is_some() || record(&ws.root)?.is_some() {
        return Ok(None);
    }
    let before = connect::record(&ws.root)?.unwrap_or_default().connections.into_iter().next().map(|c| (c.client, c.lang));
    let new = asked.connect.as_deref().and_then(|c| c.split_once('=')).map(|(c, _)| (c.to_string(), asked.lang.clone().unwrap_or_default()));
    let Some((name, lang)) = new.or(before).filter(|_| asked.connect.as_deref() != Some("none")) else { return Ok(None) };
    let Some(a) = connect::adapters().into_iter().find(|a| a.client == name) else { return Ok(None) };
    if working(cfg, &ws.snapshot()?.graph).is_empty() || !matches!(client(host, &a, &ws.root), Client::Panels(_)) {
        return Ok(None);
    }
    let lang = Record { lang, ..Record::default() }.language();
    let names: Vec<String> = (1..=4).map(|n| say(&lang, &format!("name-{n}"), &[])).collect();
    let (own, none) = (names.len(), names.len() + 1);
    let lines: Vec<String> = names.iter().cloned().chain([say(&lang, "name-own", &[]), say(&lang, "name-none", &[])]).collect();
    let list: String = lines.iter().enumerate().map(|(i, l)| format!("  {}) {l}\n", i + 1)).collect();
    let title = format!("{}\n{list}{} ", say(&lang, "ask", &[("client", a.title.clone())]), say(&lang, "ask-number", &[]));
    let mut why = String::new();
    loop {
        let line = ask(&format!("{why}{title}"))?;
        // without a line the input is over, and nobody chose
        if line.is_empty() {
            return Ok(None);
        }
        let answer = line.trim();
        let is = |l: &String| l.to_lowercase() == answer.to_lowercase();
        let n = match answer.parse::<usize>() {
            _ if answer.is_empty() => Some(0),
            Ok(n) => n.checked_sub(1),
            Err(_) if answer == "none" => Some(none),
            Err(_) => lines.iter().position(is),
        };
        match n {
            Some(n) if n == none => return Ok(Some("none".into())),
            Some(n) if n < own => return Ok(Some(names[n].clone())),
            Some(n) if n == own => {}
            // the name itself, without the number of "my own name" before it
            _ if own_name(answer) => return Ok(Some(answer.to_string())),
            _ => {
                why = say(&lang, "ask-wrong", &[("answer", answer.to_string()), ("most", lines.len().to_string()), ("n", MOST_NAME.to_string())]) + "\n";
                continue;
            }
        }
        let own = format!("{} ", say(&lang, "ask-own", &[("n", MOST_NAME.to_string())]));
        let mut why = String::new();
        loop {
            let line = ask(&format!("{why}{own}"))?;
            if line.is_empty() {
                return Ok(None);
            }
            if check_name(line.trim()).is_ok() && line.trim() != "none" {
                return Ok(Some(line.trim().to_string()));
            }
            why = say(&lang, "ask-own-wrong", &[("n", MOST_NAME.to_string())]) + "\n";
        }
    }
}
