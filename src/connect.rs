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
use crate::fail::{Fail, Kind};
use crate::store::Workspace;
use crate::summary::text::sentence;
use crate::{persona, util};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod compact;
pub(crate) use compact::KEEP_OFF;
#[path = "../adapters/embedded.rs"]
pub(crate) mod embedded;
pub mod picture;
mod weekly;

/// The version of the section; raise it when its text changes.
const SECTION_VERSION: u32 = 7;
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
    /// How a person makes the first one.
    make: String,
    /// The name of its command on Linux, when that is there.
    linux: Option<String>,
    /// A folder that is there only when the client is used on this PC.
    present: String,
    /// The instructions of a target.
    file: String,
    targets: List,
    tools: Tools,
    chats: Chats,
    nightly: Jobs,
    weekly: WeeklyJob,
    compact: compact::Hooks,
    pub(crate) panel: Panel,
    picture: Picture,
    /// The agents that make pictures, where it starts some that can.
    #[serde(default)]
    pictures: Option<Pictures>,
    /// What opens a link.
    pub(crate) link: Openers,
    #[serde(skip)]
    texts: &'static [embedded::Texts],
    #[serde(skip)]
    files: &'static [(&'static str, &'static str)],
}

impl Adapter {
    /// What it says about work on other computers, and the name of its command.
    pub fn computers(&self, lang: &str) -> (&'static str, &str) {
        let texts = self.texts.iter().find(|t| t.lang == lang).unwrap_or(&self.texts[0]);
        (texts.computers, &self.targets.command[0])
    }

    /// The agents that it can start and that make pictures, the first choice first. None: it has none.
    pub fn pictures(&self) -> Option<&[Maker]> {
        self.pictures.as_ref().map(|p| &p.agents[..])
    }

    /// How one of them is found, asked and waited for, and the name of its command.
    pub fn picture_texts(&self, lang: &str) -> (&'static str, &str) {
        let texts = self.texts.iter().find(|t| t.lang == lang).unwrap_or(&self.texts[0]);
        (texts.pictures, &self.targets.command[0])
    }

    /// The files of its panel; the one the program reads first is the last.
    pub(crate) fn panel_files(&self) -> &'static [(&'static str, &'static str)] {
        self.files
    }
}

/// A panel beside the chats ([`crate::panel`]), as a plugin of the client.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panel {
    /// The first version with panels like this.
    pub since: String,
    /// The plugins it knows.
    pub command: Vec<String>,
    pub at: String,
    /// The field with the name of a plugin, and what comes before the id of ours.
    pub key: String,
    pub prefix: String,
    /// The field that says whether it runs.
    pub state: String,
    pub load: Vec<String>,
    pub unload: Vec<String>,
    /// How `load` exits when a person has to turn the panel on first.
    pub waits: i32,
    /// What an answer has in it when all plugins are turned off.
    pub off: String,
    /// Send a message to an open chat, as if a person wrote it, and bring a chat to the front.
    pub send: Vec<String>,
    pub open: Vec<String>,
    /// Show the panel itself, once it is turned on.
    pub show: Vec<String>,
    /// The link to the place where a person turns it on.
    pub settings: String,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Pictures {
    agents: Vec<Maker>,
}

/// An agent that makes pictures.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Maker {
    pub id: String,
    pub title: String,
}

/// The picture of a target ([`picture`]).
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Picture {
    /// The file that says which picture it has; only read.
    file: String,
    /// Its fields with the id of the target and with the picture.
    id: String,
    now: String,
    /// How the picture begins while it is a drawing of the client.
    drawing: String,
    /// The link to the chat of the target.
    page: String,
}

/// The command that opens a link, on each system.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Openers {
    windows: Vec<String>,
    macos: Vec<String>,
    linux: Vec<String>,
}

impl Openers {
    /// The command for this link here. The link is part of a command line of the shell on Windows,
    /// so it may only have what is no sign there.
    pub fn command(&self, link: &str) -> Option<Vec<String>> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-' | '_');
        let words = match () {
            _ if cfg!(windows) => &self.windows,
            _ if cfg!(target_os = "macos") => &self.macos,
            _ => &self.linux,
        };
        link.chars().all(plain).then(|| words.iter().map(|w| w.replace("{link}", link)).collect())
    }
}

/// A command that prints JSON, where its list is and which field has the name.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct List {
    command: Vec<String>,
    at: String,
    name: String,
    id: String,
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
    /// The field with what a message to this chat takes.
    id: String,
    /// The field that is true for the chat this command runs in. (May be missing.)
    this: String,
    /// Titles of chats that no person opened (a pattern).
    skip: String,
    open: Vec<String>,
    /// Send a message to an open chat.
    tell: Vec<String>,
}

/// The jobs of the client that run every day.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Jobs {
    command: Vec<String>,
    at: String,
    name: String,
    id: String,
    /// The field with what the job does.
    text: String,
    /// Where the id of its target is.
    target: String,
    create: Vec<String>,
    edit: Vec<String>,
    /// Added to `edit` for another time.
    retime: Vec<String>,
    remove: Vec<String>,
}

/// The commands for the job that runs every week ([`weekly`]). It is listed and removed as the others.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct WeeklyJob {
    create: Vec<String>,
    edit: Vec<String>,
    retime: Vec<String>,
}

pub fn adapters() -> Vec<Adapter> {
    let read = |e: &embedded::Embedded| {
        let mut a = Adapter { texts: e.texts, files: e.panel, ..toml::from_str(e.toml).expect("adapters/*/adapter.toml is valid") };
        if let Some(name) = a.linux.clone().filter(|n| cfg!(target_os = "linux") && find_program(None, n).is_some()) {
            let jobs = &mut a.nightly;
            for c in [&mut jobs.command, &mut jobs.create, &mut jobs.edit, &mut jobs.remove, &mut a.weekly.create, &mut a.weekly.edit] {
                c[0] = name.clone();
            }
            for c in [
                &mut a.targets.command,
                &mut a.tools.command,
                &mut a.tools.add,
                &mut a.tools.remove,
                &mut a.chats.command,
                &mut a.chats.open,
                &mut a.chats.tell,
                &mut a.panel.command,
                &mut a.panel.load,
                &mut a.panel.unload,
                &mut a.panel.send,
                &mut a.panel.open,
                &mut a.panel.show,
            ] {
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
pub type Run<'a> = &'a dyn Fn(&[String], Duration) -> Result<String, Fail>;

/// Where the clients of this PC are: the user's folder, and how to run one of
/// their commands (for tests, which never touch the real ones).
pub struct Host<'a> {
    pub home: PathBuf,
    run: Run<'a>,
    /// The programs that did not answer in time: they are not asked again.
    silent: RefCell<BTreeSet<String>>,
    /// Whether the server of the workspace answers, where that is known without asking it.
    server: Option<crate::setup::ServerIs>,
    /// This program, for a shell that does not find it by its name.
    program: Option<PathBuf>,
}

impl<'a> Host<'a> {
    pub fn new(home: PathBuf, run: Run<'a>) -> Host<'a> {
        Host { home, run, silent: RefCell::default(), server: None, program: std::env::current_exe().ok() }
    }

    /// The same host with a server that is like this. (For tests: no server runs there.)
    pub fn with_server(self, is: crate::setup::ServerIs) -> Host<'a> {
        Host { server: Some(is), ..self }
    }

    /// The same host with seogo in this place. (For tests: they are another program.)
    pub fn with_program(self, at: PathBuf) -> Host<'a> {
        Host { program: Some(at), ..self }
    }

    fn server_is(&self, ws: &Workspace) -> Result<crate::setup::ServerIs, String> {
        self.server.map_or_else(|| crate::setup::server_is(ws), Ok)
    }

    pub(crate) fn run(&self, argv: &[String], timeout: Duration) -> Result<String, Fail> {
        let prog = argv.first().cloned().unwrap_or_default();
        if self.silent.borrow().contains(&prog) {
            return Err(format!("{prog} did not answer in time before; it was not asked again").into());
        }
        let r = (self.run)(argv, timeout);
        if r.as_ref().is_err_and(Fail::stopped) {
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
pub fn run(workspace: &Path, argv: &[String], timeout: Duration) -> Result<String, Fail> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let exe = find_program(Some(workspace), prog).ok_or_else(|| Kind::NotInstalled.with(format!("{prog}: not installed on this computer")))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args).current_dir(home());
    let out = util::run_command(cmd, timeout).map_err(|e| Fail::of_program(prog, &e))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.code == Some(0) {
        return Ok(text);
    }
    let all = format!("{} {}", text.trim(), String::from_utf8_lossy(&out.stderr).trim());
    Err(format!("{prog} exited {}: {}", out.code.unwrap_or(-1), all.trim()).into())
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
    /// The daily commit as a job of the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nightly: Option<Nightly>,
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Nightly {
    /// Also push to the remote.
    pub push: bool,
    /// Local time "HH:MM".
    pub at: String,
    /// What the job did when seogo made or changed it; none before that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    /// The id the client gave the job; its name may change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// When the daily job runs, unless the user says otherwise.
const NIGHTLY_AT: &str = "23:30";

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
    /// Open a chat for every room that has none.
    pub open_chats: bool,
    /// The number of a changed name ([`crate::rename`]): tell the open chats of its rooms.
    pub tell_chats: Option<String>,
    /// `commit`, `push` or `off`.
    pub nightly: Option<String>,
    /// "HH:MM"
    pub nightly_at: Option<String>,
    /// `on` or `off` ([`weekly`]).
    pub weekly: Option<String>,
    /// "mon 09:00"
    pub weekly_at: Option<String>,
    /// `on` or `off` ([`compact`]).
    pub compact_hook: Option<String>,
    /// How the other PCs of the workspace see this one ([`crate::pcs`]).
    pub pc_name: Option<String>,
    /// Minutes, or `off` ([`crate::receive`]).
    pub receive: Option<String>,
    /// `on` or `off` (`[accept] mode` of this computer, [`crate::saver`]).
    pub answer_first: Option<String>,
    /// The name of the panel of people, or `none` ([`crate::panel`]).
    pub panel: Option<String>,
    pub panel_group: Option<String>,
    pub panel_picture: Option<String>,
    /// A person is asked about the picture of the bot after all of it, so the plan leaves it out.
    pub picture_later: bool,
}

impl Ask {
    /// Whether something but `--connect` was asked for.
    fn more(&self) -> bool {
        self.changes() || self.chats()
    }

    fn chats(&self) -> bool {
        self.open_chat.is_some() || self.open_chats || self.tell_chats.is_some()
    }

    /// Whether a connection is to be another one than it was.
    fn changes(&self) -> bool {
        self.home_room.is_some()
            || self.lang.is_some()
            || self.own_text
            || self.nightly.is_some()
            || self.nightly_at.is_some()
            || self.weekly.is_some()
            || self.weekly_at.is_some()
            || self.compact_hook.is_some()
    }

    /// Nothing but chats was asked for.
    pub fn only_chats(&self) -> bool {
        self.chats() && !self.changes() && self.pc_name.is_none() && !self.server() && !self.panels()
    }

    /// Whether a setting of the server on this computer was asked for.
    fn server(&self) -> bool {
        self.receive.is_some() || self.answer_first.is_some()
    }

    /// Nothing but such settings was asked for.
    pub fn only_server(&self) -> bool {
        self.server() && self.connect.is_none() && self.pc_name.is_none() && !self.more() && !self.panels()
    }

    pub(crate) fn panels(&self) -> bool {
        self.panel.is_some() || self.panel_group.is_some() || self.panel_picture.is_some()
    }

    /// The options again, for the command that carries the plan out.
    pub fn options(&self) -> String {
        let mut out = String::new();
        let mut add = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                // (what a shell would read as something else is left to whoever typed it)
                let v = if in_quotes(v) { v } else { "..." };
                out.push_str(&format!(" --{k} \"{v}\""));
            }
        };
        add("answer-first", &self.answer_first);
        add("compact-hook", &self.compact_hook);
        add("connect", &self.connect);
        add("home-room", &self.home_room);
        add("lang", &self.lang);
        add("nightly", &self.nightly);
        add("nightly-at", &self.nightly_at);
        add("open-chat", &self.open_chat);
        add("panel", &self.panel);
        add("panel-group", &self.panel_group);
        add("panel-picture", &self.panel_picture);
        add("pc-name", &self.pc_name);
        add("receive", &self.receive);
        add("tell-chats", &self.tell_chats);
        add("weekly", &self.weekly);
        add("weekly-at", &self.weekly_at);
        if self.open_chats {
            out.push_str(" --open-chats");
        }
        if self.own_text {
            out.push_str(" --own-text");
        }
        out
    }
}

// ------------------------------------------------------------------ plan

/// What a step does when it is carried out.
#[derive(Debug, Clone)]
pub(crate) enum Act {
    Record(Record),
    /// Forget the connections of which every step was done.
    Forget(Vec<Of>),
    /// Commands with `{url}` still in them.
    Run(Vec<Vec<String>>),
    Open(Opening),
    Tell(Telling),
    /// The command that takes the tools of a connection away.
    RemoveTools(Connection, Vec<String>),
    Job(JobStep),
    Weekly(weekly::Weekly),
    Compact(compact::Change),
    Panel(PanelAct),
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

/// What is done for the panel of people.
#[derive(Debug, Clone)]
pub(crate) enum PanelAct {
    /// Remember it, and write these files.
    Put(crate::panel::install::Record, Vec<(String, String)>),
    Load,
    /// `unload`: the client knows it.
    Away {
        unload: bool,
    },
}

/// A command that makes, changes or removes a job.
#[derive(Debug, Clone)]
pub(crate) struct JobStep {
    c: Connection,
    cmd: Vec<String>,
    /// The job there is already.
    id: Option<String>,
    /// How it is afterwards; None: it is gone.
    want: Option<Nightly>,
    /// The record then says so. (Not for the job of another folder.)
    note: bool,
}

/// A chat for a room that has none.
#[derive(Debug, Clone)]
pub(crate) struct Opening {
    c: Connection,
    room: String,
    title: String,
    cmd: Vec<String>,
}

/// What the open chats of some rooms are told after a name changed.
#[derive(Debug, Clone)]
pub(crate) struct Telling {
    c: Connection,
    /// The number of the change: the last one about these names.
    id: String,
    /// Those before it that nobody was told of. This tells them too.
    before: Vec<String>,
    rooms: Vec<String>,
    /// Names that rooms had before these changes, and their numbers.
    old_titles: Vec<(String, String)>,
    /// With `{chat}` still in it, and the `{room}` of that chat.
    cmd: Vec<String>,
}

/// A client and a target.
type Of = (String, String);

#[derive(Debug, Clone)]
struct Step {
    /// The connection it belongs to.
    of: Option<Of>,
    shown: Value,
    act: Option<Act>,
    /// Somebody edited the section or the job.
    edited: bool,
}

/// The steps for the connections. Made once and then both shown and carried
/// out, so what runs is what was shown.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    steps: Vec<Step>,
    /// These steps are all that `seogo setup` does this time: whoever agreed to a chat agreed to nothing else.
    pub alone: bool,
    /// The number of the room that was asked for, by whatever name.
    room: Option<String>,
}

/// Whether a value means itself between double quotation marks, in every shell: people copy
/// the commands that seogo shows. (PowerShell takes curly marks for the straight ones.)
pub(crate) fn in_quotes(v: &str) -> bool {
    let bad = |c: char| c.is_control() || "\"`$%!&|<>^;\u{2028}\u{2029}".contains(c) || matches!(c, '\u{201C}'..='\u{201F}');
    !v.starts_with('-') && !v.contains(bad) && !v.ends_with('\\') && !v.contains("\\\\")
}

/// How a command names a room: by its number, else by its name. None: neither can stand there.
pub(crate) fn for_command(id: &str, name: &str) -> Option<String> {
    let plain = !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let word = if plain { id } else { name };
    in_quotes(word).then(|| word.to_string())
}

impl Plan {
    /// The options of the command that carries this out.
    pub fn options(&self, ask: &Ask) -> String {
        let named = ask.open_chat.as_ref().map(|name| self.room.as_ref().and_then(|id| for_command(id, name)).unwrap_or_else(|| name.clone()));
        Ask { open_chat: named, ..ask.clone() }.options()
    }

    pub(crate) fn say(&mut self, step: impl Into<String>, status: &str, detail: impl Into<String>) {
        self.steps.push(Step { shown: json!({"step": step.into(), "status": status, "detail": detail.into()}), act: None, edited: false, of: None });
    }

    pub(crate) fn would(&mut self, step: impl Into<String>, detail: impl Into<String>, more: Value, act: Act) {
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
        let mut opens = true;
        // held until the last of them is open
        let mut chatting = None;
        for s in &self.steps {
            let mut v = s.shown.clone();
            if let Some(act) = s.act.as_ref().filter(|_| apply) {
                let mut again_in = None;
                let (status, detail) = match act {
                    // what is not noted could not be found again
                    _ if !kept => ("skipped", "the choice could not be kept on this computer".into()),
                    Act::Open(_) if !opens => {
                        ("skipped", "not tried, as the one before was not opened. The same command again goes on, and leaves out what is open".into())
                    }
                    _ => match carry_out(ws, cfg, host, act, &failed, &mut chatting) {
                        Ok(Did::Done(d)) => ("done", d),
                        Ok(Did::NotAgain(d, secs)) => {
                            again_in = Some(secs);
                            ("skipped", d)
                        }
                        Err(e) => {
                            kept &= !matches!(act, Act::Record(_));
                            opens &= !matches!(act, Act::Open(_));
                            failed.extend(s.of.clone());
                            ("failed", crate::calllog::scrub(&e, &crate::setup::secrets(cfg)))
                        }
                    },
                };
                v = json!({"step": v["step"], "status": status, "detail": detail});
                if let Some(secs) = again_in {
                    v["again_in_seconds"] = json!(secs);
                }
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

/// What became of a step that did not fail.
enum Did {
    Done(String),
    /// Nothing was done, because it was done a moment ago; it can be done again in so many seconds.
    NotAgain(String, i64),
}

/// `failed`: the connections of which a step was not done.
fn carry_out(ws: &Workspace, cfg: &Config, host: &Host, act: &Act, failed: &BTreeSet<Of>, chatting: &mut Option<Chatting>) -> Result<Did, String> {
    let done = match act {
        Act::Record(r) => {
            let old = record(&ws.root)?.unwrap_or_default().connections;
            for c in r.connections.iter().filter(|c| !old.iter().any(|o| of(o) == of(c))) {
                // its chats begin now, with the names of now
                crate::moves::all(&ws.root).iter().try_for_each(|m| note_told(&ws.root, c, &m.id, &[]))?;
            }
            write_record(&ws.root, r)
        }
        Act::Forget(done) => {
            let mut r = record(&ws.root)?.ok_or("the choice of this computer is gone")?;
            r.connections.retain(|c| failed.contains(&of(c)) || !done.contains(&of(c)));
            r.none = r.connections.is_empty();
            let said = write_record(&ws.root, &r)?;
            if r.none { Ok(said) } else { Err(still_connected(&r.connections)) }
        }
        Act::Run(cmds) => {
            // looked at before the first command, which may take the old tools away
            match host.server_is(ws)? {
                crate::setup::ServerIs::On => {}
                crate::setup::ServerIs::Reading => {
                    return Err("the server is starting and does not answer yet; when `seogo status` says that it does, run the same command again".into());
                }
                crate::setup::ServerIs::Off => {
                    return Err("the server of this folder does not run, so the tools were not registered: start it with `seogo serve --http`, then run the same command again".into());
                }
            }
            let token = crate::server::load_or_create_token(&cfg.server.token_file)?;
            for c in cmds {
                let c: Vec<String> = c.iter().map(|a| a.replace("{url}", &url(cfg, &token))).collect();
                host.run(&c, TIMEOUT)?;
            }
            Ok("done (address not shown)".into())
        }
        Act::Tell(t) => {
            if chatting.is_none() {
                *chatting = Some(Chatting::begin(&ws.root)?);
            }
            tell(ws, cfg, host, t)
        }
        Act::Open(o) => {
            if chatting.is_none() {
                *chatting = Some(Chatting::begin(&ws.root)?);
            }
            let chatting = chatting.as_ref().ok_or("no lock")?;
            // others may have been opened before this one, and that takes time
            let a = adapters().into_iter().find(|a| a.client == o.c.client).ok_or("no adapter")?;
            // a chat has the tools that are there when it begins
            if !matches!(tools(cfg, host, &a, &o.c)?, Registered::Yes) {
                return Err(format!(
                    "not opened: {} {} does not have the tools of this folder, and a chat that is opened now would never have them. First `seogo setup --apply`, then the same command again",
                    a.title, o.c.target
                ));
            }
            match look(cfg, &ws.snapshot()?.graph, &chats(host, &a, &o.c)?, &o.room, &o.title) {
                Found::Open(t) => return Ok(Did::Done(format!("the chat {t:?} is open by now"))),
                Found::Near(t) => return Err(format!("a chat {t:?} is open by now; if it is meant for this room, give it the title {:?}", o.title)),
                Found::None => {}
            }
            let key = format!("{} {} {}", o.c.client, o.c.target, o.room);
            match chatting.lately(&key) {
                Some((ago, true)) => {
                    let again = OPENED - ago;
                    let why = format!(
                        "not opened: this chat was opened {ago} s ago, and the list of {} does not show it, or not yet. If it was closed meanwhile, the same command opens it again in {again} s",
                        a.title
                    );
                    return Ok(Did::NotAgain(why, again));
                }
                Some((ago, false)) => {
                    return Err(format!(
                        "this was tried {ago} s ago and may have opened a chat that the list of {} does not show yet; run the same command again in {} s",
                        a.title,
                        TRIED - ago
                    ));
                }
                None => {}
            }
            // noted before: whoever is stopped here may have opened it
            chatting.note(&key, false)?;
            if let Err(e) = host.run(&o.cmd, TIMEOUT) {
                // it may have waited as long as the note counts, and open the chat only now
                chatting.note(&key, false)?;
                return Err(e.text);
            }
            chatting.note(&key, true)?;
            Ok("opened".into())
        }
        Act::Job(s) => carry_out_job(ws, host, s),
        Act::Weekly(w) => weekly::carry_out(ws, host, w),
        Act::Compact(c) => compact::carry_out(ws, c),
        Act::Panel(p) => {
            let client = record(&ws.root)?.unwrap_or_default().connections.into_iter().next().map(|c| c.client);
            // (without a connection there is only one to take away)
            let a = adapters().into_iter().find(|a| client.as_ref().is_none_or(|c| *c == a.client));
            crate::panel::install::carry_out(ws, host, a.as_ref(), p)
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
    };
    done.map(Did::Done)
}

fn url(cfg: &Config, token: &str) -> String {
    format!("http://127.0.0.1:{}/mcp/{token}", cfg.server.port)
}

/// What there is to do for the connections of this PC, for the one asked for, and for the panel.
pub fn plan(ws: &Workspace, cfg: &Config, host: &Host, ask: &Ask) -> Result<Plan, String> {
    let mut out = plan_connections(ws, cfg, host, ask)?;
    if out.alone {
        return Ok(out);
    }
    let new = out.steps.iter().find_map(|s| match &s.act {
        Some(Act::Record(r)) => Some(r.connections.clone()),
        _ => None,
    });
    let connections = match new {
        Some(c) => c,
        None => record(&ws.root)?.unwrap_or_default().connections,
    };
    let all = adapters();
    let a = connections.first().and_then(|c| all.iter().find(|a| a.client == c.client));
    // where nothing is to be connected yet nothing is said about a panel either
    let waits = connections.is_empty() && ask.connect.as_deref().is_some_and(|c| c != "none");
    if !waits {
        crate::panel::install::plan(&mut out, ws, cfg, host, a, ask)?;
    }
    Ok(out)
}

fn plan_connections(ws: &Workspace, cfg: &Config, host: &Host, ask: &Ask) -> Result<Plan, String> {
    weekly::asked(ask)?;
    let hooks = compact::wish(ask)?;
    let mut out = Plan::default();
    let old = record(&ws.root)?;
    let rec = old.clone().unwrap_or(Record { schema_version: 1, ..Record::default() });
    let all = adapters();
    // without --connect the other options are about the one that is connected
    let only = match rec.connections.as_slice() {
        [c] if ask.more() => Some(format!("{}={}", c.client, c.target)),
        [] if ask.weekly.is_some() && ask.connect.is_none() => {
            return Err("nothing is connected on this computer yet; add --connect <client>=<name>. For a program that seogo cannot connect, or without one, let the scheduler of the system run `seogo summary --days 7 --needs-look` (docs/clients/scheduling.md)".into());
        }
        [] if ask.more() && ask.connect.is_none() => return Err("nothing is connected on this computer yet; add --connect <client>=<name>".into()),
        _ if ask.more() && ask.connect.is_none() => return Err("several are connected; say which one with --connect <client>=<name>".into()),
        _ => None,
    };
    let wish = ask.connect.as_deref().or(only.as_deref());
    if ask.only_chats()
        && let Some(c) = rec.connections.iter().find(|c| wish == Some(&format!("{}={}", c.client, c.target)))
        && let Some(a) = all.iter().find(|a| a.client == c.client)
    {
        out.alone = true;
        open_asked(&mut out, ws, cfg, host, a, c, ask)?;
        if out.steps.iter().any(|s| matches!(s.act, Some(Act::Open(_) | Act::Tell(_))))
            && let Some(why) = not_ready(ws, cfg, host, a, c)
        {
            out.say("before the chats", "manual", why);
            out.steps.rotate_right(1);
        }
        return Ok(out);
    }
    let Some(wish) = wish else {
        if old.is_none() {
            for a in all.iter().filter(|a| is_here(host, a)) {
                offer(&mut out, a, host);
            }
        }
        for c in &rec.connections {
            match all.iter().find(|a| a.client == c.client) {
                Some(a) => {
                    let (jobs, _) = daily(ws, cfg, host, a, Some(c), c, None)?;
                    connection(&mut out, ws, cfg, host, a, c, jobs, hooks)?;
                }
                None => out.say(format!("connect {}", c.client), "skipped", "this seogo has no adapter for it"),
            }
        }
        return Ok(out);
    };
    if wish == "none" {
        if ask.more() {
            return Err("--connect none goes with no other option about connections".into());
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
        return Err(format!("{} is not on this computer ({} is missing)", a.title, a.present));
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
        let set = std::env::var("SEOGO_LANG").ok().filter(|l| !l.is_empty());
        set.map_or_else(|| folder_language(ws), |l| crate::summary::text::language(Some(&l))).to_string()
    });
    if !languages().any(|l| l == lang) {
        return Err(format!("no language {lang:?}; there are {}", languages().collect::<Vec<_>>().join(", ")));
    }
    let own_text = ask.own_text || before.is_some_and(|c| c.own_text);
    let nightly = nightly_of(ask, before.and_then(|c| c.nightly.as_ref()))?;
    if ask.nightly.is_some() && nightly.is_some() {
        if let Some(why) = commits_already(ws, cfg)? {
            return Err(format!("{why}, and two daily commits get in each other's way; turn that off first, or leave out --nightly"));
        }
        if let Some(o) = rec.connections.iter().find(|o| o.nightly.is_some() && !(o.client == client && o.target == target)) {
            let who = format!("{}={}", o.client, o.target);
            return Err(format!("{who} commits this folder every day already; turn that off first with --connect \"{who}\" --nightly off"));
        }
    }
    let c = Connection { client: client.into(), target: target.into(), home_room, lang, own_text, nightly };
    let (jobs, noted) = daily(ws, cfg, host, a, before, &c, ask.nightly.as_deref())?;
    let kept = Connection { nightly: noted, ..c.clone() };
    let mut new = Record { schema_version: 1, none: false, connections: rec.connections.clone() };
    match new.connections.iter_mut().find(|x| x.client == client && x.target == target) {
        Some(x) => *x = kept,
        None => new.connections.push(kept),
    }
    let first = out.steps.len();
    let detail = format!(
        "remember {} {target:?} on this computer. From then on the texts of this folder, also those that come with a later `git pull`, tell this {} how to act: connect only a folder you trust",
        a.title, a.target
    );
    keep(&mut out, &old, new, detail);
    connection(&mut out, ws, cfg, host, a, &c, jobs, hooks)?;
    // the last step is the section: a bot without it would have the tools and not know what for
    let last = &out.steps.last().expect("just added").shown;
    if before.is_none() && (last["status"] == "failed" || last["status"] == "manual" && last["diff"].is_null()) {
        out.hold(first, "not connected: the instructions cannot get their section yet");
        return Ok(out);
    }
    let chats = out.steps.len();
    if let Some(w) = &ask.weekly {
        let wish = if w == "on" { weekly::Wish::On(ask.weekly_at.as_deref()) } else { weekly::Wish::Off };
        weekly::plan(&mut out, ws, cfg, host, a, &c, wish)?;
    }
    open_asked(&mut out, ws, cfg, host, a, &c, ask)?;
    if out.steps[first..chats]
        .iter()
        .any(|s| s.shown["step"].as_str().is_some_and(|n| n.ends_with(" tools")) && matches!(s.shown["status"].as_str(), Some("manual" | "failed")))
    {
        out.hold(chats, "not opened before the tools are registered: a chat has those that are there when it begins");
    }
    if before.is_none() && ask.open_chat.is_none() && !ask.open_chats {
        rooms_wait(&mut out, ws, cfg, host, a, &c)?;
    }
    if !ask.picture_later {
        picture::step(&mut out, ws, host, a, &c);
    }
    Ok(out)
}

/// The language that the rooms of this folder are written in, else its people. `en` when that says nothing.
pub fn folder_language(ws: &Workspace) -> &'static str {
    let Ok(s) = ws.snapshot() else { return "en" };
    let (cfg, g) = (&s.cfg, &s.graph);
    let people = persona::people_types(cfg);
    let rooms: Vec<String> = persona::bundles_of(cfg, &people).iter().map(|b| b.target.clone()).collect();
    let text = |types: &[String]| types.iter().flat_map(|t| g.of_type(t)).take(20).flat_map(|(_, n)| &n.docs).map(|d| d.text().to_string()).collect::<String>();
    let of = |text: String| {
        let hangul = text.chars().filter(|c| ('\u{AC00}'..='\u{D7A3}').contains(c)).count();
        let latin = text.chars().filter(char::is_ascii_alphabetic).count();
        // (a Korean text names tools and files in Latin letters, and one syllable is about two letters)
        (hangul + latin > 0).then_some(if hangul * 4 > latin { "ko" } else { "en" })
    };
    of(text(&rooms)).or_else(|| of(text(&people))).unwrap_or("en")
}

/// The language for a person who sets this PC up: the one of the connection, else what is set for seogo,
/// else that of the folder.
pub fn language_here(ws: &Workspace) -> String {
    let made = record(&ws.root).ok().flatten().and_then(|r| r.connections.into_iter().next()).map(|c| c.lang);
    let set = || std::env::var("SEOGO_LANG").ok().filter(|l| !l.is_empty());
    made.or_else(set).unwrap_or_else(|| folder_language(ws).into())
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

/// The plugins of the client.
pub(crate) fn panels(host: &Host, a: &Adapter, timeout: Duration) -> Result<Vec<Value>, String> {
    let v: Value = serde_json::from_str(host.run(&a.panel.command, timeout)?.trim()).map_err(|e| e.to_string())?;
    let all = at(&v, &a.panel.at).and_then(Value::as_array).cloned().ok_or("no list")?;
    if v["ok"] == false { Err(v["error"].to_string()) } else { Ok(all) }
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
    list(host, &a.targets.command, &a.targets.at, &[(&a.targets.name, Need::Name), (&a.targets.id, Need::Name)], "")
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
pub(crate) fn plain_value(what: &str, value: &str, max: usize) -> Result<(), String> {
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
fn section(ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Result<Section, String> {
    let texts = texts(a, c);
    let program = crate::guide::program(texts.lang, host.program.as_deref());
    let workspace = folder(&ws.root);
    plain_value("folder", &workspace, 400)?;
    let body = match &c.home_room {
        None => fill(texts.plain, &[("workspace", &workspace), ("program", &program)]),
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
            if !plain_name(&bundle) {
                return Err(format!("the bundle {bundle:?} cannot be part of the instructions: its name may have letters, digits, - and _ only"));
            }
            fill(texts.people, &[("workspace", &workspace), ("home", &label), ("bundle", &bundle), ("program", &program)])
        }
    };
    Ok(Section { id: section_id(&ws.root), v: SECTION_VERSION, sha: None, body: body.trim_end().to_string() })
}

/// The client that runs `seogo hook`.
pub fn hook_client() -> &'static str {
    embedded::HOOK_CLIENT
}

/// Whether a name can be part of a command without quotation marks.
fn plain_name(v: &str) -> bool {
    v.chars().count() <= MAX_NAME && !v.starts_with('-') && v.chars().all(|c| c.is_alphanumeric() || "-_".contains(c))
}

pub(crate) fn fill(text: &str, values: &[(&str, &str)]) -> String {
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

/// The steps of one connection: the tools, the daily job ([`daily`]), the hooks and the section.
#[allow(clippy::too_many_arguments)]
fn connection(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, jobs: Plan, hooks: compact::Wish) -> Result<(), String> {
    let step = |what: &str| format!("{} {} {what}", c.client, c.target);
    if !safe_target(&c.target) {
        return Err(format!("{}: {:?} cannot be a {}", util::display_path(&record_path(&ws.root)), c.target, a.target));
    }
    let command = |argv: &[String]| -> Vec<String> { argv.iter().map(|x| x.replace("{target}", &c.target)).collect() };
    match tools(cfg, host, a, c) {
        Err(e) => out.say(step("tools"), "failed", crate::calllog::scrub(&e, &crate::setup::secrets(cfg))),
        Ok(Registered::Yes) => out.say(step("tools"), "ok", "registered with the address of this workspace"),
        // the client asks the server for its tools, so without one it would refuse them
        Ok(_) if server_waits(ws, host) => out.say(step("tools"), "manual", format!("{START_FIRST} and this folder does not start it at login (`autostart` in .seogo/setup.toml), so {} could not take the tools. Then run the same command again", a.title)),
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
    out.steps.extend(jobs.steps);
    compact::plan(out, ws, cfg, host, a, c, hooks);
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
    let want = match section(ws, cfg, host, a, c) {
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

const START_FIRST: &str = "first start the server with `seogo serve --http`: it does not run,";

/// Whether the server is off and no step of `seogo setup` starts it.
fn server_waits(ws: &Workspace, host: &Host) -> bool {
    let off = host.server_is(ws).is_ok_and(|s| s == crate::setup::ServerIs::Off);
    off && !crate::setup::load(&ws.root).ok().flatten().is_some_and(|s| s.server.autostart)
}

/// A part of the instructions to show: whole, but without a token somebody wrote there.
fn shown_text(cfg: &Config, text: &str) -> String {
    crate::calllog::redact(text, &crate::setup::secrets(cfg))
}

fn backup_path(root: &Path, c: &Connection) -> PathBuf {
    let who = crate::txn::sha256(format!("{}={}", c.client, c.target).as_bytes());
    crate::local::workspace_file(root, &format!("{}.before.md", &who[..8]))
}

// ------------------------------------------------------------------ the daily job

/// What is wanted now: the options, else what was chosen before.
fn nightly_of(ask: &Ask, before: Option<&Nightly>) -> Result<Option<Nightly>, String> {
    let at = ask.nightly_at.clone().or(before.map(|n| n.at.clone())).unwrap_or(NIGHTLY_AT.into());
    if !crate::setup::is_hhmm(&at) {
        return Err(format!("--nightly-at {at:?} is not HH:MM"));
    }
    match (ask.nightly.as_deref(), before) {
        (Some("off"), _) => Ok(None),
        (Some(m @ ("commit" | "push")), _) => {
            Ok(Some(Nightly { push: m == "push", at, sha: before.and_then(|n| n.sha.clone()), id: before.and_then(|n| n.id.clone()) }))
        }
        (Some(m), _) => Err(format!("--nightly {m:?}: there are commit, push and off")),
        (None, Some(n)) => Ok(Some(Nightly { at, ..n.clone() })),
        (None, None) if ask.nightly_at.is_some() => Err("--nightly-at needs --nightly commit or push".into()),
        (None, None) => Ok(None),
    }
}

/// Why no job is made: something of the workspace commits every day.
fn commits_already(ws: &Workspace, cfg: &Config) -> Result<Option<&'static str>, String> {
    let setup = crate::setup::load(&ws.root)?;
    Ok(if cfg.commit.schedule.as_ref().is_some_and(|s| s.enabled) {
        Some("the server commits this folder every day (`[commit.schedule]` in seogo.toml)")
    } else if setup.is_some_and(|s| s.schedule.is_some()) {
        Some("`[schedule]` in .seogo/setup.toml commits this folder every day")
    } else {
        None
    })
}

/// The name of the job: one per folder of this PC.
fn job_name(root: &Path) -> String {
    let name: String =
        root.file_name().map(|n| n.to_string_lossy().chars().filter(|c| c.is_alphanumeric() || "-_ ".contains(*c)).take(40).collect()).unwrap_or_default();
    format!("{JOB_NAMES}{} {}", name.trim(), &section_id(root)[4..])
}

/// How the name of every job seogo makes begins.
const JOB_NAMES: &str = "seogo nightly ";

/// What the job of a folder does.
fn job_text(workspace: &str, texts: &embedded::Texts, push: bool) -> Result<String, String> {
    plain_value("folder", workspace, 400)?;
    let seogo = |rest: &str| format!("seogo --workspace \"{workspace}\" {rest}");
    let mut all = vec![seogo("commit")];
    if push {
        all.push(seogo("sync --push --yes"));
    }
    all.push(seogo(&format!("summary --lang {}", texts.lang)));
    let commands: Vec<String> = all.iter().enumerate().map(|(i, x)| format!("{}. `{x}`", i + 1)).collect();
    Ok(fill(texts.nightly, &[("commands", &commands.join("\n"))]).trim().to_string())
}

struct Job {
    id: String,
    name: String,
    text: String,
    /// The id of the target it belongs to; None when it belongs to none.
    target: Option<String>,
}

/// The jobs that have to do with seogo: the one with the id `noted`, those
/// with a name or a text seogo gives, and those that commit the folder `root`.
fn jobs(host: &Host, a: &Adapter, root: &Path, noted: Option<&str>) -> Result<Vec<Job>, String> {
    let n = &a.nightly;
    let needs = [(n.id.as_str(), Need::Name), (n.name.as_str(), Need::Name), (n.text.as_str(), Need::Text)];
    let mut out = Vec::new();
    for j in &list(host, &n.command, &n.at, &needs, "")? {
        let [id, name, text] = [&n.id, &n.name, &n.text].map(|k| util::value_str(&j[k]));
        let made = || folder_of_job(&text).is_some_and(|f| made_by_seogo(a, f, None, &text));
        if noted != Some(&id) && !name.starts_with(JOB_NAMES) && !is_for(root, &name, &text) && !made() {
            continue;
        }
        // an empty first part says that it belongs to none; a missing one says nothing
        let none = n.target.split('.').next().is_some_and(|k| j.get(k) == Some(&Value::Null));
        let target = at(j, &n.target).and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string);
        if target.is_none() && !none {
            return Err(format!("the job {name:?} is listed without {}, so nobody can tell whose it is", n.target));
        }
        out.push(Job { id, name, text, target });
    }
    Ok(out)
}

/// The id of a target in its client; None when the client does not have it any more.
fn target_id(host: &Host, a: &Adapter, c: &Connection) -> Result<Option<String>, String> {
    let all = all_targets(a, host)?;
    Ok(all.iter().find(|t| t[&a.targets.name] == c.target.as_str()).map(|t| util::value_str(&t[&a.targets.id])))
}

/// Whether a job is for this folder: by the end of the name seogo gives, or
/// because it commits the folder its text names.
fn is_for(root: &Path, name: &str, text: &str) -> bool {
    let id = section_id(root);
    let commits = || text.split(|c: char| !c.is_alphanumeric()).any(|w| w == "commit" || w == "sync");
    name.ends_with(&format!(" {}", &id[4..])) || folder_of_job(text).is_some_and(|f| section_id(Path::new(f)) == id) && commits()
}

fn text_sha(text: &str) -> String {
    crate::txn::sha256(util::normalize_newlines(text).trim().as_bytes())
}

/// Whether nobody edited a job: it does what seogo noted when it made it, or
/// what this version makes for some choice (when the note is missing).
fn made_by_seogo(a: &Adapter, workspace: &str, noted: Option<&str>, text: &str) -> bool {
    let sha = text_sha(text);
    let of = |t: &embedded::Texts, push| job_text(workspace, t, push).is_ok_and(|x| text_sha(&x) == sha);
    noted == Some(&sha) || a.texts.iter().any(|t| of(t, false) || of(t, true))
}

/// The folder a job is about.
fn folder_of_job(text: &str) -> Option<&str> {
    text.split_once("--workspace \"")?.1.split('"').next()
}

fn job_command(argv: &[String], values: &[(&str, &str)]) -> Vec<String> {
    argv.iter().map(|x| values.iter().find(|(k, _)| *x == format!("{{{k}}}")).map_or_else(|| x.clone(), |(_, v)| v.to_string())).collect()
}

fn shown_job(cmd: &[String], text: &str) -> Value {
    json!([cmd.iter().map(|x| if x == text { "<does>".to_string() } else { x.clone() }).collect::<Vec<_>>().join(" ")])
}

/// Whether a folder was moved or removed. One on a drive that is not
/// connected, or one that may not be looked at, is not gone. (The place where a
/// drive is mounted stays there without it, and is empty.)
fn folder_is_gone(folder: &Path) -> bool {
    std::fs::metadata(folder).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && folder.parent().is_some_and(|above| std::fs::read_dir(above).is_ok_and(|mut all| all.next().is_some()))
}

/// The jobs for folders that are not there. They are removed only when a job
/// is chosen for this folder: one job too many is better than none.
fn elsewhere(out: &mut Plan, a: &Adapter, c: &Connection, kind: &str, all: &[&Job], choose: bool) {
    for j in all {
        let Some(folder) = folder_of_job(&j.text).filter(|f| !Path::new(f).is_dir()) else { continue };
        let step = format!("{} {} {kind} of {folder}", c.client, c.target);
        let gone = folder_is_gone(Path::new(folder));
        if choose && gone && made_by_seogo(a, folder, None, &j.text) {
            let cmd = job_command(&a.nightly.remove, &[("id", &j.id)]);
            let shown = json!({"commands": shown_job(&cmd, "")});
            let act = Act::Job(JobStep { c: c.clone(), cmd, id: Some(j.id.clone()), want: None, note: false });
            out.would(step, format!("remove the job {:?}: its folder is not there any more, and this folder gets one", j.name), shown, act);
        } else {
            let why = if gone { "is not there any more" } else { "cannot be seen now" };
            out.say(step, "manual", format!("the job {:?} is for a folder that {why}; if it is not needed, remove it in {}", j.name, a.title));
        }
    }
}

/// The steps for the daily job of a connection, from what was chosen before to
/// what is wanted now, and what is noted until they are done: the record says
/// only what is so. `chosen`: the option `--nightly` of this run; "off" is
/// also about a job nobody noted.
fn daily(
    ws: &Workspace,
    cfg: &Config,
    host: &Host,
    a: &Adapter,
    before: Option<&Connection>,
    c: &Connection,
    chosen: Option<&str>,
) -> Result<(Plan, Option<Nightly>), String> {
    let mut out = Plan::default();
    let step = format!("{} {} nightly", c.client, c.target);
    let off = chosen == Some("off");
    let (was, want) = (before.and_then(|b| b.nightly.as_ref()), c.nightly.as_ref());
    let noted = was.and_then(|w| w.id.as_deref());
    let looked = jobs(host, a, &ws.root, noted).and_then(|all| {
        let target = if all.is_empty() { None } else { target_id(host, a, c)? };
        if target.is_none() && !all.is_empty() && !off {
            return Err(format!("{} has no {} {:?} any more", a.title, a.target, c.target));
        }
        Ok((all, target))
    });
    let (all, target) = match looked {
        Ok(x) => x,
        Err(e) => {
            if off || was.or(want).is_some() {
                out.say(step, "failed", format!("the jobs cannot be looked at, so nothing about them is changed: {}", shown_text(cfg, &e)));
            }
            return Ok((out, was.or(want).cloned()));
        }
    };
    let mine = |j: &Job| target.is_some() && j.target == target;
    // the job of another connection of this folder is looked after there
    let others = record(&ws.root)?.map(|r| r.connections).unwrap_or_default();
    let theirs = |j: &Job| others.iter().any(|o| of(o) != of(c) && o.nightly.as_ref().is_some_and(|n| n.id.as_ref() == Some(&j.id)));
    let (here, away): (Vec<&Job>, Vec<&Job>) = all.iter().filter(|j| !theirs(j)).partition(|j| noted == Some(&j.id) || is_for(&ws.root, &j.name, &j.text));
    elsewhere(&mut out, a, c, "nightly", &away.into_iter().filter(|j| mine(j)).collect::<Vec<_>>(), want.is_some() && chosen.is_some());

    // which one it is: the one that was noted, else the only one it can be
    let made_before = was.is_some_and(|w| w.sha.is_some() && w.id.is_none());
    let can_be: Vec<&Job> = match here.iter().find(|j| noted == Some(&j.id)) {
        Some(j) => vec![*j],
        None => here.iter().copied().filter(|j| made_before || mine(j)).collect(),
    };
    let names = |all: &[&Job]| all.iter().map(|j| format!("{:?} (id {})", j.name, j.id)).collect::<Vec<_>>().join(", ");
    if can_be.len() > 1 {
        let status = if want.is_some() {
            "manual"
        } else if off || was.is_some() {
            "failed"
        } else {
            "info"
        };
        let detail =
            format!("several jobs commit this folder: {}. None was changed; remove what is not needed in {}, then run this again", names(&can_be), a.title);
        out.say(step, status, detail);
        return Ok((out, was.cloned()));
    }
    let there = can_be.first().copied();
    let rest: Vec<&Job> = here.iter().copied().filter(|j| there.is_none_or(|t| t.id != j.id)).collect();
    if !rest.is_empty() && (off || was.or(want).is_some()) {
        let end = if there.is_none() && want.is_some() { "no second one is made" } else { "seogo leaves it alone" };
        let detail =
            format!("another job, not the one of this {}, commits this folder: {}; {end}. Remove what is not needed in {}", a.target, names(&rest), a.title);
        out.say(if there.is_none() && want.is_some() { step.clone() } else { format!("{step} besides") }, "manual", detail);
        if there.is_none() && want.is_some() {
            return Ok((out, was.cloned()));
        }
    }

    let folder = folder(&ws.root);
    // the text names the folder as it was written then, perhaps in other letters
    let ours = there.is_some_and(|j| {
        let named = folder_of_job(&j.text).filter(|f| section_id(Path::new(f)) == section_id(&ws.root));
        made_by_seogo(a, named.unwrap_or(&folder), was.and_then(|w| w.sha.as_deref()), &j.text)
    });
    let edited = |out: &mut Plan, j: &Job| {
        out.say(step.clone(), "manual", format!("the job {:?} was edited and stays as it is; change or remove it in {}", j.name, a.title));
        out.steps.last_mut().expect("just added").edited = true;
    };
    let act =
        |cmd: Vec<String>, id: Option<&Job>, want: Option<Nightly>| Act::Job(JobStep { c: c.clone(), cmd, id: id.map(|j| j.id.clone()), want, note: true });
    let Some(n) = want else {
        match there {
            None if was.is_some() => out.say(step, "ok", "the job is not there any more"),
            None => {}
            Some(j) if was.is_none() && !off => {
                out.say(step, "info", format!("the job {:?} is there, but not noted on this computer; `seogo setup --nightly off` removes it", j.name));
            }
            Some(j) if ours => {
                let cmd = job_command(&a.nightly.remove, &[("id", &j.id)]);
                let shown = json!({"commands": shown_job(&cmd, "")});
                out.would(step, format!("remove the job {:?}", j.name), shown, act(cmd, there, None));
                return Ok((out, was.cloned()));
            }
            Some(j) => edited(&mut out, j),
        }
        return Ok((out, None));
    };
    // two daily commits, whichever came first
    if let Some(why) = commits_already(ws, cfg)? {
        let detail = format!("{why}, and two daily commits get in each other's way: turn that off, or this one with `seogo setup --nightly off`");
        out.say(step, "manual", detail);
        return Ok((out, was.cloned()));
    }
    let text = job_text(&folder, texts(a, c), n.push)?;
    let made = Nightly { sha: Some(text_sha(&text)), id: there.map(|j| j.id.clone()), ..n.clone() };
    let what = if n.push { "commits, pushes every commit of this branch that is not on the remote yet (also those people made)" } else { "commits" };
    let does = format!("every day at {} it {what} and posts the summary in the main chat", n.at);
    let Some(j) = there else {
        let name = job_name(&ws.root);
        let cmd = job_command(&a.nightly.create, &[("name", &name), ("target", &c.target), ("time", &n.at), ("text", &text)]);
        let again =
            if was.is_some_and(|w| w.sha.is_some()) { ". (It was there before; if you removed it on purpose, choose `seogo setup --nightly off`)" } else { "" };
        let shown = json!({"does": text, "commands": shown_job(&cmd, &text), "at": n.at, "push": n.push});
        out.would(step, format!("make the job {name:?}: {does}{again}"), shown, act(cmd, None, Some(made)));
        return Ok((out, Some(Nightly { sha: None, id: None, ..n.clone() })));
    };
    let on_time = was.is_some_and(|w| w.at == n.at);
    if on_time && text_sha(&j.text) == text_sha(&text) {
        out.say(step, "ok", format!("the job {:?} is there", j.name));
        return Ok((out, Some(made)));
    }
    if ours {
        let mut cmd = job_command(&a.nightly.edit, &[("id", &j.id), ("text", &text)]);
        // the time stays the user's unless another one was chosen
        if !on_time {
            cmd.extend(job_command(&a.nightly.retime, &[("time", &n.at)]));
        }
        let shown = json!({"does": text, "commands": shown_job(&cmd, &text), "at": n.at, "push": n.push});
        out.would(step, format!("change the job {:?}: {does}", j.name), shown, act(cmd, there, Some(made)));
    } else {
        edited(&mut out, j);
    }
    Ok((out, was.cloned()))
}

/// Run the command of a job, look whether the list shows what it should, and note it.
fn carry_out_job(ws: &Workspace, host: &Host, s: &JobStep) -> Result<String, String> {
    let a = adapters().into_iter().find(|a| a.client == s.c.client).ok_or("no adapter")?;
    host.run(&s.cmd, TIMEOUT)?;
    let all = jobs(host, &a, &ws.root, s.id.as_deref()).map_err(|e| format!("cannot tell whether it is done: {e}"))?;
    let now = match (&s.want, &s.id) {
        (None, id) => {
            if let Some(j) = all.iter().find(|j| Some(&j.id) == id.as_ref()) {
                return Err(format!("{} still lists the job {:?}", a.title, j.name));
            }
            None
        }
        (Some(n), id) => {
            let name = job_name(&ws.root);
            let is = |j: &&Job| id.as_ref().map_or(j.name == name, |i| *i == j.id) && Some(text_sha(&j.text)) == n.sha;
            let j = all.iter().find(is).ok_or_else(|| format!("{} does not list the job as it should be now", a.title))?;
            Some(Nightly { id: Some(j.id.clone()), ..n.clone() })
        }
    };
    if s.note {
        let write = || {
            let mut r = record(&ws.root)?.ok_or("the choice of this computer is gone")?;
            r.connections.iter_mut().filter(|c| of(c) == of(&s.c)).for_each(|c| c.nightly = now.clone());
            write_record(&ws.root, &r)
        };
        write().map_err(|e| format!("done, but it could not be noted on this computer: {e}"))?;
    }
    Ok("done; the list shows it".into())
}

/// Take the connection back: the section, when nobody edited it, and the tools.
fn disconnect(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) {
    let step = |what: &str| format!("{} {} {what}", c.client, c.target);
    if !safe_target(&c.target) {
        out.say(step("tools"), "failed", format!("{}: {:?} cannot be a {}", util::display_path(&record_path(&ws.root)), c.target, a.target));
        return;
    }
    match daily(ws, cfg, host, a, Some(c), &Connection { nightly: None, ..c.clone() }, Some("off")) {
        Ok((jobs, _)) => out.steps.extend(jobs.steps),
        Err(e) => out.say(step("nightly"), "failed", e),
    }
    if let Err(e) = weekly::plan(out, ws, cfg, host, a, c, weekly::Wish::Away) {
        out.say(step("weekly"), "failed", e);
    }
    compact::plan(out, ws, cfg, host, a, c, compact::Wish::Away);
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

/// Chats of this folder are opened (or changed) by one seogo at a time: held from
/// the look at what is open to the last one. It also knows what was opened a moment
/// ago, because the list of the client may show a new chat late.
pub(crate) struct Chatting {
    _lock: crate::txn::Locked,
    noted: PathBuf,
}

/// How long a chat that was opened, and one that may have been, is not opened again (seconds).
const OPENED: i64 = 120;
const TRIED: i64 = 30;

impl Chatting {
    pub(crate) fn begin(root: &Path) -> Result<Chatting, String> {
        let dir = crate::txn::local_folder(root, &[], true)?;
        let lock = crate::txn::lock_file(&dir.join("chats.lock"), Duration::ZERO).map_err(|e| {
            if e.is(Kind::Locked) {
                "another seogo is opening chats of this folder now; when it is done, run the same command again: it leaves out what is open".into()
            } else {
                e.text
            }
        })?;
        Ok(Chatting { _lock: lock, noted: dir.join("chats-opened.json") })
    }

    /// {chat: {at, ok}}. Without the file, or with a broken one, the list of the client is all there is.
    fn all(&self) -> serde_json::Map<String, Value> {
        let mut all: serde_json::Map<String, Value> = std::fs::read(&self.noted).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        all.retain(|_, v| ago(v).is_some_and(|s| s < if v["ok"] == true { OPENED } else { TRIED }));
        all
    }

    /// How many seconds ago it was opened, and whether that is known to have worked.
    fn lately(&self, chat: &str) -> Option<(i64, bool)> {
        let all = self.all();
        let v = all.get(chat)?;
        Some((ago(v)?, v["ok"] == true))
    }

    fn note(&self, chat: &str, ok: bool) -> Result<(), String> {
        let mut all = self.all();
        all.insert(chat.into(), json!({"at": util::now_rfc3339(), "ok": ok}));
        util::replace_file(&self.noted, Value::Object(all).to_string().as_bytes())
    }
}

fn ago(v: &Value) -> Option<i64> {
    let s = util::now_secs() - v["at"].as_str().and_then(util::rfc3339_secs)?;
    // (a clock that was set back says nothing)
    (s >= 0).then_some(s)
}

/// Why the agent of a new chat could not prepare its room now. Nothing when that cannot be told.
fn not_ready(ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Option<String> {
    use crate::setup::ServerIs;
    let why = match tools(cfg, host, a, c).ok()? {
        Registered::No => format!("{} {} does not have the tools of this folder", a.title, c.target),
        Registered::Other => format!("the tools of {} {} have another address than this server", a.title, c.target),
        Registered::Yes => match host.server_is(ws).ok()? {
            ServerIs::On => return None,
            ServerIs::Reading => return Some("the server of this folder is starting and does not answer yet; wait until `seogo status` says that it does, or the agent of a new chat cannot prepare its room".into()),
            // `seogo setup --apply` would not start it
            ServerIs::Off if !crate::setup::load(&ws.root).ok()?.is_some_and(|s| s.server.autostart) => {
                return Some(format!("{START_FIRST} and this folder does not start it at login (`autostart` in .seogo/setup.toml), so the agent of a new chat could not prepare its room"));
            }
            ServerIs::Off => "the server of this folder does not run".to_string(),
        },
    };
    Some(format!("first run `seogo setup --apply`: {why}, so the agent of a new chat could not prepare its room"))
}

pub(crate) struct Chat {
    pub title: String,
    pub main: bool,
    /// Empty when the client does not say it.
    pub id: String,
    /// The one this command runs in.
    this: bool,
    /// The title without the name of the target that opened it: a client may write
    /// "<name>: <title>" when one target opens a chat of another.
    short: Option<String>,
}

impl Chat {
    /// The title to look for a room with. One that names a room as it is counts as it is: a room
    /// may have a colon in its name. So does one that names several, which leaves it open.
    pub(crate) fn called(&self, cfg: &Config, g: &crate::graph::Graph) -> &str {
        self.short.as_deref().filter(|_| !names_a_room(cfg, g, &self.title)).unwrap_or(&self.title)
    }

    /// The room it belongs to by its title.
    pub(crate) fn room(&self, cfg: &Config, g: &crate::graph::Graph) -> Option<String> {
        room_of(cfg, g, self.called(cfg, g))
    }
}

/// `title` after "<name>: ", when one of `names` stands there.
fn after_a_name(title: &str, names: &[String]) -> Option<String> {
    let rest = |n: &String| title.strip_prefix(n.as_str())?.strip_prefix(": ").map(str::trim).filter(|r| !r.is_empty());
    names.iter().filter_map(rest).min_by_key(|r| r.len()).map(str::to_string)
}

/// The open chats of a target, without those no person opened.
pub(crate) fn chats(host: &Host, a: &Adapter, c: &Connection) -> Result<Vec<Chat>, String> {
    let skip = util::regex(&a.chats.skip).map_err(|e| e.to_string())?;
    let needs = [(a.chats.name.as_str(), Need::Text), (a.chats.main.as_str(), Need::Flag), (a.chats.closed.as_str(), Need::Flag)];
    let all = list(host, &a.chats.command, &a.chats.at, &needs, &c.target)?;
    let open: Vec<&Value> = all.iter().filter(|x| x[&a.chats.closed] != true).collect();
    // (without an answer no title is taken apart)
    let colon = open.iter().any(|x| x[&a.chats.main] != true && util::value_str(&x[&a.chats.name]).contains(": "));
    let targets = if colon { all_targets(a, host).unwrap_or_default() } else { Vec::new() };
    let names: Vec<String> = targets.iter().map(|t| util::value_str(&t[&a.targets.name])).collect();
    let of = |x: &Value| Chat {
        title: util::value_str(&x[&a.chats.name]),
        short: after_a_name(&util::value_str(&x[&a.chats.name]), &names),
        main: x[&a.chats.main] == true,
        id: util::value_str(&x[&a.chats.id]),
        this: x[&a.chats.this] == true,
    };
    Ok(open.into_iter().map(of).filter(|x| x.main || !skip.is_match(&x.title)).collect())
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
pub(crate) fn room_of(cfg: &Config, g: &crate::graph::Graph, title: &str) -> Option<String> {
    let types: Vec<String> = persona::bundles(cfg).iter().map(|b| b.target.clone()).collect();
    crate::bundle::resolve_former(g, title, &types).map(|i| g.nodes[i].id.clone())
}

/// Whether this is a name of a room, or of several.
fn names_a_room(cfg: &Config, g: &crate::graph::Graph, title: &str) -> bool {
    let types: Vec<String> = persona::bundles(cfg).iter().map(|b| b.target.clone()).collect();
    !matches!(g.lookup_exact(title, &types), crate::graph::Lookup::Missing) || !g.formerly(title, &types).is_empty()
}

/// Other rooms that had this title as their name before: the chat may still be theirs.
pub(crate) fn rooms_before(cfg: &Config, g: &crate::graph::Graph, title: &str) -> Vec<String> {
    let types: Vec<String> = persona::bundles(cfg).iter().map(|b| b.target.clone()).collect();
    let now = room_of(cfg, g, title);
    g.formerly(title, &types).into_iter().map(|i| g.nodes[i].id.clone()).filter(|id| now.as_ref().is_some_and(|n| n != id)).collect()
}

/// The chat of a room among the open ones.
enum Found {
    Open(String),
    /// It belongs to no room, and its title is nearly the name of this one.
    Near(String),
    None,
}

fn look(cfg: &Config, g: &crate::graph::Graph, open: &[Chat], id: &str, title: &str) -> Found {
    let others: Vec<(&Chat, Option<String>)> = open.iter().filter(|x| !x.main).map(|x| (x, x.room(cfg, g))).collect();
    if let Some((x, _)) = others.iter().find(|(x, r)| x.title == title || r.as_deref() == Some(id)) {
        return Found::Open(x.title.clone());
    }
    match others.iter().find(|(x, r)| r.is_none() && alike(x.called(cfg, g), title)) {
        Some((x, _)) => Found::Near(x.title.clone()),
        None => Found::None,
    }
}

fn chat_step(c: &Connection, title: &str) -> String {
    format!("{} {} chat {title}", c.client, c.target)
}

/// The rooms that can have a chat of their own, as (id, title): not the one of the main chat.
fn rooms_with_chats(cfg: &Config, g: &crate::graph::Graph, c: &Connection) -> Vec<(String, String)> {
    let all = persona::rooms(cfg, g).into_iter().map(|r| (util::value_str(&r["id"]), util::value_str(&r["label"])));
    let mut out: Vec<(String, String)> = all.filter(|(id, _)| c.home_room.as_ref() != Some(id)).collect();
    // by number, whatever the order of the log is
    out.sort();
    out
}

/// The chats that `ask` wants, after a look at those that are open.
fn open_asked(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, ask: &Ask) -> Result<(), String> {
    match &ask.open_chat {
        _ if ask.tell_chats.is_some() && (ask.open_chats || ask.open_chat.is_some()) => Err("--tell-chats goes with no other option about chats".into()),
        Some(_) if ask.open_chats => Err("--open-chats opens a chat for every room without one; leave out --open-chat".into()),
        Some(room) => open_chat(out, ws, cfg, host, a, c, room),
        None if ask.open_chats => open_chats(out, ws, cfg, host, a, c),
        None => ask.tell_chats.as_ref().map_or(Ok(()), |id| tell_chats(out, ws, cfg, host, a, c, id)),
    }
}

/// Open a chat for a room, unless there is one. The title comes from the room.
fn open_chat(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, room: &str) -> Result<(), String> {
    let Home::Room(id) = home_room(ws, cfg, Some(room))? else { return Err(format!("no open room {room:?}")) };
    out.room = Some(id.clone());
    let s = ws.snapshot()?;
    let rooms = persona::rooms(cfg, &s.graph);
    let title = rooms.iter().find(|r| r["id"] == id.as_str()).map(|r| util::value_str(&r["label"])).unwrap_or_default();
    plain_value("room", &title, MAX_NAME)?;
    let step = chat_step(c, &title);
    if c.home_room.as_ref() == Some(&id) {
        out.say(step, "ok", "this is the room of the main chat");
        return Ok(());
    }
    match chats(host, a, c).map(|open| look(cfg, &s.graph, &open, &id, &title)) {
        Err(e) => out.say(step, "failed", shown_text(cfg, &e)),
        Ok(Found::Open(t)) => out.say(step, "ok", format!("the chat {t:?} of this room is open")),
        Ok(Found::Near(t)) => say_near(out, step, &t, &title),
        Ok(Found::None) => opening(out, a, c, &id, &title),
    }
    Ok(())
}

fn say_near(out: &mut Plan, step: String, chat: &str, title: &str) {
    out.say(step, "manual", format!("a chat {chat:?} is open; if it is meant for this room, give it the title {title:?}. Nothing was opened"));
}

/// The step that opens a chat. A server makes the same one without asking the
/// client ([`chat_for`]), so nothing in it may depend on what the client says.
fn opening(out: &mut Plan, a: &Adapter, c: &Connection, id: &str, title: &str) {
    let hello = fill(texts(a, c).hello, &[("room", title)]);
    let put = |x: &String| x.replace("{target}", &c.target).replace("{title}", title).replace("{hello}", hello.trim());
    let cmd: Vec<String> = a.chats.open.iter().map(put).collect();
    let detail = format!("open a chat with this title; its agent answers once. Closing it is done in {}", a.title);
    let shown = json!({"room": id, "commands": [cmd.join(" ")]});
    out.would(chat_step(c, title), detail, shown, Act::Open(Opening { c: c.clone(), room: id.into(), title: title.into(), cmd }));
}

/// A chat for every room without one, one after another.
fn open_chats(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Result<(), String> {
    let step = format!("{} {} chats", c.client, c.target);
    let open = match chats(host, a, c) {
        Ok(o) => o,
        Err(e) => {
            out.say(step, "failed", shown_text(cfg, &e));
            return Ok(());
        }
    };
    let s = ws.snapshot()?;
    let mut each = Plan::default();
    let mut n = 0;
    for (id, title) in rooms_with_chats(cfg, &s.graph, c) {
        match look(cfg, &s.graph, &open, &id, &title) {
            Found::Open(_) => {}
            Found::Near(t) => say_near(&mut each, chat_step(c, &title), &t, &title),
            Found::None => match plain_value("room", &title, MAX_NAME) {
                Err(e) => each.say(chat_step(c, &id), "manual", format!("{e}. Nothing was opened")),
                Ok(()) => {
                    n += 1;
                    opening(&mut each, a, c, &id, &title);
                }
            },
        }
    }
    match (n, each.steps.is_empty()) {
        (0, true) => out.say(step, "ok", "every room has a chat"),
        (0, false) => out.say(step, "info", "no chat to open"),
        _ => out.say(
            step,
            "info",
            format!(
                "{n} room(s) without a chat. They are opened one after another, and in each the agent answers once: that is the usage of {n} answer(s). seogo does not close chats; that is done in {}",
                a.title
            ),
        ),
    }
    out.steps.extend(each.steps);
    Ok(())
}

/// After a new connection: how many rooms have no chat yet. Nothing is opened.
fn rooms_wait(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection) -> Result<(), String> {
    let s = ws.snapshot()?;
    let rooms = rooms_with_chats(cfg, &s.graph, c);
    // (that the client does not answer is said by the tools)
    let Some(open) = (!rooms.is_empty()).then(|| chats(host, a, c).ok()).flatten() else { return Ok(()) };
    let n = rooms.iter().filter(|(id, title)| matches!(look(cfg, &s.graph, &open, id, title), Found::None)).count();
    if n > 0 {
        out.say(format!("{} {} chats", c.client, c.target), "info", waiting(n));
        out.steps.last_mut().expect("just added").shown["rooms_without_chat"] = json!(n);
    }
    Ok(())
}

fn waiting(n: usize) -> String {
    format!("{n} room(s) without a chat; `seogo setup --open-chats` shows them, and `--apply` with it opens them after a yes")
}

/// For the answer to a new room: the command that opens its chat, with the code
/// of a plan that holds this chat and nothing else. Asks no program. None when
/// no agent program is connected on this PC, or `id` is no room.
pub fn chat_for(ws: &Workspace, id: &str) -> Option<String> {
    let connections = record(&ws.root).ok()??.connections;
    let c = connections.first()?;
    let a = adapters().into_iter().find(|a| a.client == c.client)?;
    let s = ws.snapshot().ok()?;
    let (_, title) = rooms_with_chats(&s.cfg, &s.graph, c).into_iter().find(|(r, _)| r == id)?;
    plain_value("room", &title, MAX_NAME).ok()?;
    let room = for_command(id, &title)?;
    let mut plan = Plan::default();
    opening(&mut plan, &a, c, id, &title);
    let code = crate::setup::plan_code(&ws.root, plan.steps.iter().map(|s| &s.shown))?;
    let connect = (connections.len() > 1).then(|| format!("{}={}", c.client, c.target));
    let options = Ask { connect, open_chat: Some(room), ..Ask::default() }.options();
    Some(format!(
        "`seogo setup --apply{options} --plan {code}` opens the chat of this room ({title}) in {}, where its agent answers once. Run it when the people of the room are in it and the user has agreed to the chat too, else ask first; where you cannot run commands, show it to the user",
        a.title
    ))
}

// ------------------------------------------------------------------ chats that know an old name

/// For each change of a name and connection: the chats that were not told yet.
const TOLD: &str = "told.json";
/// How many days after a change of a name its chats are spoken of (seconds).
const TELL_FOR: i64 = 30 * 86_400;

fn told_key(c: &Connection, id: &str) -> String {
    format!("{id} {} {}", c.client, c.target)
}

fn told_all(root: &Path) -> serde_json::Map<String, Value> {
    std::fs::read(crate::txn::local_dir(root).join(TOLD)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

/// The chats that are left; None: nobody was told yet.
fn told(root: &Path, c: &Connection, id: &str) -> Option<Vec<String>> {
    let all = told_all(root);
    let left = all.get(&told_key(c, id))?["left"].as_array()?;
    Some(left.iter().map(util::value_str).collect())
}

fn note_told(root: &Path, c: &Connection, id: &str, left: &[String]) -> Result<(), String> {
    let mut all = told_all(root);
    let old = |v: &Value| ago(v).is_some_and(|s| s > 3 * TELL_FOR);
    all.retain(|_, v| !old(v));
    all.insert(told_key(c, id), json!({"at": util::now_rfc3339(), "left": left}));
    util::replace_file(&crate::txn::local_folder(root, &[], true)?.join(TOLD), Value::Object(all).to_string().as_bytes())
}

/// A change of a name was made so long ago that nobody is told any more.
fn is_late(m: &crate::moves::Record) -> bool {
    util::rfc3339_secs(&m.at).is_none_or(|t| t <= util::now_secs() - TELL_FOR)
}

/// The change with this number and the others about the same ones that nobody was told of: a chat
/// hears once of all of them. The last is the one that counts.
fn together<'m>(root: &Path, all: &'m [std::sync::Arc<crate::moves::Record>], c: &Connection, id: &str) -> Vec<&'m crate::moves::Record> {
    let of = |m: &crate::moves::Record, n: &crate::moves::Record| m.nodes.iter().any(|x| n.nodes.contains(x));
    let Some(last) = all.iter().find(|m| m.id == id).and_then(|one| all.iter().rfind(|m| of(m, one))) else { return Vec::new() };
    let open = |m: &crate::moves::Record| (m.id == id || !is_late(m)) && told(root, c, &m.id).is_none_or(|l| !l.is_empty());
    all.iter().map(|m| &**m).filter(|m| m.id == last.id || of(m, last) && open(m)).collect()
}

/// What the open chats are told about changes of a name ([`together`]). It says nothing about the
/// chats that are open, as a server makes the same one without asking the client. None: no open
/// room has a name of it that is another one now.
fn telling(ws: &Workspace, cfg: &Config, a: &Adapter, c: &Connection, these: &[&crate::moves::Record]) -> Result<Option<Telling>, String> {
    let Some((last, before)) = these.split_last() else { return Ok(None) };
    let s = ws.snapshot()?;
    let has = |r: &String| these.iter().any(|m| m.rooms.contains(r));
    let mut rooms: Vec<String> = persona::rooms(cfg, &s.graph).iter().map(|r| util::value_str(&r["id"])).filter(has).collect();
    rooms.sort();
    let mut changed: Vec<(String, String)> = Vec::new();
    for n in these.iter().flat_map(|m| m.names(cfg, &s.graph)) {
        if !changed.contains(&n) {
            changed.push(n);
        }
    }
    if rooms.is_empty() || changed.is_empty() {
        return Ok(None);
    }
    // it goes to another agent: a name may not look like a command, and what is in the
    // marks is a name and no sentence, whatever it says (no name has such marks)
    changed.iter().flat_map(|(old, new)| [old, new]).try_for_each(|n| plain_value("name", n, MAX_NAME))?;
    let one = |(old, new): &(String, String)| format!("\u{201C}{old}\u{201D} \u{2192} \u{201C}{new}\u{201D}");
    let names = changed.iter().map(one).collect::<Vec<_>>().join(", ");
    let text = fill(texts(a, c).renamed, &[("names", &names), ("room", "{room}")]);
    let put = |x: &String| x.replace("{target}", &c.target).replace("{title}", &names).replace("{text}", text.trim());
    let before = before.iter().map(|m| m.id.clone()).collect();
    let room =
        |m: &crate::moves::Record, w: &crate::names::Word| m.nodes.get(w.who)?.split_once(':').map(|(_, id)| id.to_string()).filter(|id| rooms.contains(id));
    let old_titles = these.iter().flat_map(|m| m.words.iter().filter_map(move |w| Some((w.old.clone(), room(m, w)?)))).collect();
    Ok(Some(Telling { c: c.clone(), id: last.id.clone(), before, rooms, old_titles, cmd: a.chats.tell.iter().map(put).collect() }))
}

/// The step that tells them.
fn telling_step(out: &mut Plan, a: &Adapter, c: &Connection, t: Telling) {
    let detail = format!("tell the open chats of {} room(s) that a name changed; in each the agent prepares the room again and answers once", t.rooms.len());
    let shown = json!({"change": t.id, "rooms": t.rooms, "commands": [t.cmd.join(" ")]});
    out.would(tell_step(a, c), detail, shown, Act::Tell(t));
}

fn tell_step(a: &Adapter, c: &Connection) -> String {
    format!("{} {} chats with an old name", a.client, c.target)
}

/// The chats that have to hear of it: those left the last time, or else all of these rooms.
fn to_be_told<'a>(cfg: &Config, g: &crate::graph::Graph, open: &'a [Chat], t: &Telling, left: Option<&Vec<String>>) -> Vec<&'a Chat> {
    let room = |x: &Chat| if x.main { t.c.home_room.clone() } else { x.room(cfg, g) };
    let wants = |x: &&Chat| left.map_or_else(|| room(x).is_some_and(|r| t.rooms.contains(&r)), |l| l.contains(&x.id));
    open.iter().filter(wants).collect()
}

fn tell_chats(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, id: &str) -> Result<(), String> {
    let all = crate::moves::all(&ws.root);
    let these = together(&ws.root, &all, c, id);
    let last = these.last().ok_or_else(|| format!("no change of a name has the number {id:?} here; `id` in the answer of node_rename is it"))?;
    let step = tell_step(a, c);
    let left = told(&ws.root, c, &last.id);
    let Some(t) = telling(ws, cfg, a, c, &these)? else {
        out.say(step, "ok", "no open room has an old name of this change");
        return Ok(());
    };
    if left.as_ref().is_some_and(Vec::is_empty) {
        out.say(step, "ok", "the open chats were told");
        return Ok(());
    }
    match chats(host, a, c) {
        Err(e) => out.say(step, "failed", shown_text(cfg, &e)),
        Ok(open) => {
            let these = to_be_told(cfg, &ws.snapshot()?.graph, &open, &t, left.as_ref());
            let titles: Vec<String> = these.iter().map(|x| format!("{:?}", x.title)).collect();
            let what = if titles.is_empty() { String::new() } else { format!(": {}. Each agent answers once, and that is usage", titles.join(", ")) };
            out.say(format!("{step}, now"), "info", format!("{} open chat(s) to tell{what}", titles.len()));
            telling_step(out, a, c, t);
        }
    }
    Ok(())
}

/// Tell them one by one. Whoever could not be told is noted, and the same command goes on with those.
/// The caller has [`Chatting`].
fn tell(ws: &Workspace, cfg: &Config, host: &Host, t: &Telling) -> Result<String, String> {
    let root = &ws.root;
    let a = adapters().into_iter().find(|a| a.client == t.c.client).ok_or("no adapter")?;
    let before = told(root, &t.c, &t.id);
    let open = chats(host, &a, &t.c)?;
    let these = to_be_told(cfg, &ws.snapshot()?.graph, &open, t, before.as_ref());
    if these.iter().any(|x| x.id.is_empty()) {
        return Err(format!("{} does not say the number of a chat, so nobody can be told; ask in each chat to prepare the room again", a.title));
    }
    let (own, others): (Vec<&Chat>, Vec<&Chat>) = these.into_iter().partition(|x| x.this);
    let mut left: Vec<String> = others.iter().map(|x| x.id.clone()).collect();
    note_told(root, &t.c, &t.id, &left)?;
    // (whoever is left hears of all of them with this one)
    t.before.iter().try_for_each(|id| note_told(root, &t.c, id, &[]))?;
    let graph = &ws.snapshot()?.graph;
    let mut failed = Vec::new();
    for x in &others {
        // (a title may be the old name of one room and the new one of another: then both
        // numbers, and the chat knows which one it is)
        let mut of: Vec<String> = if x.main { t.c.home_room.iter().cloned().collect() } else { x.room(cfg, graph).into_iter().collect() };
        of.extend(
            t.old_titles
                .iter()
                .filter(|(title, id)| !x.main && title == x.called(cfg, graph) && !of.contains(id))
                .map(|(_, id)| id.clone())
                .collect::<Vec<_>>(),
        );
        of.sort();
        let room = if of.is_empty() { t.rooms.join(" / ") } else { of.join(" / ") };
        let cmd: Vec<String> = t.cmd.iter().map(|w| w.replace("{chat}", &x.id).replace("{room}", &room)).collect();
        match host.run(&cmd, TIMEOUT) {
            Ok(_) => {
                left.retain(|i| *i != x.id);
                note_told(root, &t.c, &t.id, &left)?;
            }
            Err(e) => failed.push(format!("{:?} ({e})", x.title)),
        }
    }
    let mut said = format!("{} chat(s) told", others.len() - failed.len());
    if !own.is_empty() {
        said += "; this chat is one of them and cannot be told: prepare its room again with context_bundle, now";
    }
    match failed.is_empty() {
        true => Ok(said),
        false => Err(format!("{said}; not told: {}. The same command again tells only those", failed.join(", "))),
    }
}

/// The name of the program that `seogo setup --tell-chats` would go to.
pub(crate) fn told_in(root: &Path) -> Option<String> {
    let c = record(root).ok()??.connections.into_iter().next()?;
    adapters().into_iter().find(|a| a.client == c.client).map(|a| a.title)
}

/// The commands that tell the chats of this PC about changes of a name nobody told them yet, and
/// the rooms of those. With `only`: about that one. Asks no program.
pub(crate) fn to_tell(ws: &Workspace, only: Option<&str>) -> Option<(Vec<String>, BTreeSet<String>)> {
    let connections = record(&ws.root).ok()??.connections;
    if connections.is_empty() {
        return None;
    }
    let cfg = ws.config().ok()?;
    let (mut commands, mut rooms) = (Vec::new(), BTreeSet::new());
    let all = crate::moves::all(&ws.root);
    let mut done: BTreeSet<(String, usize)> = BTreeSet::new();
    for one in all.iter().filter(|m| only.map_or_else(|| !is_late(m), |id| m.id == id)) {
        for (n, c) in connections.iter().enumerate() {
            let these = together(&ws.root, &all, c, &one.id);
            let Some(m) = these.last().filter(|m| done.insert((m.id.clone(), n))) else { continue };
            let Some(a) = adapters().into_iter().find(|a| a.client == c.client) else { continue };
            if told(&ws.root, c, &m.id).is_some_and(|l| l.is_empty()) {
                continue;
            }
            let Ok(Some(t)) = telling(ws, &cfg, &a, c, &these) else { continue };
            rooms.extend(t.rooms.clone());
            let mut plan = Plan::default();
            telling_step(&mut plan, &a, c, t);
            let Some(code) = crate::setup::plan_code(&ws.root, plan.steps.iter().map(|s| &s.shown)) else { continue };
            let connect = (connections.len() > 1).then(|| format!("{}={}", c.client, c.target));
            let options = Ask { connect, tell_chats: Some(m.id.clone()), ..Ask::default() }.options();
            commands.push(format!("`seogo setup --apply{options} --plan {code}`"));
        }
    }
    (!commands.is_empty()).then_some((commands, rooms))
}

/// The same as a sentence for a person or an agent.
pub(crate) fn tell_note(ws: &Workspace, only: Option<&str>) -> Option<String> {
    let (commands, rooms) = to_tell(ws, only)?;
    Some(format!(
        "{} tells the open chats of {} room(s) in {} that a name changed; in each the agent prepares the room again and answers once. Run it when the user said yes to that, else ask first; where you cannot run commands, show it to the user. When this chat is one of these rooms, prepare it again too",
        commands.join(" and then "),
        rooms.len(),
        told_in(&ws.root).unwrap_or_default()
    ))
}

// ------------------------------------------------------------------ doctor

/// `seogo doctor` items about the connections of this PC. Runs only the
/// commands of the adapter that list something.
pub fn doctor_items(ws: &Workspace, cfg: &Config, host: &Host) -> Vec<Value> {
    let item = |name: String, status: &str, detail: String| {
        let of = |end: &str| name.ends_with(&format!(" {end}"));
        let code = match () {
            _ if of("tools") => "connection_tools",
            _ if of("compaction") => "connection_compaction",
            _ if of("nightly") || of("besides") || name.contains(" nightly of ") => "connection_nightly",
            _ if name == "connections" => "connections",
            _ if name.starts_with("connect ") => "no_connection",
            _ => "connection",
        };
        json!({"check": name, "code": code, "status": status, "detail": detail})
    };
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
        let steps = daily(ws, cfg, host, a, Some(c), c, None).and_then(|(jobs, _)| connection(&mut plan, ws, cfg, host, a, c, jobs, compact::Wish::Keep));
        if let Err(e) = steps {
            items.push(item(format!("{} {}", c.client, c.target), "error", e));
            continue;
        }
        for s in plan.steps {
            let detail = util::value_str(&s.shown["detail"]);
            let name = util::value_str(&s.shown["step"]);
            items.push(match s.shown["status"].as_str() {
                Some(s @ ("ok" | "info")) => item(name, s, detail),
                // an upgrade alone writes nothing into the folder of a target
                Some("would") if name.ends_with(" compaction") => {
                    item(name, "info", "the hooks for long conversations are not there yet, or not as this seogo makes them: `seogo setup --apply` shows them and puts them in, `seogo setup --apply --compact-hook off` keeps them out".into())
                }
                Some("would") => item(name, "warn", format!("not as chosen; `seogo setup` shows what it would do: {detail}")),
                Some("manual") if s.edited => item(name, "info", detail),
                Some("failed") if name.ends_with(" tools") || name.ends_with(" nightly") => item(name, "info", format!("cannot tell: {detail}")),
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

/// The daily job that `.seogo/setup.toml` makes with a command of a client
/// (`argv`), when the client has one of that name that does something else:
/// setup.toml is older than the job, or somebody edited it. Both stay as they are.
pub(crate) fn job_of_settings(argv: &[String], host: &Host) -> Option<Value> {
    let program = Path::new(argv.first()?).file_stem()?.to_string_lossy().to_string();
    let a = adapters().into_iter().find(|a| (program == a.client || program == a.nightly.create[0]) && argv.get(1..3) == a.nightly.create.get(1..3))?;
    let n = &a.nightly;
    let given = |what: &str| {
        let option = &n.create[n.create.iter().position(|x| x == what)? - 1];
        argv.get(argv.iter().position(|x| x == option)? + 1)
    };
    let (name, text) = (given("{name}")?, given("{text}")?);
    // that the client does not answer is said by the connection
    let all = list(host, &n.command, &n.at, &[(n.name.as_str(), Need::Name), (n.text.as_str(), Need::Text)], "").ok()?;
    let j = all.iter().find(|j| j[&n.name] == name.as_str())?;
    // a path may be written with the other slash
    let sha = |t: &str| text_sha(&t.replace('\\', "/"));
    (sha(&util::value_str(&j[&n.text])) != sha(text)).then(|| {
        let detail = format!(
            "the job {name:?} of {} does not do what .seogo/setup.toml says: the settings are older, or somebody edited the job. Both were left as they are, and a new computer gets the one of the settings. Put the text that is right into the other one",
            a.title
        );
        json!({"check": "schedule text", "code": "schedule_text", "status": "warn", "detail": detail})
    })
}

/// Titles that look like the name of a room but are not, and rooms without a chat.
fn chat_items(ws: &Workspace, cfg: &Config, c: &Connection, chats: &[Chat], items: &mut Vec<Value>) {
    let Ok(s) = ws.snapshot() else { return };
    let rooms = persona::rooms(cfg, &s.graph);
    let check = format!("{} {} chats", c.client, c.target);
    let mut found: std::collections::BTreeSet<String> = c.home_room.iter().cloned().collect();
    let (mut wrong, mut none) = (Vec::new(), 0);
    for x in chats.iter().filter(|x| !x.main) {
        if let Some(id) = x.room(cfg, &s.graph) {
            found.insert(id);
        } else if let Some(r) = rooms.iter().find(|r| alike(x.called(cfg, &s.graph), &util::value_str(&r["label"]))) {
            wrong.push(format!("{:?} is not the name of the room {:?}", x.title, util::value_str(&r["label"])));
            found.insert(util::value_str(&r["id"]));
        } else {
            none += 1;
        }
    }
    if !wrong.is_empty() {
        items.push(json!({"check": check, "code": "connection_chats", "status": "warn", "detail": format!("{}; give the chat the name of the room", wrong.join("; "))}));
    }
    let without: Vec<String> = rooms.iter().filter(|r| !found.contains(&util::value_str(&r["id"]))).map(|r| util::value_str(&r["label"])).collect();
    let mut say = Vec::new();
    if !without.is_empty() {
        let detail =
            format!("rooms without a chat (`seogo setup --open-chat \"<room>\"` opens one, `seogo setup --open-chats` all of them): {}", without.join(", "));
        items.push(json!({"check": check, "code": "rooms_without_chat", "status": "info", "count": without.len(), "detail": detail}));
    }
    if none > 0 {
        say.push(format!("{none} open chat(s) belong to no room and prepare as the room of the main chat"));
    }
    if !say.is_empty() {
        items.push(json!({"check": check, "code": "connection_chats", "status": "info", "detail": say.join("; ")}));
    } else if wrong.is_empty() && without.is_empty() {
        items.push(json!({"check": check, "code": "connection_chats", "status": "ok", "detail": "every room has a chat, and every chat a room"}));
    }
}

// ------------------------------------------------------------------ the instructions file

/// The instructions of a target: a plain file with one name, in folders that
/// are no links, so nothing else is read or replaced through it.
fn read_instructions(home: &Path, path: &Path) -> Result<String, String> {
    read_plain(home, path)?.ok_or_else(|| format!("{} is not there; write what it is for in the client first", util::display_path(path)))
}

/// Such a file, or None when it or a folder of it is not there.
fn read_plain(home: &Path, path: &Path) -> Result<Option<String>, String> {
    use std::io::Read as _;
    let shown = util::display_path(path);
    let below: Vec<&Path> = path.ancestors().take_while(|p| *p != home).collect();
    // (from the outside: a link counts also when the file behind it is not there)
    for p in below.into_iter().rev() {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_symlink() => return Err(format!("{} is a link; seogo writes nothing through links here", util::display_path(p))),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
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
    String::from_utf8(b).map(Some).map_err(|_| format!("{shown}: not UTF-8 text"))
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
pub fn questions(
    ws: &Workspace,
    cfg: &Config,
    host: &Host,
    lang: Option<&str>,
    ask: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<Option<Ask>, String> {
    if record(&ws.root)?.is_some() {
        return Ok(None);
    }
    let say = |name: &str, values: &[(&str, String)]| sentence(lang, &format!("setup.{name}"), values).trim().to_string();
    let wrong = |answer: &str, n: usize| say("not_there", &[("answer", answer.to_string()), ("n", n.to_string())]);
    let choose = |title: &str, lines: Vec<String>, usual: Option<usize>, ask: &mut dyn FnMut(&str) -> Result<String, String>| {
        choose(title, lines, usual, &say("number", &[]), &wrong, ask)
    };
    for a in adapters().iter().filter(|a| is_here(host, a)) {
        let target = crate::setup_text::of_client(lang, &format!("target_{}", a.target), &a.target);
        let names = loop {
            match targets(a, host) {
                Ok(n) if n.is_empty() => {
                    let make = crate::setup_text::of_client(lang, &format!("make_{}", a.client), &a.make);
                    let answer = ask(&format!("{} ", say("no_target", &[("client", a.title.clone()), ("target", target.clone()), ("make", make)])))?;
                    // without a line the input is over, and nobody makes one
                    if answer.is_empty() || matches!(answer.trim(), "n" | "N" | "no" | "later") {
                        break None;
                    }
                }
                Ok(n) => break Some(n),
                Err(_) => break None,
            }
        };
        let Some(names) = names else { continue };
        let title = say("which", &[("client", a.title.clone()), ("target", target)]);
        let none = say("which_none", &[]);
        let Some(i) = choose(&title, names.iter().cloned().chain([none]).collect(), None, ask)? else { continue };
        let Some(target) = names.get(i) else {
            return Ok(Some(Ask { connect: Some("none".into()), ..Ask::default() }));
        };
        let home_room = match home_room(ws, cfg, None)? {
            Home::Choose(rooms) => {
                let labels: Vec<String> = rooms.iter().map(|r| util::value_str(&r["label"])).collect();
                match choose(&say("main_room", &[("usual", labels[0].clone())]), labels, Some(0), ask)? {
                    Some(i) => Some(util::value_str(&rooms[i]["id"])),
                    None => return Ok(None),
                }
            }
            _ => None,
        };
        let langs: Vec<&str> = languages().collect();
        // the bot was chosen: Enter here must not lose it
        let here = language_here(ws);
        let usual = langs.iter().position(|l| *l == here).unwrap_or(0);
        let title = say("instructions", &[("usual", langs[usual].into())]);
        let Some(i) = choose(&title, langs.iter().map(|l| l.to_string()).collect(), Some(usual), ask)? else { return Ok(None) };
        let mut nightly = None;
        if commits_already(ws, cfg)?.is_none() {
            let jobs = ["commit", "push", "off"];
            let lines = jobs.iter().map(|j| say(&format!("nightly_{j}"), &[])).collect();
            let title = say("nightly", &[("at", NIGHTLY_AT.into())]);
            nightly = choose(&title, lines, None, ask)?.map(|i| jobs[i]).filter(|j| *j != "off").map(String::from);
        }
        return Ok(Some(Ask { connect: Some(format!("{}={target}", a.client)), home_room, lang: Some(langs[i].into()), nightly, ..Ask::default() }));
    }
    Ok(None)
}

/// What a person does next, after `seogo setup`.
pub fn next(ws: &Workspace, lang: Option<&str>) -> String {
    next_as(ws, lang, "new_chat")
}

fn next_as(ws: &Workspace, lang: Option<&str>, name: &str) -> String {
    let made = record(&ws.root).ok().flatten().and_then(|r| r.connections.into_iter().next());
    let known = made.and_then(|c| adapters().iter().find(|a| a.client == c.client).map(|a| (a.title.clone(), c.target)));
    match known {
        Some((client, target)) => crate::setup_text::init(lang, name, &[("client", client), ("target", target)]),
        None => crate::setup_text::init(lang, "connect_one", &[]),
    }
}

/// Instead of [`next`] when the tools of a target wait for the server (`done`: the answer of
/// `seogo setup --apply`): a chat now would have none. Not when it is still a plan (`would`): a
/// person who said no is told nothing more.
pub fn server_first(ws: &Workspace, done: &Value, lang: Option<&str>) -> Option<String> {
    let waits = |x: &Value| x["status"] == "manual" && x["step"].as_str().is_some_and(|s| s.ends_with(" tools"));
    let all = done["actions"].as_array()?;
    (all.iter().any(waits) && !all.iter().any(|x| x["status"] == "would"))
        .then(|| format!("{} {}", crate::setup_text::init(lang, "server_first", &[]), next_as(ws, lang, "new_chat_later")))
}

/// The place of the chosen line, by its number or its words. Enter takes the `usual` one, which the
/// title has to name; None without one, and when the input is over. `wrong` says that there is no
/// such line.
fn choose(
    title: &str,
    lines: Vec<String>,
    usual: Option<usize>,
    number: &str,
    wrong: &dyn Fn(&str, usize) -> String,
    ask: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<Option<usize>, String> {
    let list: String = lines.iter().enumerate().map(|(i, l)| format!("  {}) {l}\n", i + 1)).collect();
    let mut why = String::new();
    loop {
        let line = ask(&format!("{why}{title}\n{list}{number} "))?;
        let answer = line.trim();
        if answer.is_empty() {
            return Ok(usual.filter(|_| !line.is_empty()));
        }
        let by_number = answer.parse::<usize>().ok().filter(|n| (1..=lines.len()).contains(n)).map(|n| n - 1);
        if let Some(i) = by_number.or_else(|| lines.iter().position(|l| l.to_lowercase() == answer.to_lowercase())) {
            return Ok(Some(i));
        }
        why = format!("{}\n", wrong(answer, lines.len()));
    }
}
