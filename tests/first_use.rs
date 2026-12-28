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
    let korean = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.ko.md")).unwrap();
    assert!(!readme.contains("%LOCALAPPDATA%") && !korean.contains("%LOCALAPPDATA%"), "PowerShell runs no such path");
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
        starter: some("one"),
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
        // both rooms let everyone answer, the one made later too
        for (id, folder) in [("01", "01-home"), ("02", "02-design")] {
            let doc = std::fs::read_to_string(root.join(format!("rooms/{folder}/ROOM.md"))).unwrap();
            assert!(doc.lines().any(|l| l.starts_with("- ") && l.ends_with(seogo::everyone::MARK)), "{id}: {doc}");
        }
        let req = seogo::bundle::Request { name: "session", target: "01", ..Default::default() };
        let all = tools::bundle_chosen(&ws, &req, &seogo::speaker::Ask { message: Some("What does everyone think?"), pick: None }).unwrap();
        assert_eq!(all.ids.unwrap(), ["0001", "0002"], "{}", all.text);
        assert!(!std::fs::read_to_string(root.join("seogo.toml")).unwrap().contains("everyone"), "an older seogo reads the folder");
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
    for (typed, heading) in
        [("now\n\n\n\n\n", "do not say that you do not know"), ("now\n\n\n\nask\n", "ask the user what it should be"), ("now\n", "Make nothing up")]
    {
        let d = tempfile::tempdir().unwrap();
        let out = init_with_options(d.path(), &open, typed).unwrap();
        assert!(out.contains("made-up personas") && rule(d.path()).contains(heading), "{typed:?}: {out}");
    }
    // left for the first conversation, which is also what Enter chooses
    for typed in ["later\n", "\n", ""] {
        let d = tempfile::tempdir().unwrap();
        let out = init_with_options(d.path(), &open, typed).unwrap();
        assert!(!out.contains("made-up personas") && rule(d.path()).contains("Make nothing up"), "{typed:?}: {out}");
    }
    let d = tempfile::tempdir().unwrap();
    let closed = server::InitOptions { access: some("read-only"), personal: None, ..starter("en") };
    let e = init_with_options(d.path(), &server::InitOptions { personal: some("invent"), ..closed.clone() }, "").unwrap_err();
    assert!(e.contains("another one next time") && files(d.path()).is_empty(), "{e}");
    let out = init_with_options(d.path(), &closed, "").unwrap();
    assert!(!out.contains("made-up personas") && rule(d.path()).contains("Make nothing up"), "{out}");
}

/// The texts of the memories of one owner.
fn kept(ws: &Workspace, owner: &str) -> Vec<String> {
    let v = tools::memory_list(ws, Some(owner), &seogo::memory::ListFilter::default()).unwrap();
    v["items"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap().to_string()).collect()
}

/// The workspace of a new folder, with nothing to say about it.
fn clean(root: &Path) -> Workspace {
    let ws = Workspace::open(root, None).unwrap();
    let v = tools::check(&ws).unwrap();
    assert_eq!((&v["ok"], &v["errors"], &v["warnings"]), (&true.into(), &serde_json::json!([]), &serde_json::json!([])), "{v}");
    ws
}

/// The text that prepares the first room.
fn home(ws: &Workspace) -> String {
    tools::bundle_with(ws, &seogo::bundle::Request { name: "session", target: "01", ..Default::default() }).unwrap()
}

/// The world the people live in can be anything. Its name is in the rule, what
/// the user said in memories, and the call that the rule names finds it. The
/// code knows no kind of world.
#[test]
fn init_asks_about_the_world() {
    let some = |s: &str| Some(s.to_string());
    let open = |lang: &str| server::InitOptions { personal: None, ..starter(lang) };
    let worlds = [
        ["a small bakery", "Corner \"Crumb\" @USER@", "It is in Harbour Street. / Closed on Mondays.", "the owner", "Sora"],
        ["a country of floating islands", "The Drift \\ 'Nine {name}'", "Nobody has seen the ground. / Letters fall {down}.", "a traveller", "Sora"],
    ];
    for lang in seogo::starter::languages() {
        for [kind, called, facts, user, call] in worlds {
            // typed, and the same as options
            let d = tempfile::tempdir().unwrap();
            let out = init_with_options(d.path(), &open(lang), &format!("now\n{kind}\n{called}\n{facts}\n{user}\n{call}\ninvent\n")).unwrap();
            assert!(out.lines().last().unwrap().contains('5'), "{out}");
            let e = tempfile::tempdir().unwrap();
            let o = server::InitOptions {
                world: some(kind),
                world_name: some(called),
                world_facts: some(facts),
                user: some(user),
                call: some(call),
                ..starter(lang)
            };
            init_with_options(e.path(), &o, "").unwrap();
            for root in [d.path(), e.path()] {
                let ws = clean(root);
                let texts = home(&ws);
                assert!(texts.contains(kind) && texts.contains(called) && !texts.contains("@NAME@") && !texts.contains("Harbour"), "{texts}");
                let world = kept(&ws, "world");
                assert!(world.len() == 3 && world.iter().any(|m| m.contains(kind) && m.contains(called)), "{world:?}");
                assert!(facts.split(" / ").all(|f| world.iter().any(|m| m == f)), "{world:?}");
                let about = kept(&ws, "user");
                assert!(about.len() == 2 && about.iter().any(|m| m.contains(user)) && about.iter().any(|m| m.contains(call)), "{about:?}");
                // the call as the rule has it
                assert!(texts.contains(r#"node_get(type="memory", filter={"owner": ["world", "user"], "status": "active"}, docs=["text"])"#), "{texts}");
                let filter = serde_json::json!({"owner": ["world", "user"], "status": "active"});
                let v = seogo::server::call_tool(ws, "node_get", serde_json::json!({"type": "memory", "filter": filter, "docs": ["text"]})).unwrap();
                assert!(!v.0 && v.1.contains(user) && v.1.contains(facts.split(" / ").next().unwrap()), "{}", v.1);
            }
        }
        // nothing said: nothing written down, and the place for it is there
        for typed in ["now\n\n\n\n\n", "now\n", "later\n", "\n", ""] {
            let d = tempfile::tempdir().unwrap();
            let out = init_with_options(d.path(), &open(lang), typed).unwrap();
            let ws = clean(d.path());
            assert!(kept(&ws, "world").is_empty() && kept(&ws, "user").is_empty() && !out.contains("memories)"), "{typed:?}: {out}");
            assert!(home(&ws).contains("(world: ") && d.path().join("rules/world/RULE.md").exists(), "{typed:?}");
        }
        // only who the user is
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &open(lang), "now\n\nthe baker\n\n\n").unwrap();
        assert_eq!((kept(&clean(d.path()), "world").len(), kept(&clean(d.path()), "user").len()), (0, 1));
    }
    // where nothing can be written down it is not asked, and an option is refused
    let closed = server::InitOptions { access: some("read-only"), personal: None, ..starter("en") };
    let d = tempfile::tempdir().unwrap();
    let e = init_with_options(d.path(), &server::InitOptions { user: some("Sora"), ..closed.clone() }, "").unwrap_err();
    assert!(e.contains("--user") && files(d.path()).is_empty(), "{e}");
    let out = init_with_options(d.path(), &closed, "").unwrap();
    assert!(!out.contains("What world") && !out.contains("later | now") && !d.path().join("rules/world").exists(), "{out}");
    let d = tempfile::tempdir().unwrap();
    let e =
        init_with_options(d.path(), &server::InitOptions { starter: some("no"), personal: None, world: some("a school"), ..starter("en") }, "").unwrap_err();
    assert!(e.contains("--world") && files(d.path()).is_empty(), "{e}");
    // memories only: no conversation could settle the rest, so it is asked here
    let d = tempfile::tempdir().unwrap();
    let out = init_with_options(d.path(), &server::InitOptions { access: some("memory"), ..open("en") }, "2\n\n\n\n\n\n").unwrap();
    assert!(!out.contains("later | now") && kept(&clean(d.path()), "world").len() == 4, "{out}");
}

/// The place for what stays on this PC is there from the start, the rule for the
/// people after a yes: from `init`, or from the first conversation by the topic.
#[test]
fn init_asks_what_stays_on_this_pc() {
    let some = |s: &str| Some(s.to_string());
    for lang in seogo::starter::languages() {
        let open = server::InitOptions { personal: None, ..starter(lang) };
        let option = |v: &str| server::InitOptions { private: some(v), ..starter(lang) };
        let made = |o: &server::InitOptions, typed: &str| {
            let d = tempfile::tempdir().unwrap();
            let out = init_with_options(d.path(), o, typed).unwrap();
            let ws = clean(d.path());
            let told = home(&ws).contains("memory_add(id=\"user-private\"");
            (d, ws, told, out)
        };
        for (o, typed, yes) in [
            (&open, "now\n\n\n\ninvent\nyes\n", true),
            (&open, "now\n\n\n\ninvent\n\n", true),
            (&open, "now\n\n\n\ninvent\nno\n", false),
            // nobody said yes
            (&open, "now\n\n\n\ninvent\n", false),
            (&open, "later\n", false),
            (&option("yes"), "", true),
            (&option("no"), "", false),
        ] {
            let (_d, ws, told, out) = made(o, typed);
            assert_eq!(told, yes, "{lang} {typed:?}: {out}");
            let text = |topic: &str| seogo::guide::guide(&ws, Some(topic), Some(lang)).unwrap();
            let asked = text("interview").lines().any(|l| l.starts_with("7. ") && l.contains("git"));
            assert_eq!(asked, !yes, "{lang} {typed:?}: {}", text("interview"));
            assert!(text("private").contains("`user-private`") && !text("private").contains("@ID@"), "{}", text("private"));
        }
        // said in the first conversation: the section goes to the end of the rule
        let (d, ws, _, _) = made(&option("no"), "");
        let text = seogo::guide::guide(&ws, Some("private"), Some(lang)).unwrap();
        let section = text.split_once("```markdown\n").unwrap().1.split_once("\n```").unwrap().0;
        let rule = std::fs::read_to_string(d.path().join("rules/world/RULE.md")).unwrap();
        let mut args = serde_json::json!({"type": "rule", "id": "world", "actor": "t", "docs": {"RULE.md": format!("{}\n\n{section}\n", rule.trim_end())}});
        let mut send = || {
            let v = seogo::server::call_tool(Workspace::open(d.path(), None).unwrap(), "node_update", args.clone()).unwrap();
            let v: serde_json::Value = serde_json::from_str(&v.1).unwrap();
            args["confirm"] = v["confirm"].clone();
            v
        };
        let v = send();
        let v = if v["confirm"].is_string() { send() } else { v };
        assert!(v["confirm"].is_null() && v["error"].is_null(), "{v}");
        let (by_option, _, _, _) = made(&option("yes"), "");
        let of = |d: &Path| std::fs::read_to_string(d.join("rules/world/RULE.md")).unwrap();
        assert_eq!(of(d.path()).trim_end(), of(by_option.path()).trim_end());
        // it works at once
        let v = tools::memory_add(&ws, tools::NewMemory { owner: "user-private", text: "x", source: "t", ..Default::default() }).unwrap();
        assert_eq!(v["private"], true, "{v}");
    }
    let closed = server::InitOptions { access: some("read-only"), private: some("yes"), personal: None, ..starter("en") };
    let d = tempfile::tempdir().unwrap();
    let e = init_with_options(d.path(), &closed, "").unwrap_err();
    assert!(e.contains("--private") && files(d.path()).is_empty(), "{e}");
}

/// A world of the list by its number or its id: Enter takes what the list has,
/// and each answer can be another one. A number that is not there is asked again.
#[test]
fn init_offers_worlds_to_choose_from() {
    let some = |s: &str| Some(s.to_string());
    for lang in seogo::starter::languages() {
        for (i, w) in seogo::starter::worlds(lang).unwrap().into_iter().enumerate() {
            let typed = tempfile::tempdir().unwrap();
            let o = server::InitOptions { personal: None, ..starter(lang) };
            let out = init_with_options(typed.path(), &o, &format!("now\n99\n{}\n\n\n\n\n\n", i + 1)).unwrap();
            assert!(out.contains("99") && out.contains(&w.line) && out.contains(&format!("[{}]", w.call)), "{out}");
            let option = tempfile::tempdir().unwrap();
            init_with_options(option.path(), &server::InitOptions { world: some(&w.id), ..starter(lang) }, "").unwrap();
            for root in [typed.path(), option.path()] {
                let ws = clean(root);
                let (world, user) = (kept(&ws, "world"), kept(&ws, "user"));
                assert!(world.len() == w.facts.len() + 1 && w.facts.iter().all(|f| world.contains(f)), "{world:?}");
                assert!(world.iter().any(|m| m.contains(&w.name) && m.contains(&w.line)), "{world:?}");
                assert!(user.len() == 2 && user.iter().any(|m| m.contains(&w.user)) && user.iter().any(|m| m.contains(&w.call)), "{user:?}");
                assert!(home(&ws).contains(&w.name));
            }
        }
        // one answer of its own; with another name the sentence about the old one is left out
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &server::InitOptions { world: some("ship"), world_name: some("Tin Pear"), call: some("Sora"), ..starter(lang) }, "")
            .unwrap();
        let ship = seogo::starter::worlds(lang).unwrap().into_iter().find(|w| w.id == "ship").unwrap();
        let ws = clean(d.path());
        let world = kept(&ws, "world");
        assert!(home(&ws).contains("Tin Pear") && !world.iter().any(|m| m.contains(&ship.name) || m.contains(&ship.line)), "{world:?}");
        assert!(kept(&ws, "user").iter().any(|m| m.ends_with("Sora")));
    }
}

/// The first room offers the interview: at most two times, never after a no,
/// and only where the tools can write down what comes out of it.
#[test]
fn the_first_room_offers_the_interview() {
    use serde_json::{Map, json};
    let call = r#"workspace_guide(topic="interview""#;
    for lang in seogo::starter::languages() {
        for access in ["read-only", "memory"] {
            let d = tempfile::tempdir().unwrap();
            let o = server::InitOptions { access: Some(access.into()), personal: Some("unknown".into()), ..starter(lang) };
            init_with_options(d.path(), &o, "").unwrap();
            clean(d.path());
            assert!(!std::fs::read_to_string(d.path().join("rooms/01-home/ROOM.md")).unwrap().contains(call), "{lang} {access}");
        }
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &starter(lang), "").unwrap();
        let ws = clean(d.path());
        let path = d.path().join("rooms/01-home/ROOM.md");
        let read = || std::fs::read_to_string(&path).unwrap();
        let line = read().lines().find(|l| l.contains(call)).unwrap().to_string();
        assert!(home(&ws).contains(&line) && line.contains(" 2.") && read().trim_end().ends_with(&line), "{line}");
        // nothing else to do on this PC
        std::fs::remove_file(d.path().join(".seogo/setup.toml")).unwrap();
        let next = || seogo::guide::guide(&ws, None, Some(lang)).unwrap();
        // the update that the line itself names
        let c = seogo::perms::Caller { role: "editor".into(), room: String::new(), actor: "t".into() };
        let put = |text: String| {
            assert!(line.contains(r#"node_update(type="room", id="01", actor=""#) && line.contains(r#"docs={"ROOM.md": "#), "{line}");
            // read right before, so that nothing the user wrote since is lost
            assert!(line.contains(r#"node_get(type="room", id="01", docs=["ROOM.md"])"#) && !line.contains("room_token"), "{line}");
            let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
            let docs = json!({"ROOM.md": text}).as_object().unwrap().clone();
            write::node_update(&ws, "01", Some("room"), Map::new(), docs, &o).unwrap();
        };
        // the first offer; nobody answered, so the next conversation has one more
        put(read().replace(" 2.", " 1."));
        assert!(home(&ws).contains(&line.replace(" 2.", " 1.")) && next().contains("`interview` ("));
        // the second offer, or a no: the line is gone, and nothing suggests it any more
        put(read().lines().filter(|l| !l.contains(call)).map(|l| format!("{l}\n")).collect());
        assert!(!read().contains(call) && !next().contains("`interview` (") && next().contains("`person` ("), "{}", next());
        // asked for later, the way there is still in the card of the room
        assert!(home(&ws).contains(call));
        clean(d.path());
        // what was asked in the terminal is not offered as if nobody had, and a room with a token gives it
        let of = |o: &server::InitOptions, typed: &str| {
            let d = tempfile::tempdir().unwrap();
            init_with_options(d.path(), o, typed).unwrap();
            let text = std::fs::read_to_string(d.path().join("rooms/01-home/ROOM.md")).unwrap();
            assert!(!text.contains('@'), "{text}");
            text.lines().find(|l| l.contains(call)).unwrap().to_string()
        };
        let open = server::InitOptions { personal: None, ..starter(lang) };
        assert!(!of(&open, "").contains("seogo init") && of(&open, "now\n2\n\n\n\n\nask\n").contains("seogo init"));
        assert!(of(&server::InitOptions { rooms: Some("HR".into()), ..open }, "").contains("`room_token`"));
        // the user may have said something already
        assert!(!of(&server::InitOptions { rooms: None, ..starter(lang) }, "").contains("empty"));
        // a new room does not offer it
        assert!(!std::fs::read_to_string(d.path().join("templates/room/ROOM.md")).unwrap().contains(call));
    }
}

/// The world or a room can be settled without the interview, and the line that offers it stays in the
/// file then. It is not in the card any more, and nothing else suggests the interview. (A folder of
/// 0.6.0 is the same: its line has what the one of today is told by.)
#[test]
fn a_folder_that_is_settled_does_not_offer_the_interview() {
    use serde_json::json;
    let offer = r#"docs={"ROOM.md": "#;
    let earlier = r#"- First interview: not done yet, offers left: 2. "It's pretty empty in here. Mind if I ask a few things?" Read the text with `node_get(type="room", id="01", docs=["ROOM.md"])` and send it with `node_update(type="room", id="01", actor="<your name>", docs={"ROOM.md": "<that text>"})`. After a yes read `workspace_guide(topic="interview", lang="en")` and do as it says."#;
    for lang in seogo::starter::languages() {
        for (tool, args) in [
            ("memory_add", json!({"id": "world", "text": "This world: Fernhollow, a mill town."})),
            ("node_create", json!({"type": "room", "fields": {"name": "Mill", "purpose": "the mill", "slug": "mill"}})),
        ] {
            let d = tempfile::tempdir().unwrap();
            init_with_options(d.path(), &server::InitOptions { starter: Some("all".into()), ..starter(lang) }, "").unwrap();
            std::fs::remove_file(d.path().join(".seogo/setup.toml")).unwrap();
            let path = d.path().join("rooms/01-home/ROOM.md");
            let write = |tool: &str, mut args: serde_json::Value| {
                args["actor"] = json!("t");
                let (failed, said) = server::call_tool(clean(d.path()), tool, args).unwrap();
                assert!(!failed, "{said}");
            };
            // what to call the user is written down in the first minute, and the rest is still open
            write("memory_add", json!({"id": "user", "text": "What to call the user: Fern"}));
            let first = home(&clean(d.path()));
            assert!(first.contains(offer) && !first.contains("set it up already"), "{lang}: {first}");
            write(tool, args);
            let now = std::fs::read_to_string(&path).unwrap();
            let before = now.lines().filter(|l| !l.contains(offer)).map(|l| format!("{l}\n")).collect::<String>();
            for text in
                [now.clone(), format!("{before}{earlier}\n"), format!("{before}{earlier}\n- Mine: read `workspace_guide(topic=\"interview\")` with me\n")]
            {
                std::fs::write(&path, &text).unwrap();
                let ws = clean(d.path());
                let card = home(&ws);
                assert!(!card.contains(offer) && !card.contains("offers left"), "{lang} {tool}: {card}");
                assert!(card.contains("The user has set it up already: do not offer the interview yourself"), "{lang} {tool}: {card}");
                // a second room alone says nothing about the world
                assert!(card.contains("before you have read what is written about it"), "{lang} {tool}: {card}");
                // the user's own lines are there, and the file is as it was
                assert!(before.lines().all(|l| card.contains(l)) && card.contains("- Mine: read") == text.contains("- Mine: read"), "{card}");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
                let guide = |topic| seogo::guide::guide(&ws, topic, Some(lang)).unwrap();
                assert!(!guide(None).contains("`interview` ("), "{}", guide(None));
                // asked for, it still comes, and the card says where
                assert!(card.contains(r#"workspace_guide(topic="interview")"#) && guide(Some("interview")).contains("`request_id`"));
            }
        }
    }
}

/// What the topic `interview` says to write, done through the tools: every
/// step works, and a call that is made again with its number writes nothing twice.
#[test]
fn the_interview_can_be_written_down() {
    use serde_json::json;
    for lang in seogo::starter::languages() {
        let d = tempfile::tempdir().unwrap();
        let o = server::InitOptions { personal: None, ..starter(lang) };
        init_with_options(d.path(), &o, "").unwrap();
        clean(d.path());
        // access was given, and nobody answered the rest
        let w = seogo::starter::worlds(lang).unwrap().remove(3);
        let rule = std::fs::read_to_string(d.path().join("rules/world/RULE.md")).unwrap();
        let from = rule.find("(world: ").unwrap() + "(world: ".len();
        let to = from + rule[from..].find(')').unwrap();
        let personal = seogo::starter::personal_rules(lang, true).into_iter().find(|(a, _)| *a == "invent").unwrap().1;
        let mut calls = vec![
            ("node_update", json!({"type": "rule", "id": "world", "docs": {"RULE.md": format!("{}{} {}{}", &rule[..from], w.kind, w.name, &rule[to..])}})),
            ("memory_add", json!({"id": "world", "text": w.line})),
            ("memory_add", json!({"id": "user", "text": w.call})),
            ("node_update", json!({"type": "rule", "id": "personal", "docs": {"RULE.md": personal}})),
            ("node_create", json!({"type": "room", "fields": {"name": w.room.name, "purpose": w.room.purpose, "slug": "table", "rules": ["records"]}})),
        ];
        for (i, p) in w.people.iter().enumerate() {
            let fields = json!({"name": p.name, "emoji": p.emoji, "role": p.role, "slug": format!("p{i}"), "rooms": ["01", "02"]});
            calls.push(("node_create", json!({"type": "person", "fields": fields})));
        }
        for (i, (tool, args)) in calls.iter().enumerate() {
            let mut args = args.clone();
            args["actor"] = json!("t");
            args["request_id"] = json!(format!("interview-{i}"));
            let call = || server::call_tool(clean(d.path()), tool, args.clone()).unwrap();
            let (first, again) = (call(), call());
            assert!(!first.0 && !again.0, "{tool}: {} {}", first.1, again.1);
        }
        let ws = clean(d.path());
        assert_eq!((kept(&ws, "world"), kept(&ws, "user")), (vec![w.line.clone()], vec![w.call.clone()]));
        assert_eq!(std::fs::read_to_string(d.path().join("people.jsonl")).unwrap().lines().count(), 1 + w.people.len());
        let texts = home(&ws);
        assert!(texts.contains(&w.name) && w.people.iter().all(|p| texts.contains(&p.name)), "{texts}");
    }
}

/// A wrong answer is asked for again. A wrong option, or nobody there to
/// answer again, is an error, and nothing is written.
#[test]
fn init_asks_again() {
    let d = tempfile::tempdir().unwrap();
    let answers = "people\npersonas\nkorean\nen\nmaybe\nyes\neverything\nfull\nsoon\nnow\n\n\n\nperhaps\nask\nno\nabc\n47999\n";
    let out = init_with_options(d.path(), &server::InitOptions::default(), answers).unwrap();
    for wrong in [
        "people is not one of these: notes",
        "korean is not one of these: en",
        "maybe is not one of these: all",
        "everything is not one of these: read-only",
        "soon is not one of these: later",
        "perhaps is not one of these: invent",
        "up to 65535, not abc",
    ] {
        assert!(out.contains(wrong), "{wrong}: {out}");
    }
    assert!(std::fs::read_to_string(d.path().join("seogo.toml")).unwrap().contains("port = 47999"));

    let d = tempfile::tempdir().unwrap();
    let e = init_with_options(d.path(), &server::InitOptions::default(), "people\n").unwrap_err();
    assert!(e.contains("people is not one of these"), "{e}");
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
    assert!(out.contains("No first persona is put in") && !d.path().join("people.jsonl").exists(), "{out}");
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

/// The line that offers the interview says only what is settled, and the topic
/// says what is written down already.
#[test]
fn only_what_is_settled_is_not_asked_again() {
    let some = |s: &str| Some(s.to_string());
    let made = |o: server::InitOptions, answers: &str| {
        let d = tempfile::tempdir().unwrap();
        init_with_options(d.path(), &o, answers).unwrap();
        let ws = clean(d.path());
        let text = std::fs::read_to_string(d.path().join("rooms/01-home/ROOM.md")).unwrap();
        let line = text.lines().find(|l| l.contains("offers left")).unwrap().to_string();
        let guide = seogo::guide::guide(&ws, Some("interview"), Some("en")).unwrap();
        (line, guide)
    };
    let asked = "\n2. What world the people live in: ";
    let open = server::InitOptions { personal: None, ..starter("en") };
    let (line, guide) = made(open.clone(), "later\n");
    assert!(guide.contains(asked), "{guide}");
    assert!(line.contains("not done yet, offers left") && guide.contains("Nothing is written down about the world or the user"), "{line}");
    // the answer about personal details says nothing about the world
    let (line, _) = made(starter("en"), "");
    assert!(line.contains("settled (personal details)"), "{line}");
    let (line, guide) = made(server::InitOptions { user: some("the {owner}"), ..open.clone() }, "");
    assert!(line.contains("settled (who the user is)") && guide.contains("the {owner}"), "{line}{guide}");
    assert!(guide.contains(asked), "only the user is known: {guide}");
    // everything here and now, then the world left out
    let (line, guide) = made(open.clone(), "now\n2\n\n\n\n\n\n");
    let world = seogo::starter::worlds("en").unwrap().swap_remove(1);
    assert!(line.contains("settled (the world, who the user is, personal details)"), "{line}");
    assert!(guide.contains(&world.name) && world.facts.iter().all(|f| guide.contains(&format!("\"{f}\""))), "{guide}");
    assert!(!guide.contains(asked) && guide.contains("\n2. The world: not a question any more"), "{guide}");
    let (line, _) = made(open, "now\n\n\n\n\n\n\n");
    assert!(line.contains("settled (personal details)"), "{line}");
    // the ids of the writes have the time in them
    let stamp = guide.split_once("`interview-").unwrap().1.split('-').next().unwrap();
    assert!(stamp.len() == 14 && stamp.chars().all(|c| c.is_ascii_digit()), "{stamp}");
}

/// `seogo` in the folder `at` of `d`, with folders of its own and without a terminal: (exit code, output, errors).
fn seogo(d: &Path, at: &str, args: &[&str]) -> (i32, String, String) {
    let o = command(d, env!("CARGO_BIN_EXE_seogo")).current_dir(d.join(at)).args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

fn command(d: &Path, program: &str) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    c.current_dir(d).stdin(std::process::Stdio::null()).env_remove("SEOGO_WORKSPACE").env("SEOGO_LANG", "en");
    for v in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME", "SEOGO_CONFIG_DIR", "SEOGO_STATE_DIR", "SEOGO_LOG_DIR"] {
        c.env(v, d.join("pc"));
    }
    c
}

/// `seogo init DIR` makes the folder, and the same command again joins it.
/// Without a terminal nothing is done on the PC, and the next command is told.
#[test]
fn init_makes_a_folder_and_joins_one() {
    let d = tempfile::tempdir().unwrap();
    let d = d.path();
    let (code, out, err) = seogo(d, "", &["init", "my team"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("cd \"my team\"") && out.contains("seogo setup ") && !out.contains("Done."), "{out}");
    let ws = d.join("my team");
    let before = files(&ws);
    let set = std::fs::read_to_string(ws.join(".seogo/setup.toml")).unwrap();
    // not the version that runs: a PC with an older one that reads the folder is not locked out
    assert!(set.contains(&format!("min_seogo = \"{}\"", seogo::setup::OLDEST_SEOGO)), "{set}");
    assert!(!d.join("pc").join("workspaces").exists(), "no token without a yes");

    let (code, out, err) = seogo(d, "", &["init", "my team"]);
    assert_eq!((code, files(&ws)), (0, before.clone()), "{out}{err}");
    assert!(out.contains("already") && out.contains("seogo setup "), "{out}");
    let (code, out, _) = seogo(d, "my team", &["init"]);
    assert!(code == 0 && !out.contains("cd "), "{out}");
    // options for a new folder would be ignored here
    let (code, _, err) = seogo(d, "", &["init", "my team", "--preset", "wiki"]);
    assert!(code != 0 && err.contains("for a new folder"), "{err}");
    let (code, _, err) = seogo(d, "", &["--workspace", "my team", "init", "other"]);
    assert!(code != 0 && err.contains("once") && !d.join("other").exists(), "{err}");
    // a new folder that came to nothing is gone again; one that was there stays
    std::fs::create_dir(d.join("there")).unwrap();
    for name in ["new", "there"] {
        assert_ne!(seogo(d, "", &["init", name, "--preset", "notes", "--personal", "ask"]).0, 0);
    }
    assert!(!d.join("new").exists() && d.join("there").is_dir());

    // in the language of whoever reads it, also about a folder where nothing is yet
    for (lang, next) in [("en", "Next:"), ("ko", "\u{B2E4}\u{C74C}\u{C5D0} \u{D560} \u{C77C}:")] {
        let o = command(d, env!("CARGO_BIN_EXE_seogo")).env("SEOGO_LANG", lang).args(["init", &format!("n-{lang}"), "--preset", "notes"]).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(out.contains(next) && out.contains("notes/**/*.md") && !out.contains("nothing was read from") && !out.contains("init.n"), "{out}");
        assert_eq!(out.contains("shows what it would do"), lang == "en", "{out}");
    }

    // the plan of a folder without git
    let (code, out, err) = seogo(d, "my team", &["setup"]);
    assert!(code == 0 && out.contains("\"plan\""), "{out}{err}");
}

/// A clone without `.seogo/setup.toml` gets the usual one, but only when a person says so.
#[test]
fn a_clone_without_a_setup_file_is_offered_one() {
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    init_with_options(&ws, &server::InitOptions { rooms: Some("Dev,HR".into()), port: Some("47990".into()), ..starter("en") }, "").unwrap();
    let usual = std::fs::read_to_string(ws.join(".seogo/setup.toml")).unwrap();
    std::fs::remove_file(ws.join(".seogo/setup.toml")).unwrap();
    let (code, out, err) = seogo(d.path(), "", &["init", "ws"]);
    assert!(code == 1 && out.contains("port = 47990") && out.contains("Nothing was written"), "{out}{err}");
    assert!(!ws.join(".seogo/setup.toml").exists());
    let open = Workspace::open(&ws, None).unwrap();
    let text = server::missing_setup(&open).unwrap().unwrap();
    assert_eq!(text, usual, "the same as init writes");
    server::write_setup(&open, &text).unwrap();
    assert!(server::missing_setup(&open).unwrap().is_none());
}

/// A port that a program has, or a server of another folder had, is not proposed.
#[test]
fn init_proposes_a_free_port() {
    let state = common::isolate_state().join("state");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let used = l.local_addr().unwrap().port();
    let next = seogo::service::free_port(used);
    assert!(next > used, "{next}");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("0123.start.json"), format!("{{\"port\": {next}}}")).unwrap();
    assert!(seogo::service::free_port(next) > next);
}

/// At a terminal `init` goes on with the PC. Enter at every question, which is
/// also what an agent sends that runs it there, does nothing on the PC.
#[cfg(target_os = "linux")]
#[test]
fn init_at_a_terminal_asks_before_it_changes_the_pc() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let line = format!("{} init my-team", env!("CARGO_BIN_EXE_seogo"));
    let mut p = command(d.path(), "script")
        .args(["-qec", &line, "/dev/null"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("script (util-linux) gives the command a terminal");
    p.stdin.take().unwrap().write_all("\n".repeat(30).as_bytes()).unwrap();
    let o = p.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("Now this computer") && out.contains("[y/N]"), "{out}");
    assert!(out.contains("Nothing was done on this computer") && out.contains("seogo setup --apply"), "{out}");
    assert!(d.path().join("my-team/seogo.toml").is_file() && !d.path().join("pc/workspaces").exists());
}

/// A person at a terminal who chooses a bot, and takes what is proposed for the rest with Enter: the
/// bot is in the plan. The program of the client is made up here, and only lists one bot.
#[cfg(target_os = "linux")]
#[test]
fn a_bot_chosen_at_a_terminal_stays_chosen() {
    use std::io::{BufRead, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let adapters = Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters");
    let mut all = std::fs::read_dir(adapters).unwrap().filter_map(|e| std::fs::read_to_string(e.unwrap().path().join("adapter.toml")).ok());
    let client: toml::Table = toml::from_str(&all.next().unwrap()).unwrap();
    let of = |k: &str| client[k].as_str().unwrap().to_string();
    let (bin, bots) = (d.path().join("bin"), d.path().join("pc").join(of("present").trim_start_matches("~/")).join("helper"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&bots).unwrap();
    std::fs::write(bots.join("SOUL.md"), "Helps.\n").unwrap();
    let program = bin.join(of("linux"));
    let says = r#"#!/bin/sh
case "$1 $2" in
"bot list") echo '{"ok":true,"result":{"bots":[{"id":"b1","name":"helper"}]}}' ;;
"bot tools") echo '{"ok":true,"result":{"own":[]}}' ;;
"bot chats") echo '{"ok":true,"result":{"chats":[]}}' ;;
"automations list") echo '{"ok":true,"result":{"automations":[]}}' ;;
*) echo "not here: $*" >&2; exit 1 ;;
esac
"#;
    std::fs::write(&program, says).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    init_with_options(&d.path().join("ws"), &starter("en"), "").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut p = command(d.path(), "timeout")
        .env("PATH", path)
        .args(["--foreground", "60", "script", "-qec", &format!("{} init ws", env!("CARGO_BIN_EXE_seogo")), "/dev/null"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("script (util-linux) gives the command a terminal");
    let (mut to, mut from) = (p.stdin.take().unwrap(), std::io::BufReader::new(p.stdout.take().unwrap()));
    // each answer is typed when its question is there; when it does not come, the end of the time ends this
    let mut all = String::new();
    let mut until = |what: &[&str]| {
        let mut seen = Vec::new();
        while !what.iter().any(|w| String::from_utf8_lossy(&seen).contains(w)) {
            let some = from.fill_buf().unwrap();
            assert!(!some.is_empty(), "no {what:?} in {}", String::from_utf8_lossy(&seen));
            let one = some[0];
            seen.push(one);
            from.consume(1);
        }
        let seen = String::from_utf8_lossy(&seen).to_string();
        all.push_str(&seen);
        seen.contains(what[0])
    };
    until(&[&format!("Which bot of {}", of("title"))]);
    until(&["Number:"]);
    to.write_all(b"helper\n").unwrap();
    until(&["(Enter: en)"]);
    until(&["Number:"]);
    to.write_all(b"\n").unwrap();
    // what else is asked (every day, the name of this computer) has an Enter too
    while !until(&["[y/N]", "Number:", "only a number)"]) {
        to.write_all(b"\n").unwrap();
    }
    to.write_all(b"n\n").unwrap();
    drop(to);
    let mut rest = String::new();
    from.read_to_string(&mut rest).unwrap();
    assert!(p.wait().unwrap().success(), "{all}{rest}");
    assert!(all.contains("Give helper the tools of seogo") && all.contains("instructions of helper"), "{all}");
    assert!(rest.contains("Nothing was done on this computer") && !d.path().join("pc/workspaces").exists(), "{rest}");
}

/// "Done." is said only when the server answers. This PC (a container, or a user
/// without systemd) has nothing that starts it, or the folder does not want that.
#[cfg(target_os = "linux")]
#[test]
fn init_says_when_the_server_does_not_run() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let ws = d.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let port = seogo::service::free_port(41000);
    init_with_options(&ws, &server::InitOptions { port: Some(port.to_string()), ..starter("en") }, "").unwrap();
    let set = std::fs::read_to_string(ws.join(".seogo/setup.toml")).unwrap();
    assert!(set.contains("autostart = true"), "{set}");
    std::fs::write(ws.join(".seogo/setup.toml"), set.replace("autostart = true", "autostart = false")).unwrap();
    let init = || {
        let line = format!("{} init ws", env!("CARGO_BIN_EXE_seogo"));
        let mut c = command(d.path(), "script");
        c.args(["-qec", &line, "/dev/null"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut p = c.spawn().expect("script (util-linux) gives the command a terminal");
        // n: no agent program, and yes to the plan
        p.stdin.take().unwrap().write_all("y\n".repeat(10).as_bytes()).unwrap();
        let o = p.wait_with_output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string())
    };
    // the first time it does the plan, the second time nothing is left to do
    for _ in 0..2 {
        let (ok, out) = init();
        assert!(ok && !out.contains("Done.") && out.contains("the server does not run") && out.contains("seogo serve --http"), "{out}");
    }
    let mut s = command(d.path(), env!("CARGO_BIN_EXE_seogo"));
    let mut s = s.args(["--workspace", "ws", "serve", "--http"]).stderr(std::process::Stdio::null()).spawn().unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while seogo(d.path(), "ws", &["status"]).0 != 0 {
        assert!(std::time::Instant::now() < until && s.try_wait().unwrap().is_none(), "the server answers");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (ok, out) = init();
    let _ = s.kill();
    let _ = s.wait();
    assert!(ok && out.contains("Done."), "{out}");
}

/// What `init` looks at in the end: a server that reads is not one that answers.
#[test]
fn a_server_that_reads_does_not_answer_yet() {
    use seogo::setup::{ServerIs, server_is};
    let fx = common::fixture();
    assert_eq!(server_is(&fx.ws).unwrap(), ServerIs::Off);
    let state = common::isolate_state().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let file = |ext: &str| state.join(format!("{}.{ext}", server::instance_key(fx.root())));
    std::fs::write(file("start.json"), "{\"state\": \"reading\", \"pid\": 1}").unwrap();
    let held = seogo::txn::lock_file(&file("start.lock"), std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(server_is(&fx.ws).unwrap(), ServerIs::Reading);
    drop(held);
    assert_eq!(server_is(&fx.ws).unwrap(), ServerIs::Off);
    let _held = seogo::txn::lock_file(&file("lock"), std::time::Duration::from_secs(5)).unwrap();
    std::fs::write(file("json"), "{\"port\": 1}").unwrap();
    assert_eq!(server_is(&fx.ws).unwrap(), ServerIs::Reading, "it has the port, and does not answer");
}

/// The bot that sets seogo up reads its commands in the README: that line makes the folder and asks nothing.
#[test]
fn the_command_for_a_bot_in_the_readme_makes_a_folder() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"));
    for (file, lang) in [("README.md", "en"), ("README.ko.md", "ko")] {
        let Ok(readme) = std::fs::read_to_string(format!("{root}/{file}")) else { continue };
        let line = readme.lines().find_map(|l| l.split('`').find(|c| c.starts_with("seogo init \"$HOME"))).unwrap_or_else(|| panic!("{file}"));
        let words: Vec<&str> = line.split_whitespace().collect();
        let of = |name: &str| words.iter().position(|w| *w == name).map(|i| words[i + 1].to_string());
        assert_eq!((words.len(), of("--lang").as_deref()), (9, Some(lang)), "{line}");
        let o = server::InitOptions { preset: of("--preset"), lang: of("--lang"), access: of("--access"), ..Default::default() };
        let d = tempfile::tempdir().unwrap();
        init_with_options(&d.path().join("my-team"), &o, "").unwrap();
        let ws = Workspace::open(&d.path().join("my-team"), None).unwrap();
        assert!(ws.config().unwrap().write.enabled && tools::check(&ws).unwrap()["ok"] == true);
    }
}

/// Nothing is made before the last answer, and after the language is chosen every question is in it.
#[test]
fn init_asks_first_and_in_one_language() {
    let d = tempfile::tempdir().unwrap();
    let to = d.path().join("team");
    let o = server::InitOptions { preset: Some("personas".into()), ..Default::default() };
    // a wrong last answer, and nobody who gives another one
    let e = init_with_options(&to, &o, "ko\n\n\n\nno port").unwrap_err();
    assert!(e.contains("port") && !to.exists(), "{e}");
    let hangul = |l: &&str| l.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
    // (what is written after a question is on its line; the words to choose from are the same in every language)
    let other = |said: &str| -> Vec<String> {
        let after = said.split_once("en | ko").unwrap().1.split_once('\n').map_or("", |x| x.1).to_string();
        let parts = after.lines().flat_map(|l| l.split("]: ")).filter(|l| !hangul(l) && !l.contains(" | "));
        parts.filter(|l| l.contains(' ') || l.starts_with("personal") || l.starts_with("world")).map(String::from).collect()
    };
    for (n, access) in ["full", "read-only", "maybe\nmemory", "full\nnow\n99\n2", "full\nnow\n1"].into_iter().enumerate() {
        let to = d.path().join(n.to_string());
        let said = init_with_options(&to, &o, &format!("ko\nall\n{access}\n\n\n\n\n\n\n\n\n\n")).unwrap_or_else(|e| panic!("{access:?}: {e}"));
        assert!(other(&said).is_empty(), "{access}: {:?}", other(&said));
        assert!(!said.contains("init."), "a sentence without a text: {said}");
        assert!(tools::check(&Workspace::open(&to, None).unwrap()).unwrap()["ok"] == true);
    }
}

/// The way to a pack, up to the place where nobody answers any more.
#[test]
fn init_asks_for_a_pack_in_one_language() {
    let d = tempfile::tempdir().unwrap();
    let o = server::InitOptions { preset: Some("personas".into()), ..Default::default() };
    let e = init_with_options(&d.path().join("team"), &o, "ko\nall\nfull\nnow\n6\nnowhere\n").unwrap_err();
    assert!(e.starts_with("nowhere: ") && !e.contains("is not there"), "{e}");
    let wiki = server::InitOptions { preset: Some("wiki".into()), ..Default::default() };
    let e = init_with_options(&d.path().join("wiki"), &wiki, "memory\n").unwrap_err();
    assert!(e.contains("read-only") && e.contains("wiki"), "{e}");
}

/// A folder where nothing could be written down got the text for that, which nobody chose either.
#[test]
fn the_interview_asks_when_writing_is_turned_on_later() {
    let d = tempfile::tempdir().unwrap();
    let some = |s: &str| Some(s.to_string());
    let o = |access| server::InitOptions { preset: some("personas"), lang: some("en"), access: some(access), ..Default::default() };
    init_with_options(&d.path().join("closed"), &o("read-only"), "").unwrap();
    init_with_options(&d.path().join("open"), &o("full"), "").unwrap();
    std::fs::copy(d.path().join("open/seogo.toml"), d.path().join("closed/seogo.toml")).unwrap();
    std::fs::create_dir_all(d.path().join("closed/rules/world")).unwrap();
    std::fs::copy(d.path().join("open/rules/world/RULE.md"), d.path().join("closed/rules/world/RULE.md")).unwrap();
    let ws = Workspace::open(&d.path().join("closed"), None).unwrap();
    let text = seogo::guide::guide(&ws, Some("interview"), Some("en")).unwrap();
    assert!(text.lines().find(|l| l.starts_with("6. ")).unwrap().contains("`invent`"), "{text}");
}

/// What was chosen when the folder was made is not asked again; what `init` wrote because nobody said anything is.
#[test]
fn the_interview_leaves_out_the_personal_details_when_they_are_chosen() {
    for (personal, asked) in [(None, true), (Some("unknown"), false), (Some("ask"), false), (Some("invent"), false)] {
        for lang in ["en", "ko"] {
            let d = tempfile::tempdir().unwrap();
            let some = |s: &str| Some(s.to_string());
            let o = server::InitOptions {
                preset: some("personas"),
                lang: some(lang),
                access: some("full"),
                personal: personal.map(String::from),
                ..Default::default()
            };
            init_with_options(d.path(), &o, "").unwrap();
            let ws = Workspace::open(d.path(), None).unwrap();
            let text = seogo::guide::guide(&ws, Some("interview"), Some(lang)).unwrap();
            let six = text.lines().find(|l| l.starts_with("6. ")).unwrap();
            assert_eq!(six.contains("`invent`"), asked, "{personal:?} {lang}: {six}");
            // a text of the guide that was put in later counts as chosen too
            if asked {
                let topic = seogo::guide::guide(&ws, Some("personal"), Some(lang)).unwrap();
                let rule = topic.split("```markdown\n").nth(3).unwrap().split("\n```").next().unwrap();
                put(d.path(), "rules/personal/RULE.md", rule);
                let text = seogo::guide::guide(&Workspace::open(d.path(), None).unwrap(), Some("interview"), Some(lang)).unwrap();
                assert!(!text.lines().find(|l| l.starts_with("6. ")).unwrap().contains("`invent`"), "{text}");
            }
        }
    }
}
