//! "Keep this photo": one call makes a smaller copy, puts it where the photos of a
//! person go and registers it. All pictures are drawn by the tests.
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/running.rs"]
mod running;
use common::{Fx, hr};
use seogo::accept::{Gate, within};
use seogo::keep::{self, Picture};
use seogo::write::{self, Opts, RegisterArgs};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(120);
const REGISTRY: &str = "resources.jsonl";

/// `more`: settings of the kind `photo`.
fn fx(more: &str) -> Fx {
    let fx = common::fixture();
    let kind = format!("  {{ name = \"photo\", mode = \"link\", owner_types = [\"person\"], fields = [\"scene\"]{more} }},\n");
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", &format!("kinds = [\n{kind}"), 1));
    fx
}

fn photos() -> Fx {
    fx(", local_only = true, store = \"photos/{_name}/{file}\"")
}

fn put(fx: &Fx, rel: &str, data: &[u8]) {
    let p = fx.root().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

fn jpeg(n: usize) -> Vec<u8> {
    drawn::jpeg(120 + n * 8, 80, &[drawn::app1(1, true)])
}

fn o(c: &seogo::perms::Caller) -> Opts<'_> {
    Opts { caller: c, tool: "resource_register", dry_run: false, confirm: None, date: None }
}

fn picture<'a>(owner: &'a str, source: &'a str, fields: &'a Map<String, Value>) -> Picture<'a> {
    Picture { owner, source, name: None, description: "", checked: false, fields, preview: None, instead: None, made: None, face: None }
}

fn keep(fx: &Fx, owner: &str, source: &str) -> Result<Value, String> {
    keep::keep(&fx.ws, "photo", &[picture(owner, source, &Map::new())], false, &o(&hr()), LONG)
}

fn incoming(fx: &Fx) -> Vec<PathBuf> {
    std::fs::read_dir(fx.root().join(".seogo/local/incoming")).into_iter().flatten().map(|e| e.unwrap().path()).collect()
}

fn files(fx: &Fx, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(fx.root().join(dir)).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn lines(fx: &Fx) -> Vec<Value> {
    fx.read(REGISTRY).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn sha(fx: &Fx, rel: &str) -> String {
    seogo::txn::sha256(&std::fs::read(fx.root().join(rel)).unwrap())
}

#[test]
fn one_call_does_all_of_it() {
    let fx = photos();
    let original = jpeg(0);
    put(&fx, "inbox/At the cafe.JPG", &original);
    let fields = json!({"scene": "cafe"}).as_object().unwrap().clone();
    let p = Picture { description: "Ada at a table", checked: true, ..picture("0001", "inbox/At the cafe.JPG", &fields) };
    let v = keep::keep(&fx.ws, "photo", &[p], false, &o(&hr()), LONG).unwrap();
    let path = v["path"].as_str().unwrap().to_string();
    let hash = sha(&fx, &path);
    assert_eq!(path, format!("photos/0001-ada/{}-At-the-cafe-{}.webp", seogo::util::today(0), &hash[..8]));
    assert_eq!((&v["ok"], &v["converted"], &v["metadata"], &v["owner"]["id"]), (&json!(true), &json!(true), &json!("removed"), &json!("0001")), "{v}");
    assert!(v["originals"].as_str().unwrap().contains("where it was"), "{v}");
    assert!(v["changed"].as_array().unwrap().iter().any(|c| c["path"] == path.as_str() && c["after"] == hash.as_str()), "{v}");
    assert!(!v.to_string().contains("incoming") && !v.to_string().contains("delete"), "{v}");
    // the original is as it was, and nothing is left on the way
    assert_eq!(std::fs::read(fx.root().join("inbox/At the cafe.JPG")).unwrap(), original);
    assert!(incoming(&fx).is_empty() && files(&fx, "photos/0001-ada").len() == 1);
    let line = lines(&fx).pop().unwrap();
    assert_eq!(line["_from"], json!({"sha256": seogo::txn::sha256(&original), "of": hash}));
    assert_eq!((&line["_checked"]["sha256"], &line["_checked"]["by"]), (&json!(hash), &json!("tester")));
    assert_eq!(
        (&line["scene"], &line["description"], &line["mode"], &line["mime"]),
        (&json!("cafe"), &json!("Ada at a table"), &json!("link"), &json!("image/webp"))
    );
    assert_eq!(seogo::tools::check(&fx.ws).unwrap()["ok"], true);
    // others see it like every other photo
    let r = serde_json::from_value(json!({"kind": "photo", "where": {"scene": "cafe"}})).unwrap();
    let l = seogo::catalog::of(&fx.ws, &r).unwrap().unwrap();
    assert!(l["resources"][0]["exists"] == true && l["resources"][0]["checked_by"] == "tester", "{l}");
}

#[test]
fn a_dry_run_and_the_write_have_one_code() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let c = hr();
    let none = Map::new();
    let look = || keep::keep(&fx.ws, "photo", &[picture("0001", "inbox/a.jpg", &none)], false, &Opts { dry_run: true, ..o(&c) }, LONG).unwrap();
    let (a, b) = (look(), look());
    assert!(a["dry_run"] == true && a["confirm"] == b["confirm"], "{a} {b}");
    let to = a["path"].as_str().unwrap();
    assert!(a["files"].as_array().unwrap().iter().any(|f| f["path"] == to && f["action"] == "create"), "{a}");
    assert!(incoming(&fx).is_empty() && files(&fx, "photos").is_empty());
    assert_eq!(keep(&fx, "0001", "inbox/a.jpg").unwrap()["path"], to);
}

#[test]
fn the_same_photo_again() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    put(&fx, "inbox/again.jpg", &jpeg(0));
    let first = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    let id = first["id"].as_str().unwrap();
    let v = keep(&fx, "0001", "inbox/again.jpg").unwrap();
    assert!(v["ok"] == true && v["already"]["id"] == id && v["changed"] == json!([]) && v["id"].is_null(), "{v}");
    // the copy itself, given again
    let v = keep(&fx, "0001", first["path"].as_str().unwrap()).unwrap();
    assert_eq!(v["already"]["id"], id, "{v}");
    // of somebody else it is another photo: two people can be in it
    let other = keep(&fx, "0002", "inbox/a.jpg").unwrap();
    assert!(other["id"].is_string() && other["path"].as_str().unwrap().starts_with("photos/0002-bora/"), "{other}");
    // taken out on purpose
    write::resource_delete(&fx.ws, id, "Ada does not like it", false, &Opts { tool: "resource_delete", ..o(&hr()) }).unwrap();
    let v = keep(&fx, "0001", "inbox/again.jpg").unwrap();
    assert!(v["removed_before"]["id"] == id && v["removed_before"]["reason"] == "Ada does not like it" && v["changed"] == json!([]), "{v}");
    assert_eq!(lines(&fx).len(), 3);
}

/// It is registered, but this PC does not have the file: git brought only the line, or it
/// was deleted. The answer never sounds as if the photo were safe when it is not.
#[test]
fn one_whose_file_is_not_here() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let first = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    let (id, path) = (first["id"].as_str().unwrap(), first["path"].as_str().unwrap());
    let (hash, log) = (sha(&fx, path), fx.read(REGISTRY));
    let file = fx.root().join(path);
    for alone in [true, false] {
        // the whole folder is not there on another PC
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        let look = keep::keep(&fx.ws, "photo", &[picture("0001", "inbox/a.jpg", &Map::new())], false, &Opts { dry_run: true, ..o(&hr()) }, LONG).unwrap();
        assert!(look["restored"] == true && !file.exists(), "{look}");
        let (none, mut all) = (Map::new(), vec!["inbox/a.jpg"]);
        if !alone {
            put(&fx, "inbox/new.jpg", &jpeg(1));
            all.push("inbox/new.jpg");
        }
        let all: Vec<Picture> = all.into_iter().map(|f| picture("0001", f, &none)).collect();
        let v = keep::keep(&fx.ws, "photo", &all, !alone, &o(&hr()), LONG).unwrap();
        let one = if alone { &v } else { &v["pictures"][0] };
        assert!(one["ok"] == true && one["restored"] == true && one["id"] == id && one["path"] == path, "{v}");
        assert_eq!(sha(&fx, path), hash);
        assert_eq!(lines(&fx).len(), if alone { 1 } else { 2 }, "{v}");
        assert!(fx.read(REGISTRY).starts_with(&log) && incoming(&fx).is_empty());
    }
    assert_eq!(seogo::tools::check(&fx.ws).unwrap()["ok"], true);
    // another version of seogo made it, so the copy of now is another file
    std::fs::remove_file(&file).unwrap();
    fx.write(REGISTRY, &fx.read(REGISTRY).replace(&hash, &"0".repeat(64)));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let before = fx.read(REGISTRY);
    let r = keep::keep(&ws, "photo", &[picture("0001", "inbox/a.jpg", &Map::new())], false, &o(&hr()), LONG);
    let said = r.map_or_else(|e| e, |v| v.to_string());
    assert!(said.contains("NOT kept") && said.contains("must not be deleted") && !said.contains("kept already"), "{said}");
    assert!(!file.exists() && fx.read(REGISTRY) == before && incoming(&fx).is_empty());
    // taken out, and its file is not here either
    write::resource_delete(&ws, id, "Ada does not like it", false, &Opts { tool: "resource_delete", ..o(&hr()) }).unwrap();
    let v = keep::keep(&ws, "photo", &[picture("0001", "inbox/a.jpg", &Map::new())], false, &o(&hr()), LONG).unwrap();
    assert!(v["note"].as_str().unwrap().contains("must not be deleted"), "{v}");
}

/// The registry says that it is kept, but what lies at its place is another file.
#[test]
fn one_whose_file_is_damaged() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let first = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    let path = first["path"].as_str().unwrap();
    let good = std::fs::read(fx.root().join(path)).unwrap();
    let log = fx.read(REGISTRY);
    // cut off, and as long as before
    let mut changed = good.clone();
    *changed.last_mut().unwrap() ^= 1;
    for bad in [&good[..good.len() / 2], &changed] {
        put(&fx, path, bad);
        let e = keep(&fx, "0001", "inbox/a.jpg").unwrap_err();
        assert!(e.contains("NOT kept") && e.contains("must not be deleted") && !e.contains("kept already"), "{e}");
        let v = keep::keep(&fx.ws, "photo", &[picture("0001", "inbox/a.jpg", &Map::new())], true, &o(&hr()), LONG).unwrap();
        assert!(v["kept"] == 0 && v["pictures"][0]["ok"] == false && v["pictures"][0]["already"].is_null(), "{v}");
        assert!(std::fs::read(fx.root().join(path)).unwrap() == bad && fx.read(REGISTRY) == log);
    }
    put(&fx, path, &good);
    assert_eq!(keep(&fx, "0001", "inbox/a.jpg").unwrap()["already"]["id"], first["id"]);
    // one that was taken out
    write::resource_delete(&fx.ws, first["id"].as_str().unwrap(), "blurred", false, &Opts { tool: "resource_delete", ..o(&hr()) }).unwrap();
    put(&fx, path, &changed);
    let v = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    assert!(v["removed_before"]["reason"] == "blurred" && v["note"].as_str().unwrap().contains("must not be deleted"), "{v}");
}

/// What the answer of a photo that is not kept says to do: it works for one that is damaged,
/// one that is nowhere any more, and for another photo.
#[test]
fn another_file_takes_the_place_of_a_photo() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    put(&fx, "inbox/b.jpg", &jpeg(1));
    let fields = json!({"scene": "cafe"}).as_object().unwrap().clone();
    let p = Picture { description: "Ada at a table", checked: true, ..picture("0001", "inbox/a.jpg", &fields) };
    let first = keep::keep(&fx.ws, "photo", &[p], false, &o(&hr()), LONG).unwrap();
    let c = hr();
    let replace = |id: &Value, with: &str, text: Option<&str>, dry_run: bool| {
        let ids = [id.as_str().unwrap().to_string()];
        let c2 = seogo::resources::Change { ids: &ids, replace_with: Some(with), description: text, checked: text.is_some(), ..Default::default() };
        write::resource_change(&fx.ws, &c2, &Opts { tool: "resource_update", dry_run, ..o(&c) })
    };
    let path = first["path"].as_str().unwrap();
    let state = |id: &Value| {
        let s = fx.ws.snapshot().unwrap();
        s.graph
            .nodes
            .iter()
            .find(|n| n.id == id.as_str().unwrap())
            .map(|n| (n.get_str("status"), n.get_str("reason"), n.get_str("description"), n.get_str("scene")))
            .unwrap()
    };
    // it is there as it was kept: there is nothing to do
    let v = replace(&first["id"], "inbox/a.jpg", None, false).unwrap();
    assert!(v["already"]["id"] == first["id"] && lines(&fx).len() == 1, "{v}");
    // damaged: the original is kept anew, and the damaged file is not touched
    put(&fx, path, b"damaged");
    let look = replace(&first["id"], "inbox/a.jpg", None, true).unwrap();
    assert!(look["dry_run"] == true && lines(&fx).len() == 1, "{look}");
    let second = replace(&first["id"], "inbox/a.jpg", None, false).unwrap();
    let new = second["path"].as_str().unwrap();
    assert!(new != path && second["id"] != first["id"] && second["archived"] == json!([first["id"]]), "{second}");
    assert!(second["next"].as_str().unwrap().contains("the one from before"), "{second}");
    assert_eq!(std::fs::read(fx.root().join(path)).unwrap(), b"damaged");
    assert_eq!(lines(&fx)[1]["sha256"], sha(&fx, new));
    assert!(lines(&fx)[1]["_checked"].is_null());
    assert_eq!(state(&second["id"]), ("active".into(), "".into(), "Ada at a table".into(), "cafe".into()));
    let (status, reason, ..) = state(&first["id"]);
    assert!(status == "archived" && reason.contains("took its place"), "{status} {reason}");
    assert_eq!(keep(&fx, "0001", "inbox/a.jpg").unwrap()["already"]["id"], second["id"]);
    // nowhere any more: the same photo goes back, another one takes its place
    std::fs::remove_file(fx.root().join(new)).unwrap();
    let v = replace(&second["id"], "inbox/a.jpg", None, false).unwrap();
    assert!(v["restored"] == true && v["id"] == second["id"], "{v}");
    std::fs::remove_file(fx.root().join(new)).unwrap();
    let third = replace(&second["id"], "inbox/b.jpg", Some("Ada at the window"), false).unwrap();
    assert!(third["archived"] == json!([second["id"]]) && third["next"].is_null(), "{third}");
    assert_eq!(state(&third["id"]).2, "Ada at the window");
    // one that is archived has no place any more, and the answer names the one that has it
    let log = lines(&fx).len();
    for id in [&first["id"], &second["id"]] {
        let e = replace(id, "inbox/a.jpg", None, false).unwrap_err();
        assert!(e.contains("is archived") && e.contains(third["id"].as_str().unwrap()), "{e}");
    }
    // a file that is registered with another id already: the one that was meant stays in use
    put(&fx, "inbox/c.jpg", &jpeg(2));
    let other = keep(&fx, "0001", "inbox/c.jpg").unwrap();
    let v = replace(&third["id"], "inbox/c.jpg", None, false).unwrap();
    assert!(v["already"]["id"] == other["id"] && v["still_used"] == third["id"] && v["note"].as_str().unwrap().starts_with("nothing was replaced"), "{v}");
    assert_eq!((state(&third["id"]).0, lines(&fx).len()), ("active".into(), log + 1));
    // taken out for another reason
    write::resource_delete(&fx.ws, other["id"].as_str().unwrap(), "blurred", false, &Opts { tool: "resource_delete", ..o(&c) }).unwrap();
    let e = replace(&other["id"], "inbox/b.jpg", None, false).unwrap_err();
    assert!(e.contains("nothing to replace"), "{e}");
    assert_eq!(seogo::tools::check(&fx.ws).unwrap()["ok"], true);
    assert!(incoming(&fx).is_empty());
}

/// Several at once for one photo: one of them has its place, the others are told.
#[test]
fn one_place_is_taken_once() {
    let fx = photos();
    for n in 0..5 {
        put(&fx, &format!("inbox/{n}.jpg"), &jpeg(n));
    }
    let first = keep(&fx, "0001", "inbox/0.jpg").unwrap();
    let ids = [first["id"].as_str().unwrap().to_string()];
    let done: Vec<bool> = std::thread::scope(|s| {
        let one = |n: usize| {
            let (fx, ids) = (&fx, &ids);
            s.spawn(move || {
                let (c, with) = (hr(), format!("inbox/{n}.jpg"));
                let change = seogo::resources::Change { ids, replace_with: Some(&with), ..Default::default() };
                write::resource_change(&fx.ws, &change, &Opts { tool: "resource_update", ..o(&c) }).is_ok()
            })
        };
        let all: Vec<_> = (1..5).map(one).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(done.iter().filter(|d| **d).count(), 1);
    assert_eq!(lines(&fx).len(), 3);
}

/// Two people in one picture, where the place says nothing of the owner, in one call.
#[test]
fn two_people_in_one_picture() {
    let fx = fx(", local_only = true, store = \"flat/{file}\"");
    put(&fx, "inbox/a.jpg", &jpeg(0));
    put(&fx, "inbox/b.jpg", &jpeg(1));
    let none = Map::new();
    let all = [picture("0001", "inbox/a.jpg", &none), picture("0002", "inbox/a.jpg", &none), picture("0001", "inbox/b.jpg", &none)];
    let v = keep::keep(&fx.ws, "photo", &all, true, &o(&hr()), LONG).unwrap();
    let p = v["pictures"].as_array().unwrap();
    assert!(p.iter().all(|p| p["ok"] == true) && p[0]["path"] == p[1]["path"] && p[0]["id"] != p[1]["id"], "{v}");
    assert_eq!((lines(&fx).len(), files(&fx, "flat").len()), (3, 2));
    assert_eq!(seogo::tools::check(&fx.ws).unwrap()["ok"], true);
}

#[test]
fn photos_from_before_and_lines_of_an_older_seogo() {
    let fx = photos();
    // registered where it is, without a word of where it came from
    put(&fx, "photos/0001-ada/old.jpg", &jpeg(0));
    let a = RegisterArgs { owner: "0001", kind: "photo", path: Some("photos/0001-ada/old.jpg"), source: None, description: "" };
    let old = write::resource_register(&fx.ws, &a, &o(&hr())).unwrap();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    assert_eq!(keep(&fx, "0001", "inbox/a.jpg").unwrap()["already"]["id"], old["id"]);
    // a program that does not know `_from` changed the file: it is another photo now
    put(&fx, "inbox/b.jpg", &jpeg(1));
    let b = keep(&fx, "0001", "inbox/b.jpg").unwrap();
    let line = json!({"date": seogo::util::today(0), "recorded": seogo::util::now_rfc3339(), "op": "update", "id": b["id"], "sha256": "0".repeat(64)});
    fx.write(REGISTRY, &format!("{}{line}\n", fx.read(REGISTRY)));
    std::fs::remove_file(fx.root().join(b["path"].as_str().unwrap())).unwrap();
    let v = keep(&fx, "0001", "inbox/b.jpg").unwrap();
    assert!(v["id"].is_string() && v["id"] != b["id"], "{v}");
}

#[test]
fn a_place_without_a_name_is_refused() {
    for (store, says) in [
        ("", "has no place for new files"),
        (", store = \"photos/{_name}\"", "needs {file}"),
        (", store = \"photos/{nickname}/{file}\"", "no \"nickname\""),
        (", store = \".seogo/{file}\"", "protected"),
    ] {
        let fx = fx(store);
        put(&fx, "inbox/a.jpg", &jpeg(0));
        let e = keep(&fx, "0001", "inbox/a.jpg").unwrap_err();
        assert!(e.contains(says), "{store}: {e}");
        assert!(incoming(&fx).is_empty() && !fx.root().join(REGISTRY).exists());
    }
    let fx = fx(", store = \"{_path}/p/{id}/{file}\"");
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let v = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    assert!(v["path"].as_str().unwrap().starts_with("people/0001-ada/p/0001/"), "{v}");
    assert!(keep(&fx, "nobody", "inbox/a.jpg").is_err());
}

/// The copy is made first and only gets its name in the write: that name is looked at as every new one.
#[test]
fn a_place_that_windows_cannot_have() {
    let fx = fx(", local_only = true, store = \"photos?/{_name}/{file}\"");
    put(&fx, "in.jpg", &jpeg(1));
    let e = keep(&fx, "0002", "in.jpg").unwrap_err();
    assert!(e.contains("Windows cannot have \"photos?\""), "{e}");
    assert!(!fx.root().join(REGISTRY).exists() && !fx.root().join("photos").exists());
}

fn git(fx: &Fx, args: &[&str]) {
    let o = std::process::Command::new("git").arg("-C").arg(fx.root()).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn a_photo_that_git_would_take_is_not_written() {
    for (store, pattern) in [("photos/{_name}/{file}", "photos/*/*"), ("{_path}/photos/{file}", "people/*/photos/*")] {
        let fx = fx(&format!(", local_only = true, store = \"{store}\""));
        put(&fx, "inbox/a.jpg", &jpeg(0));
        fx.write(".gitignore", "/.seogo/local/\n");
        git(&fx, &["init", "-q", "-b", "main"]);
        let e = keep(&fx, "0001", "inbox/a.jpg").unwrap_err();
        let rule = format!("[[resources.tracking]] path = \"{pattern}\", store = \"exclude\"");
        assert!(e.contains(&rule) && e.contains("nothing was kept"), "{e}");
        assert!(!fx.root().join("photos").exists() && !fx.root().join(REGISTRY).exists());
        // the rule as the answer gives it, not in place yet
        fx.write(".seogo/setup.toml", &rule.replace(", ", "\n").replacen("]] ", "]]\n", 1));
        let e = keep(&fx, "0001", "inbox/a.jpg").unwrap_err();
        assert!(e.contains("not in place yet"), "{e}");
        fx.write(".gitignore", &format!("/.seogo/local/\n/{pattern}\n"));
        let v = keep(&fx, "0001", "inbox/a.jpg").unwrap();
        assert!(v["id"].is_string() && v["git"].is_null(), "{v}");
    }
}

#[test]
fn where_it_was_taken_does_not_get_into_git() {
    // unset or false: others may see it
    for more in ["", ", local_only = false"] {
        let fx = fx(&format!("{more}, store = \"photos/{{_name}}/{{file}}\""));
        put(&fx, "inbox/a.jpg", &jpeg(0));
        let v = keep(&fx, "0001", "inbox/a.jpg").unwrap();
        assert!(v["converted"] == true && v["metadata"] == "removed", "{v}");
        let data = std::fs::read(fx.root().join(v["path"].as_str().unwrap())).unwrap();
        assert!(!data.windows(4).any(|w| w == b"Exif" || w == b"EXIF" || w == b"XMP "));
        put(&fx, "inbox/b.heic", &drawn::heic());
        let e = keep(&fx, "0001", "inbox/b.heic").unwrap_err();
        assert!(e.contains("where it was taken") && files(&fx, "photos/0001-ada").len() == 1, "{e}");
    }
    let fx = photos();
    put(&fx, "inbox/b.heic", &drawn::heic());
    let v = keep(&fx, "0001", "inbox/b.heic").unwrap();
    assert!(v["converted"] == false && v["metadata"] == "kept" && v["path"].as_str().unwrap().ends_with(".heic"), "{v}");
    assert_eq!(sha(&fx, v["path"].as_str().unwrap()), sha(&fx, "inbox/b.heic"));
    assert!(lines(&fx)[0]["_from"].is_null());
}

/// In a server that answers before it saves: the lines that wait come first.
#[test]
fn it_comes_after_the_writes_that_wait() {
    use seogo::saver::{Saver, Settings};
    let fx = photos();
    put(&fx, "photos/old.png", b"old");
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let ws = std::sync::Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
    let saver = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    let a = RegisterArgs { owner: "0001", kind: "photo", path: Some("photos/old.png"), source: None, description: "" };
    let old = write::resource_register(&ws, &a, &o(&hr())).unwrap();
    assert_eq!(old["status"], "accepted", "{old}");
    let none = Map::new();
    let v = keep::keep(&ws, "photo", &[picture("0001", "inbox/a.jpg", &none)], false, &o(&hr()), LONG).unwrap();
    assert!(v["status"] == "saved" && fx.root().join(v["path"].as_str().unwrap()).is_file(), "{v}");
    let ids: Vec<Value> = lines(&fx).iter().map(|l| l["id"].clone()).collect();
    assert_eq!(ids, [old["id"].clone(), v["id"].clone()]);
    drop(saver);
}

/// What belongs in git gets there, and nothing of the way it took.
#[test]
fn a_commit_takes_the_photo() {
    let fx = fx(", local_only = false, store = \"photos/{_name}/{file}\"");
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\npaths = [", "\npaths = [\"photos/**\", ", 1));
    put(&fx, "inbox/a.jpg", &jpeg(0));
    fx.write(".gitignore", "/.seogo/local/\n/inbox/\n");
    git(&fx, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(&fx, &["config", k, v]);
    }
    git(&fx, &["add", "-A"]);
    git(&fx, &["commit", "-qm", "start"]);
    let v = keep(&fx, "0001", "inbox/a.jpg").unwrap();
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!((&c["files"], &c["skipped"]), (&json!([v["path"], REGISTRY]), &json!([])), "{c}");
}

#[test]
fn twenty_at_once_and_one_is_broken() {
    let fx = photos();
    let sources: Vec<String> = (0..keep::MOST).map(|n| format!("inbox/{n}.jpg")).collect();
    for (n, s) in sources.iter().enumerate() {
        let b = jpeg(n);
        put(&fx, s, if n == 7 { &b[..b.len() / 2] } else { &b });
    }
    let none = Map::new();
    let of = |all: &[String], most: Duration| {
        let p: Vec<Picture> = all.iter().map(|s| picture("0001", s, &none)).collect();
        keep::keep(&fx.ws, "photo", &p, true, &o(&hr()), most)
    };
    // no time: one is done, and the call says to come again
    let v = within(Gate::new(LONG), || of(&sources, Duration::ZERO)).unwrap();
    assert_eq!((&v["kept"], &v["left"]), (&json!(1), &json!(keep::MOST - 1)), "{v}");
    assert!(v["next"].as_str().unwrap().contains("call again"));
    let v = of(&sources, LONG).unwrap();
    assert_eq!((&v["kept"], &v["left"]), (&json!(keep::MOST - 2), &Value::Null), "{v}");
    let p = v["pictures"].as_array().unwrap();
    assert!(p[0]["already"].is_object() && p[7]["ok"] == false && p[7]["error"].as_str().unwrap().contains("damaged"), "{v}");
    assert!(p.iter().enumerate().all(|(n, p)| p["source"] == sources[n].as_str() && (p["ok"] == true || n == 7)), "{v}");
    assert!(incoming(&fx).is_empty() && files(&fx, "photos/0001-ada").len() == keep::MOST - 1);
    // the same one twice in a call, and nothing but broken ones
    put(&fx, "inbox/x.jpg", &jpeg(50));
    put(&fx, "inbox/y.jpg", &jpeg(50));
    let v = of(&["inbox/x.jpg".into(), "inbox/y.jpg".into()], LONG).unwrap();
    assert!(v["kept"] == 1 && v["pictures"][1]["error"].as_str().unwrap().contains("twice"), "{v}");
    let v = of(&[sources[7].clone()], LONG).unwrap();
    assert!(v["kept"] == 0 && v["changed"] == json!([]) && v["pictures"][0]["ok"] == false, "{v}");
    let more: Vec<String> = sources.iter().cloned().chain(["one more".into()]).collect();
    assert!(of(&more, LONG).unwrap_err().contains("1 to 20"));
}

#[test]
fn a_photo_from_a_chat_lies_outside() {
    let fx = photos();
    let chat = fx.dir.path().join("chat");
    std::fs::create_dir_all(&chat).unwrap();
    std::fs::write(chat.join("image.jpg"), jpeg(0)).unwrap();
    let folder = seogo::util::slash_path(&chat);
    let e = keep(&fx, "0001", &format!("{folder}/image.jpg")).unwrap_err();
    assert!(e.contains("import_roots = [\"") && e.contains("/chat\"]"), "{e}");
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[resources]\n", &format!("[resources]\nimport_roots = [\"{folder}\"]\n"), 1));
    assert!(keep(&fx, "0001", &format!("{folder}/image.jpg")).unwrap()["id"].is_string());
}

#[test]
fn undone_it_is_no_photo_of_the_person_any_more() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    let who = |more: Value| {
        let mut v = json!({"room": "HR", "actor": "tester", "room_token": token});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    let id = "0123456789abcdef0123456789abcdef";
    let args = who(json!({"id": "0001", "kind": "photo", "source": "inbox/a.jpg", "text": "Ada", "checked": true, "request_id": id}));
    let (code, v, err) = running::call(&fx, "resource_register", &args, &[]);
    assert!(code == 0 && v["ok"] == true && v["undo_note"].is_null(), "{v} {err}");
    // the same request again has the same answer
    let (_, again, _) = running::call(&fx, "resource_register", &args, &[]);
    assert_eq!(again["id"], v["id"], "{again}");
    let (code, u, err) = running::call(&fx, "workspace_undo", &who(json!({"id": id})), &[]);
    let u = if u["ok"] == true { u } else { running::call(&fx, "workspace_undo", &who(json!({"id": id, "confirm": u["confirm"]})), &[]).1 };
    assert!(code == 0 && u["ok"] == true, "{u} {err}");
    let n = write::resource_get(&fx.ws, v["id"].as_str().unwrap()).unwrap();
    assert_eq!(n["status"], "archived", "{n}");
    assert_eq!(seogo::tools::check(&fx.ws).unwrap()["ok"], true);
}

/// Killed anywhere, the photo is there with its line, or neither is; and what was on
/// the way goes when seogo comes by later.
#[test]
fn ended_at_every_step() {
    let mut seen = (0, 0);
    for step in ["planned", "txn_staged", "txn_move#1", "txn_move#2", "txn_replace", "txn_renaming", "txn_folders", "txn_committed"] {
        let fx = photos();
        put(&fx, "inbox/a.jpg", &jpeg(0));
        let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
        let args = json!({"room": "HR", "actor": "tester", "room_token": token, "id": "0001", "kind": "photo", "source": "inbox/a.jpg"});
        let file = fx.dir.path().join("args.json");
        std::fs::write(&file, args.to_string()).unwrap();
        let mut c = running::command(&fx);
        c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
        let died = c.env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
        assert!(!died.status.success(), "{step} is no step: {}", String::from_utf8_lossy(&died.stdout));
        // the next write puts it right, and the photo can be kept after all
        put(&fx, "inbox/b.jpg", &jpeg(1));
        let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
        let none = Map::new();
        let again = |source: &str| keep::keep(&ws, "photo", &[picture("0001", source, &none)], false, &o(&hr()), LONG).unwrap();
        assert!(again("inbox/b.jpg")["id"].is_string(), "{step}");
        let there = files(&fx, "photos/0001-ada");
        assert_eq!(there.len(), lines(&fx).len(), "{step}: {there:?}");
        assert!(there.iter().all(|f| f.ends_with(".webp") && !f.starts_with('.')), "{step}: {there:?}");
        match there.len() {
            1 => {
                seen.0 += 1;
                assert!(again("inbox/a.jpg")["id"].is_string(), "{step}");
            }
            _ => {
                seen.1 += 1;
                assert!(again("inbox/a.jpg")["already"].is_object(), "{step}");
            }
        }
        assert_eq!(seogo::tools::check(&ws).unwrap()["ok"], true, "{step}");
        // (an hour later: nobody works on them any more)
        let old = std::time::SystemTime::now() - Duration::from_secs(7200);
        for p in incoming(&fx) {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
        }
        again("inbox/a.jpg");
        assert!(incoming(&fx).is_empty(), "{step}");
    }
    assert!(seen.0 > 0 && seen.1 > 0, "{seen:?}");
}

#[test]
fn one_that_takes_too_long_is_ended() {
    let fx = photos();
    put(&fx, "inbox/a.jpg", &jpeg(0));
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    let args = json!({"room": "HR", "actor": "tester", "room_token": token, "id": "0001", "kind": "photo", "source": "inbox/a.jpg"});
    let file = fx.dir.path().join("args.json");
    std::fs::write(&file, args.to_string()).unwrap();
    let mut c = running::command(&fx);
    c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
    let begun = std::time::Instant::now();
    let o = c.env("SEOGO_TEST_CONVERT_MS", "60000").env("SEOGO_TEST_CONVERT_LIMIT_MS", "1000").output().unwrap();
    let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
    assert!(said.contains("took longer than 1 seconds") && begun.elapsed() < Duration::from_secs(30), "{said}");
    assert!(incoming(&fx).is_empty() && !fx.root().join(REGISTRY).exists());
}

const TOLD: &str = "SEOGO_KEEP_TOLD";

/// What the test below has as its hook.
#[test]
fn hook_child() {
    if let (Ok(file), Ok(text)) = (std::env::var(TOLD), std::env::var("SEOGO_CHANGE")) {
        std::fs::write(format!("{file}.new"), text).unwrap();
        std::fs::rename(format!("{file}.new"), file).unwrap();
    }
}

/// Over MCP: several at once, with what counts for all of them, and a script of the
/// company hears which photos are new.
#[test]
fn a_script_hears_which_photos_are_new() {
    let fx = photos();
    let told = fx.dir.path().join("told.json");
    // the settings of this PC, as the server of the test sees them
    let key = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let dir = fx.dir.path().join("config/workspaces");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = seogo::util::slash_path(&std::env::current_exe().unwrap());
    std::fs::write(dir.join(key), format!("[hooks]\non_change = [\"{exe}\", \"--exact\", \"hook_child\"]\n")).unwrap();
    let (_s, _) = running::serve_as(&fx, "state", |c| c.env(TOLD, &told).spawn().unwrap());
    put(&fx, "inbox/a.jpg", &jpeg(0));
    put(&fx, "inbox/b.jpg", &jpeg(1));
    let token = seogo::perms::issue_room_token(&fx.ws.config().unwrap(), "HR").unwrap();
    let all = json!([{"source": "inbox/a.jpg", "text": "Ada", "checked": true}, {"source": "inbox/b.jpg", "id": "0002", "fields": {"scene": "sea"}, "name": "Waves"}]);
    let args = json!({"room": "HR", "actor": "tester", "room_token": token, "id": "0001", "kind": "photo", "fields": {"scene": "cafe"}, "pictures": all});
    let (code, v, err) = running::call(&fx, "resource_register", &args, &[]);
    assert!(code == 0 && v["kept"] == 2, "{v} {err}");
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while !told.exists() {
        assert!(std::time::Instant::now() < end, "the hook did not run");
        std::thread::sleep(Duration::from_millis(20));
    }
    let t: Value = serde_json::from_str(&std::fs::read_to_string(&told).unwrap()).unwrap();
    let want: Vec<Value> = v["pictures"].as_array().unwrap().iter().map(|p| json!({"id": p["id"], "kind": "photo", "path": p["path"]})).collect();
    assert_eq!((&t["tool"], &t["resources"]), (&json!("resource_register"), &json!(want)), "{t}");
    assert!(want[1]["path"].as_str().unwrap().starts_with("photos/0002-bora/") && want[1]["path"].as_str().unwrap().contains("-Waves-"), "{want:?}");
    let l = lines(&fx);
    assert_eq!((&l[0]["scene"], &l[1]["scene"]), (&json!("cafe"), &json!("sea")));
}
