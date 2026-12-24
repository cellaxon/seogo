//! The first steps of a new user: `check` says when nothing was read, a
//! missing config says what to do, and the example of the README works.
mod common;
use seogo::store::Workspace;
use seogo::{server, tools, write};
use std::path::Path;

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `check`: its answer and the warnings about sources that gave nothing.
fn unread(root: &Path) -> (serde_json::Value, Vec<String>) {
    let v = tools::check(&Workspace::open(root, None).unwrap()).unwrap();
    let w = v["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("read from")).map(String::from).collect();
    (v, w)
}

fn init(root: &Path, answers: &str) {
    init_with_options(root, &server::InitOptions::default(), answers).unwrap();
}

fn init_with_options(root: &Path, o: &server::InitOptions, answers: &str) -> Result<String, String> {
    common::isolate_state();
    let mut out = Vec::new();
    server::init_options(root, o, &mut std::io::Cursor::new(answers.as_bytes().to_vec()), &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

/// `seogo init` in a folder whose notes are not under `notes/`: `check` says
/// where it looked, and still passes.
#[test]
fn check_warns_when_the_notes_are_elsewhere() {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "ideas.md", "# Ideas\n");
    init(d.path(), "");
    let (v, w) = unread(d.path());
    assert_eq!((&v["ok"], &v["nodes"]), (&true.into(), &0.into()), "a warning, not an error: {v}");
    assert_eq!(w.len(), 1, "{v}");
    assert!(w[0].contains(r#"type "note""#) && w[0].contains(r#""notes/**/*.md" (there is no folder "notes")"#), "{w:?}");
    // an empty folder is named too while nothing at all was read
    std::fs::create_dir(d.path().join("notes")).unwrap();
    assert!(unread(d.path()).1[0].contains("no file there"), "{:?}", unread(d.path()));
    put(d.path(), "notes/ideas.md", "# Ideas\n");
    let (v, w) = unread(d.path());
    assert_eq!((&v["nodes"], w.len()), (&1.into(), 0), "{v}");
}

const TYPES: &str = r#"
schema_version = 1
[[types]]
name = "note"
sources = [{ kind = "files", pattern = "notes/*.md" }]
[[types]]
name = "decision"
sources = [{ kind = "files", pattern = "decisions/[0-9]*.md" }]
[[types]]
name = "person"
sources = [{ kind = "records", path = "people.jsonl", key = "id" }, { kind = "dirs", pattern = "people/*" }]
[[types]]
name = "rule"
sources = [{ kind = "sections", path = "RULES.md" }]
"#;

/// In a workspace in use, a kind left empty on purpose (its folder or file is
/// there and empty) is quiet; one that reads the wrong place is not.
#[test]
fn check_is_quiet_about_kinds_left_empty() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    put(root, "seogo.toml", TYPES);
    put(root, "notes/a.md", "# A\n");
    put(root, "decisions/.gitkeep", "");
    put(root, "decisions/README.md", "Numbered decisions go here.\n");
    put(root, "people.jsonl", "");
    put(root, "people/.gitkeep", "");
    put(root, "RULES.md", "");
    let (v, w) = unread(root);
    assert!(w.is_empty(), "{v}");
    // files the pattern or the levels do not fit, and a folder that is gone
    put(root, "decisions/first.md", "# First\n");
    put(root, "RULES.md", "# Only a title\n");
    std::fs::remove_dir_all(root.join("people")).unwrap();
    let (v, w) = unread(root);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(w.len(), 3, "one per type: {w:?}");
    assert!(w[0].contains(r#""decisions/[0-9]*.md" (no file there fits)"#), "{w:?}");
    assert!(w[1].contains(r#""people/*" (there is no folder "people")"#) && !w[1].contains("people.jsonl"), "{w:?}");
    assert!(w[2].contains(r#""RULES.md" (no heading of level 2 in it)"#), "{w:?}");
}

#[test]
fn check_warns_when_no_wiki_page_was_read() {
    let d = tempfile::tempdir().unwrap();
    init(d.path(), "wiki\n");
    // the folders that are missing have their own warning
    let (v, w) = unread(d.path());
    assert!(w.is_empty() && v["warnings"].to_string().contains("does not exist"), "{v}");
    put(d.path(), "wiki/page.markdown", "# Page\n");
    let w = unread(d.path()).1;
    assert!(w.len() == 1 && w[0].contains(r#""wiki/**/*.md" (no file there fits)"#), "{w:?}");
}

/// No `seogo.toml`: the error names the next step, or the folder above or
/// below that has one.
#[test]
fn a_missing_config_says_what_to_do() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let err = |p: &Path, c: Option<&Path>| Workspace::open(p, c).err().expect("no config");
    let name = |p: &Path| seogo::util::display_path(&p.canonicalize().unwrap());
    let ws = d.path().join("team");
    std::fs::create_dir_all(ws.join("rooms")).unwrap();
    let e = err(&ws, None);
    assert!(e.contains("run `seogo init`") && e.contains("--workspace") && e.contains(&name(&ws)), "{e}");
    put(&ws, "seogo.toml", "schema_version = 1\n");
    for wrong in [d.path().to_path_buf(), ws.join("rooms")] {
        let e = err(&wrong, None);
        assert!(e.contains(&format!("there is one in {};", name(&ws))) && e.contains("--workspace"), "{e}");
    }
    // a file named with --config is not something `init` writes
    let e = err(&ws, Some(&ws.join("other.toml")));
    assert!(e.contains("other.toml") && e.contains("--config") && !e.contains("init"), "{e}");
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), &t).map(|_| ()).unwrap() }
    }
}

/// The quick start of the README: a copy of the example passes `check`
/// without a warning, is found by search and gives a bundle.
#[test]
fn the_example_of_the_quick_start_works() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("my-team");
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/team"), &ws);
    let run = |args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"))
            .args(args)
            .current_dir(&ws)
            .env_remove("SEOGO_WORKSPACE")
            .env("APPDATA", d.path().join("appdata"))
            .env("XDG_CONFIG_HOME", d.path().join("appdata"))
            .env("SEOGO_CONFIG_DIR", d.path().join("config"))
            .env("SEOGO_STATE_DIR", d.path().join("state"))
            .env("SEOGO_LOG_DIR", d.path().join("logs"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    };
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    for step in ["seogo check ", "seogo search \"event log\"", "seogo bundle session 01"] {
        assert!(readme.contains(step), "the README no longer has {step:?}");
    }
    let v: serde_json::Value = serde_json::from_str(&run(&["check"])).unwrap();
    assert_eq!((&v["ok"], &v["warnings"]), (&true.into(), &serde_json::json!([])), "{v}");
    let v: serde_json::Value = serde_json::from_str(&run(&["search", "event log"])).unwrap();
    assert!(v["count"].as_u64().unwrap() > 0, "{v}");
    let bundle = run(&["bundle", "session", "01"]);
    assert!(bundle.contains("Ada Example") && bundle.contains("room ready"), "{bundle}");
    assert_eq!(run(&["call", "context_bundle", "--json", r#"{"name": "session", "id": "01", "max_bytes": 0}"#]), bundle);
}

/// What the options of `seogo init` say for a folder with a first person.
fn starter(lang: &str) -> server::InitOptions {
    let some = |s: &str| Some(s.to_string());
    server::InitOptions {
        preset: some("personas"),
        starter: some("yes"),
        lang: some(lang),
        access: some("full"),
        personal: some("invent"),
        port: some("47999"),
        ..Default::default()
    }
}

fn files(root: &Path) -> Vec<String> {
    let all = seogo::util::walk_glob(root, "**/*", &[], false).unwrap();
    all.iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect()
}

/// `seogo init` gives a team that answers at once, and that can grow: in every
/// language the check is clean, the room is prepared with the first person, and
/// the write tools add a person and a room and move people.
#[test]
fn init_puts_in_a_first_person() {
    use serde_json::{Map, Value, json};
    let obj = |v: Value| v.as_object().unwrap().clone();
    for lang in seogo::starter::languages() {
        let name = seogo::starter::Starter::new(lang).unwrap().name().to_string();
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let out = init_with_options(root, &starter(lang), "").unwrap();
        assert!(out.contains(&name) && !out.contains("[yes]"), "nothing is asked: {out}");
        let ws = Workspace::open(root, None).unwrap();
        let clean = || {
            let v = tools::check(&ws).unwrap();
            assert_eq!((&v["ok"], &v["errors"], &v["warnings"]), (&true.into(), &json!([]), &json!([])), "{lang}: {v}");
        };
        clean();
        let room = |id: &str| {
            let req = seogo::bundle::Request { name: "session", target: id, ..Default::default() };
            tools::bundle_chosen(&ws, &req, &seogo::speaker::Ask { message: Some("How is the weather?"), pick: None }).unwrap()
        };
        let home = room("01");
        assert!(home.text.contains("Speakers: \u{1F431} ["), "the first person answers when nobody is called: {}", home.text);
        let card = std::fs::read_to_string(root.join("people/0001-guide/PROFILE.md")).unwrap();
        for part in [card.trim_end(), &format!("] {name}")] {
            assert!(home.text.contains(part), "{lang}: {part}\n{}", home.text);
        }
        let rule = |id: &str| std::fs::read_to_string(root.join(format!("rules/{id}/RULE.md"))).unwrap().trim_end().to_string();
        assert!(home.text.contains(&rule("common")) && home.text.contains(&rule("records")) && !home.text.contains(&rule("talk")), "{}", home.text);

        let cfg = ws.config().unwrap();
        let ask = |write| seogo::perms::Request { group: "persona", node_type: None, room: None, room_token: None, actor: Some("me"), write };
        let c = seogo::perms::authorize(&cfg, &ask(true)).unwrap();
        let o = |tool| seogo::write::Opts { caller: &c, tool, dry_run: false, confirm: None, date: None };
        let made = seogo::write::node_create(
            &ws,
            "room",
            obj(json!({"name": "Design", "purpose": "the look of things", "slug": "design", "rules": ["work", "records"]})),
            Map::new(),
            &o("node_create"),
        );
        assert_eq!(made.unwrap()["id"], "02");
        clean();
        let made = seogo::write::node_create(
            &ws,
            "person",
            obj(json!({"name": "Sora", "emoji": "\u{1F3A8}", "role": "Designer", "slug": "sora", "rooms": ["01"]})),
            Map::new(),
            &o("node_create"),
        );
        assert_eq!(made.unwrap()["id"], "0002");
        assert!(root.join("people/0002-sora/NOTES.md").exists() && root.join("rooms/02-design/ROOM.md").exists());
        assert_eq!(room("01").ids.unwrap(), ["0001"], "of two people the one whom the room names first");
        seogo::write::node_update(&ws, "0002", Some("person"), obj(json!({"rooms": ["02"]})), Map::new(), &o("node_update")).unwrap();
        seogo::write::node_update(&ws, "02", Some("room"), obj(json!({"first": ["0002"]})), Map::new(), &o("node_update")).unwrap();
        // a rule can be changed too: it is a text in a folder of its own
        seogo::write::node_update(&ws, "talk", Some("rule"), Map::new(), obj(json!({"RULE.md": "## Talk\n\n- Short.\n"})), &o("node_update")).unwrap();
        clean();
        let design = room("02");
        assert!(design.text.contains("# \u{1F3A8} [Designer] Sora") && design.text.contains(&rule("work")), "{}", design.text);
        assert!(!room("01").text.contains("[Designer]"), "moved, not copied");
        // the first person keeps the folder; another one can take over, and nothing else changes
        let keeps = |id: &str| room(id).text.lines().find(|l| l.contains("Questions about this workspace")).map(String::from);
        assert!(keeps("01").unwrap().contains(&format!("{name} (0001)")) && keeps("02").is_none());
        let before = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
        let c = seogo::perms::authorize(&cfg, &seogo::perms::Request { group: "workspace", ..ask(true) }).unwrap();
        let o = seogo::write::Opts { caller: &c, tool: "workspace_keeper", dry_run: false, confirm: None, date: None };
        seogo::keeper::set(&ws, "Sora", &o).unwrap();
        assert!(keeps("01").unwrap().contains("Sora (0002)"));
        assert_eq!(std::fs::read_to_string(root.join("seogo.toml")).unwrap(), before.replace("keeper = \"0001\"", "keeper = \"0002\""));
        clean();
    }
}

/// How people answer what is not written down about themselves: one rule for
/// every room. Nothing is made up where it could not be remembered, nor when
/// nobody answered the question.
#[test]
fn init_asks_about_personal_details() {
    let some = |s: &str| Some(s.to_string());
    let rule = |root: &Path| std::fs::read_to_string(root.join("rules/personal/RULE.md")).unwrap();
    let bundle = |root: &Path| {
        let ws = Workspace::open(root, None).unwrap();
        let v = tools::check(&ws).unwrap();
        assert_eq!((&v["ok"], &v["warnings"]), (&true.into(), &serde_json::json!([])), "{v}");
        tools::bundle_with(&ws, &seogo::bundle::Request { name: "session", target: "01", ..Default::default() }).unwrap()
    };
    for lang in seogo::starter::languages() {
        for (answer, access) in [("invent", "full"), ("invent", "memory"), ("ask", "full"), ("unknown", "full"), ("unknown", "read-only")] {
            let d = tempfile::tempdir().unwrap();
            init_with_options(d.path(), &server::InitOptions { personal: some(answer), access: some(access), ..starter(lang) }, "").unwrap();
            let text = rule(d.path());
            assert!(bundle(d.path()).contains(text.trim_end()), "{lang} {answer}");
            // all tell to look first and to keep what is new apart, and name no tool that is not there
            let keeps = access != "read-only";
            assert_eq!((text.contains("memory_search"), text.contains("tags=[\"personal\"]")), (keeps, keeps), "{lang} {answer}: {text}");
            let texts = bundle(d.path());
            assert!(keeps || !texts.contains("memory_"), "{lang} {answer}: {texts}");
        }
    }
    // asked in the language of the first person; Enter takes the proposal, no answer makes nothing up
    let open = server::InitOptions { personal: None, ..starter("en") };
    for (typed, heading) in [("\n", "do not say that you do not know"), ("ask\n", "ask the user what it should be"), ("", "Make nothing up")] {
        let d = tempfile::tempdir().unwrap();
        let out = init_with_options(d.path(), &open, typed).unwrap();
        assert!(out.contains("made-up people") && rule(d.path()).contains(heading), "{typed:?}: {out}");
    }
    let d = tempfile::tempdir().unwrap();
    let closed = server::InitOptions { access: some("read-only"), personal: None, ..starter("en") };
    let e = init_with_options(d.path(), &server::InitOptions { personal: some("invent"), ..closed.clone() }, "").unwrap_err();
    assert!(e.contains("another one next time") && files(d.path()).is_empty(), "{e}");
    let out = init_with_options(d.path(), &closed, "").unwrap();
    assert!(!out.contains("made-up people") && rule(d.path()).contains("Make nothing up"), "{out}");
}

/// The world the people live in can be anything. Its name is in the
/// configuration and in the rule, what the user said in memories, and the call
/// that the rule names finds it. The code knows no kind of world.
#[test]
fn init_asks_about_the_world() {
    let some = |s: &str| Some(s.to_string());
    let read = |root: &Path, rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    let clean = |root: &Path| {
        let ws = Workspace::open(root, None).unwrap();
        let v = tools::check(&ws).unwrap();
        assert_eq!((&v["ok"], &v["warnings"]), (&true.into(), &serde_json::json!([])), "{v}");
        ws
    };
    let kept = |root: &Path, owner: &str| -> Vec<String> {
        let v = tools::memory_list(&clean(root), Some(owner), &seogo::memory::ListFilter::default()).unwrap();
        v["items"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap().to_string()).collect()
    };
    let name = |root: &Path| {
        let s = tools::snap(&clean(root)).unwrap();
        s.graph.nodes.iter().find(|n| n.ty == "world" && n.id == "world").map(|n| n.label.clone())
    };
    let room = |root: &Path| tools::bundle_with(&clean(root), &seogo::bundle::Request { name: "session", target: "01", ..Default::default() }).unwrap();
    let worlds = [
        ["a small bakery", "Corner \"Crumb\" @USER@", "It is in Harbour Street. Closed on Mondays.", "the owner, Sora"],
        ["a country of floating islands", "The Drift \\ 'Nine {name}'", "Nobody has seen the ground.", "a traveller, Sora"],
    ];
    for lang in seogo::starter::languages() {
        for [kind, called, facts, user] in worlds {
            // typed, and the same as options
            let d = tempfile::tempdir().unwrap();
            let out = init_with_options(d.path(), &starter(lang), &format!("{kind}\n{called}\n{facts}\n{user}\n")).unwrap();
            assert!(out.contains("2 memories"), "{out}");
            let e = tempfile::tempdir().unwrap();
            let o = server::InitOptions { world: some(kind), world_name: some(called), world_facts: some(facts), user: some(user), ..starter(lang) };
            init_with_options(e.path(), &o, "").unwrap();
            for root in [d.path(), e.path()] {
                let label = name(root).unwrap();
                assert!(label.contains(kind) && label.contains(called), "{label}");
                let texts = room(root);
                assert!(texts.contains(&label) && !texts.contains("@NAME@") && !texts.contains(facts), "{texts}");
                assert!(read(root, "rules/personal/RULE.md").trim_end().lines().last().unwrap().contains(if lang == "ko" {
                    "\u{c138}\u{acc4}\u{ad00}"
                } else {
                    "the world"
                }));
                assert_eq!((kept(root, "world"), kept(root, "user")), (vec![facts.to_string()], vec![user.to_string()]));
                // the call as the rule has it
                assert!(texts.contains(r#"node_get(type="memory", filter={"owner": ["world", "user"], "status": "active"}, docs=["text"])"#), "{texts}");
                let filter = serde_json::json!({"owner": ["world", "user"], "status": "active"});
                let v = seogo::server::call_tool(clean(root), "node_get", serde_json::json!({"type": "memory", "filter": filter, "docs": ["text"]})).unwrap();
                assert!(!v.0 && v.1.contains(facts) && v.1.contains(user), "{}", v.1);
            }
        }
        // Enter everywhere, or nobody there: no name and no facts are asked for, and there is no world
        for typed in ["\n\n", ""] {
            let d = tempfile::tempdir().unwrap();
            init_with_options(d.path(), &starter(lang), typed).unwrap();
            assert!(name(d.path()).is_none() && !d.path().join("rules/world").exists() && !read(d.path(), "seogo.toml").contains("world"));
            assert!(!room(d.path()).contains("\"world\""));
        }
        // only who the user is
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &starter(lang), "\nSora\n").unwrap();
        assert!(!name(d.path()).unwrap().is_empty());
        assert_eq!((kept(d.path(), "world").len(), kept(d.path(), "user")), (0, vec!["Sora".to_string()]));
        // a name that is also the id of the other part
        let d = tempfile::tempdir().unwrap();
        let o = server::InitOptions { world_name: some("user"), world_facts: some("Small."), user: some("Sora"), ..starter(lang) };
        init_with_options(d.path(), &o, "\n").unwrap();
        assert_eq!((kept(d.path(), "world"), kept(d.path(), "user")), (vec!["Small.".to_string()], vec!["Sora".to_string()]));
    }
    // where nothing can be written down it is not asked, and an option is refused
    let closed = server::InitOptions { access: some("read-only"), personal: None, ..starter("en") };
    let d = tempfile::tempdir().unwrap();
    let e = init_with_options(d.path(), &server::InitOptions { user: some("Sora"), ..closed.clone() }, "").unwrap_err();
    assert!(e.contains("--user") && files(d.path()).is_empty(), "{e}");
    let out = init_with_options(d.path(), &closed, "").unwrap();
    assert!(!out.contains("What world"), "{out}");
    let d = tempfile::tempdir().unwrap();
    let e =
        init_with_options(d.path(), &server::InitOptions { starter: some("no"), personal: None, world: some("a school"), ..starter("en") }, "").unwrap_err();
    assert!(e.contains("--world") && files(d.path()).is_empty(), "{e}");
}

/// A wrong answer is asked for again. A wrong option, or nobody there to
/// answer again, is an error, and nothing is written.
#[test]
fn init_asks_again() {
    let d = tempfile::tempdir().unwrap();
    let answers = "people\npersonas\nkorean\nen\nmaybe\nyes\neverything\nfull\nperhaps\nask\n\n\nabc\n47999\n";
    let out = init_with_options(d.path(), &server::InitOptions::default(), answers).unwrap();
    for wrong in
        ["unknown preset people", "unknown language korean", "not \"maybe\"", "unknown access level everything", "unknown answer perhaps", "not \"abc\""]
    {
        assert!(out.contains(wrong), "{wrong}: {out}");
    }
    assert!(std::fs::read_to_string(d.path().join("seogo.toml")).unwrap().contains("port = 47999"));

    let d = tempfile::tempdir().unwrap();
    let e = init_with_options(d.path(), &server::InitOptions::default(), "people\n").unwrap_err();
    assert!(e.contains("unknown preset people"), "{e}");
    let some = |s: &str| Some(s.to_string());
    let e = init_with_options(d.path(), &server::InitOptions { port: some("abc"), ..starter("en") }, "47999\n").unwrap_err();
    assert!(e.contains("port") && files(d.path()).is_empty(), "{e}");
    let e = init_with_options(d.path(), &server::InitOptions { rooms: some("yes"), ..starter("en") }, "").unwrap_err();
    assert!(e.contains("names of the rooms") && files(d.path()).is_empty(), "{e}");
}

/// What is in `.gitignore` stays byte for byte, in whatever encoding.
#[test]
fn init_only_adds_to_gitignore() {
    // a comment in cp949, and no line end at the end
    let old = b"# \xc7\xd1\xb1\xdb\r\nnode_modules/\r\nsecret.env";
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join(".gitignore");
    std::fs::write(&path, old).unwrap();
    init_with_options(d.path(), &starter("en"), "").unwrap();
    let new = std::fs::read(&path).unwrap();
    assert!(new.starts_with(old) && new[old.len()..].starts_with(b"\n") && new.ends_with(b"/.seogo/local/\n"), "{}", String::from_utf8_lossy(&new));
    assert!(!server::ensure_gitignore(d.path()).unwrap(), "added once");

    let d = tempfile::tempdir().unwrap();
    let path = d.path().join(".gitignore");
    let utf16 = b"\xff\xfes\0e\0c\0r\0e\0t\0";
    std::fs::write(&path, utf16).unwrap();
    let e = init_with_options(d.path(), &starter("en"), "").unwrap_err();
    assert!(e.contains("UTF-16") && files(d.path()) == [".gitignore"] && std::fs::read(&path).unwrap() == utf16, "{e}");
}

/// The dates are those of this PC, the first room may write when others get
/// the right, and the keeper's line goes with the field, not with one room.
#[test]
fn the_first_room_is_ready_for_the_keeper() {
    let some = |s: &str| Some(s.to_string());
    for lang in seogo::starter::languages() {
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &server::InitOptions { rooms: some("HR"), ..starter(lang) }, "").unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        let cfg = ws.config().unwrap();
        assert_eq!(cfg.settings.utc_offset_hours, seogo::pc::utc_offset_hours().unwrap());
        let rooms: Vec<&str> = cfg.permissions.rooms.iter().map(|r| r.room.as_str()).collect();
        let home = seogo::starter::Starter::new(lang).unwrap().room().to_string();
        assert_eq!(rooms, [home.as_str(), "HR"]);
        let setup = seogo::setup::load(d.path()).unwrap().unwrap();
        assert_eq!(setup.rooms, rooms);

        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &starter(lang), "").unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        let c = seogo::perms::Caller { role: "editor".into(), room: String::new(), actor: "t".into() };
        let o = |tool| write::Opts { caller: &c, tool, dry_run: false, confirm: None, date: None };
        let obj = |v: serde_json::Value| v.as_object().unwrap().clone();
        write::node_create(
            &ws,
            "room",
            obj(serde_json::json!({"name": "Office", "purpose": "work", "slug": "office", "desk": true})),
            Default::default(),
            &o("node_create"),
        )
        .unwrap();
        write::node_update(&ws, "0001", Some("person"), obj(serde_json::json!({"rooms": ["02"]})), Default::default(), &o("node_update")).unwrap();
        let req = seogo::bundle::Request { name: "session", target: "02", ..Default::default() };
        let card = tools::bundle_chosen(&ws, &req, &seogo::speaker::Ask { message: Some("How is the weather?"), pick: None }).unwrap().text;
        assert!(card.lines().any(|l| l.contains("Questions about this workspace") && l.contains("(0001)")), "{card}");
    }
}

/// A folder with people of its own gets nobody, and says why; an option that
/// asks for somebody is refused there, and nothing is written.
#[test]
fn init_leaves_people_alone_who_are_there() {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "people/ada/PROFILE.md", "# Ada\n");
    let e = init_with_options(d.path(), &starter("en"), "").unwrap_err();
    assert!(e.contains("without people"), "{e}");
    assert_eq!(files(d.path()), ["people/ada/PROFILE.md"]);
    let out = init_with_options(d.path(), &server::InitOptions::default(), "personas\nread-only\n47999\n").unwrap();
    assert!(out.contains("No first person is put in") && !d.path().join("people.jsonl").exists(), "{out}");
}

/// Writing is on only when somebody said so, not because the input was over.
#[test]
fn init_without_answers_does_not_turn_writing_on() {
    let d = tempfile::tempdir().unwrap();
    init(d.path(), "");
    let cfg = Workspace::open(d.path(), None).unwrap().config().unwrap();
    assert!(d.path().join("people/0001-guide").exists() && !cfg.write.enabled && cfg.memory.is_none());
    let d = tempfile::tempdir().unwrap();
    init(d.path(), "personas\nen\nyes\n\n\n47999\n");
    assert!(Workspace::open(d.path(), None).unwrap().config().unwrap().write.enabled, "full is what Enter chooses here");
}

/// `seogo.toml` comes last: after a failure the folder is as it was, and `init` can be run again.
#[test]
fn init_takes_back_what_it_wrote_when_it_fails() {
    let d = tempfile::tempdir().unwrap();
    // a folder where a file has to be: .gitignore cannot be written
    std::fs::create_dir(d.path().join(".gitignore")).unwrap();
    assert!(init_with_options(d.path(), &starter("en"), "").is_err());
    let left: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [".gitignore"]);
    std::fs::remove_dir(d.path().join(".gitignore")).unwrap();
    init_with_options(d.path(), &starter("en"), "").unwrap();
}
