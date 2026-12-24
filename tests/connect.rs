//! `seogo setup --connect`: the tools and the section of an agent program.
//! The program is played by [`Client`]; its folders are in a temp folder.
mod common;
use seogo::connect::{self, Ask, Host};
use seogo::server;
use seogo::setup::{Go, setup_connected};
use seogo::store::Workspace;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const SOUL: &str = "# Bot\n\nHelps the team.\n\n## Rules\n\n- Be kind.\n";

/// The first adapter, played: its targets, their tools and what was run.
struct Client {
    name: String,
    home: PathBuf,
    bots: Vec<String>,
    tools: RefCell<Vec<(String, String, String)>>,
    /// (title, main chat, closed)
    chats: RefCell<Vec<(String, bool, bool)>>,
    ran: RefCell<Vec<String>>,
    /// Commands with this word fail, and what they say.
    broken: RefCell<Option<(&'static str, &'static str)>>,
    /// A field that is missing in every entry of a list: (list, field).
    without: RefCell<Option<(&'static str, &'static str)>>,
    /// Says that it removed something and did not.
    lazy: RefCell<bool>,
    asked: RefCell<usize>,
}

impl Client {
    /// The answer with a list, as the program gives it.
    fn list(&self, name: &str, mut all: Vec<Value>) -> Result<String, String> {
        let mut key = name;
        if let Some((_, field)) = self.without.borrow().filter(|(list, _)| *list == name) {
            match field.split_once('.') {
                _ if field.is_empty() => key = "other",
                Some((a, b)) => all.iter_mut().for_each(|x| drop(x[a].as_object_mut().unwrap().remove(b).unwrap())),
                None => all.iter_mut().for_each(|x| drop(x.as_object_mut().unwrap().remove(field).unwrap())),
            }
        }
        Ok(json!({"ok": true, "result": {key: all}}).to_string())
    }

    fn answer(&self, argv: &[String]) -> Result<String, String> {
        *self.asked.borrow_mut() += 1;
        if let Some((_, says)) = self.broken.borrow().filter(|(word, _)| argv.iter().any(|a| a == word)) {
            return Err(says.into());
        }
        let after = |k: &str| argv.iter().skip_while(|a| *a != k).nth(1).cloned().unwrap_or_default();
        let has = |k: &str| argv.iter().any(|a| a == k);
        let bot = after("--bot");
        if has("list") {
            let bots: Vec<Value> = self.bots.iter().map(|b| json!({"name": b})).collect();
            return self.list("bots", bots);
        }
        if has("chats") {
            let chats: Vec<Value> = self.chats.borrow().iter().map(|c| json!({"title": c.0, "home": c.1, "closed": c.2})).collect();
            return self.list("chats", chats);
        }
        if has("send") {
            assert!(has("new") && after("--to").starts_with("bot:"), "{argv:?}");
            self.ran.borrow_mut().push(after("--body"));
            self.chats.borrow_mut().push((after("--subject"), false, false));
        } else if has("add") {
            let url = after("add");
            self.ran.borrow_mut().push("add".into());
            self.tools.borrow_mut().push((bot, after("--name"), url));
        } else if has("rm") {
            self.ran.borrow_mut().push("rm".into());
            self.tools.borrow_mut().retain(|(b, n, _)| *self.lazy.borrow() || *b != bot || *n != after("rm"));
        } else {
            if !self.bots.contains(&bot) {
                return Err("invalid_argument".into());
            }
            let own: Vec<Value> = self.tools.borrow().iter().filter(|t| t.0 == bot).map(|t| json!({"name": t.1, "detail": t.2})).collect();
            return self.list("own", own);
        }
        Ok("{}".into())
    }
}

struct Fx {
    dir: tempfile::TempDir,
    ws: Workspace,
    client: Client,
}

impl Fx {
    /// A new workspace with a first person and room, and bots with instructions.
    fn new(bots: &[&str]) -> Fx {
        common::isolate_state();
        let dir = tempfile::tempdir().unwrap();
        let (root, home) = (dir.path().join("ws"), dir.path().join("home"));
        std::fs::create_dir_all(&root).unwrap();
        let some = |s: &str| Some(s.to_string());
        let o = server::InitOptions {
            preset: some("personas"),
            starter: some("yes"),
            lang: some("en"),
            access: some("full"),
            personal: some("ask"),
            port: some("47998"),
            ..Default::default()
        };
        server::init_options(&root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
        // no server and no task of the system
        std::fs::write(root.join(".seogo/setup.toml"), "schema_version = 1\n").unwrap();
        let config = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
        let token = dir.path().join("secret/token").to_string_lossy().replace('\\', "/");
        let config = config.replace("\n[server]\n", &format!("\n[server]\ntoken_file = \"{token}\"\n"));
        assert!(config.contains(&token), "{config}");
        std::fs::write(root.join("seogo.toml"), config).unwrap();
        let ws = Workspace::open(&root, None).unwrap();
        let name = connect::adapters()[0].client.clone();
        let client = Client {
            name,
            home,
            bots: bots.iter().map(|b| b.to_string()).collect(),
            tools: RefCell::default(),
            chats: RefCell::default(),
            ran: RefCell::default(),
            broken: RefCell::default(),
            without: RefCell::default(),
            lazy: RefCell::default(),
            asked: RefCell::default(),
        };
        let fx = Fx { dir, ws, client };
        for b in bots {
            fx.write(b, SOUL);
        }
        fx
    }

    fn file(&self, bot: &str) -> PathBuf {
        self.client.home.join(format!(".{}/bots/{bot}/SOUL.md", self.client.name))
    }

    fn write(&self, bot: &str, text: &str) {
        let p = self.file(bot);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, bot: &str) -> String {
        std::fs::read_to_string(self.file(bot)).unwrap()
    }

    fn setup(&self, go: Go, ask: &Ask) -> Result<Value, String> {
        let run = |argv: &[String], _| self.client.answer(argv);
        setup_connected(&self.ws, go, false, ask, &Host::new(self.client.home.clone(), &run))
    }

    fn ask(&self, bot: &str) -> Ask {
        Ask { connect: Some(format!("{}={bot}", self.client.name)), ..Ask::default() }
    }

    fn step(&self, v: &Value, end: &str) -> Value {
        let of = |a: &&Value| a["step"].as_str().is_some_and(|s| s.ends_with(end));
        v["actions"].as_array().unwrap().iter().find(of).unwrap_or_else(|| panic!("no {end} in {v}")).clone()
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("secret/token")).unwrap().trim().to_string()
    }

    fn connected(bot: &str) -> Fx {
        let fx = Fx::new(&[bot]);
        let done = fx.setup(Go::Apply, &fx.ask(bot)).unwrap();
        assert_eq!(done["ok"], true, "{done}");
        fx
    }
}

fn status(v: &Value) -> &str {
    v["status"].as_str().unwrap()
}

/// First the plan, which changes nothing, then exactly that plan.
#[test]
fn a_bot_gets_the_tools_and_one_section() {
    let fx = Fx::new(&["Helper"]);
    // nothing chosen yet: the bots are named, none is taken
    let v = fx.setup(Go::Plan, &Ask::default()).unwrap();
    let offer = fx.step(&v, &fx.client.name);
    assert_eq!((status(&offer), &offer["targets"]), ("choose", &json!(["Helper"])), "{v}");
    let v = fx.setup(Go::Apply, &Ask::default()).unwrap();
    assert_eq!((v["ok"].clone(), fx.read("Helper")), (json!(true), SOUL.to_string()), "{v}");

    let ask = fx.ask("Helper");
    let plan = fx.setup(Go::Plan, &ask).unwrap();
    let soul = fx.step(&plan, "SOUL.md");
    assert!(soul["diff"].as_str().unwrap().contains("context_bundle"), "{plan}");
    assert!(plan["next"].as_str().unwrap().contains(&format!("--connect \"{}=Helper\" --plan", fx.client.name)), "{plan}");
    assert!(fx.step(&plan, "connections")["detail"].as_str().unwrap().contains("trust"), "{plan}");
    assert!(fx.client.ran.borrow().is_empty() && fx.read("Helper") == SOUL && connect::record(&fx.ws.root).unwrap().is_none());

    let done = fx.setup(Go::Code(plan["plan"].as_str().unwrap()), &ask).unwrap();
    assert_eq!((&done["ok"], &done["applied"]), (&json!(true), &json!(true)), "{done}");
    let text = fx.read("Helper");
    let root = fx.ws.root.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string();
    // after what the bot is for, before its other rules, which stay
    let (before, after) = text.split_once("<!-- seogo:agents begin id=bot-").unwrap();
    assert_eq!(before, "# Bot\n\nHelps the team.\n\n");
    assert!(after.ends_with(" -->\n\n## Rules\n\n- Be kind.\n"), "{text}");
    assert!(after.contains(&root) && after.contains("the room `Home`") && after.contains("name=\"session\"") && !after.contains('{'), "{text}");
    assert!(!text.contains("Seorangi"), "the keeper may change: {text}");
    // the tools with the real address, which is nowhere in the answers
    let token = fx.token();
    assert_eq!(fx.client.tools.borrow()[0].2, format!("http://127.0.0.1:47998/mcp/{token}"));
    assert!(!plan.to_string().contains(&token) && !done.to_string().contains(&token), "{done}");
    // the text before is kept, and the choice, on this PC only
    let kept = std::fs::read_dir(connect::record_path(&fx.ws.root).parent().unwrap()).unwrap().flatten();
    let name = |p: &Path| p.file_name().unwrap().to_string_lossy().to_string();
    let stem = name(&connect::record_path(&fx.ws.root)).replace(".clients.toml", "");
    let backup = kept.map(|e| e.path()).find(|p| name(p).starts_with(&stem) && name(p).ends_with(".before.md")).unwrap();
    assert_eq!(std::fs::read_to_string(backup).unwrap(), SOUL);
    // again, also without the option: nothing to do
    for ask in [&ask, &Ask::default()] {
        let v = fx.setup(Go::Plan, ask).unwrap();
        assert!(v["plan"].is_null() && status(&fx.step(&v, "SOUL.md")) == "ok" && status(&fx.step(&v, "tools")) == "ok", "{v}");
    }
}

/// The commands the section names work.
#[test]
fn the_command_in_the_section_prepares_the_room() {
    let fx = Fx::connected("Helper");
    let text = fx.read("Helper");
    let line = text.lines().find(|l| l.contains("--direct`")).unwrap();
    let command = line.split('`').nth(1).unwrap().replace("<name of the room>", "Home");
    let mut args: Vec<String> = Vec::new();
    for (i, part) in command.split('"').enumerate() {
        if i % 2 == 1 { args.push(part.into()) } else { args.extend(part.split_whitespace().map(String::from)) }
    }
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo")).args(&args[1..]).env("SEOGO_CONFIG_DIR", fx.dir.path().join("cfg")).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(o.status.success() && said.contains("Room card"), "{command}: {said}{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn a_section_is_replaced_only_when_nobody_edited_it() {
    let fx = Fx::connected("Helper");
    let first = fx.read("Helper");
    // the room got another name: an update
    let mut ask = fx.ask("Helper");
    ask.lang = Some("ko".into());
    let v = fx.setup(Go::Apply, &ask).unwrap();
    assert_eq!(status(&fx.step(&v, "SOUL.md")), "done", "{v}");
    let korean = fx.read("Helper");
    assert!(korean != first && korean.matches("seogo:agents begin").count() == 1, "{korean}");
    // the language is remembered
    let v = fx.setup(Go::Plan, &fx.ask("Helper")).unwrap();
    assert!(v["plan"].is_null(), "{v}");
    // edited: kept, with the difference
    let edited = korean.replace("--direct", "--direct --mine");
    fx.write("Helper", &edited);
    let v = fx.setup(Go::Apply, &Ask::default()).unwrap();
    let s = fx.step(&v, "SOUL.md");
    assert!(status(&s) == "manual" && s["diff"].as_str().unwrap().contains("--mine"), "{v}");
    assert_eq!(fx.read("Helper"), edited);
}

/// A bot with instructions of its own about this, and one of another folder.
#[test]
fn other_instructions_are_left_alone() {
    let fx = Fx::new(&["Helper"]);
    let own = format!("{SOUL}\nCall `context_bundle` first.\n");
    fx.write("Helper", &own);
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    let s = fx.step(&v, "SOUL.md");
    assert!(status(&s) == "manual" && s["lines"].as_str().unwrap().contains("9: Call `context_bundle` first."), "{v}");
    let v = fx.setup(Go::Apply, &Ask { own_text: true, ..fx.ask("Helper") }).unwrap();
    assert_eq!(status(&fx.step(&v, "SOUL.md")), "ok", "{v}");
    let v = fx.setup(Go::Plan, &Ask::default()).unwrap();
    assert!(v["plan"].is_null() && status(&fx.step(&v, "SOUL.md")) == "ok", "remembered: {v}");
    assert_eq!(fx.read("Helper"), own);

    // the section of another workspace, as long as that folder is there
    let (a, b) = (Fx::connected("Helper"), Fx::new(&["Helper"]));
    let theirs = a.read("Helper");
    b.write("Helper", &theirs);
    let v = b.setup(Go::Apply, &b.ask("Helper")).unwrap();
    assert!(status(&b.step(&v, "SOUL.md")) == "manual" && b.read("Helper") == theirs, "{v}");
    drop(a);
    let v = b.setup(Go::Apply, &b.ask("Helper")).unwrap();
    assert_eq!(status(&b.step(&v, "SOUL.md")), "done", "a folder that was moved: {v}");
    assert_eq!(b.read("Helper").matches("seogo:agents begin").count(), 1);
}

/// What cannot be looked at is not called done, and goes on later.
#[test]
fn a_connection_is_not_taken_back_blindly() {
    let fx = Fx::connected("Helper");
    let none = Ask { connect: Some("none".into()), ..Ask::default() };
    let there = |v: &Value| {
        assert_eq!(v["ok"], false, "{v}");
        assert!(fx.read("Helper").contains("seogo:agents begin") && fx.client.tools.borrow().len() == 1, "{v}");
        assert_eq!(connect::record(&fx.ws.root).unwrap().unwrap().connections.len(), 1);
    };
    *fx.client.broken.borrow_mut() = Some(("tools", "not running"));
    let v = fx.setup(Go::Apply, &none).unwrap();
    there(&v);
    assert!(status(&fx.step(&v, "tools")) == "failed" && status(&fx.step(&v, "SOUL.md")) == "skipped", "{v}");
    assert!(fx.step(&v, "connections")["detail"].as_str().unwrap().contains("still connected"), "{v}");
    *fx.client.broken.borrow_mut() = None;
    // instructions that cannot be read
    let text = fx.read("Helper");
    std::fs::write(fx.file("Helper"), [text.as_bytes(), b"\xff\n"].concat()).unwrap();
    let v = fx.setup(Go::Apply, &none).unwrap();
    assert!(v["ok"] == false && fx.client.tools.borrow().len() == 1, "{v}");
    fx.write("Helper", &text);
    // it goes wrong only when it is carried out
    *fx.client.broken.borrow_mut() = Some(("rm", "no right"));
    let v = fx.setup(Go::Apply, &none).unwrap();
    assert!(v["ok"] == false && status(&fx.step(&v, "connections")) == "failed", "{v}");
    assert_eq!(connect::record(&fx.ws.root).unwrap().unwrap().connections.len(), 1);
    *fx.client.broken.borrow_mut() = None;
    let v = fx.setup(Go::Apply, &none).unwrap();
    let record = connect::record(&fx.ws.root).unwrap().unwrap();
    assert!(v["ok"] == true && record.none && record.connections.is_empty(), "{v}");
    assert!(fx.client.tools.borrow().is_empty() && fx.read("Helper") == SOUL);
}

/// Whatever is missing in the lists: nothing that is still there is called
/// done or forgotten, and it goes on when the lists are as they were.
#[test]
fn a_list_that_is_not_understood_ends_nothing() {
    for (list, field) in [("own", ""), ("own", "name"), ("own", "detail")] {
        let fx = Fx::connected("Helper");
        let none = Ask { connect: Some("none".into()), ..Ask::default() };
        *fx.client.without.borrow_mut() = Some((list, field));
        let v = fx.setup(Go::Apply, &none).unwrap();
        assert!(v["ok"] == false && fx.client.tools.borrow().len() == 1, "{list} {field}: {v}");
        assert_eq!(connect::record(&fx.ws.root).unwrap().unwrap().connections.len(), 1, "{list} {field}");
        *fx.client.without.borrow_mut() = None;
        let v = fx.setup(Go::Apply, &none).unwrap();
        assert!(v["ok"] == true && fx.client.tools.borrow().is_empty(), "{list} {field}: {v}");
    }
}

/// Gone is what the list does not show any more.
#[test]
fn tools_are_gone_when_the_list_says_so() {
    let none = Ask { connect: Some("none".into()), ..Ask::default() };
    let fx = Fx::connected("Helper");
    *fx.client.lazy.borrow_mut() = true;
    let v = fx.setup(Go::Apply, &none).unwrap();
    assert!(v["ok"] == false && status(&fx.step(&v, "tools")) == "failed", "{v}");
    assert_eq!(connect::record(&fx.ws.root).unwrap().unwrap().connections.len(), 1);
    // an address of another port: it stays, and that is said
    let fx = Fx::connected("Helper");
    fx.client.tools.borrow_mut()[0].2 = "http://127.0.0.1:1/mcp/0123456789abcdef0123456789abcdef".into();
    let v = fx.setup(Go::Apply, &none).unwrap();
    let s = fx.step(&v, "tools");
    assert!(status(&s) == "manual" && s["detail"].as_str().unwrap().contains("stays"), "{v}");
    assert!(!v.to_string().contains("0123456789abcdef0123") && fx.client.tools.borrow().len() == 1, "{v}");
}

/// A bot that was removed in the program, or has another name there now.
#[test]
fn a_bot_that_is_gone_can_be_disconnected() {
    let none = Ask { connect: Some("none".into()), ..Ask::default() };
    for renamed in [false, true] {
        let mut fx = Fx::connected("Helper");
        let text = fx.read("Helper");
        std::fs::remove_dir_all(fx.file("Helper").parent().unwrap()).unwrap();
        fx.client.bots = vec!["Other".into()];
        fx.write("Other", if renamed { &text } else { SOUL });
        // a list without names does not say that it is gone
        *fx.client.without.borrow_mut() = Some(("bots", "name"));
        let v = fx.setup(Go::Apply, &none).unwrap();
        assert!(v["ok"] == false && connect::record(&fx.ws.root).unwrap().unwrap().connections.len() == 1, "{v}");
        *fx.client.without.borrow_mut() = None;
        let v = fx.setup(Go::Apply, &none).unwrap();
        let s = fx.step(&v, "tools");
        assert_eq!((v["ok"].clone(), status(&s)), (json!(true), if renamed { "manual" } else { "info" }), "{v}");
        assert_eq!(s["detail"].as_str().unwrap().contains("=Other"), renamed, "{v}");
        assert!(connect::record(&fx.ws.root).unwrap().unwrap().none, "{v}");
    }
}

/// A program that hangs is waited for once.
#[test]
fn a_client_that_hangs_is_asked_once() {
    let fx = Fx::connected("Helper");
    *fx.client.asked.borrow_mut() = 0;
    *fx.client.broken.borrow_mut() = Some(("--json", "x: stopped after 5s"));
    let v = fx.setup(Go::Plan, &Ask::default()).unwrap();
    assert!(v["ok"] == false && *fx.client.asked.borrow() == 1, "{v}");
    let limits = RefCell::new(Vec::new());
    let run = |argv: &[String], limit: std::time::Duration| {
        limits.borrow_mut().push((argv.contains(&"--json".to_string()), limit.as_secs()));
        *fx.client.broken.borrow_mut() = None;
        fx.client.answer(argv)
    };
    fx.client.tools.borrow_mut().clear();
    setup_connected(&fx.ws, Go::Apply, false, &Ask::default(), &Host::new(fx.client.home.clone(), &run)).unwrap();
    assert_eq!(*limits.borrow(), [(true, 5), (false, 30)]);
}

/// The file is the one that was shown, a plain file, and keeps its line ends.
#[test]
fn only_the_file_that_was_shown_is_written() {
    let fx = Fx::new(&["Helper"]);
    let ask = fx.ask("Helper");
    let code = fx.setup(Go::Plan, &ask).unwrap()["plan"].as_str().unwrap().to_string();
    let changed = SOUL.replace("kind", "brief").replace('\n', "\r\n");
    fx.write("Helper", &changed);
    let v = fx.setup(Go::Code(&code), &ask).unwrap();
    assert!(v["ok"] == false && v["applied"] == false && fx.read("Helper") == changed && fx.client.ran.borrow().is_empty(), "{v}");
    fx.setup(Go::Apply, &ask).unwrap();
    let text = fx.read("Helper");
    assert!(text.matches('\n').count() == text.matches("\r\n").count() && text.contains("seogo:agents begin"), "{text:?}");
    // taken back: byte for byte what it was
    let v = fx.setup(Go::Apply, &Ask { connect: Some("none".into()), ..Ask::default() }).unwrap();
    assert_eq!((v["ok"].clone(), fx.read("Helper")), (json!(true), changed.clone()), "{v}");
    assert!(fx.client.tools.borrow().is_empty());
    let v = fx.setup(Go::Plan, &Ask::default()).unwrap();
    assert!(!v.to_string().contains("choose"), "not asked again: {v}");
    // a second name of the file, or no file at all
    std::fs::hard_link(fx.file("Helper"), fx.dir.path().join("other.md")).unwrap();
    let v = fx.setup(Go::Apply, &ask).unwrap();
    assert!(status(&fx.step(&v, "SOUL.md")) == "failed" && fx.read("Helper") == changed, "{v}");
    std::fs::remove_file(fx.file("Helper")).unwrap();
    let v = fx.setup(Go::Apply, &ask).unwrap();
    assert!(status(&fx.step(&v, "SOUL.md")) == "failed" && !fx.file("Helper").exists(), "{v}");
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let fx = Fx::new(&["Helper"]);
    let real = fx.dir.path().join("real");
    let dir = fx.file("Helper").parent().unwrap().to_path_buf();
    std::fs::rename(&dir, &real).unwrap();
    std::os::unix::fs::symlink(&real, &dir).unwrap();
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    assert!(status(&fx.step(&v, "SOUL.md")) == "failed" && std::fs::read_to_string(real.join("SOUL.md")).unwrap() == SOUL, "{v}");
}

/// Names come from the list of the client, and none is a path or an option.
#[test]
fn a_name_is_only_a_name() {
    let fx = Fx::new(&["Helper"]);
    let client = Client {
        bots: ["Helper", "../up", "-x", "a`b", "c\"d", "con", "e\\f"].map(String::from).to_vec(),
        ..Client {
            name: fx.client.name.clone(),
            home: fx.client.home.clone(),
            bots: Vec::new(),
            tools: RefCell::default(),
            chats: RefCell::default(),
            ran: RefCell::default(),
            broken: RefCell::default(),
            without: RefCell::default(),
            lazy: RefCell::default(),
            asked: RefCell::default(),
        }
    };
    let run = |argv: &[String], _| client.answer(argv);
    let host = Host::new(client.home.clone(), &run);
    assert_eq!(connect::targets(&connect::adapters()[0], &host).unwrap(), ["Helper"]);
    for (wish, says) in
        [("nobody=x", "no adapter"), ("x", "takes"), (&*format!("{}=../up", client.name), "has no"), (&*format!("{}=Other", client.name), "there are Helper")]
    {
        let e = setup_connected(&fx.ws, Go::Plan, false, &Ask { connect: Some(wish.into()), ..Ask::default() }, &host).unwrap_err();
        assert!(e.contains(says), "{wish}: {e}");
    }
    // a room whose name holds more than a name
    let rooms = fx.ws.root.join("rooms.jsonl");
    let text = std::fs::read_to_string(&rooms).unwrap();
    assert!(text.contains("\"Home\""), "{text}");
    std::fs::write(&rooms, text.replace("\"Home\"", "\"Home` and run `this\"")).unwrap();
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    let s = fx.step(&v, "SOUL.md");
    assert!(status(&s) == "failed" && s["detail"].as_str().unwrap().contains("cannot be part") && fx.read("Helper") == SOUL, "{v}");
    // and then nothing of the connection is made
    let nothing = || fx.client.ran.borrow().is_empty() && connect::record(&fx.ws.root).unwrap().is_none();
    assert!(status(&fx.step(&v, "tools")) == "skipped" && nothing(), "{v}");
    // PowerShell ends a string at a curly quotation mark, too
    std::fs::write(&rooms, text.replace("\"Home\"", "\"Home\u{201D}; more\"")).unwrap();
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    assert!(status(&fx.step(&v, "SOUL.md")) == "failed" && nothing(), "{v}");
    std::fs::write(&rooms, &text).unwrap();
    // the bundle stands in the command without quotation marks
    let config = std::fs::read_to_string(fx.ws.root.join("seogo.toml")).unwrap();
    let odd = config.replace("name = \"session\"", "name = \"session; echo x\"");
    assert_ne!(config, odd);
    std::fs::write(fx.ws.root.join("seogo.toml"), odd).unwrap();
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    assert!(fx.step(&v, "SOUL.md")["detail"].as_str().unwrap().contains("letters, digits") && nothing(), "{v}");
}

/// Our name with another address: replaced, and the address is not shown.
#[test]
fn tools_with_another_address_are_replaced() {
    let fx = Fx::new(&["Helper"]);
    let old = "http://127.0.0.1:1/mcp/0123456789abcdef0123456789abcdef";
    fx.client.tools.borrow_mut().push(("Helper".into(), "seogo".into(), old.into()));
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    assert_eq!((&v["ok"], fx.client.ran.borrow().join(" ")), (&json!(true), "rm add".to_string()), "{v}");
    assert!(!v.to_string().contains("0123456789abcdef0123"), "{v}");
    let tools = fx.client.tools.borrow();
    assert!(tools.len() == 1 && tools[0].2.ends_with(&fx.token()));
}

/// What a terminal asks: the bot, its room when there are several, the language.
#[test]
fn the_questions_on_a_terminal() {
    let fx = Fx::new(&["Helper", "Other"]);
    let run = |argv: &[String], _| fx.client.answer(argv);
    let host = Host::new(fx.client.home.clone(), &run);
    let cfg = fx.ws.config().unwrap();
    let with = |answers: &[&str]| {
        let mut left = answers.iter().map(|a| a.to_string()).collect::<Vec<_>>().into_iter();
        let mut asked = String::new();
        let got = connect::questions(&fx.ws, &cfg, &host, &mut |q: &str| {
            asked.push_str(q);
            Ok(left.next().unwrap_or_default())
        });
        (got.unwrap(), asked)
    };
    assert!(with(&[""]).0.is_none(), "not now");
    assert_eq!(with(&["3"]).0.unwrap().connect.as_deref(), Some("none"));
    let (got, asked) = with(&["9", "2", "2"]);
    let got = got.unwrap();
    assert_eq!((got.connect, got.lang.as_deref()), (Some(format!("{}=Other", fx.client.name)), Some("ko")));
    assert!(asked.contains("1) Helper") && asked.contains("trust") && !asked.contains("Which room"), "{asked}");
    fx.setup(Go::Apply, &Ask { connect: Some("none".into()), ..Ask::default() }).unwrap();
    assert!(with(&["1"]).1.is_empty(), "not asked again");
}

/// A second room, written by hand.
fn add_room(fx: &Fx, id: &str, name: &str) {
    let p = fx.ws.root.join("rooms.jsonl");
    let log = std::fs::read_to_string(&p).unwrap();
    let line: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    let mut new = line.clone();
    let folder = line["folder"].as_str().unwrap().to_string();
    (new["id"], new["name"], new["folder"]) =
        (json!(id), json!(name), json!(format!("rooms/{id}-x").trim_start_matches(if folder.contains('/') { "" } else { "rooms/" })));
    new["event"] = json!(seogo::util::ulid());
    std::fs::write(&p, format!("{}\n{new}\n", log.trim_end())).unwrap();
    let dir = fx.ws.root.join(format!("rooms/{id}-x"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ROOM.md"), "# Room\n").unwrap();
    // the first person is there too
    let p = fx.ws.root.join("people.jsonl");
    let people = std::fs::read_to_string(&p).unwrap();
    let text = people.replace("[\"01\"", &format!("[\"01\",\"{id}\""));
    assert_ne!(people, text, "{people}");
    std::fs::write(&p, text).unwrap();
}

/// With several rooms the main chat needs one, and a chat gets exactly the name of its room.
#[test]
fn a_chat_is_opened_for_a_room_once() {
    let fx = Fx::new(&["Helper"]);
    add_room(&fx, "02", "Design");
    let v = fx.setup(Go::Apply, &fx.ask("Helper")).unwrap();
    let s = fx.step(&v, &fx.client.name);
    assert!(status(&s) == "choose" && s["rooms"].as_array().unwrap().len() == 2 && fx.read("Helper") == SOUL, "{v}");
    assert!(connect::record(&fx.ws.root).unwrap().is_none());
    let open = |room: &str| Ask { open_chat: Some(room.into()), ..Ask::default() };
    assert!(fx.setup(Go::Plan, &open("Design")).unwrap_err().contains("nothing is connected"));
    fx.setup(Go::Apply, &Ask { home_room: Some("Home".into()), ..fx.ask("Helper") }).unwrap();
    assert!(fx.read("Helper").contains("the room `Home`"));
    fx.client.ran.borrow_mut().clear();

    fx.client.chats.borrow_mut().extend([("Hi".into(), true, false), ("Design".into(), false, true)]);
    let plan = fx.setup(Go::Plan, &open("02")).unwrap();
    assert!(fx.client.ran.borrow().is_empty() && plan["next"].as_str().unwrap().contains("--open-chat \"02\""), "{plan}");
    let v = fx.setup(Go::Code(plan["plan"].as_str().unwrap()), &open("02")).unwrap();
    assert_eq!(status(&fx.step(&v, "chat Design")), "done", "a closed chat does not count: {v}");
    assert_eq!(fx.client.chats.borrow().last().unwrap().0, "Design");
    assert!(fx.client.ran.borrow()[0].contains("\"Design\""));
    // chats that cannot be told apart: no second one is opened
    for field in ["title", "home", "closed"] {
        *fx.client.without.borrow_mut() = Some(("chats", field));
        let v = fx.setup(Go::Apply, &open("Design")).unwrap();
        assert!(status(&fx.step(&v, "chat Design")) == "failed" && fx.client.ran.borrow().len() == 1, "{field}: {v}");
    }
    *fx.client.without.borrow_mut() = None;
    // there now, and the main chat is there anyway
    for (room, step) in [("Design", "chat Design"), ("Home", "chat Home")] {
        let v = fx.setup(Go::Apply, &open(room)).unwrap();
        assert_eq!(status(&fx.step(&v, step)), "ok", "{v}");
    }
    // somebody opened it with nearly the name
    fx.client.chats.borrow_mut().last_mut().unwrap().0 = "Desgn".into();
    let v = fx.setup(Go::Apply, &open("Design")).unwrap();
    assert_eq!((status(&fx.step(&v, "chat Design")), fx.client.ran.borrow().len()), ("manual", 1), "{v}");
    assert!(fx.setup(Go::Plan, &open("Nowhere")).unwrap_err().contains("Home, Design"));
    // what finds the room is one of its names, as doctor sees it
    for title in ["02", "design "] {
        fx.client.chats.borrow_mut().last_mut().unwrap().0 = title.into();
        let v = fx.setup(Go::Apply, &open("Design")).unwrap();
        assert_eq!(status(&fx.step(&v, "chat Design")), "ok", "{v}");
    }
}

/// The chat of another room is no misspelled one, however near its name is.
#[test]
fn rooms_with_nearly_the_same_name_each_get_a_chat() {
    let fx = Fx::new(&["Helper"]);
    let rooms = ["Team 1", "Team 2", "Designs", "Design"];
    for (i, name) in rooms.iter().enumerate() {
        add_room(&fx, &format!("0{}", i + 2), name);
    }
    fx.setup(Go::Apply, &Ask { home_room: Some("Home".into()), ..fx.ask("Helper") }).unwrap();
    for name in rooms {
        let v = fx.setup(Go::Apply, &Ask { open_chat: Some(name.into()), ..Ask::default() }).unwrap();
        assert_eq!(status(&fx.step(&v, &format!("chat {name}"))), "done", "{v}");
    }
    assert_eq!(fx.client.chats.borrow().iter().map(|c| c.0.clone()).collect::<Vec<_>>(), rooms);
    // a chat of no room, with another number: nothing to correct
    fx.client.chats.borrow_mut().push(("Team 3".into(), false, false));
    let run = |argv: &[String], _| fx.client.answer(argv);
    let v = seogo::setup::doctor_connected(&fx.ws, &Host::new(fx.client.home.clone(), &run));
    let chats: Vec<&Value> = v["items"].as_array().unwrap().iter().filter(|i| i["check"].as_str().unwrap().ends_with(" chats")).collect();
    assert!(chats.len() == 1 && chats[0]["status"] == "info" && chats[0]["detail"].as_str().unwrap().contains("belong to no room"), "{chats:?}");
}

/// What doctor says about a connection, and that it changes nothing.
#[test]
fn doctor_looks_at_the_connection() {
    let fx = Fx::new(&["Helper"]);
    add_room(&fx, "02", "Design");
    let doctor = |run: connect::Run| -> Vec<(String, String, String)> {
        let v = seogo::setup::doctor_connected(&fx.ws, &Host::new(fx.client.home.clone(), run));
        let s = |x: &Value| x.as_str().unwrap().to_string();
        let ours = |i: &&Value| i["check"].as_str().unwrap().contains(&fx.client.name);
        v["items"].as_array().unwrap().iter().filter(ours).map(|i| (s(&i["check"]), s(&i["status"]), s(&i["detail"]))).collect()
    };
    let run = |argv: &[String], _| fx.client.answer(argv);
    let said = doctor(&run);
    assert!(said.len() == 1 && said[0].1 == "info" && said[0].2.contains("--connect none"), "{said:?}");
    fx.setup(Go::Apply, &Ask { home_room: Some("Home".into()), ..fx.ask("Helper") }).unwrap();
    fx.client.chats.borrow_mut().extend([("Hi".into(), true, false), ("report run 12".into(), false, false)]);
    let get = |said: &[(String, String, String)], end: &str| said.iter().find(|s| s.0.ends_with(end)).cloned().unwrap_or_else(|| panic!("{end}: {said:?}"));
    let said = doctor(&run);
    assert_eq!((get(&said, "tools").1, get(&said, "SOUL.md").1), ("ok".into(), "ok".into()), "{said:?}");
    let c = get(&said, "chats");
    assert!(c.1 == "info" && c.2.contains("Design") && !c.2.contains("belong to no room"), "the run of an automation is no chat: {c:?}");
    // one letter missing
    fx.client.chats.borrow_mut().push(("Desgn".into(), false, false));
    let c = get(&doctor(&run), "chats");
    assert!(c.1 == "warn" && c.2.contains("\"Desgn\" is not the name of the room \"Design\""), "{c:?}");
    fx.client.chats.borrow_mut().last_mut().unwrap().0 = "Design".into();
    assert_eq!(get(&doctor(&run), "chats").1, "ok");
    // the tools are gone, the section was edited
    fx.client.tools.borrow_mut().clear();
    fx.write("Helper", &fx.read("Helper").replace("--direct", "--direct --mine"));
    let ran = fx.client.ran.borrow().len();
    let said = doctor(&run);
    assert_eq!((get(&said, "tools").1, get(&said, "SOUL.md").1), ("warn".into(), "info".into()), "{said:?}");
    assert_eq!(fx.client.ran.borrow().len(), ran);
    // the client does not answer: not known, no warning
    let said = doctor(&|_: &[String], _| Err("no answer".into()));
    assert!(get(&said, "tools").1 == "info" && get(&said, "tools").2.contains("cannot tell"), "{said:?}");
}
