//! Videos: their folders, their length, the small picture that others made of them,
//! what they show, and "keep this video". The videos are only heads, made here.
mod common;
#[path = "common/drawn.rs"]
mod drawn;
#[path = "common/running.rs"]
mod running;

use common::Fx;
use running::*;
use serde_json::{Value, json};
use std::time::Duration;

/// `more`: settings of the kind `video`.
fn fx(more: &str) -> Fx {
    let fx = common::fixture();
    let kinds = format!(
        "kinds = [\n  {{ name = \"video\", mode = \"link\", owner_types = [\"person\"], fields = [\"scene\", \"seconds\"]{more} }},\n  {{ name = \"photo\", mode = \"link\", owner_types = [\"person\"], fields = [\"scene\"] }},\n"
    );
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", &kinds, 1));
    fx
}

fn place() -> Fx {
    fx(", local_only = true, store = \"videos/{_name}/{file}\"")
}

fn put(fx: &Fx, rel: &str, data: &[u8]) {
    let p = fx.root().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

fn part(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32 + 8).to_be_bytes()[..], name, data].concat()
}

/// A video of so many seconds, 1920 wide and 1080 high.
fn mp4(seconds: u32) -> Vec<u8> {
    let mut mvhd = vec![0; 12];
    mvhd.extend(1000u32.to_be_bytes());
    mvhd.extend((seconds * 1000).to_be_bytes());
    mvhd.extend([0; 80]);
    let mut tkhd = vec![0; 40];
    let one = 0x10000u32;
    [one, 0, 0, 0, one, 0, 0, 0, 1 << 30, 1920 << 16, 1080 << 16].iter().for_each(|n| tkhd.extend(n.to_be_bytes()));
    let moov = [part(b"mvhd", &mvhd), part(b"trak", &part(b"tkhd", &tkhd))].concat();
    [part(b"ftyp", b"isom\0\0\0\0"), part(b"moov", &moov), part(b"mdat", &[7; 100])].concat()
}

fn thumb(n: usize) -> Vec<u8> {
    drawn::jpeg(120 + n * 8, 80, &[])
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

fn register(fx: &Fx, mut args: Value) -> Value {
    args["id"] = json!("0001");
    ok(fx, "resource_register", hr(fx, args))
}

fn not(fx: &Fx, mut args: Value) -> String {
    args["id"] = json!("0001");
    no(fx, "resource_register", hr(fx, args))
}

fn update(fx: &Fx, args: Value) -> Value {
    ok(fx, "resource_update", hr(fx, args))
}

fn list(fx: &Fx, mut args: Value) -> Value {
    args["kind"] = json!("video");
    ok(fx, "resource_list", args)
}

/// What a list says of this file.
fn one(fx: &Fx, id: &str) -> Value {
    list(fx, json!({"where": {"id": id}}))["resources"][0].clone()
}

fn lines(fx: &Fx) -> Vec<Value> {
    fx.read("resources.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn id(v: &Value) -> &str {
    v["id"].as_str().or(v["ids"][0].as_str()).unwrap_or_else(|| panic!("{v}"))
}

fn files(fx: &Fx, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(fx.root().join(dir)).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn sound(fx: &Fx) {
    let v = ok(fx, "workspace_check", json!({}));
    assert_eq!(v["ok"], true, "{v}");
}

/// Before, only the pictures got in, and as videos.
#[test]
fn a_folder_of_videos_with_their_pictures() {
    let fx = fx("");
    for n in 1..4u32 {
        put(&fx, &format!("media/sea.{n}.mp4"), &mp4(n));
        put(&fx, &format!("media/thumbs/sea.{n}.jpg"), &thumb(n as usize));
    }
    let v = register(&fx, json!({"kind": "video", "path": "media", "dry_run": true}));
    assert!(v["media"] == "image" && v["skipped"].to_string().contains("media=\\\"video\\\""), "nothing is known of the kind yet: {v}");
    assert!(not(&fx, json!({"kind": "video", "path": "media", "media": "film"})).contains("image, video, audio, pdf"));
    assert!(not(&fx, json!({"kind": "video", "path": "media", "media": "video", "preview": "media/thumbs/sea.1.jpg"})).contains("{stem}"));
    std::fs::remove_file(fx.root().join("media/thumbs/sea.3.jpg")).unwrap();
    let v = register(&fx, json!({"kind": "video", "path": "media", "media": "video", "preview": "{dir}/thumbs/{stem}.jpg"}));
    assert!(v["registered"] == 3 && v["media"] == "video" && v["without_preview"]["count"] == 1, "{v}");
    assert!(v["without_preview"]["first"].as_str().unwrap().contains("media/thumbs/sea.3.jpg"), "{v}");
    // the next ones without a word about it, and a preview is no file of its own
    put(&fx, "media/sea.4.mp4", &mp4(4));
    let v = register(&fx, json!({"kind": "video", "path": "media"}));
    assert!(v["registered"] == 1 && v["media"] == "video", "{v}");
    let v = register(&fx, json!({"kind": "photo", "path": "media", "dry_run": true}));
    assert!(v["registered"] == 0 && v["skipped"].to_string().contains("preview of a registered"), "{v}");
    assert!(not(&fx, json!({"kind": "photo", "path": "media/thumbs/sea.1.jpg"})).contains("is the preview of"));
    let v = list(&fx, json!({"where": {"path": "media/sea.2.mp4"}}));
    let r = &v["resources"][0];
    assert_eq!(r["media"], json!({"seconds": 2.0, "width": 1920, "height": 1080}), "{v}");
    let to = r["preview"]["absolute_path"].as_str().unwrap();
    assert!(to.ends_with("/media/thumbs/sea.2.jpg") && r["preview"]["exists"] == true && r["preview"]["old"].is_null(), "{v}");
    assert!(!r.to_string().contains("_media") && !r.to_string().contains("_parts"), "{v}");
    let next = v["next"].as_str().unwrap();
    assert!(next.contains("Never put a video into ![]()") && next.contains("media.seconds"), "{v}");
    assert_eq!(list(&fx, json!({"where": {"media.seconds": 4.0}}))["resources"].as_array().unwrap().len(), 1);
    assert!(no(&fx, "resource_list", json!({"kind": "video", "where": {"media.colour": 1}})).contains("media.seconds"));
    sound(&fx);
}

/// A video that is archived takes its preview along: that is still no photo of its own.
#[test]
fn the_preview_of_an_archived_video_is_no_new_photo() {
    let fx = fx("");
    put(&fx, "media/sea.mp4", &mp4(1));
    put(&fx, "media/sea.jpg", &thumb(1));
    let v = register(&fx, json!({"kind": "video", "path": "media/sea.mp4", "preview": "media/sea.jpg"}));
    ok(&fx, "resource_delete", hr(&fx, json!({"id": v["id"], "reason": "double"})));
    put(&fx, "media/other.jpg", &thumb(2));
    let v = register(&fx, json!({"kind": "photo", "path": "media"}));
    assert!(v["registered"] == 1 && v["skipped"].to_string().contains("preview of a registered"), "{v}");
    // who wants it says so
    let v = register(&fx, json!({"kind": "photo", "path": "media/sea.jpg"}));
    assert!(v["id"].is_string() || v["ids"][0].is_string(), "{v}");
    sound(&fx);
}

/// What is no video, or says nothing of its length, is registered where it lies.
#[test]
fn a_head_that_says_nothing_is_no_error() {
    let fx = fx("");
    let whole = mp4(9);
    let mut lie = whole.clone();
    lie[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    for (name, data) in [("text.mp4", b"hello".to_vec()), ("cut.mp4", whole[..40].to_vec()), ("lie.mov", lie)] {
        put(&fx, &format!("media/{name}"), &data);
        let v = register(&fx, json!({"kind": "video", "path": format!("media/{name}")}));
        assert!(v["media"].is_null() && one(&fx, id(&v))["media"].is_null(), "{name}: {v}");
    }
    let mime: Vec<Value> = lines(&fx).iter().map(|l| l["mime"].clone()).collect();
    assert_eq!(mime, ["video/mp4", "video/mp4", "video/quicktime"]);
}

#[test]
fn a_preview_is_a_picture_that_is_there() {
    let fx = fx("");
    put(&fx, "media/sea.mp4", &mp4(5));
    put(&fx, "media/sea.jpg", &thumb(1));
    fx.write("media/notes.txt", "a");
    for (preview, why) in
        [("media/none.jpg", "not on this computer"), ("media/notes.txt", "not a picture"), ("media/sea.mp4", "the file itself"), (".seogo/a.jpg", "protected")]
    {
        let e = not(&fx, json!({"kind": "video", "path": "media/sea.mp4", "preview": preview}));
        assert!(e.contains(why) && e.contains(preview), "{e}");
    }
    let v = register(&fx, json!({"kind": "video", "path": "media/sea.mp4"}));
    assert!(v["next"].as_str().unwrap().contains("resource_update(id, preview="), "{v}");
    let id = id(&v).to_string();
    let v = update(&fx, json!({"id": id, "preview": "{dir}/{stem}.jpg"}));
    assert!(v["ok"] == true && one(&fx, &id)["preview"]["exists"] == true, "{v}");
    assert_eq!(update(&fx, json!({"id": id, "preview": "media/sea.jpg"}))["changed"], json!([]), "it is that already");
    // another video in its place: the picture is of the one before
    put(&fx, "media/sea.mp4", &mp4(70));
    assert!(one(&fx, &id)["preview"]["old"].is_null(), "of the same size, a list does not read it");
    put(&fx, "media/sea.mp4", &[mp4(70), part(b"free", &[0; 9])].concat());
    assert_eq!(one(&fx, &id)["preview"]["old"], true);
    put(&fx, "media/sea.jpg", &thumb(2));
    update(&fx, json!({"id": id, "preview": "media/sea.jpg"}));
    assert!(one(&fx, &id)["preview"]["old"].is_null());
    update(&fx, json!({"id": id, "preview": ""}));
    assert!(one(&fx, &id)["preview"].is_null() && fx.root().join("media/sea.jpg").is_file());
    sound(&fx);
}

/// The same marks as of a picture, and other words of what to do.
#[test]
fn what_a_video_shows() {
    let fx = fx("");
    put(&fx, "media/sea.mp4", &mp4(5));
    let args = |more: Value| {
        let mut v = json!({"kind": "video", "path": "media/sea.mp4"});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    assert!(not(&fx, args(json!({"checked": true}))).contains("give that as text"));
    let v = register(&fx, args(json!({"text": "Ada runs to the sea, then she swims", "checked": true})));
    let id = id(&v).to_string();
    let r = one(&fx, &id);
    assert!(r["checked_by"] == "t" && r["describe"].is_null(), "{r}");
    assert_eq!(list(&fx, json!({"text": "swims"}))["matches"], 1);
    put(&fx, "media/sea.mp4", &[mp4(65), part(b"free", &[0; 9])].concat());
    let r = one(&fx, &id);
    assert!(r["describe"] == "changed" && r["media"].is_null(), "the length was that of the other file: {r}");
    let sha = r["description_sha"].clone();
    update(&fx, json!({"id": id, "text": "Ada sleeps", "checked": true, "expect_sha": sha}));
    let r = one(&fx, &id);
    assert!(r["describe"].is_null() && r["media"]["seconds"] == 65.0, "{r}");
}

#[test]
fn a_name_changes_and_the_preview_goes_along() {
    let fx = place();
    put(&fx, "videos/0001-ada/ada-1.mp4", &mp4(5));
    put(&fx, "videos/0001-ada/thumbs/ada-1.jpg", &thumb(1));
    let v = register(&fx, json!({"kind": "video", "path": "videos/0001-ada/ada-1.mp4", "preview": "{dir}/thumbs/{stem}.jpg"}));
    let who = seogo::perms::Caller { role: "admin".into(), room: "Home".into(), actor: "tester".into() };
    let words = json!({"Ada": "Mina"}).as_object().unwrap().clone();
    let change = seogo::rename::Change { id: "0001".into(), name: Some("Mina".into()), slug: Some("mina".into()), words, ..Default::default() };
    let r = seogo::rename::Req { changes: vec![change], ..Default::default() };
    let rename = |confirm: Option<&str>| {
        let o = seogo::write::Opts { caller: &who, tool: "node_rename", dry_run: false, confirm, date: None };
        seogo::rename::rename(&fx.ws, &r, &|_, _| Ok(()), &o).unwrap()
    };
    let shown = rename(None);
    let done = rename(Some(shown["confirm"].as_str().unwrap_or_else(|| panic!("{shown}"))));
    let r = one(&fx, id(&v));
    let to = r["preview"]["absolute_path"].as_str().unwrap();
    assert!(to.contains("/videos/0001-mina/thumbs/") && r["preview"]["exists"] == true && r["exists"] == true, "{r} {done}");
    sound(&fx);
}

fn git(fx: &Fx, args: &[&str]) -> String {
    let o = std::process::Command::new("git").current_dir(fx.root()).args(args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

/// What stays out of git stays out with its preview, and a kept video never gets in.
#[test]
fn a_preview_stays_out_of_git_with_its_video() {
    let fx = place();
    fx.write(".gitignore", "/.seogo/local/\n/videos/*/*.mp4\n");
    git(&fx, &["init", "-q", "-b", "main"]);
    put(&fx, "videos/0001-ada/a.mp4", &mp4(5));
    put(&fx, "videos/0001-ada/a.jpg", &thumb(1));
    let v = register(&fx, json!({"kind": "video", "path": "videos/0001-ada/a.mp4", "preview": "{dir}/{stem}.jpg"}));
    assert!(v["git"].as_str().unwrap().contains("a.jpg"), "git would take the picture: {v}");
    put(&fx, "inbox/b.mp4", &mp4(6));
    put(&fx, "inbox/b.jpg", &thumb(2));
    let keep = json!({"kind": "video", "source": "inbox/b.mp4", "preview": "inbox/b.jpg"});
    assert!(not(&fx, keep.clone()).contains("nothing was kept"));
    assert_eq!(files(&fx, "videos/0001-ada"), ["a.jpg", "a.mp4"]);
    fx.write(".gitignore", "/.seogo/local/\n/videos/**\n");
    assert!(register(&fx, keep)["git"].is_null());
}

#[test]
fn keep_this_video() {
    let fx = place();
    let video = mp4(12);
    put(&fx, "inbox/At the sea.MOV", &video);
    put(&fx, "inbox/one.jpg", &thumb(1));
    let args = json!({"kind": "video", "source": "inbox/At the sea.MOV", "preview": "inbox/one.jpg", "text": "Ada runs, then swims", "checked": true, "fields": {"scene": "sea"}});
    let mut dry = args.clone();
    dry["dry_run"] = json!(true);
    let shown = register(&fx, dry);
    assert!(files(&fx, "videos").is_empty() && files(&fx, ".seogo/local/incoming").is_empty());
    let v = register(&fx, args.clone());
    let path = v["path"].as_str().unwrap();
    let hash = seogo::txn::sha256(&video);
    assert!(shown["path"] == path && path.ends_with(&format!("-At-the-sea-{}.mov", &hash[..8])), "{v}");
    assert!(v["metadata"] == "kept" && v["converted"] == false && v["media"]["seconds"] == 12.0 && v["next"].is_null(), "{v}");
    assert_eq!(std::fs::read(fx.root().join(path)).unwrap(), video);
    assert_eq!(std::fs::read(fx.root().join("inbox/At the sea.MOV")).unwrap(), video);
    assert_eq!(v["preview"]["path"], path.replace(".mov", ".preview.webp"));
    assert!(files(&fx, "videos/0001-ada").len() == 2 && files(&fx, ".seogo/local/incoming").is_empty());
    let r = one(&fx, id(&v));
    assert!(r["preview"]["exists"] == true && r["scene"].as_str().or(r["fields"]["scene"].as_str()) == Some("sea") && r["describe"].is_null(), "{r}");
    // again, and what is no video
    assert_eq!(register(&fx, args)["already"]["id"], v["id"]);
    fx.write("inbox/no.mp4", "text");
    assert!(not(&fx, json!({"kind": "video", "source": "inbox/no.mp4"})).contains("no video"));
    assert!(not(&fx, json!({"kind": "video", "source": "inbox/one.jpg", "preview": "inbox/one.jpg"})).contains("preview is for a video"));
    let two = json!({"id": "0001", "kind": "video", "pictures": [{"source": "inbox/one.jpg"}, {"source": "inbox/At the sea.MOV"}]});
    let v = ok(&fx, "resource_register", hr(&fx, two));
    assert!(v["kept"] == 1 && v["pictures"][1]["error"].as_str().unwrap().contains("a call of its own"), "{v}");
    // without a preview it is kept all the same
    put(&fx, "inbox/c.webm", &[&[0x1A, 0x45, 0xDF, 0xA3, 0x87, 0x42, 0x82, 0x84][..], b"webm"].concat());
    let v = register(&fx, json!({"kind": "video", "source": "inbox/c.webm"}));
    assert!(v["path"].as_str().unwrap().ends_with(".webm") && v["next"].as_str().unwrap().contains("preview="), "{v}");
    sound(&fx);
}

/// The video that another PC kept, and one that was deleted here.
#[test]
fn a_video_whose_file_is_not_here() {
    let fx = place();
    put(&fx, "inbox/sea.mp4", &mp4(9));
    let args = || json!({"kind": "video", "source": "inbox/sea.mp4", "text": "The sea"});
    let v = register(&fx, args());
    let path = v["path"].as_str().unwrap();
    let log = lines(&fx).len();
    std::fs::remove_dir_all(fx.root().join(path).parent().unwrap()).unwrap();
    let again = register(&fx, args());
    assert!(again["restored"] == true && again["path"] == path && again["id"] == v["id"], "{again}");
    assert_eq!(std::fs::read(fx.root().join(path)).unwrap(), mp4(9));
    assert_eq!(lines(&fx).len(), log);
    let again = register(&fx, args());
    assert!(again["already"]["id"] == v["id"] && again["restored"].is_null(), "{again}");
    // another file lies there: it stays, and the answer does not call the video kept
    put(&fx, path, &mp4(8));
    let e = not(&fx, args());
    assert!(e.contains("NOT kept") && e.contains("must not be deleted"), "{e}");
    assert_eq!((std::fs::read(fx.root().join(path)).unwrap(), lines(&fx).len()), (mp4(8), log));
    // the way that it names
    put(&fx, "inbox/one.jpg", &thumb(1));
    let new = update(&fx, json!({"id": v["id"], "replace_with": "inbox/sea.mp4", "preview": "inbox/one.jpg"}));
    assert!(new["archived"] == json!([v["id"]]) && new["preview"]["path"].is_string() && new["media"]["seconds"] == 9.0, "{new}");
    assert_eq!(std::fs::read(fx.root().join(new["path"].as_str().unwrap())).unwrap(), mp4(9));
    assert_eq!((std::fs::read(fx.root().join(path)).unwrap(), one(&fx, id(&new))["description"].as_str()), (mp4(8), Some("The sea")));
    assert_eq!(register(&fx, args())["already"]["id"], new["id"]);
}

/// A preview that a call has is used, or the answer says that it is not.
#[test]
fn what_becomes_of_the_preview_of_a_video_that_is_registered() {
    let fx = place();
    put(&fx, "inbox/sea.mp4", &mp4(9));
    put(&fx, "inbox/one.jpg", &thumb(1));
    put(&fx, "inbox/two.jpg", &thumb(2));
    let args = |preview: Option<&str>| {
        let mut v = json!({"kind": "video", "source": "inbox/sea.mp4", "text": "The sea"});
        if let Some(p) = preview {
            v["preview"] = json!(p);
        }
        v
    };
    let v = register(&fx, args(Some("inbox/one.jpg")));
    let (path, preview) = (v["path"].as_str().unwrap(), v["preview"]["path"].as_str().unwrap());
    let small = std::fs::read(fx.root().join(preview)).unwrap();
    let gone = || std::fs::remove_dir_all(fx.root().join("videos")).unwrap();
    // both are missing: the same preview goes back with it
    gone();
    let again = register(&fx, args(Some("inbox/one.jpg")));
    assert!(again["restored"] == true && again["preview"]["path"] == preview && again["preview_note"].is_null(), "{again}");
    assert!(std::fs::read(fx.root().join(preview)).unwrap() == small && files(&fx, ".seogo/local/incoming").is_empty());
    assert_eq!(one(&fx, id(&v))["preview"]["exists"], true);
    // another one, and none
    for (given, says) in
        [(Some("inbox/two.jpg"), "was not used, and the registered one is not on this computer"), (None, "its preview is not on this computer")]
    {
        gone();
        let again = register(&fx, args(given));
        let note = again["preview_note"].as_str().unwrap();
        assert!(again["restored"] == true && note.contains(says) && note.contains("resource_update"), "{again}");
        assert!(!fx.root().join(preview).exists());
    }
    // the video is here
    let again = register(&fx, args(Some("inbox/two.jpg")));
    assert!(again["already"]["id"] == v["id"] && again["preview_note"].as_str().unwrap().contains("was not used"), "{again}");
    update(&fx, json!({"id": v["id"], "preview": "inbox/two.jpg"}));
    assert!(register(&fx, args(None))["preview_note"].is_null());
    // another video in its place, without a preview: said, and what else there is to do too
    put(&fx, "inbox/new.mp4", &mp4(5));
    let new = update(&fx, json!({"id": v["id"], "replace_with": "inbox/new.mp4"}));
    let next = new["next"].as_str().unwrap();
    assert!(new["preview_note"].as_str().unwrap().contains("had a preview") && next.contains("preview=") && next.contains("from before"), "{new}");
    let new = update(&fx, json!({"id": new["id"], "replace_with": "inbox/sea.mp4"}));
    assert!(new["preview_note"].is_null(), "the one before had none: {new}");
    assert!(fx.root().join(path).exists());
    sound(&fx);
}

/// A big copy cannot be purged: said at once, with the way that is left.
#[test]
fn a_big_copy_is_not_purged() {
    let fx = common::fixture();
    let v = {
        let f = std::fs::File::create(fx.root().join("big.bin")).unwrap();
        f.set_len((64 << 20) + 1).unwrap();
        fx.write(
            "seogo.toml",
            &fx.read("seogo.toml").replacen(
                "kinds = [\n",
                "kinds = [\n  { name = \"big\", mode = \"copy\", owner_types = [\"person\"], store = \"big/{_name}/{file}\" },\n",
                1,
            ),
        );
        register(&fx, json!({"kind": "big", "source": "big.bin", "text": "zeros"}))
    };
    let line = lines(&fx).pop().unwrap();
    let (path, args) = (line["path"].as_str().unwrap(), |purge: bool| hr(&fx, json!({"id": id(&v), "reason": "old", "purge": purge})));
    let said = no(&fx, "resource_delete", args(true));
    assert!(said.contains("without purge") && fx.root().join(path).is_file(), "{said}");
    ok(&fx, "resource_delete", args(false));
    assert!(fx.root().join(path).is_file());
}

#[test]
fn a_kind_that_may_get_into_git_keeps_no_video() {
    let fx = fx(", store = \"videos/{_name}/{file}\"");
    put(&fx, "inbox/a.mp4", &mp4(5));
    assert!(not(&fx, json!({"kind": "video", "source": "inbox/a.mp4"})).contains("local_only"));
}

/// The biggest size is one of what is copied, not of what is registered where it lies.
#[test]
fn how_big_a_file_may_be() {
    let fx = place();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[resources]\n", "[resources]\nmax_bytes = 100\n", 1));
    put(&fx, "media/a.mp4", &mp4(5));
    let e = not(&fx, json!({"kind": "video", "source": "media/a.mp4"}));
    assert!(e.contains("max_bytes = 100") && e.contains(&format!("max_bytes = {} or more", mp4(5).len())), "{e}");
    let v = register(&fx, json!({"kind": "video", "path": "media/a.mp4"}));
    assert_eq!(one(&fx, id(&v))["exists"], true);
    let v = ok(&fx, "node_get", json!({"id": id(&v)}));
    assert!(v.to_string().contains("\"hash_ok\":true"), "{v}");
}

/// Killed anywhere, the video is there with its preview and its line, or none of it is.
#[test]
fn ended_at_every_step() {
    let mut seen = (0, 0);
    for step in ["copy_in", "planned", "txn_staged", "txn_move#1", "txn_move#2", "txn_replace", "txn_committed"] {
        let fx = place();
        put(&fx, "inbox/a.mp4", &mp4(5));
        put(&fx, "inbox/a.jpg", &thumb(1));
        let args = hr(&fx, json!({"id": "0001", "kind": "video", "source": "inbox/a.mp4", "preview": "inbox/a.jpg"}));
        let file = fx.dir.path().join("args.json");
        std::fs::write(&file, args.to_string()).unwrap();
        let mut c = command(&fx);
        c.args(["call", "resource_register", "--json", "-"]).stdin(std::fs::File::open(&file).unwrap());
        let died = c.env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
        assert!(!died.status.success(), "{step} is no step: {}", String::from_utf8_lossy(&died.stdout));
        sound(&fx);
        let v = register(&fx, args.clone());
        match v["already"].is_object() {
            true => seen.1 += 1,
            false => seen.0 += 1,
        }
        let there = files(&fx, "videos/0001-ada");
        assert!(there.len() == 2 && there[0].ends_with(".mp4") && there[1].ends_with(".preview.webp"), "{step}: {there:?}");
        assert_eq!(lines(&fx).len(), 1, "{step}");
        // (an hour later: nobody works on them any more)
        let old = std::time::SystemTime::now() - Duration::from_secs(7200);
        for f in files(&fx, ".seogo/local/incoming") {
            std::fs::File::options().write(true).open(fx.root().join(".seogo/local/incoming").join(f)).unwrap().set_modified(old).unwrap();
        }
        register(&fx, args);
        assert!(files(&fx, ".seogo/local/incoming").is_empty(), "{step}");
    }
    assert!(seen.0 > 0 && seen.1 > 0, "{seen:?}");
}

/// The most memory a process ever had, in MB. None: not known on this system.
fn most_memory(pid: u32) -> Option<u64> {
    if cfg!(target_os = "linux") {
        let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        return Some(s.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().trim_end_matches(" kB").parse::<u64>().ok()? >> 10);
    }
    if !cfg!(windows) {
        return None;
    }
    let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-Process -Id {pid}).PeakWorkingSet64")]).output().ok()?;
    Some(String::from_utf8(o.stdout).ok()?.trim().parse::<u64>().ok()? >> 20)
}

/// Before, 200 MB were never copied: they went through the memory, within the time of
/// one write.
#[test]
fn a_big_copy_is_not_in_memory() {
    let fx = place();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[resources]\n", "[resources]\nmax_bytes = 300000000\n", 1));
    for name in ["a.mp4", "b.mp4"] {
        put(&fx, &format!("inbox/{name}"), &mp4(name.len() as u32 + u32::from(name.as_bytes()[0])));
        std::fs::File::options().write(true).open(fx.root().join("inbox").join(name)).unwrap().set_len(200_000_000).unwrap();
    }
    let (s, _) = serve(&fx);
    let v = register(&fx, json!({"kind": "video", "source": "inbox/a.mp4"}));
    assert_eq!(std::fs::metadata(fx.root().join(v["path"].as_str().unwrap())).unwrap().len(), 200_000_000);
    // a kind that copies
    register(&fx, json!({"kind": "file", "source": "inbox/b.mp4"}));
    let line = lines(&fx).pop().unwrap();
    assert!(line["kind"] == "file" && line["_media"]["width"] == 1920, "{line}");
    assert_eq!(std::fs::metadata(fx.root().join(line["path"].as_str().unwrap())).unwrap().len(), 200_000_000);
    if let Some(mb) = most_memory(s.0.id()) {
        assert!((1..150).contains(&mb), "{mb} MB");
    }
}

/// An older seogo writes a line without what it does not know; that of before counts.
#[test]
fn a_line_of_an_older_seogo_takes_nothing_away() {
    let fx = fx("");
    put(&fx, "media/sea.mp4", &mp4(5));
    put(&fx, "media/sea.jpg", &thumb(1));
    let v = register(&fx, json!({"kind": "video", "path": "media/sea.mp4", "preview": "media/sea.jpg"}));
    let id = id(&v);
    let line = json!({"date": "2099-01-01", "recorded": "2099-01-01T00:00:00.000Z", "op": "update", "id": id, "description": "the sea"});
    fx.write("resources.jsonl", &format!("{}{line}\n", fx.read("resources.jsonl")));
    let r = one(&fx, id);
    assert!(r["description"] == "the sea" && r["media"]["seconds"] == 5.0 && r["preview"]["exists"] == true, "{r}");
}
