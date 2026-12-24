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
    ran: RefCell<Vec<String>>,
}

impl Client {
    fn answer(&self, argv: &[String]) -> Result<String, String> {
        let after = |k: &str| argv.iter().skip_while(|a| *a != k).nth(1).cloned().unwrap_or_default();
        let has = |k: &str| argv.iter().any(|a| a == k);
        let bot = after("--bot");
        if has("list") {
            let bots: Vec<Value> = self.bots.iter().map(|b| json!({"name": b})).collect();
            return Ok(json!({"ok": true, "result": {"bots": bots}}).to_string());
        }
        if has("add") {
            let url = after("add");
            self.ran.borrow_mut().push("add".into());
            self.tools.borrow_mut().push((bot, after("--name"), url));
        } else if has("rm") {
            self.ran.borrow_mut().push("rm".into());
            self.tools.borrow_mut().retain(|(b, n, _)| *b != bot || *n != after("rm"));
        } else {
            let own: Vec<Value> = self.tools.borrow().iter().filter(|t| t.0 == bot).map(|t| json!({"name": t.1, "detail": t.2})).collect();
            return Ok(json!({"ok": true, "result": {"own": own}}).to_string());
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
        let client = Client { name, home, bots: bots.iter().map(|b| b.to_string()).collect(), tools: RefCell::default(), ran: RefCell::default() };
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
        let run = |argv: &[String]| self.client.answer(argv);
        setup_connected(&self.ws, go, false, ask, &Host { home: self.client.home.clone(), run: &run })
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
        ..Client { name: fx.client.name.clone(), home: fx.client.home.clone(), bots: Vec::new(), tools: RefCell::default(), ran: RefCell::default() }
    };
    let run = |argv: &[String]| client.answer(argv);
    let host = Host { home: client.home.clone(), run: &run };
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
    let run = |argv: &[String]| fx.client.answer(argv);
    let host = Host { home: fx.client.home.clone(), run: &run };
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
