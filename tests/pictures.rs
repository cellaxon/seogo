//! What pictures show, in words: when a description counts, who may write over
//! it, what was there before, and finding pictures by it.

mod common;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use running::*;
use serde_json::{Value, json};

const KINDS: &str = r#"kinds = [
  { name = "photo", mode = "link", owner_types = ["person"], fields = ["scene"], owner_fields = ["name"] },
"#;
/// "a cup of coffee at the cafe by the window", more or less, in Korean.
const CUP: &str = "\u{cc3d}\u{ac00} \u{ce74}\u{d398}\u{c5d0}\u{c11c} \u{cee4}\u{d53c}\u{b97c} \u{b9c8}\u{c2e0}\u{b2e4}";

/// The registry line of a photo of Ada.
fn line(id: &str, path: &str, data: &[u8], description: &str, scene: &str) -> String {
    let (hash, bytes) = (seogo::txn::sha256(data), data.len());
    json!({"date": "2026-01-05", "recorded": "2026-01-05T10:00:00.000Z", "op": "register", "id": id, "owner": "0001", "owner_type": "person", "kind": "photo", "path": path, "sha256": hash, "bytes": bytes, "description": description, "mode": "link", "scene": scene})
        .to_string()
        + "\n"
}

/// Photos of these (id, content, description, scene).
fn album(photos: &[(&str, &str, &str, &str)]) -> Fx {
    let fx = common::fixture();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", KINDS, 1));
    let mut lines = String::new();
    for (id, data, description, scene) in photos {
        let path = format!("media/{id}.png");
        fx.write(&path, data);
        lines += &line(id, &path, data.as_bytes(), description, scene);
    }
    fx.write("resources.jsonl", &lines);
    fx
}

/// Answers come before the files are written.
fn later(fx: &Fx) {
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let file = fx.dir.path().join("config").join("workspaces").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[accept]\nmode = \"async\"\n").unwrap();
}

fn ok(fx: &Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn no(fx: &Fx, tool: &str, args: Value) -> String {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 1, "{tool}: {v} {err}");
    v["error"]["message"].as_str().unwrap().to_string()
}

fn list(fx: &Fx, mut args: Value) -> Value {
    args["kind"] = json!("photo");
    ok(fx, "resource_list", args)
}

fn one(fx: &Fx, id: &str) -> Value {
    list(fx, json!({"where": {"id": id}, "history": true}))["resources"][0].clone()
}

fn update(fx: &Fx, args: Value) -> Value {
    ok(fx, "resource_update", hr(fx, args))
}

fn refused(fx: &Fx, args: Value) -> String {
    no(fx, "resource_update", hr(fx, args))
}

fn ids(v: &Value) -> Vec<&str> {
    v["resources"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[test]
fn a_name_a_scene_or_a_text_for_many_is_no_description() {
    let fx = album(&[
        ("r-1", "1", "", "cafe"),
        ("r-2", "2", "R-2.png", "cafe"),
        ("r-3", "3", "r-3", "cafe"),
        ("r-4", "4", " Cafe ", "cafe"),
        ("r-5", "5", "Ada Lovelace", "cafe"),
        ("r-6", "6", "Ada, summer", "sea"),
        ("r-7", "7", "Ada, summer", "sea"),
        ("r-8", "8", "Ada on a pier, a red scarf.", "sea"),
    ]);
    let (_s, _) = serve(&fx);
    let v = list(&fx, json!({}));
    let none = |r: &Value| r["describe"] == "none";
    let all = v["resources"].as_array().unwrap();
    assert_eq!(all.iter().map(none).collect::<Vec<_>>(), [true, true, true, true, true, true, true, false], "{v}");
    let last = &all[7];
    assert!(last["description_sha"].is_string() && last.get("describe").is_none() && last.get("checked").is_none(), "{last}");
    // the way to one, and that a write may be refused: a read names no room
    let next = v["next"].as_str().unwrap();
    assert!(next.contains("open its absolute_path") && next.contains("checked=true") && next.contains("If the write is refused"), "{next}");
    // the same with a condition; nothing to do for the one that has a description
    let v = list(&fx, json!({"where": {"scene": "sea"}}));
    assert!(v["resources"][0]["describe"] == "none" && v["next"].is_string(), "{v}");
    // that one is not opened, and shown by a line in the answer
    let next = list(&fx, json!({"where": {"id": "r-8"}}))["next"].as_str().unwrap().to_string();
    assert!(next.contains("do not open") && next.contains("![](absolute_path)") && !next.contains("has no description"), "{next}");
    // where the list goes on, `next` says that too
    let v = list(&fx, json!({"limit": 2}));
    assert!(v["next"]["offset"] == 2 && v["next"]["describe"].as_str().unwrap().contains("open its absolute_path"), "{v}");
    let v = list(&fx, json!({"offset": 7}));
    assert!(v["next"].as_str().unwrap().contains("do not open"), "{v}");
}

#[test]
fn a_changed_file_is_looked_at_again() {
    let fx = album(&[("r-1", "one", "Ada on a pier.", "sea"), ("r-2", "two", "Ada in a boat.", "sea")]);
    // of another size: seen without reading; of the same size: when it is picked
    fx.write("media/r-1.png", "one, cropped");
    fx.write("media/r-2.png", "TWO");
    let (_s, _) = serve(&fx);
    let v = list(&fx, json!({}));
    assert!(v["resources"][0]["describe"] == "changed" && v["resources"][1].get("describe").is_none(), "{v}");
    let v = list(&fx, json!({"pick": 2}));
    assert!(v["resources"].as_array().unwrap().iter().all(|r| r["describe"] == "changed" && r["description_sha"].is_string()), "{v}");
    assert!(v["next"].as_str().unwrap().contains("expect_sha"), "{v}");
    // the description is still right
    let v = update(&fx, json!({"id": "r-2", "checked": true}));
    assert_eq!(v["ok"], true, "{v}");
    let v = one(&fx, "r-2");
    assert!(v.get("describe").is_none() && v["checked_by"] == "t" && v["description"] == "Ada in a boat.", "{v}");
}

/// A description that somebody checked, from the first one to a correction, with
/// what was there before, and back.
fn written(fx: &Fx, asynchronous: bool) {
    let (_s, _) = serve(fx);
    let before = fx.read("resources.jsonl");
    let v = update(fx, json!({"id": "r-1", "text": "Ada at a window seat.", "checked": true}));
    let sha = one(fx, "r-1")["description_sha"].clone();
    assert_eq!(v["description_sha"], sha, "{v}");
    let r = one(fx, "r-1");
    let today = seogo::util::today(fx.ws.config().unwrap().settings.utc_offset_hours);
    assert_eq!(
        (&r["checked"], &r["checked_by"], &r["descriptions"]),
        (&json!(today), &json!("t"), &json!([{"description": "cafe", "date": "2026-01-05"}])),
        "{r}"
    );
    assert!(r.get("describe").is_none() && !r.to_string().contains("_checked"), "{r}");
    assert_eq!(list(fx, json!({"where": {"checked_by": "t"}}))["matches"], 1);
    // nobody writes over it without having read it
    for args in [json!({"text": "x"}), json!({"add": "x"}), json!({"checked": true}), json!({"text": "x", "expect_sha": "0123456789abcdef"})] {
        let mut args = args;
        args["id"] = json!("r-1");
        let e = refused(fx, args);
        assert!(e.contains("Ada at a window seat.") && e.contains(sha.as_str().unwrap()), "{e}");
    }
    assert!(refused(fx, json!({"ids": ["r-1", "r-2"], "text": "x"})).contains("1 of these files"));
    // more of it, seen; then what no picture tells: the check stays as it was
    let v = update(fx, json!({"id": "r-1", "add": "A blue cup.", "checked": true, "expect_sha": sha}));
    update(fx, json!({"id": "r-1", "add": "It was her birthday.", "expect_sha": v["description_sha"]}));
    let r = one(fx, "r-1");
    assert_eq!(r["description"], "Ada at a window seat.\nA blue cup.\nIt was her birthday.");
    let texts: Vec<&str> = r["descriptions"].as_array().unwrap().iter().map(|d| d["description"].as_str().unwrap()).collect();
    assert_eq!(texts, ["Ada at a window seat.\nA blue cup.", "Ada at a window seat.", "cafe"]);
    assert!(r["descriptions"][1]["checked_by"] == "t" && r["checked_by"] == "t", "{r}");
    // other values do not need it
    update(fx, json!({"ids": ["r-1", "r-2"], "fields": {"scene": "bar"}}));
    if asynchronous {
        assert_eq!(fx.read("resources.jsonl"), before, "nothing is in the file yet");
        assert_eq!(ok(fx, "workspace_flush", json!({}))["ok"], true);
        assert_eq!(one(fx, "r-1")["descriptions"], r["descriptions"]);
    }
    // an undo takes the text and its check back
    let v = update(fx, json!({"id": "r-2", "text": "Ada on a pier.", "checked": true}));
    assert!(one(fx, "r-2")["checked"].is_string());
    assert_eq!(ok(fx, "workspace_undo", hr(fx, json!({"id": v["request_id"]})))["ok"], true);
    let r = one(fx, "r-2");
    assert!(r["description"] == "" && r["describe"] == "none" && r.get("checked").is_none() && r.get("checked_by").is_none(), "{r}");
}

#[test]
fn a_checked_description_is_not_lost() {
    written(&album(&[("r-1", "1", "cafe", "cafe"), ("r-2", "2", "", "sea")]), false);
}

#[test]
fn a_checked_description_is_not_lost_while_it_waits() {
    let fx = album(&[("r-1", "1", "cafe", "cafe"), ("r-2", "2", "", "sea")]);
    later(&fx);
    written(&fx, true);
}

#[test]
fn a_check_is_of_a_picture_that_was_there() {
    let fx = album(&[("r-1", "1", "", ""), ("r-2", "2", "Ada on a pier.", "")]);
    fx.write("resources.jsonl", &(fx.read("resources.jsonl") + &line("r-3", "NOTES.md", b"x", "", "")));
    std::fs::remove_file(fx.root().join("media/r-2.png")).unwrap();
    let (_s, _) = serve(&fx);
    for (args, why) in [
        (json!({"id": "r-1", "checked": true}), "there is no description yet"),
        (json!({"id": "r-1", "text": " ", "checked": true}), "there is no description yet"),
        (json!({"id": "r-1", "text": "a", "add": "b"}), "not both"),
        (json!({"ids": ["r-1", "r-2"], "add": "b"}), "one file at a time"),
        (json!({"ids": ["r-1", "r-2"], "text": "b", "checked": true}), "one file at a time"),
        (json!({"id": "r-2", "text": "b", "checked": true}), "not on this computer"),
        (json!({"id": "r-3", "text": "b", "checked": true}), "is no picture"),
    ] {
        let e = refused(&fx, args.clone());
        assert!(e.contains(why), "{args}: {e}");
    }
    // behind a mere name nothing is kept
    update(&fx, json!({"id": "r-1", "text": "r-1.png"}));
    update(&fx, json!({"id": "r-1", "add": "Ada in a boat.", "checked": true}));
    assert_eq!(one(&fx, "r-1")["description"], "Ada in a boat.");
    // where nothing can be written, only looking is left
    fx.write("media/r-1.png", "another one");
    let next = list(&fx, json!({}))["next"].as_str().unwrap().to_string();
    assert!(next.contains("resource_update"), "{next}");
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[write]\nenabled = true", "[write]\nenabled = false", 1));
    let shown = || list(&fx, json!({"where": {"id": "r-1"}}))["next"].as_str().unwrap_or_default().to_string();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while shown().contains("resource_update") && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(shown().contains("say what you see") && !shown().contains("resource_update"), "{}", shown());
    let v = list(&fx, json!({"kind": "photo"}));
    assert!(!v["next"].to_string().contains("resource_update"), "{v}");
}

/// Words as `node_search` takes them, in any order, also parts of Korean words;
/// on a PC without the photos too.
#[test]
fn pictures_are_found_by_what_they_show() {
    let mut photos: Vec<(String, String, String, &str)> =
        (0..30).map(|i| (format!("r-{i:02}"), format!("{i}"), format!("Ada, blue cup number {i}"), "cafe")).collect();
    photos.push(("r-30".into(), "30".into(), CUP.into(), "sea"));
    photos.push(("r-31".into(), "31".into(), String::new(), "sea"));
    let photos: Vec<_> = photos.iter().map(|(a, b, c, d)| (a.as_str(), b.as_str(), c.as_str(), *d)).collect();
    let fx = album(&photos);
    let (_s, _) = serve(&fx);
    let v = list(&fx, json!({"text": "CUP blue"}));
    assert_eq!((&v["matches"], &v["count"], &v["next"]["offset"]), (&json!(30), &json!(10), &json!(10)), "{v}");
    assert_eq!(list(&fx, json!({"text": "cup", "limit": 25}))["count"], 25);
    for words in ["\u{ce74}\u{d398}", "\u{cee4}\u{d53c} \u{cc3d}\u{ac00}", "sea \u{ce74}\u{d398}"] {
        assert_eq!(ids(&list(&fx, json!({"text": words}))), ["r-30"], "{words}");
    }
    let v = list(&fx, json!({"text": "cup zebra"}));
    assert!(v["matches"] == 0 && v["note"].as_str().unwrap().contains("none of them"), "{v}");
    // with the other conditions
    assert_eq!(list(&fx, json!({"text": "cup", "where": {"scene": "sea"}}))["matches"], 0);
    assert_eq!(list(&fx, json!({"text": "cup", "id": "0002"}))["matches"], 0);
    assert_eq!(ids(&list(&fx, json!({"text": "7 cup", "pick": 1}))).len(), 1);
    // which of them have a description
    fx.write("media/r-00.png", "a longer one");
    let of = |state: &str| list(&fx, json!({"describe": state, "limit": 40}));
    assert_eq!((ids(&of("none")), ids(&of("changed")), &of("done")["matches"]), (vec!["r-31"], vec!["r-00"], &json!(30)));
    assert!(no(&fx, "resource_list", json!({"kind": "photo", "describe": "maybe"})).contains("\"done\", \"none\" or \"changed\""));
    // another PC: the registry came with git, the photos did not
    std::fs::remove_dir_all(fx.root().join("media")).unwrap();
    let v = list(&fx, json!({"text": "\u{ce74}\u{d398}"}));
    let r = &v["resources"][0];
    assert!(v["matches"] == 1 && r["exists"] == false && r["description"] == CUP, "{v}");
    assert!(r["note"].as_str().unwrap().contains("never as if you had seen it") && v.get("next").is_none(), "{v}");
    let v = of("none");
    assert!(v["matches"] == 1 && v.get("next").is_none(), "{v}");
}

/// Thousands of photos do not hide the people and the wiki, and are in no text
/// that prepares a room.
#[test]
fn photos_stay_out_of_other_searches() {
    let fx = album(&[("r-1", "1", "Ada pours zebrawood tea.", "cafe"), ("r-2", "2", "Zebrawood shelves.", "cafe")]);
    fx.write("people/0002-bora/NOTES.md", "# Notes\n\nCollects zebrawood.\n");
    let (_s, _) = serve(&fx);
    let v = ok(&fx, "node_search", json!({"text": "zebrawood"}));
    assert_eq!((&v["count"], &v["hits"][0]["id"]), (&json!(1), &json!("0002")), "{v}");
    let note = v["note"].as_str().unwrap();
    assert!(note.starts_with("2 registered") && note.contains("resource_list"), "{note}");
    assert!(ok(&fx, "node_search", json!({"text": "Collects"})).get("note").is_none());
    assert_eq!(ok(&fx, "node_search", json!({"text": "zebrawood", "type": "resource"}))["count"], 2);
    let v = ok(&fx, "node_query", json!({"type": "person"}));
    assert!(v["nodes"].as_array().unwrap().iter().all(|n| n["type"] == "person" || n.get("type").is_none()) && !v.to_string().contains("ebrawood"), "{v}");
    assert_eq!(ok(&fx, "node_query", json!({"type": "resource"}))["count"], 2);
    for room in ["home", "01", "02"] {
        let (code, v, _) = call(&fx, "context_bundle", &json!({"name": "room", "id": room}), &[]);
        let text = v.to_string();
        assert!(code == 0 && !text.contains("zebrawood tea") && !text.contains("media/r-"), "{room}: {text}");
    }
}

/// A list of something else: what it says of a picture comes into the registry,
/// and the registry says it when the list is asked.
#[test]
fn descriptions_come_from_a_list() {
    let fx = album(&[("r-1", "1", "Ada, as she wrote it.", "cafe")]);
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"list.json\"\nitems = \"people[].photos[]\"\nowner = \"id\"\n\n[wiki]\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", catalog, 1));
    for n in ["a", "b", "c", "d", "e"] {
        fx.write(&format!("media/{n}.png"), n);
    }
    let sha = seogo::txn::sha256(b"a");
    let photos = json!([
        {"path": "media/r-1.png", "description": "other words", "checked": "2026-02-03", "checked_by": "Sora"},
        {"path": "media/a.png", "description": "Ada in a boat.", "checked": "2026-02-03", "checked_by": "Sora", "checked_sha256": sha.to_uppercase()},
        {"path": "media/b.png", "description": "Ada on a hill.", "checked": "2026-02-03", "checked_by": "Sora"},
        {"path": "media/c.png", "description": "Ada in a car.", "checked": "2026-02-03", "checked_by": "Sora", "checked_sha256": sha},
        {"path": "media/d.png", "description": "Ada with a kite.", "checked": "last week", "checked_by": "Sora"},
        {"path": "media/e.png"},
    ]);
    // (what is said of the person is not said of each photo)
    fx.write("list.json", &json!({"people": [{"id": "0001", "description": "a person", "photos": photos}]}).to_string());
    let (_s, _) = serve(&fx);
    let v = ok(&fx, "resource_register", hr(&fx, json!({"catalog": "old", "kind": "photo"})));
    assert_eq!(v["registered"], 5, "{v}");
    let v = list(&fx, json!({}));
    let row = |r: &Value| ["description", "checked", "checked_by", "describe"].map(|k| r[k].as_str().unwrap_or("-").to_string());
    let rows: Vec<_> = v["resources"].as_array().unwrap().iter().map(row).collect();
    let want = [
        ["Ada, as she wrote it.", "-", "-", "-"],
        ["Ada in a boat.", "2026-02-03", "Sora", "-"],
        ["Ada on a hill.", "2026-02-03", "Sora", "-"],
        ["Ada in a car.", "-", "-", "changed"],
        ["Ada with a kite.", "-", "-", "-"],
        ["", "-", "-", "none"],
    ];
    assert_eq!(rows, want, "{v}");
    // the list itself, with what the registry knows
    let v = ok(&fx, "resource_list", json!({"kind": "old", "text": "boat"}));
    let r = &v["resources"][0]["registered"];
    assert!(v["matches"] == 1 && r["description"] == "Ada in a boat." && r["checked_by"] == "Sora" && r["id"].is_string(), "{v}");
    assert!(v["next"].as_str().unwrap().contains("do not open"), "{v}");
    let v = ok(&fx, "resource_list", json!({"kind": "old", "describe": "none"}));
    assert!(v["matches"] == 1 && v["resources"][0]["registered"]["describe"] == "none" && v["next"].is_string(), "{v}");
}

/// A copied picture gets another file: its description is of the one before.
#[test]
fn a_replaced_picture_is_looked_at_again() {
    let kind = "kinds = [\n  { name = \"photo\", mode = \"copy\", store = \"media/{file}\", owner_types = [\"person\"], fields = [\"scene\"] },\n";
    for asynchronous in [false, true] {
        let fx = common::fixture();
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", kind, 1));
        let photos = [("r-1", "Ada on a pier."), ("r-2", ""), ("r-3", "Ada in a boat.")];
        let mut lines = String::new();
        for (id, text) in photos {
            fx.write(&format!("media/{id}.png"), id);
            lines += &line(id, &format!("media/{id}.png"), id.as_bytes(), text, "sea").replace("\"link\"", "\"copy\"");
        }
        fx.write("resources.jsonl", &lines);
        if asynchronous {
            later(&fx);
        }
        let (_s, _) = serve(&fx);
        update(&fx, json!({"id": "r-3", "checked": true}));
        // one of the same size, too
        fx.write("inbox/new.png", "new");
        fx.write("inbox/longer.png", "a longer one");
        for (id, file) in [("r-1", "new"), ("r-2", "new"), ("r-3", "longer")] {
            update(&fx, json!({"id": id, "replace_with": format!("inbox/{file}.png")}));
        }
        let v = list(&fx, json!({}));
        let all = v["resources"].as_array().unwrap();
        assert_eq!(all.iter().map(|r| r["describe"].as_str().unwrap_or("-")).collect::<Vec<_>>(), ["changed", "none", "changed"], "{v}");
        // nobody looked at the first one, and it is written without `expect_sha`
        assert!(all[0].get("checked").is_none() && all[2]["checked"].is_string(), "{v}");
        update(&fx, json!({"id": "r-1", "text": "Ada at home.", "checked": true}));
        assert!(one(&fx, "r-1").get("describe").is_none() && one(&fx, "r-1")["checked_by"] == "t");
    }
}

/// `node_get` says of a picture what the list says.
#[test]
fn a_picture_by_its_id_says_the_same() {
    let fx = album(&[("r-1", "1", "cafe", "cafe")]);
    let (_s, _) = serve(&fx);
    assert_eq!(ok(&fx, "node_get", json!({"id": "r-1"}))["describe"], "none");
    update(&fx, json!({"id": "r-1", "text": "Ada on a pier.", "checked": true}));
    let v = ok(&fx, "node_get", json!({"id": "r-1"}));
    assert!(v["checked_by"] == "t" && v["description_sha"].is_string() && v.get("describe").is_none() && !v.to_string().contains("_checked"), "{v}");
}
