//! `seogo setup --connect <client>=<target>`: the program an agent runs in
//! gets seogo's tools, and the instructions of the chosen target get one
//! marked section that says how to answer from this workspace.
//!
//! What runs and which file is written comes from `adapters/`, which is part
//! of the program; this module knows no client by name. What was chosen is
//! kept on this PC ([`record_path`]), never in the workspace: a clone or a
//! pull cannot pick a target, a file or a command. The workspace gives only
//! its folder and the names of a bundle and a room, and [`plain_value`]
//! refuses those that could hold more than a name.
//!
//! The commands that list targets and tools only read; they run also for the
//! plan. Everything else runs with `--apply`, after the plan was shown.

use crate::agents::{self, Doc, Section};
use crate::config::Config;
use crate::store::Workspace;
use crate::{persona, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "../adapters/embedded.rs"]
mod embedded;

/// The version of the section; raise it when its text changes.
const SECTION_VERSION: u32 = 1;
/// For a command that changes something, and for one that only lists.
const TIMEOUT: Duration = Duration::from_secs(30);
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest name of a room, a bundle or a target, in characters.
const MAX_NAME: usize = 64;
/// Largest instructions file read.
const MAX_FILE: u64 = 1 << 20;
/// The name the tools get in the client.
const TOOLS: &str = "seogo";

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Adapter {
    /// The name in `--connect <client>=<target>`.
    pub client: String,
    pub title: String,
    /// What a target is called ("bot").
    pub target: String,
    /// The name of its command on Linux, when that is there.
    linux: Option<String>,
    /// A folder that is there only when the client is used on this PC.
    present: String,
    /// The instructions of a target.
    file: String,
    targets: List,
    tools: Tools,
    chats: Chats,
    #[serde(skip)]
    texts: &'static [embedded::Texts],
}

/// A command that prints JSON, where its list is and which field has the name.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct List {
    command: Vec<String>,
    at: String,
    name: String,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Tools {
    command: Vec<String>,
    at: String,
    name: String,
    /// The field with the address.
    url: String,
    add: Vec<String>,
    remove: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Chats {
    command: Vec<String>,
    at: String,
    name: String,
    /// The field that is true for the main chat.
    main: String,
    /// The field that is true for a chat that takes no messages any more.
    closed: String,
    /// Titles of chats that no person opened (a pattern).
    skip: String,
    open: Vec<String>,
}

pub fn adapters() -> Vec<Adapter> {
    let read = |e: &embedded::Embedded| {
        let mut a = Adapter { texts: e.texts, ..toml::from_str(e.toml).expect("adapters/*/adapter.toml is valid") };
        if let Some(name) = a.linux.clone().filter(|n| cfg!(target_os = "linux") && find_program(None, n).is_some()) {
            for c in [&mut a.targets.command, &mut a.tools.command, &mut a.tools.add, &mut a.tools.remove, &mut a.chats.command, &mut a.chats.open] {
                c[0] = name.clone();
            }
        }
        a
    };
    embedded::ADAPTERS.iter().map(read).collect()
}

/// The languages a section can have.
pub fn languages() -> impl Iterator<Item = &'static str> {
    embedded::ADAPTERS[0].texts.iter().map(|t| t.lang)
}

/// How a command of a client is run: its words, and how long it may take.
pub type Run<'a> = &'a dyn Fn(&[String], Duration) -> Result<String, String>;

/// Where the clients of this PC are: the user's folder, and how to run one of
/// their commands (for tests, which never touch the real ones).
pub struct Host<'a> {
    pub home: PathBuf,
    run: Run<'a>,
    /// The programs that did not answer in time: they are not asked again.
    silent: RefCell<BTreeSet<String>>,
}

impl<'a> Host<'a> {
    pub fn new(home: PathBuf, run: Run<'a>) -> Host<'a> {
        Host { home, run, silent: RefCell::default() }
    }

    fn run(&self, argv: &[String], timeout: Duration) -> Result<String, String> {
        let prog = argv.first().cloned().unwrap_or_default();
        if self.silent.borrow().contains(&prog) {
            return Err(format!("{prog} did not answer in time before; it was not asked again"));
        }
        let r = (self.run)(argv, timeout);
        if r.as_ref().is_err_and(|e| e.contains(crate::child::STOPPED)) {
            self.silent.borrow_mut().insert(prog);
        }
        r
    }
}

/// The user's folder. (Windows programs go by USERPROFILE; a shell there may
/// have another HOME.)
pub fn home() -> PathBuf {
    let profile = std::env::var_os("USERPROFILE").filter(|p| cfg!(windows) && !p.is_empty());
    profile.map_or_else(|| PathBuf::from(crate::perms::expand("~/")), PathBuf::from)
}

/// Run a command of an adapter outside the workspace, so nothing in there is
/// taken for the client. The answer is its standard output.
pub fn run(workspace: &Path, argv: &[String], timeout: Duration) -> Result<String, String> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let exe = find_program(Some(workspace), prog).ok_or_else(|| format!("{prog}: not installed on this PC"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args).current_dir(home());
    let out = util::run_command(cmd, timeout).map_err(|e| format!("{prog}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.code == Some(0) {
        return Ok(text);
    }
    let all = format!("{} {}", text.trim(), String::from_utf8_lossy(&out.stderr).trim());
    Err(format!("{prog} exited {}: {}", out.code.unwrap_or(-1), all.trim()))
}

/// The program in the `PATH`, without its relative folders and those inside the workspace.
fn find_program(workspace: Option<&Path>, prog: &str) -> Option<PathBuf> {
    let names = if cfg!(windows) { vec![format!("{prog}.exe"), format!("{prog}.cmd")] } else { vec![prog.to_string()] };
    let path = std::env::var_os("PATH")?;
    let dirs = std::env::split_paths(&path).filter(|d| d.is_absolute() && !workspace.is_some_and(|w| util::is_inside(w, d)));
    dirs.flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>()).find(|p| p.is_file())
}

// ------------------------------------------------------------------ what was chosen

/// `<config dir>/workspaces/<folder>-<hash>.clients.toml`.
#[derive(Debug, Deserialize, Serialize, Default, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema_version: u32,
    /// The user wants no connection; `seogo setup` does not ask again.
    #[serde(default)]
    pub none: bool,
    #[serde(default)]
    pub connections: Vec<Connection>,
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub client: String,
    pub target: String,
    /// The id of the room of the main chat; none in a workspace without rooms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_room: Option<String>,
    pub lang: String,
    /// The instructions have a text of the user's own; seogo writes no section.
    #[serde(default)]
    pub own_text: bool,
}

pub fn record_path(root: &Path) -> PathBuf {
    crate::local::workspace_file(root, "clients.toml")
}

/// What was chosen on this PC; None before anything was.
pub fn record(root: &Path) -> Result<Option<Record>, String> {
    let p = record_path(root);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", util::display_path(&p))),
    };
    let r: Record = toml::from_str(&text).map_err(|e| format!("{}: {}", util::display_path(&p), e.message()))?;
    if r.schema_version != 1 {
        return Err(format!("{}: schema_version {} is not one this seogo understands (1); upgrade seogo", util::display_path(&p), r.schema_version));
    }
    Ok(Some(r))
}

/// The options of `seogo setup` about connections.
#[derive(Debug, Default, Clone)]
pub struct Ask {
    /// `<client>=<target>` or `none`.
    pub connect: Option<String>,
    pub home_room: Option<String>,
    pub lang: Option<String>,
    pub own_text: bool,
    /// A room to open a chat for.
    pub open_chat: Option<String>,
}

impl Ask {
    /// The options again, for the command that carries the plan out.
    pub fn options(&self) -> String {
        let mut out = String::new();
        let mut add = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                out.push_str(&format!(" --{k} \"{v}\""));
            }
        };
        add("connect", &self.connect);
        add("home-room", &self.home_room);
        add("lang", &self.lang);
        if self.own_text {
            out.push_str(" --own-text");
        }
        if let Some(room) = &self.open_chat {
            out.push_str(&format!(" --open-chat \"{room}\""));
        }
        out
    }
}

// ------------------------------------------------------------------ plan

/// What a step does when it is carried out.
#[derive(Debug, Clone)]
enum Act {
    Record(Record),
    /// Forget the connections of which every step was done.
    Forget(Vec<Of>),
    /// Commands with `{url}` still in them.
    Run(Vec<Vec<String>>),
    /// The command that takes the tools of a connection away.
    RemoveTools(Connection, Vec<String>),
    Write {
        /// The user's folder, below which no folder may be a link.
        home: PathBuf,
        path: PathBuf,
        /// The file as the plan saw it.
        seen: String,
        new: String,
        backup: PathBuf,
    },
}

/// A client and a target.
type Of = (String, String);

#[derive(Debug, Clone)]
struct Step {
    /// The connection it belongs to.
    of: Option<Of>,
    shown: Value,
    act: Option<Act>,
    /// Somebody edited the section.
    edited: bool,
}

/// The steps for the connections. Made once and then both shown and carried
/// out, so what runs is what was shown.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    steps: Vec<Step>,
}

impl Plan {
    fn say(&mut self, step: impl Into<String>, status: &str, detail: impl Into<String>) {
        self.steps.push(Step { shown: json!({"step": step.into(), "status": status, "detail": detail.into()}), act: None, edited: false, of: None });
    }

    fn would(&mut self, step: impl Into<String>, detail: impl Into<String>, more: Value, act: Act) {
        let mut shown = json!({"step": step.into(), "status": "would", "detail": detail.into()});
        for (k, v) in more.as_object().into_iter().flatten() {
            shown[k] = v.clone();
        }
        self.steps.push(Step { shown, act: Some(act), edited: false, of: None });
    }

    /// The steps from `first` on belong to a connection. True when one of them cannot be done.
    fn belong(&mut self, first: usize, c: &Connection) -> bool {
        self.steps[first..].iter_mut().for_each(|s| s.of = Some(of(c)));
        self.steps[first..].iter().any(|s| s.shown["status"] == "failed")
    }

    /// Nothing from `first` on is done, as one of these steps cannot be.
    fn hold(&mut self, first: usize, why: &str) {
        for s in self.steps[first..].iter_mut().filter(|s| s.act.is_some()) {
            s.act = None;
            s.shown = json!({"step": s.shown["step"], "status": "skipped", "detail": why});
        }
    }

    /// The steps as actions of `seogo setup`; with `apply` those that are to be done are done.
    pub fn actions(&self, ws: &Workspace, cfg: &Config, host: &Host, apply: bool) -> Vec<Value> {
        let mut out = Vec::new();
        let mut failed = BTreeSet::new();
        let mut kept = true;
        for s in &self.steps {
            let mut v = s.shown.clone();
            if let Some(act) = s.act.as_ref().filter(|_| apply) {
                let (status, detail) = match act {
                    // what is not noted could not be found again
                    _ if !kept => ("skipped", "the choice could not be kept on this PC".into()),
                    _ => match carry_out(ws, cfg, host, act, &failed) {
                        Ok(d) => ("done", d),
                        Err(e) => {
                            kept &= !matches!(act, Act::Record(_));
                            failed.extend(s.of.clone());
                            ("failed", crate::calllog::scrub(&e, &crate::setup::secrets(cfg)))
                        }
                    },
                };
                v = json!({"step": v["step"], "status": status, "detail": detail});
            }
            out.push(v);
        }
        out
    }
}

fn write_record(root: &Path, r: &Record) -> Result<String, String> {
    let p = record_path(root);
    crate::perms::write_private(&p, toml::to_string(r).map_err(|e| e.to_string())?.as_bytes())?;
    Ok(format!("kept in {}", util::display_path(&p)))
}

fn of(c: &Connection) -> Of {
    (c.client.clone(), c.target.clone())
}

/// `failed`: the connections of which a step was not done.
fn carry_out(ws: &Workspace, cfg: &Config, host: &Host, act: &Act, failed: &BTreeSet<Of>) -> Result<String, String> {
    match act {
        Act::Record(r) => write_record(&ws.root, r),
        Act::Forget(done) => {
            let mut r = record(&ws.root)?.ok_or("the choice of this PC is gone")?;
            r.connections.retain(|c| failed.contains(&of(c)) || !done.contains(&of(c)));
            r.none = r.connections.is_empty();
            let said = write_record(&ws.root, &r)?;
            if r.none { Ok(said) } else { Err(still_connected(&r.connections)) }
        }
        Act::Run(cmds) => {
            let token = crate::server::load_or_create_token(&cfg.server.token_file)?;
            for c in cmds {
                let c: Vec<String> = c.iter().map(|a| a.replace("{url}", &url(cfg, &token))).collect();
                host.run(&c, TIMEOUT)?;
            }
            Ok("done (address not shown)".into())
        }
        Act::RemoveTools(c, cmd) => {
            host.run(cmd, TIMEOUT)?;
            // done is only what the list shows
            let a = adapters().into_iter().find(|a| a.client == c.client).ok_or("no adapter")?;
            match tools(cfg, host, &a, c).map_err(|e| format!("cannot tell whether the tools are gone: {e}"))? {
                Registered::No => Ok("removed".into()),
                _ => Err(format!("{} still lists them", a.title)),
            }
        }
        Act::Write { home, path, seen, new, backup } => {
            // looked at again right before it is replaced
            if read_instructions(home, path)? != *seen {
                return Err(format!("{} changed since the plan; run `seogo setup` again", util::display_path(path)));
            }
            crate::perms::write_private(backup, seen.as_bytes())?;
            util::replace_file(path, new.as_bytes())?;
            Ok(format!("written; the text before is in {}", util::display_path(backup)))
        }
    }
}

fn url(cfg: &Config, token: &str) -> String {
    format!("http://127.0.0.1:{}/mcp/{token}", cfg.server.port)
}

/// What there is to do for the connections of this PC, and for the one asked for.
pub fn plan(ws: &Workspace, cfg: &Config, host: &Host, ask: &Ask) -> Result<Plan, String> {
    let mut out = Plan::default();
    let old = record(&ws.root)?;
    let rec = old.clone().unwrap_or(Record { schema_version: 1, ..Record::default() });
    let all = adapters();
    let Some(wish) = ask.connect.as_deref() else {
        if ask.home_room.is_some() || ask.lang.is_some() || ask.own_text {
            return Err("--home-room, --lang and --own-text belong to --connect <client>=<name>".into());
        }
        if old.is_none() {
            for a in all.iter().filter(|a| is_here(host, a)) {
                offer(&mut out, a, host);
            }
        }
        for c in &rec.connections {
            match all.iter().find(|a| a.client == c.client) {
                Some(a) => connection(&mut out, ws, cfg, host, a, c)?,
                None => out.say(format!("connect {}", c.client), "skipped", "this seogo has no adapter for it"),
            }
        }
        if let Some(room) = &ask.open_chat {
            let known: Vec<_> = rec.connections.iter().filter_map(|c| Some((all.iter().find(|a| a.client == c.client)?, c))).collect();
            match known.as_slice() {
                [(a, c)] => open_chat(&mut out, ws, cfg, host, a, c, room)?,
                [] => return Err("nothing is connected on this PC yet; add --connect <client>=<name>".into()),
                _ => return Err("several are connected; say with --connect <client>=<name> where the chat is to be opened".into()),
            }
        }
        return Ok(out);
    };
    if wish == "none" {
        if ask.open_chat.is_some() {
            return Err("--open-chat needs a connection".into());
        }
        let (mut free, mut left) = (Vec::new(), Vec::new());
        for c in &rec.connections {
            let first = out.steps.len();
            match all.iter().find(|a| a.client == c.client) {
                Some(a) => disconnect(&mut out, ws, cfg, host, a, c),
                None => out.say(format!("connect {}", c.client), "failed", "this seogo has no adapter for it, so it cannot take it back"),
            }
            if out.belong(first, c) {
                out.hold(first, "nothing is taken back before everything can be looked at");
                left.push(c.clone());
            } else {
                free.push(of(c));
            }
        }
        let detail = "no connection; `seogo setup` does not ask again";
        if rec.connections.is_empty() {
            keep(&mut out, &old, Record { schema_version: 1, none: true, connections: Vec::new() }, detail.into());
        } else if free.is_empty() {
            out.say("connections", "failed", still_connected(&left));
        } else {
            let detail = if left.is_empty() { detail.to_string() } else { still_connected(&left) };
            out.would("connections", detail, json!({"connections": left}), Act::Forget(free));
        }
        return Ok(out);
    }
    let known = || all.iter().map(|a| format!("{}=<{}>", a.client, a.target)).collect::<Vec<_>>().join(", ");
    let (client, target) = wish.split_once('=').ok_or_else(|| format!("--connect takes {} or none", known()))?;
    let a = all.iter().find(|a| a.client == client).ok_or_else(|| format!("no adapter {client:?}; --connect takes {}", known()))?;
    if !is_here(host, a) {
        return Err(format!("{} is not on this PC ({} is missing)", a.title, a.present));
    }
    let names = targets(a, host)?;
    if !names.iter().any(|n| n == target) {
        return Err(format!("{} has no {} {target:?}; there are {}", a.title, a.target, names.join(", ")));
    }
    let before = rec.connections.iter().find(|c| c.client == client && c.target == target);
    let home_room = match home_room(ws, cfg, ask.home_room.as_deref().or(before.and_then(|c| c.home_room.as_deref())))? {
        Home::Room(id) => Some(id),
        Home::None => None,
        Home::Choose(rooms) => {
            let detail = format!("which room is the main chat of {target}? Ask the user, then add --home-room \"<room>\"");
            out.say(format!("connect {client}"), "choose", detail);
            out.steps.last_mut().expect("just added").shown["rooms"] = json!(rooms);
            return Ok(out);
        }
    };
    let lang = ask.lang.clone().or(before.map(|c| c.lang.clone())).unwrap_or_else(|| {
        let set = std::env::var("SEOGO_LANG").ok();
        crate::summary::text::language(set.as_deref()).to_string()
    });
    if !languages().any(|l| l == lang) {
        return Err(format!("no language {lang:?}; there are {}", languages().collect::<Vec<_>>().join(", ")));
    }
    let own_text = ask.own_text || before.is_some_and(|c| c.own_text);
    let c = Connection { client: client.into(), target: target.into(), home_room, lang, own_text };
    let mut new = Record { schema_version: 1, none: false, connections: rec.connections.clone() };
    match new.connections.iter_mut().find(|x| x.client == client && x.target == target) {
        Some(x) => *x = c.clone(),
        None => new.connections.push(c.clone()),
    }
    let first = out.steps.len();
    let detail = format!(
        "remember {} {target:?} on this PC. From then on the texts of this folder, also those that come with a later `git pull`, tell this {} how to act: connect only a folder you trust",
        a.title, a.target
    );
    keep(&mut out, &old, new, detail);
    connection(&mut out, ws, cfg, host, a, &c)?;
    // the last step is the section: a bot without it would have the tools and not know what for
    let last = &out.steps.last().expect("just added").shown;
    if before.is_none() && (last["status"] == "failed" || last["status"] == "manual" && last["diff"].is_null()) {
        out.hold(first, "not connected: the instructions cannot get their section yet");
        return Ok(out);
    }
    if let Some(room) = &ask.open_chat {
        open_chat(&mut out, ws, cfg, host, a, &c, room)?;
    }
    Ok(out)
}

fn keep(out: &mut Plan, old: &Option<Record>, new: Record, detail: String) {
    if old.as_ref() == Some(&new) {
        out.say("connections", "ok", "as chosen before");
    } else {
        let shown = json!({"connections": new.connections});
        out.would("connections", detail, shown, Act::Record(new));
    }
}

fn still_connected(left: &[Connection]) -> String {
    let names: Vec<String> = left.iter().map(|c| format!("{} {}", c.client, c.target)).collect();
    format!("still connected, because not everything could be taken back: {}; run `seogo setup --connect none` again", names.join(", "))
}

fn is_here(host: &Host, a: &Adapter) -> bool {
    in_home(host, &a.present).is_dir()
}

fn in_home(host: &Host, path: &str) -> PathBuf {
    path.strip_prefix("~/").map_or_else(|| PathBuf::from(path), |rest| host.home.join(rest))
}

/// Nothing was chosen yet: which targets there are, and how to choose.
fn offer(out: &mut Plan, a: &Adapter, host: &Host) {
    let step = format!("connect {}", a.client);
    match targets(a, host) {
        Err(e) => out.say(step, "skipped", format!("{} is here but did not answer: {e}", a.title)),
        Ok(names) if names.is_empty() => out.say(step, "info", format!("{} has no {} yet; create one there, then run `seogo setup` again", a.title, a.target)),
        Ok(names) => {
            let how = format!(
                "which {} should answer from this folder? Ask the user, then run `seogo setup --connect \"{}=<{}>\"`; `--connect none` means none, and seogo does not ask again",
                a.target, a.client, a.target
            );
            out.say(step, "choose", how);
            out.steps.last_mut().expect("just added").shown["targets"] = json!(names);
        }
    }
}

/// What a field of an entry has to be.
#[derive(Clone, Copy)]
enum Need {
    /// Text that is not empty.
    Name,
    Text,
    Flag,
}

/// The value at a path like `bot.id`.
fn at<'v>(v: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.').try_fold(v, |v, k| v.get(k))
}

/// The entries of a list a command prints. An entry without one of the fields
/// `needs` is an error: read as "another one" or "none", it would make
/// something that is still there look gone.
fn list(host: &Host, command: &[String], place: &str, needs: &[(&str, Need)], target: &str) -> Result<Vec<Value>, String> {
    let argv: Vec<String> = command.iter().map(|a| a.replace("{target}", target)).collect();
    let text = host.run(&argv, LIST_TIMEOUT)?;
    let v: Value = serde_json::from_str(text.trim()).map_err(|_| format!("`{}` did not print JSON", argv.join(" ")))?;
    let found = at(&v, place).and_then(Value::as_array).ok_or_else(|| format!("`{}` answered without {place}", argv.join(" ")))?;
    for (field, need) in needs {
        let has = |x: &Value| {
            let v = at(x, field);
            match need {
                Need::Name => v.and_then(Value::as_str).is_some_and(|s| !s.is_empty()),
                Need::Text => v.is_some_and(Value::is_string),
                Need::Flag => v.is_some_and(Value::is_boolean),
            }
        };
        if !found.iter().all(has) {
            return Err(format!("`{}` answered with an entry without {field}, which this seogo does not understand", argv.join(" ")));
        }
    }
    Ok(found.clone())
}

fn all_targets(a: &Adapter, host: &Host) -> Result<Vec<Value>, String> {
    list(host, &a.targets.command, &a.targets.at, &[(&a.targets.name, Need::Name)], "")
}

/// The names of the targets that can be a folder name and part of a command.
pub fn targets(a: &Adapter, host: &Host) -> Result<Vec<String>, String> {
    let all = all_targets(a, host)?;
    Ok(all.iter().filter_map(|t| t[&a.targets.name].as_str()).filter(|n| safe_target(n)).map(str::to_string).collect())
}

fn safe_target(name: &str) -> bool {
    let bad = |c: char| c.is_control() || r#"/\:*?"<>|`$%{}"#.contains(c);
    !name.is_empty()
        && name.chars().count() <= MAX_NAME
        && !name.starts_with(['-', '.', ' '])
        && !name.contains(bad)
        && crate::txn::portable_name(name).is_ok()
        && crate::txn::alias_name(name).is_none()
}

/// A value of the workspace that goes into the section: a name, not a text.
/// (PowerShell takes curly quotation marks for the straight ones.)
fn plain_value(what: &str, value: &str, max: usize) -> Result<(), String> {
    let bad = |c: char| {
        c.is_control()
            || matches!(c, '`' | '"' | '<' | '>' | '$' | '{' | '}' | '\u{2028}' | '\u{2029}' | '\u{201C}'..='\u{201F}')
            || crate::txn::alias_name(&c.to_string()).is_some()
    };
    if value.trim().is_empty() || value.contains(bad) || value.chars().count() > max {
        return Err(format!(
            "the {what} {value:?} cannot be part of the instructions: it must be one line of at most {max} characters without ` \" < > $ {{ }} or curly quotation marks"
        ));
    }
    Ok(())
}

// ------------------------------------------------------------------ rooms

pub enum Home {
    Room(String),
    /// The workspace has no rooms with people.
    None,
    Choose(Vec<Value>),
}

/// The room of the main chat: the one asked for, or the only one there is.
pub fn home_room(ws: &Workspace, cfg: &Config, asked: Option<&str>) -> Result<Home, String> {
    let s = ws.snapshot()?;
    let rooms = persona::rooms(cfg, &s.graph);
    let named = |k: &str| {
        let is = |r: &&Value| r["id"] == k || r["label"] == k;
        rooms.iter().find(is).and_then(|r| r["id"].as_str()).map(str::to_string)
    };
    match (asked, rooms.as_slice()) {
        (Some(k), _) => named(k).map(Home::Room).ok_or_else(|| format!("no open room {k:?}; there are {}", names_of(&rooms))),
        (None, []) => Ok(Home::None),
        (None, [one]) => Ok(Home::Room(util::value_str(&one["id"]))),
        (None, _) => Ok(Home::Choose(rooms)),
    }
}

fn names_of(rooms: &[Value]) -> String {
    rooms.iter().map(|r| util::value_str(&r["label"])).collect::<Vec<_>>().join(", ")
}

fn texts(a: &Adapter, c: &Connection) -> &'static embedded::Texts {
    a.texts.iter().find(|t| t.lang == c.lang).unwrap_or(&a.texts[0])
}

/// The section for a connection.
fn section(ws: &Workspace, cfg: &Config, a: &Adapter, c: &Connection) -> Result<Section, String> {
    let texts = texts(a, c);
    let workspace = folder(&ws.root);
    plain_value("folder", &workspace, 400)?;
    let body = match &c.home_room {
        None => fill(texts.plain, &[("workspace", &workspace)]),
        Some(id) => {
            let s = ws.snapshot()?;
            let rooms = persona::rooms(cfg, &s.graph);
            let room = rooms.iter().find(|r| r["id"] == id.as_str()).ok_or_else(|| {
                format!(
                    "the room {id:?} of the main chat is not there any more; choose another with --connect \"{}={}\" --home-room \"<room>\"",
                    c.client, c.target
                )
            })?;
            let label = util::value_str(&room["label"]);
            let bundle = persona::bundles(cfg).first().map(|b| b.name.clone()).ok_or("no bundle prepares a room")?;
            plain_value("room", &label, MAX_NAME)?;
            // part of a command, without quotation marks
            if bundle.chars().count() > MAX_NAME || bundle.starts_with('-') || !bundle.chars().all(|c| c.is_alphanumeric() || "-_".contains(c)) {
                return Err(format!("the bundle {bundle:?} cannot be part of the instructions: its name may have letters, digits, - and _ only"));
            }
            fill(texts.people, &[("workspace", &workspace), ("home", &label), ("bundle", &bundle)])
        }
    };
    Ok(Section { id: section_id(&ws.root), v: SECTION_VERSION, sha: None, body: body.trim_end().to_string() })
}

fn fill(text: &str, values: &[(&str, &str)]) -> String {
    util::render_template(&text.replace("\r\n", "\n"), |k| values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
}

fn folder(root: &Path) -> String {
    util::display_path(root).replace('\\', "/").trim_start_matches("//?/").to_string()
}

fn section_id(root: &Path) -> String {
    let key = folder(root);
    let key = if cfg!(windows) { key.to_lowercase() } else { key };
    format!("bot-{}", &crate::txn::sha256(key.as_bytes())[..8])
}

// ------------------------------------------------------------------ one connection

/// The steps of one connection: the tools and the section.
fn connection(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Result<(), String> {
    let step = |what: &str| format!("{} {} {what}", c.client, c.target);
    if !safe_target(&c.target) {
        return Err(format!("{}: {:?} cannot be a {}", util::display_path(&record_path(&ws.root)), c.target, a.target));
    }
    let command = |argv: &[String]| -> Vec<String> { argv.iter().map(|x| x.replace("{target}", &c.target)).collect() };
    match tools(cfg, host, a, c) {
        Err(e) => out.say(step("tools"), "failed", crate::calllog::scrub(&e, &crate::setup::secrets(cfg))),
        Ok(Registered::Yes) => out.say(step("tools"), "ok", "registered with the address of this workspace"),
        Ok(other) => {
            let mut cmds = vec![command(&a.tools.add)];
            let detail = if matches!(other, Registered::Other) {
                cmds.insert(0, command(&a.tools.remove));
                format!("a tool {TOOLS:?} with another address (not shown) is there; replace it with this workspace. New chats see the tools")
            } else {
                "register the tools of this workspace. New chats see them".to_string()
            };
            let shown: Vec<String> = cmds.iter().map(|x| x.join(" ").replace("{url}", &url(cfg, "<token>"))).collect();
            out.would(step("tools"), detail, json!({"commands": shown}), Act::Run(cmds));
        }
    }
    let path = in_home(host, &a.file.replace("{target}", &c.target));
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let step = step(&name);
    if c.own_text {
        out.say(step, "ok", "has a text of your own (--own-text); seogo leaves it alone");
        return Ok(());
    }
    let text = match read_instructions(&host.home, &path) {
        Ok(t) => t,
        Err(e) => {
            out.say(step, "failed", e);
            return Ok(());
        }
    };
    let want = match section(ws, cfg, a, c) {
        Ok(s) => s,
        Err(e) => {
            out.say(step, "failed", e);
            return Ok(());
        }
    };
    match place(&text, &want, &folder(&ws.root))? {
        Place::Current => out.say(step, "ok", "the section is current"),
        Place::Manual(why, more) => {
            out.say(step, "manual", why);
            // (doctor: an edited section is no problem)
            out.steps.last_mut().expect("just added").edited = more.get("diff").is_some();
            let last = &mut out.steps.last_mut().expect("just added").shown;
            for (k, v) in more.as_object().into_iter().flatten() {
                last[k] = json!(shown_text(cfg, &util::value_str(v)));
            }
        }
        Place::Write(why, new) => {
            let diff = shown_text(cfg, &crate::txn::line_diff(Some(text.as_bytes()), Some(new.as_bytes())).text);
            let more = json!({"file": util::display_path(&path), "diff": diff, "result": crate::setup::result_of(&new)});
            let backup = backup_path(&ws.root, c);
            out.would(step, why, more, Act::Write { home: host.home.clone(), path, seen: text, new, backup });
        }
    }
    Ok(())
}

/// A part of the instructions to show: whole, but without a token somebody wrote there.
fn shown_text(cfg: &Config, text: &str) -> String {
    crate::calllog::redact(text, &crate::setup::secrets(cfg))
}

fn backup_path(root: &Path, c: &Connection) -> PathBuf {
    let who = crate::txn::sha256(format!("{}={}", c.client, c.target).as_bytes());
    crate::local::workspace_file(root, &format!("{}.before.md", &who[..8]))
}

/// Take the connection back: the section, when nobody edited it, and the tools.
fn disconnect(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) {
    let step = |what: &str| format!("{} {} {what}", c.client, c.target);
    if !safe_target(&c.target) {
        out.say(step("tools"), "failed", format!("{}: {:?} cannot be a {}", util::display_path(&record_path(&ws.root)), c.target, a.target));
        return;
    }
    let command = || -> Vec<String> { a.tools.remove.iter().map(|x| x.replace("{target}", &c.target)).collect() };
    match tools(cfg, host, a, c) {
        // it has no tools when it is not there
        Err(_) if is_gone(host, a, c) => gone(out, ws, host, a, c),
        Err(e) => {
            out.say(step("tools"), "failed", format!("cannot tell whether they are registered: {}", crate::calllog::scrub(&e, &crate::setup::secrets(cfg))))
        }
        Ok(Registered::Yes) => {
            let cmd = command();
            let shown = json!({"commands": [cmd.join(" ")]});
            out.would(step("tools"), "remove the tools of this workspace", shown, Act::RemoveTools(c.clone(), cmd));
        }
        // this folder with an old port or token, or another one
        Ok(Registered::Other) => {
            let detail = format!(
                "the tool {TOOLS:?} has another address (not shown) than this workspace has now, so it stays; if it is an old one of this workspace, remove it with `{}`",
                command().join(" ")
            );
            out.say(step("tools"), "manual", detail);
        }
        Ok(Registered::No) => {}
    }
    let path = in_home(host, &a.file.replace("{target}", &c.target));
    let id = section_id(&ws.root);
    let step = step(&path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return;
    }
    let text = match read_instructions(&host.home, &path) {
        Ok(t) => t,
        Err(e) => return out.say(step, "failed", e),
    };
    let s = match Doc::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)) {
        Ok(d) => d.section(&id).cloned(),
        Err(e) => return out.say(step, "failed", format!("seogo cannot read its section markers: {e}; correct them by hand")),
    };
    let Some(s) = s else { return };
    match agents::without_section(&text, &id) {
        Ok(new) if untouched(&s) => {
            let diff = shown_text(cfg, &crate::txn::line_diff(Some(text.as_bytes()), Some(new.as_bytes())).text);
            let more = json!({"file": util::display_path(&path), "diff": diff, "result": crate::setup::result_of(&new)});
            out.would(step, "remove the section", more, Act::Write { home: host.home.clone(), path, seen: text, new, backup: backup_path(&ws.root, c) });
        }
        _ => out.say(step, "manual", "the section was edited by hand; remove it yourself"),
    }
}

/// The client answers and does not have the target any more.
fn is_gone(host: &Host, a: &Adapter, c: &Connection) -> bool {
    all_targets(a, host).is_ok_and(|all| all.iter().all(|t| t[&a.targets.name] != c.target.as_str()))
}

/// Say that the target is gone, and where it may be under another name.
fn gone(out: &mut Plan, ws: &Workspace, host: &Host, a: &Adapter, c: &Connection) {
    let step = format!("{} {} tools", c.client, c.target);
    let id = section_id(&ws.root);
    let ours = |t: &String| {
        let text = read_instructions(&host.home, &in_home(host, &a.file.replace("{target}", t)));
        text.is_ok_and(|x| Doc::parse(x.strip_prefix('\u{feff}').unwrap_or(&x)).is_ok_and(|d| d.section(&id).is_some()))
    };
    let known = record(&ws.root).ok().flatten().map(|r| r.connections).unwrap_or_default();
    let new: Vec<String> = targets(a, host).unwrap_or_default().into_iter().filter(|t| !known.iter().any(|k| k.target == *t) && ours(t)).collect();
    let none = format!("{} has no {} {:?} any more, so there are no tools to remove", a.title, a.target, c.target);
    match new.first() {
        None => out.say(step, "info", none),
        Some(t) => {
            let how = format!(
                "{:?} has the section of this folder, perhaps it is the new name: run `seogo setup --connect \"{}={t}\"`, then `--connect none` again",
                t, a.client
            );
            out.say(step, "manual", format!("{none}. {how}"));
        }
    }
}

enum Registered {
    Yes,
    No,
    /// Our name with another address.
    Other,
}

fn tools(cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Result<Registered, String> {
    let needs = [(a.tools.name.as_str(), Need::Name), (a.tools.url.as_str(), Need::Text)];
    let all = list(host, &a.tools.command, &a.tools.at, &needs, &c.target)?;
    let ours = crate::client::read_token(&cfg.server.token_file).map(|t| url(cfg, &t));
    let has_ours = |t: &Value| ours.as_deref().is_some_and(|u| t[&a.tools.url].as_str().is_some_and(|x| crate::perms::same_secret(x.trim_end_matches('/'), u)));
    Ok(if all.iter().any(has_ours) {
        Registered::Yes
    } else if all.iter().any(|t| t[&a.tools.name] == TOOLS) {
        Registered::Other
    } else {
        Registered::No
    })
}

// ------------------------------------------------------------------ chats

struct Chat {
    title: String,
    main: bool,
}

/// The open chats of a target, without those no person opened.
fn chats(host: &Host, a: &Adapter, c: &Connection) -> Result<Vec<Chat>, String> {
    let skip = util::regex(&a.chats.skip).map_err(|e| e.to_string())?;
    let needs = [(a.chats.name.as_str(), Need::Text), (a.chats.main.as_str(), Need::Flag), (a.chats.closed.as_str(), Need::Flag)];
    let all = list(host, &a.chats.command, &a.chats.at, &needs, &c.target)?;
    let open = all.iter().filter(|x| x[&a.chats.closed] != true);
    let of = |x: &Value| Chat { title: util::value_str(&x[&a.chats.name]), main: x[&a.chats.main] == true };
    Ok(open.map(of).filter(|x| x.main || !skip.is_match(&x.title)).collect())
}

/// What a title and a name have in common when somebody meant the same:
/// letters of one case, without spaces, dashes and the like.
fn letters(s: &str) -> Vec<char> {
    util::nfc(s).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether two names differ only in how they are written, or in one letter.
/// (Not in a digit: "Team 1" and "Team 2" are two names.)
fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (letters(a), letters(b));
    if !a.iter().filter(|c| c.is_numeric()).eq(b.iter().filter(|c| c.is_numeric())) {
        return false;
    }
    if a == b {
        return !a.is_empty();
    }
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    // in a very short name one letter is another name
    if short.len() < 3 || long.len() - short.len() > 1 {
        return false;
    }
    let same = short.iter().zip(long.iter()).take_while(|(x, y)| x == y).count();
    let rest = &long[same + 1..];
    if short.len() == long.len() { short[same + 1..] == *rest } else { short[same..] == *rest }
}

/// The room a chat with this title belongs to, by its name, id or another name of it.
fn room_of(cfg: &Config, g: &crate::graph::Graph, title: &str) -> Option<String> {
    let types: Vec<String> = persona::bundles(cfg).iter().map(|b| b.target.clone()).collect();
    crate::bundle::resolve_exact(g, title, &types).ok().map(|i| g.nodes[i].id.clone())
}

/// Open a chat for a room, unless there is one. The title comes from the room.
fn open_chat(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, room: &str) -> Result<(), String> {
    let Home::Room(id) = home_room(ws, cfg, Some(room))? else { return Err(format!("no open room {room:?}")) };
    let s = ws.snapshot()?;
    let rooms = persona::rooms(cfg, &s.graph);
    let title = rooms.iter().find(|r| r["id"] == id.as_str()).map(|r| util::value_str(&r["label"])).unwrap_or_default();
    plain_value("room", &title, MAX_NAME)?;
    let step = format!("{} {} chat {title}", c.client, c.target);
    if c.home_room.as_ref() == Some(&id) {
        out.say(step, "ok", "this is the room of the main chat");
        return Ok(());
    }
    let there = match chats(host, a, c) {
        Ok(t) => t,
        Err(e) => {
            out.say(step, "failed", shown_text(cfg, &e));
            return Ok(());
        }
    };
    let others: Vec<(&Chat, Option<String>)> = there.iter().filter(|x| !x.main).map(|x| (x, room_of(cfg, &s.graph, &x.title))).collect();
    if let Some((x, _)) = others.iter().find(|(x, r)| x.title == title || r.as_ref() == Some(&id)) {
        out.say(step, "ok", format!("the chat {:?} of this room is open", x.title));
    } else if let Some((x, _)) = others.iter().find(|(x, r)| r.is_none() && alike(&x.title, &title)) {
        out.say(step, "manual", format!("a chat {:?} is open; if it is meant for this room, give it the title {title:?}. Nothing was opened", x.title));
    } else {
        let hello = fill(texts(a, c).hello, &[("room", &title)]);
        let put = |x: &String| x.replace("{target}", &c.target).replace("{title}", &title).replace("{hello}", hello.trim());
        let cmd: Vec<String> = a.chats.open.iter().map(put).collect();
        let shown = json!({"commands": [cmd.join(" ")]});
        out.would(step, "open a chat with this title; its agent answers once", shown, Act::Run(vec![cmd]));
    }
    Ok(())
}

// ------------------------------------------------------------------ doctor

/// `seogo doctor` items about the connections of this PC. Runs only the
/// commands of the adapter that list something.
pub fn doctor_items(ws: &Workspace, cfg: &Config, host: &Host) -> Vec<Value> {
    let item = |name: String, status: &str, detail: String| json!({"check": name, "status": status, "detail": detail});
    let rec = match record(&ws.root) {
        Ok(r) => r,
        Err(e) => return vec![item("connections".into(), "error", e)],
    };
    let all = adapters();
    let Some(rec) = rec else {
        let here = all.iter().filter(|a| is_here(host, a));
        return here
            .map(|a| {
                let how = format!(
                    "no {} answers from this folder yet; `seogo setup` shows how to choose one, `seogo setup --apply --connect none` stops this line",
                    a.target
                );
                item(format!("connect {}", a.client), "info", how)
            })
            .collect();
    };
    let mut items = Vec::new();
    for (a, c) in rec.connections.iter().filter_map(|c| Some((all.iter().find(|a| a.client == c.client)?, c))) {
        let mut plan = Plan::default();
        if let Err(e) = connection(&mut plan, ws, cfg, host, a, c) {
            items.push(item(format!("{} {}", c.client, c.target), "error", e));
            continue;
        }
        for s in plan.steps {
            let detail = util::value_str(&s.shown["detail"]);
            let name = util::value_str(&s.shown["step"]);
            items.push(match s.shown["status"].as_str() {
                Some("ok") => item(name, "ok", detail),
                Some("would") => item(name, "warn", format!("not as chosen; `seogo setup` shows what it would do: {detail}")),
                Some("manual") if s.edited => item(name, "info", detail),
                Some("failed") if name.ends_with(" tools") => item(name, "info", format!("cannot tell: {detail}")),
                _ => item(name, "warn", detail),
            });
        }
        match chats(host, a, c) {
            Ok(t) if c.home_room.is_some() => chat_items(ws, cfg, c, &t, &mut items),
            // the tools said already that the client does not answer
            _ => {}
        }
    }
    items
}

/// Titles that look like the name of a room but are not, and rooms without a chat.
fn chat_items(ws: &Workspace, cfg: &Config, c: &Connection, chats: &[Chat], items: &mut Vec<Value>) {
    let Ok(s) = ws.snapshot() else { return };
    let rooms = persona::rooms(cfg, &s.graph);
    let check = format!("{} {} chats", c.client, c.target);
    let mut found: std::collections::BTreeSet<String> = c.home_room.iter().cloned().collect();
    let (mut wrong, mut none) = (Vec::new(), 0);
    for x in chats.iter().filter(|x| !x.main) {
        if let Some(id) = room_of(cfg, &s.graph, &x.title) {
            found.insert(id);
        } else if let Some(r) = rooms.iter().find(|r| alike(&x.title, &util::value_str(&r["label"]))) {
            wrong.push(format!("{:?} is not the name of the room {:?}", x.title, util::value_str(&r["label"])));
            found.insert(util::value_str(&r["id"]));
        } else {
            none += 1;
        }
    }
    if !wrong.is_empty() {
        items.push(json!({"check": check, "status": "warn", "detail": format!("{}; give the chat the name of the room", wrong.join("; "))}));
    }
    let without: Vec<String> = rooms.iter().filter(|r| !found.contains(&util::value_str(&r["id"]))).map(|r| util::value_str(&r["label"])).collect();
    let mut say = Vec::new();
    if !without.is_empty() {
        say.push(format!("rooms without a chat (`seogo setup --open-chat \"<room>\"` opens one): {}", without.join(", ")));
    }
    if none > 0 {
        say.push(format!("{none} open chat(s) belong to no room and prepare as the room of the main chat"));
    }
    if !say.is_empty() {
        items.push(json!({"check": check, "status": "info", "detail": say.join("; ")}));
    } else if wrong.is_empty() {
        items.push(json!({"check": check, "status": "ok", "detail": "every room has a chat, and every chat a room"}));
    }
}

// ------------------------------------------------------------------ the instructions file

/// The instructions of a target: a plain file with one name, in folders that
/// are no links, so nothing else is read or replaced through it.
fn read_instructions(home: &Path, path: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let shown = util::display_path(path);
    let below: Vec<&Path> = path.ancestors().take_while(|p| *p != home).collect();
    for p in below {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_symlink() => return Err(format!("{} is a link; seogo writes no instructions through links", util::display_path(p))),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("{shown} is not there; write what it is for in the client first")),
            Err(e) => return Err(format!("{shown}: {e}")),
        }
    }
    let f = std::fs::File::open(path).map_err(|e| format!("{shown}: {e}"))?;
    let meta = f.metadata().map_err(|e| format!("{shown}: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(format!("{shown} is not a text file of at most {MAX_FILE} bytes"));
    }
    if !util::one_name(&f) {
        return Err(format!("{shown} has a second name (hard link); seogo does not replace it"));
    }
    let mut b = Vec::new();
    f.take(MAX_FILE + 1).read_to_end(&mut b).map_err(|e| format!("{shown}: {e}"))?;
    String::from_utf8(b).map_err(|_| format!("{shown}: not UTF-8 text"))
}

enum Place {
    Current,
    /// Nothing is written; why, and what to look at.
    Manual(String, Value),
    /// Why, and the new text of the file.
    Write(&'static str, String),
}

fn untouched(s: &Section) -> bool {
    s.sha.as_deref() == Some(agents::sha(&s.body).as_str())
}

/// The folder a section is about: its first code span.
fn folder_of(s: &Section) -> Option<&str> {
    s.body.split('`').nth(1)
}

/// What to do with the section `want` in the instructions `text`.
fn place(text: &str, want: &Section, workspace: &str) -> Result<Place, String> {
    let doc = match Doc::parse(text.strip_prefix('\u{feff}').unwrap_or(text)) {
        Ok(d) => d,
        Err(e) => return Ok(Place::Manual(format!("seogo cannot read its section markers: {e}; correct them by hand"), json!({}))),
    };
    if let Some(s) = doc.section(&want.id) {
        return Ok(if agents::sha(&s.body) == agents::sha(&want.body) {
            Place::Current
        } else if s.v > want.v {
            Place::Manual("the section is from a newer seogo; upgrade this one".into(), json!({}))
        } else if untouched(s) {
            Place::Write("update the section", agents::with_section(text, &want.id, want.clone())?)
        } else {
            let diff = crate::txn::line_diff(Some(s.body.as_bytes()), Some(want.body.as_bytes())).text;
            Place::Manual("the section was edited by hand and stays as it is; the diff shows what this seogo would write".into(), json!({"diff": diff}))
        });
    }
    if let Some(s) = doc.sections().find(|s| s.id.starts_with("bot-")) {
        let other = folder_of(s).unwrap_or("?").to_string();
        // the workspace was moved, and nobody edited the section
        if untouched(s) && !Path::new(&other).is_dir() {
            let id = s.id.clone();
            return Ok(Place::Write("replace the section of a folder that is gone", agents::with_section(text, &id, want.clone())?));
        }
        return Ok(Place::Manual("it answers from another folder already; one agent answers from one folder".into(), json!({"folder": other})));
    }
    let own = own_lines(text, workspace);
    if !own.is_empty() {
        let why = "it has a text of its own about this; seogo adds nothing beside it. Remove those lines and run setup again, or keep them with --own-text";
        return Ok(Place::Manual(why.into(), json!({"lines": own.join("\n")})));
    }
    Ok(Place::Write("add the section", agents::with_section(text, &want.id, want.clone())?))
}

/// The lines outside seogo's sections that prepare a room or name the folder already.
fn own_lines(text: &str, workspace: &str) -> Vec<String> {
    let marked = agents::marked_lines(text);
    let folder = workspace.to_lowercase();
    let is = |l: &str| l.contains("context_bundle") || l.replace("\\\\", "/").replace('\\', "/").to_lowercase().contains(&folder);
    let lines = text.lines().enumerate().map(|(n, l)| (n + 1, l));
    let outside = lines.filter(|(n, _)| !marked.iter().any(|(a, b)| (a..=b).contains(&n)));
    outside.filter(|(_, l)| is(l)).take(10).map(|(n, l)| format!("{n}: {}", l.trim().chars().take(160).collect::<String>())).collect()
}

// ------------------------------------------------------------------ on a terminal

/// Ask on a terminal what `--connect` would say. `ask` prints a question and
/// returns the answer. None: nothing to choose, or not now.
pub fn questions(ws: &Workspace, cfg: &Config, host: &Host, ask: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Option<Ask>, String> {
    if record(&ws.root)?.is_some() {
        return Ok(None);
    }
    for a in adapters().iter().filter(|a| is_here(host, a)) {
        let names = match targets(a, host) {
            Ok(n) if !n.is_empty() => n,
            _ => continue,
        };
        let title = format!("Which {} {} should answer from this folder? Connect only a folder you trust.", a.title, a.target);
        let none = "none, and do not ask again".to_string();
        let Some(i) = choose(&title, names.iter().cloned().chain([none]), ask)? else { continue };
        let Some(target) = names.get(i) else {
            return Ok(Some(Ask { connect: Some("none".into()), ..Ask::default() }));
        };
        let home_room = match home_room(ws, cfg, None)? {
            Home::Choose(rooms) => {
                let labels = rooms.iter().map(|r| util::value_str(&r["label"]));
                match choose("Which room is its main chat?", labels, ask)? {
                    Some(i) => Some(util::value_str(&rooms[i]["id"])),
                    None => return Ok(None),
                }
            }
            _ => None,
        };
        let langs: Vec<&str> = languages().collect();
        let Some(i) = choose("In which language should the instructions be?", langs.iter().map(|l| l.to_string()), ask)? else { return Ok(None) };
        return Ok(Some(Ask { connect: Some(format!("{}={target}", a.client)), home_room, lang: Some(langs[i].into()), ..Ask::default() }));
    }
    Ok(None)
}

/// The number of the chosen line; None for an empty answer.
fn choose(title: &str, lines: impl Iterator<Item = String>, ask: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Option<usize>, String> {
    let lines: Vec<String> = lines.collect();
    let list: String = lines.iter().enumerate().map(|(i, l)| format!("  {}) {l}\n", i + 1)).collect();
    loop {
        let answer = ask(&format!("{title}\n{list}Number (Enter: not now): "))?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Ok(None);
        }
        if let Some(i) = answer.parse::<usize>().ok().filter(|n| (1..=lines.len()).contains(n)) {
            return Ok(Some(i - 1));
        }
    }
}
