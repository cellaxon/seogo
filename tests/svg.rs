//! Drawn pictures: an SVG becomes a webp and lies beside it as its source, wherever that goes;
//! the square that shows the face; and how a picture was made. Everything here is made up.
#[path = "common/bad_pack.rs"]
mod bad_pack;
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/pack_pc.rs"]
mod pack_pc;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use pack_pc::Pc;
use running::{call, command, hr};
use seogo::store::Workspace;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const KINDS: &str = r#"kinds = [
  { name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["person"], single = true },
  { name = "photo", mode = "link", store = "photos/{_name}/{file}", owner_types = ["person"], fields = ["scene"] },
  { name = "paper", mode = "copy", store = "{_path}/papers/{file}", owner_types = ["person"] },
  { name = "seen", mode = "link", owner_types = ["person"] },
"#;

fn fx() -> Fx {
    let fx = common::fixture();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", KINDS, 1));
    fx
}

/// Somebody with eyes of this colour: the left half of the picture is red, the right one blue.
fn svg(eyes: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">
<!-- 0001-ada -->
<rect width="256" height="512" fill="#e01010"/><rect x="256" width="256" height="512" fill="#1010e0"/>
<g id="eyes" fill="{eyes}"><circle cx="200" cy="200" r="20"/><circle cx="312" cy="200" r="20"/></g>
</svg>
"##
    )
}

fn put(fx: &Fx, rel: &str, data: impl AsRef<[u8]>) {
    let p = fx.root().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

fn ok(fx: &Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &hr(fx, args), &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn no(fx: &Fx, tool: &str, args: Value) -> String {
    let (code, v, err) = call(fx, tool, &hr(fx, args), &[]);
    assert_eq!(code, 1, "{tool}: {v} {err}");
    v["error"]["message"].as_str().unwrap().to_string()
}

fn with(kind: &str, source: &str, more: Value) -> Value {
    let mut v = json!({"id": "0001", "kind": kind, "source": source});
    v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    v
}

fn register(fx: &Fx, kind: &str, source: &str, more: Value) -> Value {
    ok(fx, "resource_register", with(kind, source, more))
}

fn refused(fx: &Fx, kind: &str, source: &str, more: Value) -> String {
    no(fx, "resource_register", with(kind, source, more))
}

/// What is known of a registered file.
fn get(fx: &Fx, v: &Value) -> Value {
    let (code, r, err) = call(fx, "resource_list", &json!({"kind": line(fx, v)["kind"], "where": {"id": v["id"]}}), &[]);
    assert_eq!((code, &r["matches"]), (0, &json!(1)), "{r} {err}");
    r["resources"][0].clone()
}

/// The last line of its number.
fn line(fx: &Fx, v: &Value) -> Value {
    let all: Vec<Value> = fx.read("resources.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).filter(|l: &Value| l["id"] == v["id"]).collect();
    let mut one = all[0].clone();
    for l in &all[1..] {
        one.as_object_mut().unwrap().extend(l.as_object().unwrap().clone());
    }
    one
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn bytes(p: impl AsRef<Path>) -> Vec<u8> {
    std::fs::read(p.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", p.as_ref().display()))
}

fn sound(ws: &Workspace) {
    let v = seogo::tools::check(ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

/// Width, height and some pixels of a webp.
struct Seen(usize, usize, Vec<u8>, usize);

fn seen(b: &[u8]) -> Seen {
    let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).unwrap();
    let (w, h) = d.dimensions();
    let mut data = vec![0; d.output_buffer_size().unwrap()];
    d.read_image(&mut data).unwrap();
    Seen(w as usize, h as usize, data, if d.has_alpha() { 4 } else { 3 })
}

impl Seen {
    /// 'r', 'b' or '?': which of the two colours is there, in hundredths of the picture.
    fn at(&self, x: usize, y: usize) -> char {
        let i = ((self.1 - 1) * y / 100 * self.0 + (self.0 - 1) * x / 100) * self.3;
        match &self.2[i..i + 3] {
            [r, _, b] if *r > 150 && *b < 100 => 'r',
            [r, _, b] if *b > 150 && *r < 100 => 'b',
            _ => '?',
        }
    }
}

// ------------------------------------------------------------------ an SVG becomes a webp

#[test]
fn the_webp_is_registered_and_the_svg_lies_beside_it() {
    let fx = fx();
    let text = svg("#ffffff");
    put(&fx, "inbox/ada.svg", &text);
    for (kind, dir) in [("portrait", "people/0001-ada/portrait"), ("photo", "photos/0001-ada")] {
        let dry = register(&fx, kind, "inbox/ada.svg", json!({"dry_run": true, "text": "Ada"}));
        let look = dry["look_at"]["picture"].as_str().unwrap_or_else(|| panic!("{dry}"));
        let first = bytes(look);
        assert!(look.contains("/.seogo/local/drafts/") && files(&fx.root().join(dir)).is_empty(), "{dry}");
        let small = seen(&bytes(dry["look_at"]["small_face"].as_str().unwrap()));
        assert_eq!((small.0, small.1, small.at(10, 50), small.at(90, 50)), (160, 160, 'r', 'b'));
        // what it is called does not matter
        let v = register(&fx, kind, "inbox/ada.svg", json!({"text": "Ada", "checked": true}));
        let rel = v["path"].as_str().unwrap();
        assert!(rel.starts_with(dir) && rel.ends_with(".webp"), "{v}");
        let beside = rel.replace(".webp", ".svg");
        assert_eq!(files(&fx.root().join(dir)).len(), 2);
        assert_eq!(bytes(fx.root().join(&beside)), text.as_bytes(), "as it was given");
        assert_eq!(bytes(fx.root().join(rel)), first, "the same picture as in the dry run");
        assert_eq!(v["look_at"]["picture"].as_str().unwrap(), seogo::util::slash_path(&fx.root().join(rel)));
        let big = seen(&first);
        assert_eq!((big.0, big.1, big.at(10, 50), big.at(90, 50)), (1024, 1024, 'r', 'b'));
        let l = line(&fx, &v);
        let (hash, source) = (seogo::txn::sha256(&first), seogo::txn::sha256(text.as_bytes()));
        assert_eq!((&l["mime"], &l["sha256"], &l["bytes"]), (&json!("image/webp"), &json!(hash), &json!(first.len())), "{l}");
        assert_eq!(l["_parts"], json!({"source": {"path": beside, "sha256": source, "bytes": text.len(), "of": hash, "of_bytes": first.len()}}));
        assert_eq!(l["_made"], json!({"how": "drawn", "of": hash}));
        // a list shows the picture and names the source, which is no file of its own
        let g = get(&fx, &v).clone();
        assert!(g["absolute_path"].as_str().unwrap().ends_with(".webp") && g["checked_by"] == "t" && g["made"] == "drawn", "{g}");
        assert!(g["source"]["absolute_path"].as_str().unwrap().ends_with(".svg") && g["source"]["exists"] == true && g["source"]["old"].is_null(), "{g}");
        assert!(no(&fx, "resource_register", json!({"id": "0001", "kind": "seen", "path": beside})).contains("is the source of"));
        assert!(files(&fx.root().join(".seogo/local/incoming")).is_empty());
    }
    // a folder of photos has the picture, and not its source
    let v = ok(&fx, "resource_register", json!({"id": "0001", "kind": "seen", "path": "photos", "dry_run": true}));
    assert!(v["registered"] == 0 && !v["skipped"].to_string().contains(".svg"), "{v}");
    sound(&fx.ws);
}

/// What is in it counts and not its name; and kinds that are for other files have theirs as they are.
#[test]
fn the_name_says_nothing() {
    let fx = fx();
    put(&fx, "inbox/a.png", svg("#ffffff"));
    put(&fx, "inbox/b.svg", drawn::png(&drawn::colours(20, 10), 20, 10, false, false, None));
    put(&fx, "inbox/c.svg", "no picture at all");
    for kind in ["portrait", "photo"] {
        let v = register(&fx, kind, "inbox/a.png", json!({}));
        let rel = v["path"].as_str().unwrap();
        assert!(rel.ends_with(".webp") && fx.root().join(rel.replace(".webp", ".svg")).is_file(), "{v}");
        for other in ["inbox/b.svg", "inbox/c.svg"] {
            assert!(refused(&fx, kind, other, json!({})).contains("is called .svg, and is no SVG"));
        }
    }
    put(&fx, "inbox/logo.svg", svg("#00ff00"));
    let v = register(&fx, "paper", "inbox/logo.svg", json!({}));
    let l = line(&fx, &v);
    assert!(l["path"].as_str().unwrap().ends_with(".svg") && l["_parts"].is_null() && l["_made"].is_null(), "{l}");
    assert_eq!(files(&fx.root().join("people/0001-ada/papers")).len(), 1);
    // one that stays where it lies is registered as it was before, and the answer says what that means
    let v = ok(&fx, "resource_register", json!({"id": "0001", "kind": "seen", "path": "inbox/logo.svg"}));
    assert!(v["note"].as_str().unwrap().contains("do not show it"), "{v}");
}

#[test]
fn what_is_refused_leaves_nothing() {
    let fx = fx();
    let bad = |inside: &str| svg("#ffffff").replace("</svg>", &format!("{inside}\n</svg>"));
    for (text, says) in [
        (bad("<script>alert(1)</script>"), "line 5, column 1: <script> is not allowed"),
        (bad("<image href=\"file:///srv/secret.png\"/>"), "<image> is not allowed"),
        (bad("<g fill=\"url(https://example.com/#a)\"/>"), "only url(#name)"),
        (bad("<g"), "it is broken"),
        (svg("#ffffff")[..200].to_string(), "it is broken"),
        (format!("<!DOCTYPE svg [<!ENTITY a \"b\">]>{}", svg("#ffffff")), "DOCTYPE"),
        (bad(&"<g/>".repeat(500)), "more than 500 elements"),
        (bad(&format!("{}{}", "<g>".repeat(16), "</g>".repeat(16))), "more than 16 deep"),
        (bad(&format!("<!--{}-->", " ".repeat(64 << 10))), "at most 65536 (64 KB)"),
    ] {
        put(&fx, "inbox/x.svg", &text);
        for kind in ["portrait", "photo"] {
            let e = refused(&fx, kind, "inbox/x.svg", json!({}));
            assert!(e.contains(says) && e.contains("the SVG is not taken"), "{kind} {says}: {e}");
        }
    }
    assert!(!fx.root().join("resources.jsonl").exists() || !fx.read("resources.jsonl").contains("portrait"));
    assert!(files(&fx.root().join("people/0001-ada/portrait")).is_empty() && !fx.root().join("photos").exists());
    assert!(files(&fx.root().join(".seogo/local/incoming")).is_empty() && files(&fx.root().join(".seogo/local/drafts")).is_empty());
}

/// It is drawn in a process of its own, and that one is ended.
#[test]
fn one_that_takes_too_long_is_ended() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let file = fx.dir.path().join("args.json");
    for kind in ["portrait", "photo"] {
        std::fs::write(&file, hr(&fx, with(kind, "inbox/a.svg", json!({}))).to_string()).unwrap();
        let mut c = command(&fx);
        c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
        let begun = std::time::Instant::now();
        let o = c.env("SEOGO_TEST_CONVERT_MS", "60000").env("SEOGO_TEST_CONVERT_LIMIT_MS", "1000").output().unwrap();
        let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
        assert!(said.contains("took longer than 1 seconds") && begun.elapsed().as_secs() < 30, "{said}");
    }
    assert!(files(&fx.root().join(".seogo/local/incoming")).is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_leads_nowhere() {
    let fx = fx();
    std::fs::write(fx.dir.path().join("outside.svg"), svg("#ffffff")).unwrap();
    std::fs::create_dir_all(fx.root().join("inbox")).unwrap();
    std::os::unix::fs::symlink(fx.dir.path().join("outside.svg"), fx.root().join("inbox/a.svg")).unwrap();
    for kind in ["portrait", "photo"] {
        refused(&fx, kind, "inbox/a.svg", json!({}));
    }
    // where the source belongs there is a link already: nothing goes through it
    put(&fx, "inbox/b.svg", svg("#ffffff"));
    let dry = register(&fx, "portrait", "inbox/b.svg", json!({"dry_run": true}));
    let beside = fx.root().join(dry["path"].as_str().unwrap().replace(".webp", ".svg"));
    std::fs::create_dir_all(beside.parent().unwrap()).unwrap();
    std::fs::write(fx.dir.path().join("mine"), "mine").unwrap();
    std::os::unix::fs::symlink(fx.dir.path().join("mine"), &beside).unwrap();
    refused(&fx, "portrait", "inbox/b.svg", json!({}));
    assert_eq!(bytes(fx.dir.path().join("mine")), b"mine");
}

/// Another file that lies where the source belongs is nobody's to take.
#[test]
fn a_file_in_its_place_stays() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    for kind in ["portrait", "photo"] {
        let dry = register(&fx, kind, "inbox/a.svg", json!({"dry_run": true}));
        let beside = dry["path"].as_str().unwrap().replace(".webp", ".svg");
        put(&fx, &beside, "mine");
        let (_, v, _) = call(&fx, "resource_register", &hr(&fx, with(kind, "inbox/a.svg", json!({}))), &[]);
        assert_eq!(bytes(fx.root().join(&beside)), b"mine", "{v}");
        if v["ok"] == true {
            assert_ne!(v["path"], dry["path"], "{v}");
        }
    }
}

/// The answer comes before anything is saved, and the next call uses what waits.
#[test]
fn one_that_waits_to_be_saved() {
    use seogo::saver::{Saver, Settings};
    use seogo::write;
    let fx = fx();
    let ws = std::sync::Arc::new(Workspace::open(fx.root(), None).unwrap());
    let long = std::time::Duration::from_secs(120);
    let saver = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: None }, true).unwrap();
    let c = common::hr();
    let o = |tool| write::Opts { caller: &c, tool, dry_run: false, confirm: None, date: None };
    put(&fx, "inbox/ada.svg", svg("#ffffff"));
    let register = |owner, kind, source: &str| {
        let a = write::RegisterArgs { owner, kind, path: None, source: Some(source), description: "" };
        write::resource_register(&ws, &a, &o("resource_register")).unwrap()
    };
    // (a text of this kind is kept as it is, and waits)
    let paper = register("0001", "paper", "inbox/ada.svg");
    let waits = paper["changed"].as_array().unwrap().iter().find_map(|c| c["path"].as_str().filter(|p| p.ends_with(".svg"))).unwrap();
    assert!(paper["status"] == "accepted" && !fx.root().join(waits).exists(), "{paper}");
    let v = register("0002", "portrait", waits);
    assert_eq!(seen(&bytes(v["look_at"]["picture"].as_str().unwrap())).at(10, 50), 'r', "{v}");
    drop(saver);
    assert_eq!(bytes(fx.root().join(v["path"].as_str().unwrap().replace(".webp", ".svg"))), svg("#ffffff").as_bytes());
    sound(&Workspace::open(fx.root(), None).unwrap());
}

// ------------------------------------------------------------------ the life of the source

#[test]
fn it_goes_and_comes_with_its_picture() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    put(&fx, "inbox/b.svg", svg("#00ff00"));
    for kind in ["portrait", "photo"] {
        let v = register(&fx, kind, "inbox/a.svg", json!({"text": "Ada"}));
        let rel = v["path"].as_str().unwrap().to_string();
        let both = [fx.root().join(&rel), fx.root().join(rel.replace(".webp", ".svg"))];
        let there = || both.iter().map(|p| p.is_file()).collect::<Vec<_>>();
        // out of use, and back
        ok(&fx, "resource_delete", json!({"id": v["id"], "reason": "later"}));
        assert_eq!(there(), [true, true]);
        ok(&fx, "resource_update", json!({"id": v["id"], "status": "active"}));
        let g = get(&fx, &v).clone();
        assert!(g["exists"] == true && g["source"]["exists"] == true, "{g}");
        if kind == "photo" {
            // (one that is kept is never deleted for good)
            continue;
        }
        // for good, with both files
        let args = json!({"id": v["id"], "reason": "a slip", "purge": true});
        let asked = ok(&fx, "resource_delete", args.clone());
        let done = match asked["confirm"].as_str() {
            Some(c) => ok(&fx, "resource_delete", json!({"id": v["id"], "reason": "a slip", "purge": true, "confirm": c})),
            None => asked,
        };
        assert_eq!(there(), [false, false], "{done}");
        assert!(done["note"].is_null(), "{done}");
    }
    sound(&fx.ws);
}

/// The file of a kept picture is not on this computer: the same SVG brings both back.
#[test]
fn both_come_back_to_their_place() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let v = register(&fx, "photo", "inbox/a.svg", json!({}));
    let rel = v["path"].as_str().unwrap();
    let lines = fx.read("resources.jsonl");
    assert_eq!(register(&fx, "photo", "inbox/a.svg", json!({}))["already"]["id"], v["id"]);
    std::fs::remove_dir_all(fx.root().join("photos")).unwrap();
    let again = register(&fx, "photo", "inbox/a.svg", json!({}));
    assert!(again["restored"] == true && again["id"] == v["id"], "{again}");
    assert_eq!(bytes(fx.root().join(rel.replace(".webp", ".svg"))), svg("#ffffff").as_bytes());
    assert_eq!(fx.read("resources.jsonl"), lines);
}

#[test]
fn another_picture_takes_its_place() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    put(&fx, "inbox/b.svg", svg("#00ff00"));
    put(&fx, "inbox/c.webp", bytes(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack/people/sora/portrait.webp")));
    let v = register(&fx, "portrait", "inbox/a.svg", json!({"face": [200, 200, 600], "made": "generated"}));
    let rel = v["path"].as_str().unwrap().to_string();
    let beside = fx.root().join(rel.replace(".webp", ".svg"));
    assert_eq!(line(&fx, &v)["_made"]["how"], "generated");
    // a corrected one
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/b.svg"}));
    let l = line(&fx, &v);
    assert_eq!(bytes(&beside), svg("#00ff00").as_bytes());
    assert!(l["_parts"]["source"]["of"] == l["sha256"] && l["_made"] == json!({"how": "drawn", "of": l["sha256"]}) && l["_face"].is_null(), "{l}");
    assert_eq!(l["sha256"], seogo::txn::sha256(&bytes(fx.root().join(&rel))).as_str());
    // one that nobody drew here has no source
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/c.webp"}));
    let l = line(&fx, &v);
    assert!(!beside.exists() && l["_parts"].is_null() && l["_made"].is_null(), "{l}");
    // and a drawn one again
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/a.svg", "face": [0, 0, 1000]}));
    let l = line(&fx, &v);
    assert!(beside.is_file() && l["_face"] == json!({"square": [0, 0, 1000], "of": l["sha256"]}), "{l}");
    // the same file and the same square again: the square stays
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/a.svg", "face": [0, 0, 1000], "made": ""}));
    let l = line(&fx, &v);
    assert!(l["_face"] == json!({"square": [0, 0, 1000], "of": l["sha256"]}) && l["_made"]["how"] == "drawn", "{l}");
    // what is shown before the write is the new picture, and the same one has the same small face
    let dry =
        |source: &str| ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": source, "face": [0, 0, 500], "dry_run": true}))["look_at"].clone();
    assert!(dry("inbox/c.webp")["picture"].as_str().unwrap().ends_with("inbox/c.webp"));
    let first = dry("inbox/b.svg");
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(dry("inbox/b.svg"), first);
    // a kept one: a new line, and the one before is put away
    let p = register(&fx, "photo", "inbox/a.svg", json!({"text": "Ada"}));
    let new = ok(&fx, "resource_update", json!({"id": p["id"], "replace_with": "inbox/b.svg"}));
    assert_eq!(new["archived"], json!([p["id"]]), "{new}");
    assert_eq!(line(&fx, &new)["_made"]["how"], "drawn");
    assert_eq!(files(&fx.root().join("photos/0001-ada")).len(), 4);
    sound(&fx.ws);
}

/// It is moved with the folder of the person, and its text stays as it is registered.
#[test]
fn a_new_name_moves_it_and_changes_nothing_in_it() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let all = [register(&fx, "portrait", "inbox/a.svg", json!({})), register(&fx, "photo", "inbox/a.svg", json!({}))];
    let who = seogo::perms::Caller { role: "admin".into(), room: "Home".into(), actor: "tester".into() };
    let words = json!({"Ada": "Mina", "0001-ada": "0001-mina"}).as_object().unwrap().clone();
    let change = seogo::rename::Change { id: "0001".into(), name: Some("Mina".into()), slug: Some("mina".into()), words, ..Default::default() };
    let r = seogo::rename::Req { changes: vec![change], ..Default::default() };
    let rename = |confirm: Option<&str>| {
        let o = seogo::write::Opts { caller: &who, tool: "node_rename", dry_run: false, confirm, date: None };
        seogo::rename::rename(&fx.ws, &r, &|_, _| Ok(()), &o).unwrap()
    };
    let shown = rename(None);
    rename(Some(shown["confirm"].as_str().unwrap_or_else(|| panic!("{shown}"))));
    for v in &all {
        let l = line(&fx, v);
        let beside = l["_parts"]["source"]["path"].as_str().unwrap();
        assert!(beside.contains("0001-mina/") && l["path"].as_str().unwrap().contains("0001-mina/"), "{l}");
        assert_eq!(bytes(fx.root().join(beside)), svg("#ffffff").as_bytes());
        assert!(fx.root().join(l["path"].as_str().unwrap()).is_file());
    }
}

/// Killed anywhere, both files are there with the line, or none of them is.
#[test]
fn ended_at_every_step() {
    for step in ["planned", "txn_staged", "txn_move#1", "txn_move#2", "txn_replace", "txn_renaming", "txn_committed"] {
        for kind in ["portrait", "photo"] {
            let fx = fx();
            put(&fx, "inbox/a.svg", svg("#ffffff"));
            let file = fx.dir.path().join("args.json");
            std::fs::write(&file, hr(&fx, with(kind, "inbox/a.svg", json!({}))).to_string()).unwrap();
            let mut c = command(&fx);
            c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
            c.env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
            // the next write puts it right
            let ws = Workspace::open(fx.root(), None).unwrap();
            ok(&fx, "resource_register", json!({"id": "0002", "kind": "seen", "path": "inbox/a.svg"}));
            let dir = fx.root().join(if kind == "portrait" { "people/0001-ada/portrait" } else { "photos/0001-ada" });
            let registered = pack_pc::lines(&fx.read("resources.jsonl")).iter().any(|l| l["kind"] == kind);
            assert_eq!(files(&dir).len(), if registered { 2 } else { 0 }, "{step} {kind}: {:?}", files(&dir));
            sound(&ws);
        }
    }
}

/// Two pictures in one call: the one whose SVG has no place leaves nothing, and the other is kept.
#[test]
fn one_of_many_that_is_refused_leaves_nothing() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    put(&fx, "inbox/b.svg", svg("#00ff00"));
    let dry = register(&fx, "photo", "inbox/a.svg", json!({"dry_run": true}));
    let beside = dry["path"].as_str().unwrap().replace(".webp", ".svg");
    put(&fx, &beside, "mine");
    let many = |all: Value| ok(&fx, "resource_register", json!({"id": "0001", "kind": "photo", "pictures": all}));
    let v = many(json!([{"source": "inbox/a.svg"}, {"source": "inbox/b.svg"}]));
    assert!(v["pictures"][0]["ok"] == false && v["pictures"][1]["ok"] == true, "{v}");
    assert!(!fx.root().join(dry["path"].as_str().unwrap()).exists(), "{v}");
    assert_eq!(files(&fx.root().join("photos/0001-ada")).len(), 3);
    sound(&fx.ws);
}

/// In a folder for everybody two texts that look the same are not one source.
#[test]
fn two_sources_of_one_picture() {
    let fx = fx();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("photos/{_name}/{file}", "photos/{file}", 1));
    put(&fx, "inbox/1/a.svg", svg("#ffffff"));
    put(&fx, "inbox/2/a.svg", svg("#ffffff").replace("0001-ada", "another remark"));
    let both = |second: &str| {
        let all = json!([{"id": "0001", "source": "inbox/1/a.svg"}, {"id": "0002", "source": second}]);
        ok(&fx, "resource_register", json!({"kind": "photo", "pictures": all}))
    };
    let v = both("inbox/2/a.svg");
    assert!(v["pictures"][0]["ok"] == true && v["pictures"][1]["ok"] == false, "{v}");
    // the very same one is one file for both
    let fx2 = self::fx();
    fx2.write("seogo.toml", &fx2.read("seogo.toml").replacen("photos/{_name}/{file}", "photos/{file}", 1));
    put(&fx2, "inbox/1/a.svg", svg("#ffffff"));
    let all = json!([{"id": "0001", "source": "inbox/1/a.svg"}, {"id": "0002", "source": "inbox/1/a.svg"}]);
    let v = ok(&fx2, "resource_register", json!({"kind": "photo", "pictures": all}));
    assert_eq!((&v["kept"], files(&fx2.root().join("photos")).len()), (&json!(2), 2), "{v}");
}

/// The source goes only when nobody else has it and nobody changed it.
#[test]
fn a_source_that_is_not_only_ours_stays() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    put(&fx, "inbox/b.svg", svg("#00ff00"));
    put(&fx, "inbox/c.webp", bytes(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack/people/sora/portrait.webp")));
    let dry = register(&fx, "portrait", "inbox/a.svg", json!({"dry_run": true}));
    let beside = dry["path"].as_str().unwrap().replace(".webp", ".svg");
    // where the source belongs somebody has registered that very file
    put(&fx, &beside, svg("#ffffff"));
    let seen = ok(&fx, "resource_register", json!({"id": "0001", "kind": "seen", "path": beside}));
    let e = refused(&fx, "portrait", "inbox/a.svg", json!({}));
    assert!(e.contains(seen["id"].as_str().unwrap()), "{e}");
    // or registered it while the picture was out of use
    put(&fx, "inbox/f.svg", svg("#ffffff"));
    let v = register(&fx, "portrait", "inbox/f.svg", json!({}));
    let beside = v["path"].as_str().unwrap().replace(".webp", ".svg");
    ok(&fx, "resource_delete", json!({"id": v["id"], "reason": "later"}));
    let seen = ok(&fx, "resource_register", json!({"id": "0001", "kind": "seen", "path": beside}));
    ok(&fx, "resource_update", json!({"id": v["id"], "status": "active"}));
    let purge = |v: &Value| {
        let mut args = json!({"id": v["id"], "reason": "a slip", "purge": true});
        let asked = ok(&fx, "resource_delete", args.clone());
        if asked["confirm"].is_null() {
            return asked;
        }
        args["confirm"] = asked["confirm"].clone();
        ok(&fx, "resource_delete", args)
    };
    let there = || fx.read(&beside);
    assert!(no(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/b.svg"})).contains(seen["id"].as_str().unwrap()));
    let r = ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/c.webp"}));
    assert!(there() == svg("#ffffff") && r["note"].as_str().unwrap().contains("stays"), "{r}");
    assert!(line(&fx, &v)["_parts"].is_null());
    purge(&v);
    assert_eq!(there(), svg("#ffffff"));

    // one that somebody changed by hand
    let hand = svg("#ffffff").replace("0001-ada", "by hand");
    for (kind, owner) in [("replace", "0001"), ("purge", "0002")] {
        put(&fx, "inbox/d.svg", svg("#0000ff"));
        let v = ok(&fx, "resource_register", json!({"id": owner, "kind": "portrait", "source": "inbox/d.svg"}));
        let beside = v["path"].as_str().unwrap().replace(".webp", ".svg");
        put(&fx, &beside, &hand);
        let r = if kind == "purge" {
            purge(&v)
        } else {
            assert!(no(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/b.svg"})).contains("changed"));
            ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/c.webp"}))
        };
        assert!(fx.read(&beside) == hand && r["note"].as_str().unwrap().contains("changed"), "{r}");
    }

    // git may have written it with other line ends, which is no change; and a corrected one may be given from its place
    put(&fx, "inbox/e.svg", svg("#00ffff"));
    let v = ok(&fx, "resource_register", json!({"id": "0001", "kind": "portrait", "source": "inbox/e.svg"}));
    let beside = v["path"].as_str().unwrap().replace(".webp", ".svg");
    put(&fx, &beside, svg("#00ffff").replace('\n', "\r\n"));
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": "inbox/b.svg"}));
    assert_eq!(fx.read(&beside), svg("#00ff00"));
    put(&fx, &beside, &hand);
    ok(&fx, "resource_update", json!({"id": v["id"], "replace_with": beside}));
    assert_eq!(line(&fx, &v)["_parts"]["source"]["sha256"], seogo::txn::sha256(hand.as_bytes()).as_str());
    sound(&fx.ws);
}

/// It runs in a process that may not have much memory.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn one_that_needs_too_much_memory_is_ended() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let file = fx.dir.path().join("args.json");
    std::fs::write(&file, hr(&fx, with("portrait", "inbox/a.svg", json!({}))).to_string()).unwrap();
    for (most, fine) in [(Some("4"), false), (None, true)] {
        let mut c = command(&fx);
        c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
        most.map(|m| c.env("SEOGO_TEST_CONVERT_MB", m));
        let o = c.output().unwrap();
        let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
        assert!(o.status.success() == fine && said.contains("broke the program") != fine, "{said}");
    }
}

// ------------------------------------------------------------------ the square of the face

#[test]
fn the_square_shows_the_face() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let v = register(&fx, "portrait", "inbox/a.svg", json!({"face": [500, 250, 500]}));
    let small = |v: &Value| seen(&bytes(v["look_at"]["small_face"].as_str().unwrap_or_else(|| panic!("{v}"))));
    let s = small(&v);
    assert_eq!((s.0, s.1, s.at(5, 50), s.at(95, 50)), (160, 160, 'b', 'b'), "only the right half");
    assert_eq!(get(&fx, &v)["face"], json!([500, 250, 500]));
    // another one makes the small picture again; the same one is nothing to change
    let u = ok(&fx, "resource_update", json!({"id": v["id"], "face": [0, 0, 500]}));
    assert_ne!(u["look_at"]["small_face"], v["look_at"]["small_face"]);
    assert_eq!((small(&u).at(5, 50), small(&u).at(95, 50)), ('r', 'r'));
    let lines = fx.read("resources.jsonl");
    call(&fx, "resource_update", &hr(&fx, json!({"id": v["id"], "face": [0, 0, 500]})), &[]);
    assert_eq!(fx.read("resources.jsonl"), lines);
    ok(&fx, "resource_update", json!({"id": v["id"], "face": []}));
    assert!(get(&fx, &v)["face"].is_null());
    // the edges of a square picture
    for (face, fine) in [
        (json!([0, 0, 1000]), true),
        (json!([950, 950, 50]), true),
        (json!([0, 950, 50]), true),
        (json!([951, 0, 50]), false),
        (json!([0, 960, 50]), false),
        (json!([0, 0, 49]), false),
        (json!([0, 0, 1001]), false),
        (json!([1000, 0, 50]), false),
        (json!([0, 0]), false),
        (json!([0, 0, 500, 500]), false),
    ] {
        let args = json!({"id": v["id"], "face": face, "dry_run": true});
        let (code, r, _) = call(&fx, "resource_update", &hr(&fx, args), &[]);
        assert_eq!(code == 0, fine, "{face}: {r}");
        assert!(fine || r["error"]["message"].as_str().unwrap().starts_with("face"), "{r}");
    }
}

/// A picture that is not square: `y` is of its height, the side of its width.
#[test]
fn a_high_and_a_wide_picture() {
    let fx = fx();
    let high = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 200"><rect width="100" height="100" fill="#e01010"/><rect y="100" width="100" height="100" fill="#1010e0"/></svg>"##;
    put(&fx, "inbox/high.svg", high);
    put(&fx, "inbox/wide.svg", high.replace("0 0 100 200", "0 0 200 100"));
    let v = register(&fx, "portrait", "inbox/high.svg", json!({"face": [0, 500, 1000]}));
    let s = seen(&bytes(v["look_at"]["small_face"].as_str().unwrap()));
    assert_eq!((s.0, s.1, s.at(50, 4), s.at(50, 96)), (160, 160, 'b', 'b'));
    assert!(refused(&fx, "portrait", "inbox/high.svg", json!({"face": [0, 510, 1000]})).contains("y is at most 500"));
    assert!(refused(&fx, "portrait", "inbox/wide.svg", json!({"face": [0, 0, 501]})).contains("at most 500 thousandths of its width"));
    register(&fx, "portrait", "inbox/wide.svg", json!({"face": [500, 0, 500], "dry_run": true}));
    // what has no pixels for seogo has no square
    put(&fx, "inbox/a.heic", drawn::heic());
    assert!(refused(&fx, "portrait", "inbox/a.heic", json!({"face": [0, 0, 500]})).contains("no small picture"));
    put(&fx, "inbox/a.txt", "text");
    assert!(refused(&fx, "portrait", "inbox/a.txt", json!({"made": "drawn"})).contains("no picture"));
    assert!(refused(&fx, "portrait", "inbox/high.svg", json!({"made": "photo"})).contains("no photo"));
    assert!(refused(&fx, "portrait", "inbox/high.svg", json!({"made": "painted"})).contains("generated"));
}

/// An older seogo put another file in the place, and left the notes: they are of a file that is gone.
#[test]
fn notes_of_another_file_do_not_count() {
    let fx = fx();
    put(&fx, "inbox/a.svg", svg("#ffffff"));
    let v = register(&fx, "portrait", "inbox/a.svg", json!({"face": [500, 250, 500]}));
    let other = bytes(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack/people/sora/portrait.webp"));
    put(&fx, v["path"].as_str().unwrap(), &other);
    ok(&fx, "resource_update", json!({"id": v["id"], "text": "Ada"}));
    let all = fx.read("resources.jsonl");
    let mut l: Value = serde_json::from_str(all.lines().last().unwrap()).unwrap();
    l["sha256"] = json!(seogo::txn::sha256(&other));
    l["bytes"] = json!(other.len());
    fx.write("resources.jsonl", &format!("{all}{l}\n"));
    let g = get(&fx, &v).clone();
    assert!(g["face"].is_null() && g["made"].is_null() && g["source"]["old"] == true, "{g}");
}

// ------------------------------------------------------------------ a folder of personas

/// A folder with the first person and Sora (0002), who was drawn.
fn village(more: Value) -> (Pc, Value) {
    let pc = Pc::new(&bad_pack::Pack::good());
    pc.init(&["--memory", "markdown"]);
    let new = json!({"type": "person", "fields": {"name": "Sora", "emoji": "\u{1F35E}", "role": "Baker", "slug": "sora", "rooms": ["01"]},
        "docs": {"PROFILE.md": "# Sora\n\n- Voice: chatty\n"}});
    home(&pc, "village", "node_create", new);
    std::fs::write(pc.at("sora.svg"), svg("#ffffff")).unwrap();
    std::fs::write(pc.at("w/village/sora.svg"), svg("#ffffff")).unwrap();
    let mut args = json!({"id": "0002", "kind": "portrait", "source": "sora.svg", "text": "Sora at the oven"});
    args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let v = home(&pc, "village", "resource_register", args);
    std::fs::remove_file(pc.at("w/village/sora.svg")).unwrap();
    (pc, v)
}

fn home(pc: &Pc, folder: &str, tool: &str, mut args: Value) -> Value {
    (args["room"], args["actor"]) = (json!("Home"), json!("tester"));
    pc.run(&["--workspace", folder, "call", tool, "--json", &args.to_string()]).unwrap_or_else(|e| panic!("{tool}: {e}"))
}

/// Both calls.
fn done(pc: &Pc, folder: &str, args: &[&str]) -> Value {
    let args = [&["--workspace", folder], args].concat();
    let shown = pc.run(&args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    let code = shown["confirm"].as_str().unwrap_or_else(|| panic!("no code: {shown}"));
    let v = pc.run(&[&args[..], &["--confirm", code]].concat()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn unzip(file: &Path) -> BTreeMap<String, Vec<u8>> {
    let Ok(mut z) = seogo::pack::zip::Zip::open_large(std::fs::File::open(file).unwrap(), 10_000) else { panic!("{}", file.display()) };
    let names: Vec<String> = z.entries.iter().map(|e| e.name.clone()).collect();
    names.into_iter().enumerate().map(|(i, n)| (n, z.read(i, 64 << 20).ok().unwrap())).collect()
}

#[test]
fn the_panel_shows_the_square() {
    let (pc, v) = village(json!({}));
    let ws = Workspace::open(&pc.at("w/village"), None).unwrap();
    let face = || {
        let f = seogo::panel::faces(&ws, &["0002".into()]).unwrap()["faces"]["0002"].as_str().unwrap().to_string();
        let b = f.strip_prefix("data:image/webp;base64,").unwrap_or_else(|| panic!("{f}")).to_string();
        seen(&base64(&b))
    };
    let whole = face();
    assert_eq!((whole.at(10, 50), whole.at(90, 50)), ('r', 'b'));
    let u = home(&pc, "village", "resource_update", json!({"id": v["id"], "face": [0, 0, 400]}));
    // the room card has the same small picture
    let args = ["--workspace", "village", "call", "context_bundle", "--json", r#"{"name": "session", "id": "01", "ids": ["0002"]}"#];
    let card = String::from_utf8(pc.command(&args).output().unwrap().stdout).unwrap();
    let small = u["look_at"]["small_face"].as_str().unwrap().rsplit('/').next().unwrap();
    assert!(card.contains(small), "{small}: {card}");
    let f = face();
    assert_eq!((f.0, f.at(10, 50), f.at(90, 50)), (160, 'r', 'r'), "a small file is cut too");
}

fn base64(s: &str) -> Vec<u8> {
    let of = |c: u8| b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|x| *x == c).unwrap() as u32;
    let all: Vec<u8> = s.bytes().filter(|c| *c != b'=').collect();
    all.chunks(4)
        .flat_map(|c| {
            let n = c.iter().fold(0, |n, c| n << 6 | of(*c)) << (6 * (4 - c.len()));
            n.to_be_bytes()[1..c.len()].to_vec()
        })
        .collect()
}

#[test]
fn a_backup_has_the_source_where_it_has_the_picture() {
    let (pc, v) = village(json!({"face": [100, 100, 800]}));
    let line = |folder: &str| {
        let t = std::fs::read_to_string(pc.at("w").join(folder).join("resources.jsonl")).unwrap();
        pack_pc::lines(&t).into_iter().rfind(|l| l["id"] == v["id"]).unwrap()
    };
    let was = line("village");
    let source = was["_parts"]["source"]["path"].as_str().unwrap().to_string();
    for (choice, has) in [("all", true), ("portraits", true), ("none", false)] {
        let to = format!("../{choice}.zip");
        let b = pc.run(&["--workspace", "village", "backup", "--to", &to, "--pictures", choice]).unwrap_or_else(|e| panic!("{e}"));
        let all = unzip(&pc.at(&to[3..]));
        assert_eq!(all.contains_key(&format!("workspace/{source}")), has, "{choice}: {b}");
        assert_eq!(all.keys().any(|k| k.ends_with(".webp") && k.contains("sora")), has, "{choice}");
    }
    done(&pc, "village", &["restore", "../all.zip", "--into", "again"]);
    assert_eq!(bytes(pc.at("w/again").join(&source)), svg("#ffffff").as_bytes());
    let is = line("again");
    assert_eq!((&is["_parts"], &is["_made"], &is["_face"]), (&was["_parts"], &was["_made"], &was["_face"]));
    pc.check("again");
}

const SAYS: [&str; 12] =
    ["pack", "export", "--author", "Somebody", "--license", "CC-BY-4.0", "--people", "Sora", "--no-world", "--id=my-sora", "--set", "pictures.by=Somebody"];

/// A pack has the picture and says how it was made without asking; the SVG stays here.
#[test]
fn a_pack_knows_how_it_was_made() {
    for (given, made) in [(None, "drawn"), (Some("generated"), "generated")] {
        let (pc, _) = village(given.map_or(json!({}), |g| json!({"made": g})));
        let args = [&["--workspace", "village"][..], &SAYS, &["--to", "../sora.zip"]].concat();
        let shown = pc.run(&args).unwrap_or_else(|e| panic!("{e}"));
        assert!(shown["pictures"][0]["made"] == made && !shown["needs"].to_string().contains(".made="), "{shown}");
        assert!(shown["notes"].to_string().contains("the SVG of 1 drawn picture(s) stays here"), "{shown}");
        done(&pc, "village", &[&SAYS[..], &["--to", "../sora.zip"]].concat());
        let all = unzip(&pc.at("sora.zip"));
        assert!(!all.keys().any(|k| k.ends_with(".svg")) && all.keys().any(|k| k.ends_with(".webp")), "{:?}", all.keys());
        assert!(all.values().all(|d| !String::from_utf8_lossy(d).contains("<svg")));
        let told = pc.run(&["pack", "check", "../sora.zip"]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(told["ok"], true, "{told}");
    }
}

/// A photo is still asked for one by one.
#[test]
fn a_photo_goes_into_no_pack_by_itself() {
    let (pc, _) = village(json!({}));
    std::fs::write(pc.at("w/village/p.jpg"), drawn::jpeg_with(&drawn::colours(64, 64), 64, 64, &[], false)).unwrap();
    home(&pc, "village", "resource_register", json!({"id": "0002", "kind": "portrait", "source": "p.jpg", "made": "photo"}));
    let shown = pc.run(&[&["--workspace", "village"][..], &SAYS].concat()).unwrap_or_else(|e| panic!("{e}"));
    assert!(shown["pictures"].as_array().unwrap().is_empty() && shown["notes"].to_string().contains("one by one"), "{shown}");
}

/// Another file in the place of a picture: nobody said how that one was made.
#[test]
fn a_pack_asks_again_for_another_file() {
    let (pc, v) = village(json!({}));
    let other = bytes(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack/people/sora/portrait.webp"));
    std::fs::write(pc.at("w/village").join(v["path"].as_str().unwrap()), other).unwrap();
    let shown = pc.run(&[&["--workspace", "village"][..], &SAYS].concat()).unwrap_or_else(|e| panic!("{e}"));
    assert!(shown["pictures"][0]["made"] == "" && shown["needs"].to_string().contains("pictures.made"), "{shown}");
    assert!(!shown["notes"].to_string().contains("the SVG of"), "{shown}");
}

/// A pack says how its pictures were made, and that is known until another file takes their place.
#[test]
fn one_from_a_pack_says_how_it_was_made() {
    let portrait = bytes(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pack/people/sora/portrait.webp"));
    let list = "\n[[pictures]]\nfile = \"people/sora/portrait.webp\"\nmade = \"generated\"\nby = \"Little Lighthouse\"\n";
    let pc = Pc::new(&bad_pack::Pack::good().list(list).with("people/sora/portrait.webp", portrait));
    pc.done(&["--memory", "markdown", "--without", "room:home", "--set", "sora.emoji=x"]);
    let list = ["--workspace", "village", "call", "resource_list", "--json", r#"{"id": "0004"}"#];
    let get = || pc.run(&list).unwrap_or_else(|e| panic!("{e}"))["resources"][0].clone();
    let one = get();
    assert_eq!(one["made"], "generated", "{one}");
    std::fs::write(pc.at("w/village/new.webp"), {
        let fx = fx();
        put(&fx, "inbox/a.svg", svg("#ffffff"));
        let v = register(&fx, "portrait", "inbox/a.svg", json!({}));
        bytes(fx.root().join(v["path"].as_str().unwrap()))
    })
    .unwrap();
    home(&pc, "village", "resource_update", json!({"id": one["id"], "replace_with": "new.webp"}));
    let one = get();
    assert!(one["made"].is_null(), "{one}");
}
