//! Expressions: other faces of somebody, which the card names and an answer may have. What is
//! registered, what the card says, turning them off, and where they go. Everybody here is made up.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/pack_pc.rs"]
mod pack_pc;

use bad_pack::Pack;
use pack_pc::Pc;
use seogo::store::Workspace;
use seogo::write::{self, Also, RegisterArgs};
use seogo::{guide, resources, tools};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A word of another alphabet, whole and in parts.
const SMILE: &str = "\u{C6C3}\u{C74C}";
const SMILE_IN_PARTS: &str = "\u{110B}\u{116E}\u{11BA}\u{110B}\u{1173}\u{11B7}";
const NO: &str = "<!-- seogo:no-expressions -->";
const YES: &str = "<!-- seogo:expressions -->";

fn new(dir: &Path) -> Workspace {
    common::isolate_state();
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("one"),
        lang: some("en"),
        access: some("full"),
        personal: some("ask"),
        ..Default::default()
    };
    std::fs::create_dir_all(dir).unwrap();
    seogo::server::init_options(dir, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
    std::fs::create_dir_all(dir.join("inbox")).unwrap();
    Workspace::open(dir, None).unwrap()
}

/// The left half is red, the right one blue, with eyes of this colour.
fn svg(eyes: &str, side: usize) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 {side}"><rect width="256" height="{side}" fill="#e01010"/><rect x="256" width="256" height="{side}" fill="#1010e0"/><g id="eyes" fill="{eyes}"><circle cx="200" cy="200" r="20"/></g></svg>"##
    )
}

/// The place of a new file in the inbox.
fn file(ws: &Workspace, name: &str, data: impl AsRef<[u8]>) -> String {
    std::fs::write(ws.root.join("inbox").join(name), data).unwrap();
    format!("inbox/{name}")
}

fn register(ws: &Workspace, kind: &str, source: &str, fields: Value, face: Option<&[u32]>) -> Result<Value, String> {
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "resource_register", dry_run: false, confirm: None, date: None };
    let fields = fields.as_object().unwrap().clone();
    let a = RegisterArgs { owner: "0001", kind, path: None, source: Some(source), description: "a face" };
    write::resource_register_as(ws, &a, &Also { fields: Some(&fields), face, ..Default::default() }, &o)
}

fn add(ws: &Workspace, name: &str, eyes: &str) -> Value {
    let source = file(ws, &format!("x{}.svg", &eyes[1..]), svg(eyes, 512));
    register(ws, "expression", &source, json!({"expression": name}), None).unwrap()
}

fn portrait(ws: &Workspace, face: Option<&[u32]>) -> Value {
    let source = file(ws, "plain.svg", svg("#ffffff", 512));
    register(ws, "portrait", &source, json!({}), face).unwrap()
}

fn change(ws: &Workspace, id: &Value, fields: Value, status: Option<&str>) -> Result<Value, String> {
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "resource_update", dry_run: false, confirm: None, date: None };
    let (ids, fields) = ([id.as_str().unwrap().to_string()], fields.as_object().unwrap().clone());
    write::resource_change(ws, &resources::Change { ids: &ids, fields: &fields, status, ..Default::default() }, &o)
}

fn card(ws: &Workspace) -> String {
    let text = tools::bundle(ws, "session", "01", &["0001".to_string()], &[]).unwrap();
    text.split("\n# Rules").next().unwrap().to_string()
}

/// The plain face that the card has, and the names behind it.
fn faces(card: &str) -> (PathBuf, Vec<String>) {
    let l = card.lines().find(|l| l.contains("![")).unwrap_or_else(|| panic!("{card}"));
    let (line, names) = l.split_once(" | ").unwrap_or((l, ""));
    let path = line.split_once("](").unwrap().1.strip_suffix(')').unwrap().replace("%20", " ");
    (PathBuf::from(path), names.split(", ").filter(|n| !n.is_empty()).map(Into::into).collect())
}

/// The file that an answer shows for an expression, as the card says it is made.
fn of(plain: &Path, name: &str) -> PathBuf {
    PathBuf::from(plain.to_str().unwrap().replace(".webp", &format!(".{name}.webp")))
}

/// Which colour is at the left and at the right edge of a small picture.
fn edges(p: &Path) -> String {
    let b = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).unwrap();
    let (w, h) = d.dimensions();
    assert_eq!((w, h), (160, 160));
    let mut data = vec![0; d.output_buffer_size().unwrap()];
    d.read_image(&mut data).unwrap();
    let n = if d.has_alpha() { 4 } else { 3 };
    let at = |x: usize| {
        let i = (80 * 160 + x) * n;
        if data[i] > data[i + 2] { 'r' } else { 'b' }
    };
    [at(4), at(155)].iter().collect()
}

fn write_text(ws: &Workspace, ty: &str, id: &str, doc: &str, change: impl Fn(&str) -> String) {
    let c = common::hr();
    let s = ws.snapshot().unwrap();
    let old = s.graph.nodes[s.graph.node(ty, id).unwrap()].doc(doc).unwrap().text().to_string();
    let docs = [(doc.to_string(), json!(change(&old)))].into_iter().collect();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(ws, id, Some(ty), Default::default(), docs, &o).unwrap();
}

#[test]
fn what_an_expression_may_be_called() {
    let most = "x".repeat(24);
    for (name, want) in [
        ("smile", "smile"),
        ("Smile-2", "Smile-2"),
        (SMILE, SMILE),
        (SMILE_IN_PARTS, SMILE),
        (&most, &most),
        (&SMILE.repeat(12), &SMILE.repeat(12)),
        ("\u{917}\u{941}\u{938}\u{94D}\u{938}\u{93E}", "\u{917}\u{941}\u{938}\u{94D}\u{938}\u{93E}"),
    ] {
        assert_eq!(seogo::faces::expression(name).as_deref(), Ok(want), "{name}");
    }
    let long = "x".repeat(25);
    for name in [
        "",
        " ",
        "-",
        "-a",
        "a b",
        "a.b",
        "a/b",
        "..",
        "a\\b",
        "a|b",
        "a,b",
        "a_b",
        "a)",
        "%41",
        "\u{1F600}",
        "\u{3164}",
        "a\u{3164}",
        "a\u{FE0F}",
        "a\u{200D}",
        &long,
    ] {
        assert!(seogo::faces::expression(name).is_err(), "{name:?}");
    }
}

/// To the byte: what the card of a folder says does not change because this kind is there.
#[test]
fn a_card_without_expressions_stays_the_same() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let was = card(&ws);
    assert!(!was.contains(" | ") && !was.contains("expression"), "{was}");
    let plain = faces(&was).0;
    let settings = std::fs::read_to_string(ws.root.join("seogo.toml")).unwrap();
    let without: String = settings.lines().filter(|l| !l.contains("name = \"expression\"")).map(|l| format!("{l}\n")).collect();
    assert_ne!(settings, without);
    std::fs::write(ws.root.join("seogo.toml"), &without).unwrap();
    let old = Workspace::open(d.path(), None).unwrap();
    assert_eq!(card(&old), was);
    // there the guide offers the kind and changes nothing; the folder with the line has it
    let text = guide::guide(&old, Some("photos"), Some("en")).unwrap();
    let line = settings.lines().find(|l| l.contains("name = \"expression\"")).unwrap().trim().trim_end_matches(',');
    assert!(text.contains(line), "{text}");
    std::fs::write(ws.root.join("seogo.toml"), &settings).unwrap();
    let ws = Workspace::open(d.path(), None).unwrap();
    let text = guide::guide(&ws, Some("photos"), Some("en")).unwrap();
    assert!(!text.contains(line) && text.contains("`kind=\"expression\"`") && text.contains("- Expressions: 0"), "{text}");

    // one that is taken out again leaves the card as it was, with the same small picture
    let v = add(&ws, "smile", "#00ff00");
    assert_ne!(card(&ws), was);
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "resource_delete", dry_run: false, confirm: None, date: None };
    write::resource_delete(&ws, v["id"].as_str().unwrap(), "not needed", false, &o).unwrap();
    assert_eq!(card(&ws), was);
    assert_eq!(faces(&was).0, plain);
}

#[test]
fn the_card_names_them_and_their_files_are_there() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(&d.path().join("my team"));
    portrait(&ws, Some(&[0, 0, 500]));
    let before = faces(&card(&ws)).0;
    let v = add(&ws, SMILE_IN_PARTS, "#00ff00");
    assert_eq!(edges(Path::new(v["look_at"]["small_face"].as_str().unwrap())), "rr", "cut like the portrait: {v}");
    add(&ws, "thinking", "#00ffff");
    let c = card(&ws);
    let (plain, names) = faces(&c);
    assert_eq!(names, ["thinking", SMILE]);
    assert_ne!(plain, before, "the set has a name of its own");
    assert!(c.matches("There are no other names").count() == 1 && c.contains("`.thinking.webp`"), "{c}");
    for p in [plain.clone(), of(&plain, SMILE), of(&plain, "thinking")] {
        assert_eq!(edges(&p), "rr", "{}", p.display());
    }
    assert_eq!(card(&ws), c, "a second call says the same");

    // another size: nobody knows where the face is, unless it is said
    let wide = file(&ws, "high.svg", svg("#00aa00", 600));
    register(&ws, "expression", &wide, json!({"expression": "surprise"}), None).unwrap();
    let (next, _) = faces(&card(&ws));
    assert_ne!(next, plain, "any change gives all of them another name");
    assert_eq!((edges(&next), edges(&of(&next, "thinking")), edges(&of(&next, "surprise"))), ("rr".into(), "rr".into(), "rb".into()));
    let own = file(&ws, "own.svg", svg("#00aa77", 512));
    register(&ws, "expression", &own, json!({"expression": "surprise"}), Some(&[500, 0, 500])).unwrap();
    let (next, _) = faces(&card(&ws));
    assert_eq!(edges(&of(&next, "surprise")), "bb", "its own square counts");

    // one that cannot be read is not named; the others are
    let path = add(&ws, "sad", "#aaaaaa")["path"].as_str().unwrap().to_string();
    for bad in [Some(&b"RIFF\0\0\0\0WEBPbroken"[..]), None] {
        match bad {
            Some(b) => std::fs::write(ws.root.join(&path), b).unwrap(),
            None => std::fs::remove_file(ws.root.join(&path)).unwrap(),
        }
        let (plain, names) = faces(&card(&ws));
        assert_eq!(names, ["surprise", "thinking", SMILE]);
        assert!(names.iter().all(|n| of(&plain, n).is_file()));
    }
    // a portrait that cannot be read: nobody makes the small ones of the expressions then
    let small = || std::fs::read_dir(ws.root.join(".seogo/local/faces")).unwrap().flatten().filter(|f| f.metadata().unwrap().len() > 0).count();
    let (was, face) = (small(), std::fs::read_dir(ws.root.join("people/0001-guide/portrait")).unwrap().flatten().map(|f| f.path()));
    let face = face.into_iter().find(|p| p.extension().is_some_and(|e| e == "webp")).unwrap();
    std::fs::write(face, b"RIFF\0\0\0\0WEBPbroken").unwrap();
    assert!(!card(&ws).contains("![") && small() == was);
    // without a portrait there is nothing to choose from
    let all = std::fs::read_dir(ws.root.join("people/0001-guide/portrait")).unwrap().flatten().map(|f| f.path());
    all.for_each(|p| std::fs::remove_file(p).unwrap());
    let c = card(&ws);
    assert!(!c.contains("![") && !c.contains("expression"), "{c}");
}

#[test]
fn one_of_each_name() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let a = add(&ws, "smile", "#00ff00");
    let first = faces(&card(&ws)).0;
    let other = add(&ws, "thinking", "#00ffff");
    assert!(other["archived"].is_null(), "{other}");
    let b = add(&ws, "Smile", "#aaaaaa");
    assert_eq!(b["archived"], json!([a["id"]]), "{b}");
    assert!(ws.root.join(a["path"].as_str().unwrap()).is_file(), "the file stays");
    let now = faces(&card(&ws));
    assert!(now.0 != first && now.1 == ["Smile", "thinking"], "{now:?}");
    // the one before comes back in its place
    let v = change(&ws, &a["id"], json!({}), Some("active")).unwrap();
    assert_eq!(v["archived"], json!([b["id"]]), "{v}");
    // another name for one: the one that had it goes
    let v = change(&ws, &a["id"], json!({"expression": "thinking"}), None).unwrap();
    assert_eq!(v["archived"], json!([other["id"]]), "{v}");
    assert_eq!(faces(&card(&ws)).1, ["thinking"]);
    for bad in [json!({"expression": "a.b"}), json!({"expression": ["a"]}), json!({"expression": ""})] {
        assert!(change(&ws, &a["id"], bad.clone(), None).is_err(), "{bad}");
    }
    let source = file(&ws, "new.svg", svg("#123456", 512));
    for bad in [json!({}), json!({"expression": "a b"}), json!({"expression": 3})] {
        let e = register(&ws, "expression", &source, bad.clone(), None).unwrap_err();
        assert!(e.contains("24 letters"), "{bad}: {e}");
    }
    assert_eq!(tools::check(&ws).unwrap()["ok"], true);
}

/// An older seogo knows only files of a kind: both stay in the registry, and the later one counts.
#[test]
fn two_of_one_name_by_an_older_seogo() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let a = add(&ws, "smile", "#00ff00");
    let b = add(&ws, "joy", "#00ffff");
    let c = add(&ws, "calm", "#aaaaaa");
    let log = ws.root.join("resources.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, text.replace("\"joy\"", "\"smile\"").replace("\"calm\"", "\"a b\"")).unwrap();
    let ws = Workspace::open(d.path(), None).unwrap();
    let (plain, names) = faces(&card(&ws));
    assert_eq!(names, ["smile"], "one without a usable name is not named");
    assert!(of(&plain, "smile").is_file());
    let told = tools::check(&ws).unwrap();
    assert_eq!(told["ok"], true, "{told}");
    let all = told.to_string();
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    assert!(all.contains(&format!("{} (expression; {} was chosen later)", id(&a), id(&b))), "{told}");
    assert!(!all.contains(&format!("{} (expression", id(&b))) && all.contains(&id(&c)), "{told}");
    // a new one takes the place of both
    let v = add(&ws, "smile", "#345678");
    let gone: std::collections::BTreeSet<&str> = v["archived"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(gone, [&a, &b].iter().map(|v| v["id"].as_str().unwrap()).collect());
}

/// Two computers: one gives an older picture the name of one that the other registered meanwhile.
#[test]
fn a_new_name_counts_from_when_it_was_given() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let a = add(&ws, "joy", "#00ff00");
    let b = add(&ws, "smile", "#00ffff");
    change(&ws, &a["id"], json!({"expression": "smile"}), None).unwrap();
    // (the line that only the first one could write, had it known)
    let log = ws.root.join("resources.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    let merged: String = text.lines().filter(|l| !l.contains("\"op\": \"archive\"")).map(|l| format!("{l}\n")).collect();
    assert_ne!(merged, text);
    std::fs::write(&log, merged).unwrap();
    let told = tools::check(&Workspace::open(d.path(), None).unwrap()).unwrap().to_string();
    let want = format!("{} (expression; {} was chosen later)", b["id"].as_str().unwrap(), a["id"].as_str().unwrap());
    assert!(told.contains(&want), "{told}");
}

/// The card names twelve, so no thirteenth puts one of them out without a word.
#[test]
fn twelve_of_one_person() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    let all: Vec<Value> = (10..22).map(|i| add(&ws, &format!("m{i}"), &format!("#0000{i}"))).collect();
    let source = file(&ws, "more.svg", svg("#123456", 512));
    let more = |name: &str| register(&ws, "expression", &source, json!({"expression": name}), None);
    let e = more("angry").unwrap_err();
    assert!(e.contains("12 expressions") && e.contains("resource_delete"), "{e}");
    // another picture of one that is there is no new one
    assert_eq!(more("M10").unwrap()["archived"], json!([all[0]["id"]]));
    // nor does one come back as a thirteenth; in the place of another one it does
    let e = change(&ws, &all[0]["id"], json!({"expression": "angry"}), Some("active")).unwrap_err();
    assert!(e.contains("12 expressions"), "{e}");
    change(&ws, &all[0]["id"], json!({"expression": "m11"}), Some("active")).unwrap();
    change(&ws, &all[0]["id"], json!({"expression": "angry"}), None).unwrap();
    let e = change(&ws, &all[1]["id"], json!({}), Some("active"));
    assert!(e.is_err(), "angry has the place of m11: {e:?}");
    // two computers can have more together: that is told
    let log = ws.root.join("resources.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, text.lines().filter(|l| !l.contains("\"op\": \"archive\"")).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let told = tools::check(&Workspace::open(d.path(), None).unwrap()).unwrap();
    assert!(told["ok"] == true && told.to_string().contains("0001 has 13 expressions, and answers use the first 12"), "{told}");
}

#[test]
fn off_and_on() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let plain = card(&ws);
    add(&ws, "smile", "#00ff00");
    let with = card(&ws);
    let text = || guide::guide(&ws, Some("faces"), Some("en")).unwrap();
    assert!(text().contains("- Expressions: with expressions. People who have some: 1") && text().contains(NO), "{}", text());
    // everywhere: the faces stay, and are the ones of before
    write_text(&ws, "rule", "common", "RULE.md", |t| format!("{t}- Expressions: none {NO}\n"));
    assert_eq!(faces(&card(&ws)).0, faces(&plain).0);
    assert_eq!(faces(&card(&ws)).1, [""; 0]);
    assert!(text().contains("without expressions, by the rule `common`") && text().contains("Every room: with faces"), "{}", text());
    // this room has them
    write_text(&ws, "room", "01", "ROOM.md", |t| format!("{t}\n- Expressions: on {YES}\n"));
    assert_eq!(faces(&card(&ws)), faces(&with));
    assert!(text().contains("(01): with expressions"), "{}", text());
    write_text(&ws, "rule", "common", "RULE.md", |t| t.replace(NO, ""));
    write_text(&ws, "room", "01", "ROOM.md", |t| t.replace(YES, NO));
    assert!(faces(&card(&ws)).1.is_empty() && text().contains("(01): without expressions"), "{}", text());
    write_text(&ws, "room", "01", "ROOM.md", |t| t.replace(NO, ""));
    assert_eq!(faces(&card(&ws)), faces(&with));
    // without faces there are none, whatever is said of them
    write_text(&ws, "room", "01", "ROOM.md", |t| format!("{t}\n{YES}\n<!-- seogo:no-faces -->\n"));
    assert!(!card(&ws).contains("![") && !card(&ws).contains(".webp"), "{}", card(&ws));
    assert!(text().contains("(01): without faces\n"), "{}", text());
    write_text(&ws, "rule", "common", "RULE.md", |t| t.replace("<!-- seogo:faces -->", "<!-- seogo:no-faces -->"));
    assert!(text().contains("- Expressions: with expressions, where there are faces"), "{}", text());
}

/// A picture that is deleted for good leaves no small one.
#[test]
fn deleted_for_good() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    let settings = std::fs::read_to_string(ws.root.join("seogo.toml")).unwrap();
    std::fs::write(ws.root.join("seogo.toml"), settings.replace("{_path}/expression/{file}", "moods/{file}").replace("\"resource_delete:purge\", ", ""))
        .unwrap();
    let ws = Workspace::open(d.path(), None).unwrap();
    portrait(&ws, None);
    let v = add(&ws, "smile", "#00ff00");
    let small = of(&faces(&card(&ws)).0, "smile");
    assert!(small.is_file());
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "resource_delete", dry_run: false, confirm: None, date: None };
    write::resource_delete(&ws, v["id"].as_str().unwrap(), "a slip", true, &o).unwrap();
    assert!(!ws.root.join(v["path"].as_str().unwrap()).exists() && !small.exists());
}

// ------------------------------------------------------------------ where they go

fn home(pc: &Pc, folder: &str, tool: &str, mut args: Value) -> Value {
    if tool != "resource_list" {
        (args["room"], args["actor"]) = (json!("Home"), json!("tester"));
    }
    let v = pc.run(&["--workspace", folder, "call", tool, "--json", &args.to_string()]).unwrap_or_else(|e| panic!("{tool}: {e}"));
    assert!(v.get("error").is_none(), "{tool}: {v}");
    v
}

fn done(pc: &Pc, folder: &str, args: &[&str]) -> Value {
    let args = [&["--workspace", folder], args].concat();
    let shown = pc.run(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    let code = shown["confirm"].as_str().unwrap_or_else(|| panic!("no code: {shown}"));
    let v = pc.run(&[&args[..], &["--confirm", code]].concat()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(v["ok"], true, "{v}");
    v
}

/// Sora (0002), with a portrait and two expressions.
fn village() -> Pc {
    let pc = Pc::new(&Pack::good());
    pc.init(&[]);
    let new = json!({"type": "person", "fields": {"name": "Sora", "emoji": "\u{1F35E}", "role": "Baker", "slug": "sora", "rooms": ["01"]},
        "docs": {"PROFILE.md": "# Sora\n\n- Voice: chatty\n"}});
    home(&pc, "village", "node_create", new);
    for (kind, name, eyes) in [("portrait", "", "#ffffff"), ("expression", SMILE, "#00ff00"), ("expression", "thinking", "#00ffff")] {
        std::fs::write(pc.at("w/village/x.svg"), svg(eyes, 512)).unwrap();
        let fields = if name.is_empty() { json!({}) } else { json!({"expression": name}) };
        home(&pc, "village", "resource_register", json!({"id": "0002", "kind": kind, "source": "x.svg", "text": format!("Sora {name}"), "fields": fields}));
    }
    std::fs::remove_file(pc.at("w/village/x.svg")).unwrap();
    pc
}

/// The names in the card of Sora, whose files are all there.
fn named(pc: &Pc, folder: &str, id: &str) -> Vec<String> {
    let args = json!({"name": "session", "id": "01", "ids": [id]}).to_string();
    let o = pc.command(&["--workspace", folder, "call", "context_bundle", "--json", &args]).output().unwrap();
    let text = String::from_utf8(o.stdout).unwrap().replace("\\n", "\n");
    let (plain, names) = faces(text.split("# Rules").next().unwrap());
    assert!(plain.is_file() && names.iter().all(|n| of(&plain, n).is_file()), "{text}");
    names
}

/// A picture that was another expression: the answer says how it gets the name that was asked for.
#[test]
fn the_same_picture_under_another_name() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path());
    portrait(&ws, None);
    let first = add(&ws, "smile", "#00ff00");
    let again = |name: &str| register(&ws, "expression", "inbox/x00ff00.svg", json!({"expression": name}), None).unwrap_err();
    assert!(again("joy").contains(r#"is the expression smile of 0001 already; resource_update with id ="#));
    assert!(again("joy").contains(r#"fields = {"expression":"joy"}"#));
    assert!(again("smile").ends_with("is the expression of 0001 already"));
    add(&ws, "smile", "#00ffff");
    assert!(again("joy").contains(r#"status = "active" and fields = {"expression":"joy"} brings it back"#));
    change(&ws, &first["id"], json!({"expression": "joy"}), Some("active")).unwrap();
    assert_eq!(faces(&card(&ws)).1, ["joy", "smile"]);
    // written in parts it is the same name, and it is kept whole
    change(&ws, &first["id"], json!({"expression": SMILE_IN_PARTS}), None).unwrap();
    assert!(again(SMILE).ends_with("is the expression of 0001 already"), "{}", again(SMILE));
    let other = add(&ws, SMILE_IN_PARTS, "#aaaaaa");
    let text = std::fs::read_to_string(ws.root.join("resources.jsonl")).unwrap();
    assert!(text.contains(SMILE) && !text.contains(SMILE_IN_PARTS) && other["archived"] == json!([first["id"]]), "{other}");
    // one that an older seogo took without a name
    std::fs::write(ws.root.join("resources.jsonl"), text.replace("\"expression\": \"smile\"", "\"x\": 1")).unwrap();
    assert!(again("joy").contains(r#"fields = {"expression":"joy"} brings it back"#), "{}", again("joy"));
}

#[test]
fn undo_rename_rest_and_backup() {
    let pc = village();
    let both = ["thinking", SMILE];
    assert_eq!(named(&pc, "village", "0002"), both);
    // a new one and back
    std::fs::write(pc.at("w/village/x.svg"), svg("#aaaaaa", 512)).unwrap();
    let args = json!({"id": "0002", "kind": "expression", "source": "x.svg", "text": "Sora thinks", "fields": {"expression": "thinking"}});
    let v = home(&pc, "village", "resource_register", args);
    let list = || home(&pc, "village", "resource_list", json!({"kind": "expression", "where": {"owner": "0002"}}))["resources"].clone();
    let after = list();
    home(&pc, "village", "workspace_undo", json!({"id": v["request_id"]}));
    assert_ne!(list(), after);
    assert_eq!(named(&pc, "village", "0002"), both);
    // another name for one puts the other out; one undo brings both back
    let was = list();
    let smile = was.as_array().unwrap().iter().find(|r| r["expression"] == SMILE).unwrap()["id"].clone();
    let v = home(&pc, "village", "resource_update", json!({"id": smile, "fields": {"expression": "thinking"}}));
    assert_eq!(named(&pc, "village", "0002"), ["thinking"]);
    home(&pc, "village", "workspace_undo", json!({"id": v["request_id"]}));
    assert_eq!(named(&pc, "village", "0002"), both);
    // the place was taken since: the undo says so and changes nothing
    std::fs::write(pc.at("w/village/x.svg"), svg("#bbbbbb", 512)).unwrap();
    let v = home(&pc, "village", "resource_update", json!({"id": smile, "fields": {"expression": "joy"}}));
    let args = json!({"id": "0002", "kind": "expression", "source": "x.svg", "text": "Sora smiles", "fields": {"expression": SMILE}});
    home(&pc, "village", "resource_register", args);
    let args = json!({"id": v["request_id"], "room": "Home", "actor": "tester"}).to_string();
    let e = pc.run(&["--workspace", "village", "call", "workspace_undo", "--json", &args]).map(|v| v.to_string()).unwrap_or_else(|e| e);
    assert!(e.contains(&format!("is the expression {SMILE} of 0002 by now")), "{e}");
    let all = ["joy", "thinking", SMILE];
    assert_eq!(named(&pc, "village", "0002"), all);

    // everywhere they go, portraits alone too
    let to = ["--workspace", "village", "backup", "--to", "../b.zip", "--pictures", "portraits"];
    assert_eq!(pc.run(&to).unwrap()["ok"], true);
    done(&pc, "village", &["restore", "../b.zip", "--into", "again"]);
    assert_eq!(named(&pc, "again", "0002"), all);
    pc.check("again");
    // a name that changes takes the folder along
    let args = json!({"changes": [{"id": "0002", "name": "Mina", "slug": "mina"}], "room": "Home", "actor": "tester"});
    let v = home(&pc, "village", "node_rename", args.clone());
    if let Some(c) = v["confirm"].as_str() {
        let mut args = args;
        args["confirm"] = json!(c);
        home(&pc, "village", "node_rename", args);
    }
    assert_eq!(named(&pc, "village", "0002"), all);
    assert!(list().as_array().unwrap().iter().all(|r| r["absolute_path"].as_str().unwrap().contains("0002-mina/") && r["exists"] == true));
    pc.check("village");
}

/// One person out of a backup: what is missing comes back, but not in the place of a newer one.
#[test]
fn back_for_one_person() {
    let pc = village();
    assert_eq!(pc.run(&["--workspace", "village", "backup", "--to", "../b.zip"]).unwrap()["ok"], true);
    let text = pc.text("resources.jsonl");
    let without: String = text.lines().filter(|l| !l.contains("\"expression\": ")).map(|l| format!("{l}\n")).collect();
    std::fs::write(pc.at("w/village/resources.jsonl"), without).unwrap();
    std::fs::write(pc.at("w/village/x.svg"), svg("#aaaaaa", 512)).unwrap();
    let args = json!({"id": "0002", "kind": "expression", "source": "x.svg", "text": "Sora thinks", "fields": {"expression": "Thinking"}});
    let new = home(&pc, "village", "resource_register", args)["id"].clone();
    let v = done(&pc, "village", &["restore", "../b.zip", "--people", "Sora"]);
    assert!(v.to_string().contains("1 registered file(s) of 0002 stay out"), "{v}");
    assert_eq!(named(&pc, "village", "0002"), ["Thinking", SMILE]);
    assert!(pc.text("resources.jsonl").contains(new.as_str().unwrap()));
    pc.check("village");
}

#[test]
fn out_in_a_pack_and_in_again() {
    let pc = village();
    let says = ["pack", "export", "--author", "Somebody", "--license", "CC-BY-4.0", "--people", "Sora", "--no-world", "--set", "pictures.by=Somebody"];
    done(&pc, "village", &[&says[..], &["--to", "../sora.zip"]].concat());
    let told = pc.run(&["pack", "check", "../sora.zip"]).unwrap();
    assert!(told["ok"] == true && !told.to_string().contains("left out"), "{told}");
    let init = ["init", "other", "--preset", "personas", "--lang", "en", "--starter", "one", "--access", "full", "--confirm", "no", "--port", "47998"];
    assert!(pc.command(&init).output().unwrap().status.success());
    done(&pc, "other", &["pack", "import", "../sora.zip"]);
    home(&pc, "other", "node_update", json!({"id": "0002", "fields": {"rooms": ["01"]}}));
    let mut names = named(&pc, "other", "0002");
    names.sort();
    assert_eq!(names, ["thinking", SMILE]);
    pc.check("other");

    // one made by hand: without a name, with a wrong one and twice, they stay out
    let px = drawn::png(&drawn::colours(16, 16), 16, 16, false, false, None);
    let entry = |n: usize, more: &str| format!("\n[[pictures]]\nfile = \"people/sora/expression-{n}.png\"\nmade = \"drawn\"\nby = \"Somebody\"\n{more}");
    let mut p = Pack::good();
    let mut list = String::new();
    for (n, more) in [(1, "expression = \"smile\"\n"), (2, ""), (3, "expression = \"a b\"\n"), (4, "expression = \"Smile\"\n")] {
        list += &entry(n, more);
        p = p.with(&format!("people/sora/expression-{n}.png"), px.clone());
    }
    std::fs::write(pc.at("hand.zip"), p.list(&list).zip()).unwrap();
    let told = pc.run(&["pack", "check", "../hand.zip"]).unwrap().to_string();
    for (n, out) in [(1, false), (2, true), (3, true), (4, true)] {
        let file = format!("people/sora/expression-{n}.png");
        assert_eq!(told.contains(&format!("\"{file}\"")), out, "{file}: {told}");
    }

    // what is refused stays so when it is left out for another reason too
    let told = |p: Pack| {
        std::fs::write(pc.at("hand.zip"), p.zip()).unwrap();
        pc.run(&["pack", "check", "../hand.zip"]).unwrap()
    };
    let v = told(Pack::good().list(&entry(1, "")).with("people/sora/expression-1.png", b"MZ no picture".to_vec()));
    assert!(v["ok"] == false && v.to_string().contains("other_content"), "{v}");
    let twice = Pack::good().list(&entry(1, "expression = \"smile\"\n"));
    let v = told(twice.with("people/sora/expression-1.png", px.clone()).with("people/sora/expression-1.webp", px.clone()));
    assert!(v["ok"] == false && v.to_string().contains("key_twice"), "{v}");
    // a damaged one does not put out the good one of the same name
    let both = Pack::good().list(&[entry(1, "expression = \"smile\"\n"), entry(2, "expression = \"smile\"\n")].concat());
    let v = told(both.with("people/sora/expression-1.png", px[..40].to_vec()).with("people/sora/expression-2.png", px.clone())).to_string();
    assert!(v.contains("\"people/sora/expression-1.png\"") && !v.contains("\"people/sora/expression-2.png\""), "{v}");
}
