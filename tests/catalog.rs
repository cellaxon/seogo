//! `resource_list` over a list of files that something else keeps
//! (`[[resources.catalogs]]`): find entries and pick some at random.
mod common;
use seogo::catalog;
use seogo::server::ResourceListReq;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const CATALOG: &str = r#"
[[resources.catalogs]]
name = "photo"
file = "photos/index.json"
items = "people[].photos[]"
owner = "id"
label = "tag"
fields = ["scene", "best"]
names = { scene = "scenes" }

[wiki]
"#;

/// Ada has 90 photos, Bora 9 and Cy 3; every third one is at the cafe.
fn photos() -> common::Fx {
    let fx = common::fixture();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", CATALOG, 1));
    let mut people = Vec::new();
    for (id, tag, n) in [("0001", "Ada", 90), ("0002", "Bora", 9), ("0003", "Cy", 3)] {
        let mut list = Vec::new();
        for i in 0..n {
            let p = format!("photos/{id}/{i}.jpg");
            fx.write(&p, "x");
            // absolute or relative
            let path = if i % 2 == 0 { fx.root().join(&p).to_string_lossy().into_owned() } else { p };
            list.push(json!({"path": path, "scene": if i % 3 == 0 { "cafe" } else { "sea" }, "best": i == 0}));
        }
        people.push(json!({"id": id, "tag": tag, "team": format!("{tag} team"), "photos": list}));
    }
    fx.write("photos/index.json", &json!({"scenes": {"cafe": "Coffee shop", "sea": "Seaside"}, "people": people}).to_string());
    fx
}

fn ask(fx: &common::Fx, mut args: Value) -> Result<Value, String> {
    args["kind"] = json!("photo");
    let r: ResourceListReq = serde_json::from_value(args).unwrap();
    catalog::of(&fx.ws, &r).map(|v| v.expect("a catalog"))
}

fn files(v: &Value) -> Vec<String> {
    v["resources"].as_array().unwrap().iter().map(|r| r["absolute_path"].as_str().unwrap().to_string()).collect()
}

fn count(fx: &common::Fx, args: Value) -> u64 {
    let v = ask(fx, args).unwrap();
    assert_eq!(v["matches"], v["resources"].as_array().unwrap().len());
    v["matches"].as_u64().unwrap()
}

#[test]
fn entries_are_found_by_their_fields() {
    let fx = photos();
    for (args, n) in [
        (json!({}), 102),
        (json!({"id": "0002"}), 9),
        (json!({"id": "Ada Lovelace"}), 90),
        (json!({"where": {"scene": "cafe"}}), 34),
        (json!({"where": {"scene": "Coffee shop"}}), 34),
        (json!({"where": {"not": {"scene": "cafe"}}}), 68),
        (json!({"where": {"best": true}}), 3),
        (json!({"where": {"tag": {"contains": "Bora"}, "scene": "sea"}}), 6),
        (json!({"where": {"path": {"contains": "0003/1"}}}), 1),
        (json!({"id": "0003", "where": {"scene": "cafe"}}), 1),
    ] {
        assert_eq!(count(&fx, args.clone()), n, "{args}");
    }
    let v = ask(&fx, json!({"id": "0003", "where": {"best": true}})).unwrap();
    let r = &v["resources"][0];
    assert_eq!((&r["tag"], &r["id"], &r["scene"], &r["best"], r.get("team")), (&json!("Cy"), &json!("0003"), &json!("cafe"), &json!(true), None));
    assert!(std::path::Path::new(&files(&v)[0]).is_file(), "{v}");
    // a field that is not shown cannot be guessed either, and is not told from one that is not there
    for (field, cond) in [("team", json!({"team": "Ada team"})), ("teem", json!({"any": [{"scene": "sea"}, {"not": {"field": "teem", "exists": true}}]}))] {
        let e = ask(&fx, json!({"where": cond})).unwrap_err();
        assert_eq!(e.replace(field, "?"), ask(&fx, json!({"where": {"nothing": 1}})).unwrap_err().replace("nothing", "?"));
        assert!(e.contains("tag, id, scene, best"), "{e}");
    }
    let v = ask(&fx, json!({"where": {"scene": "forest"}})).unwrap();
    assert!(v["note"].as_str().unwrap().contains("none matches"), "{v}");
    for bad in [
        json!({"id": "nobody"}),
        json!({"status": "all"}),
        json!({"pick": 0}),
        json!({"pick": 21}),
        json!({"pick": 1, "limit": 3}),
        json!({"where": {"scene": {"like": 1}}}),
    ] {
        assert!(ask(&fx, bad.clone()).is_err(), "{bad}");
    }
    let r: ResourceListReq = serde_json::from_value(json!({"kind": "avatars", "pick": 1})).unwrap();
    assert!(catalog::of(&fx.ws, &r).unwrap_err().contains("photo"), "names the kinds and catalogs");
}

#[test]
fn conditions_take_either_way_to_write_a_text() {
    let fx = photos();
    let (one, two) = ("caf\u{e9}", "cafe\u{301}");
    for (list, asked) in [(one, two), (two, one)] {
        let photo = json!({"path": "a.jpg", "scene": list, "best": [list, "x"]});
        fx.write("photos/index.json", &json!({"people": [{"id": "0001", "tag": "Ada", "photos": [photo]}]}).to_string());
        for cond in [
            json!({"scene": asked}),
            json!({"scene": {"in": ["x", asked]}}),
            json!({"scene": {"contains": asked}}),
            json!({"scene": {"matches": format!("^{asked}$")}}),
            json!({"best": asked}),
            json!({"best": {"contains": asked}}),
            json!({"best": {"matches": asked}}),
        ] {
            assert_eq!(count(&fx, json!({"where": cond})), 1, "{cond}");
        }
        assert_eq!(count(&fx, json!({"where": {"scene": {"ne": asked}}})), 0);
    }
}

#[test]
fn owners_take_turns_whatever_they_have() {
    let fx = photos();
    let mut first: BTreeMap<String, usize> = BTreeMap::new();
    for _ in 0..20 {
        let v = ask(&fx, json!({"pick": 3})).unwrap();
        let ids: BTreeSet<&str> = v["resources"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        if v["resources"].as_array().unwrap().len() == 3 && first.values().sum::<usize>() < 3 {
            assert_eq!(ids.len(), 3, "three owners for three files: {v}");
        }
        *first.entry(v["resources"][0]["id"].as_str().unwrap().into()).or_default() += 1;
    }
    let one = ask(&fx, json!({"pick": 20, "id": "0002"})).unwrap();
    assert_eq!(files(&one).iter().collect::<BTreeSet<_>>().len(), 9, "each file once, also when more are asked for: {one}");
    assert!(one["note"].is_string(), "{one}");
}

#[test]
fn picks_do_not_come_again_while_others_match() {
    let fx = photos();
    let mut last: Vec<String> = Vec::new();
    for i in 0..60 {
        let v = files(&ask(&fx, json!({"pick": 1, "id": "0001"})).unwrap());
        assert!(!last.contains(&v[0]), "{i}: {v:?} was picked lately");
        last.extend(v);
    }
    // nine photos: the tenth pick is the oldest one again
    let nine: Vec<String> = (0..12).flat_map(|_| files(&ask(&fx, json!({"pick": 1, "id": "0002"})).unwrap())).collect();
    assert_eq!(nine[..9].iter().collect::<BTreeSet<_>>().len(), 9);
    assert_eq!(nine[9..], nine[..3]);
}

#[test]
fn only_files_on_this_pc_are_picked() {
    let fx = photos();
    let there = fx.root().join("photos/0003/2.jpg");
    for i in 0..2 {
        std::fs::remove_file(fx.root().join(format!("photos/0003/{i}.jpg"))).unwrap();
    }
    let v = ask(&fx, json!({"pick": 3, "id": "0003"})).unwrap();
    assert_eq!((files(&v).len(), files(&v)[0].ends_with("0003/2.jpg")), (1, true), "{v}");
    std::fs::remove_file(there).unwrap();
    let v = ask(&fx, json!({"pick": 3, "id": "0003"})).unwrap();
    assert!(files(&v).is_empty() && v["matches"] == 3 && v["note"].as_str().unwrap().contains("on this computer"), "{v}");
    // a list may not point out of the workspace
    let out = fx.dir.path().join("outside.jpg");
    std::fs::write(&out, "x").unwrap();
    let list = |path: &str| json!({"people": [{"id": "0001", "photos": [{"path": path}]}]}).to_string();
    for path in [out.to_str().unwrap(), "../outside.jpg", "photos/../../outside.jpg"] {
        fx.write("photos/index.json", &list(path));
        assert!(files(&ask(&fx, json!({"pick": 1})).unwrap()).is_empty(), "{path}");
    }
    let v = ask(&fx, json!({})).unwrap();
    assert!(v["resources"][0]["exists"] == false && v["resources"][0].get("absolute_path").is_none(), "not told as if it were here: {v}");
    fx.write("photos/index.json", "{");
    assert!(ask(&fx, json!({})).unwrap_err().contains("photos/index.json"));
}

#[test]
fn a_listed_file_says_whether_it_is_here() {
    let fx = photos();
    std::fs::remove_file(fx.root().join("photos/0003/1.jpg")).unwrap();
    let v = ask(&fx, json!({"id": "0003"})).unwrap();
    let here: Vec<bool> = v["resources"].as_array().unwrap().iter().map(|r| r["exists"].as_bool().unwrap()).collect();
    assert_eq!(here, [true, false, true]);
    // only the page that is shown
    let v = ask(&fx, json!({"offset": 50, "limit": 2})).unwrap();
    let all = v["resources"].as_array().unwrap();
    assert_eq!((all.len(), all.iter().filter(|r| r.is_object()).count(), all[51].is_object()), (102, 2, true));
}

#[test]
fn a_catalog_that_does_not_fit_its_list_is_told() {
    let warnings = |fx: &common::Fx| -> Vec<String> {
        let v = seogo::tools::check(&fx.ws).unwrap();
        v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).filter(|w| w.contains("catalog")).collect()
    };
    let fx = photos();
    assert_eq!(warnings(&fx), Vec::<String>::new());
    let types = seogo::tools::list_types(&fx.ws).unwrap();
    assert_eq!((&types["catalogs"][0]["name"], &types["catalogs"][0]["where"]), (&json!("photo"), &json!(["tag", "id", "scene", "best"])));
    let good = fx.read("seogo.toml");
    for (from, to, says) in [
        ("people[].photos[]", "people[].pictures[]", "no entry at items"),
        ("label = \"tag\"", "path = \"file\"\nlabel = \"tag\"", "the field \"file\""),
        ("\"best\"", "\"bets\"", "the field \"bets\""),
    ] {
        fx.write("seogo.toml", &good.replace(from, to));
        let w = warnings(&fx);
        assert!(w.len() == 1 && w[0].contains(says), "{w:?}");
        if !to.contains("bets") {
            assert_eq!(ask(&fx, json!({})).unwrap()["note"], w[0], "the tool says it too");
        }
    }
    fx.write("seogo.toml", &good);
    std::fs::remove_file(fx.root().join("photos/index.json")).unwrap();
    assert!(warnings(&fx)[0].contains("cannot be read"));
}

#[test]
fn a_changed_list_is_seen_at_once() {
    let fx = photos();
    for i in 1..20 {
        let one: Vec<Value> = (0..i).map(|n| json!({"path": format!("{n}.jpg")})).collect();
        fx.write("photos/index.json", &json!({"people": [{"id": "0001", "photos": one}]}).to_string());
        assert_eq!(count(&fx, json!({})), i);
    }
}

#[test]
fn wrong_catalogs_are_refused() {
    for (from, to) in [
        ("name = \"photo\"", "name = \"avatar\""),
        ("photos/index.json", "../index.json"),
        ("people[].photos[]", "people.photos"),
        ("people[].photos[]", "people[][]"),
        ("label =", "lable ="),
    ] {
        let fx = common::fixture();
        let bad = CATALOG.replace(from, to);
        assert_ne!(bad, CATALOG);
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", &bad, 1));
        assert!(fx.ws.config().is_err(), "{from} -> {to}");
    }
}

#[test]
fn reading_ahead_leaves_out_videos_and_what_is_too_much() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, len: u64| {
        let p = dir.path().join(name);
        std::fs::File::create(&p).unwrap().set_len(len).unwrap();
        p
    };
    let files = [file("a.jpg", 1000), file("b.mp4", 500), file("big.png", catalog::AHEAD), file("c.png", 30), dir.path().join("gone.jpg")];
    assert_eq!(catalog::read_ahead(&files), 1030);
}
