//! Registered files as a list that seogo keeps: one portrait at a time, values
//! with each file, finding and picking, and many files in one write.
mod common;
use common::{Fx, hr};
use seogo::accept::{Gate, within};
use seogo::resources::{self, Change, From, Many};
use seogo::server::ResourceListReq;
use seogo::txn::fault;
use seogo::write::{self, Opts, RegisterArgs};
use seogo::{catalog, tools};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

const KINDS: &str = r#"kinds = [
  { name = "portrait", mode = "copy", store = "{_path}/portrait/{file}", owner_types = ["person"], single = true },
  { name = "photo", mode = "link", owner_types = ["person"], local_only = true, fields = ["scene", "best"], owner_fields = ["name", "team"] },
"#;
const LONG: Duration = Duration::from_secs(60);
const REGISTRY: &str = "resources.jsonl";

fn photos() -> Fx {
    let fx = common::fixture();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", KINDS, 1));
    fx
}

fn o<'a>(c: &'a seogo::perms::Caller, tool: &'a str) -> Opts<'a> {
    Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn portrait(fx: &Fx, owner: &str, source: &str) -> Value {
    let a = RegisterArgs { owner, kind: "portrait", path: None, source: Some(source), description: "" };
    write::resource_register(&fx.ws, &a, &o(&hr(), "resource_register")).unwrap()
}

fn photo(fx: &Fx, owner: &str, path: &str, fields: Value) -> Result<Value, String> {
    let a = RegisterArgs { owner, kind: "photo", path: Some(path), source: None, description: "" };
    write::resource_register_with(&fx.ws, &a, &obj(fields), &o(&hr(), "resource_register"))
}

fn many(fx: &Fx, owner: Option<&str>, from: From, fields: Value, most: Duration, dry_run: bool) -> Result<Value, String> {
    let m = Many { owner, kind: "photo", from, description: "", fields: &obj(fields) };
    resources::register_many(&fx.ws, &m, &Opts { dry_run, ..o(&hr(), "resource_register") }, most)
}

fn folder(fx: &Fx, owner: &str, path: &str) -> Value {
    many(fx, Some(owner), From::Files(path), json!({}), LONG, false).unwrap()
}

fn change(fx: &Fx, ids: &[String], fields: Value, status: Option<&str>) -> Result<Value, String> {
    write::resource_change(&fx.ws, &Change { ids, fields: &obj(fields), status, ..Default::default() }, &o(&hr(), "resource_update"))
}

fn ask(fx: &Fx, args: Value) -> Result<Value, String> {
    let r: ResourceListReq = serde_json::from_value(args).unwrap();
    catalog::of(&fx.ws, &r).map(|v| v.expect("an answer"))
}

/// The active files of a kind: (id, owner, file name).
fn active(fx: &Fx, kind: &str) -> Vec<(String, String, String)> {
    let v = write::resource_list(&fx.ws, None, Some(kind), None).unwrap();
    let s = |r: &Value, k: &str| r[k].as_str().unwrap().to_string();
    v["resources"].as_array().unwrap().iter().map(|r| (s(r, "id"), s(r, "owner"), s(r, "path").rsplit('/').next().unwrap().to_string())).collect()
}

fn names(v: &Value) -> Vec<String> {
    v["resources"].as_array().unwrap().iter().map(|r| r["absolute_path"].as_str().unwrap().rsplit('/').next().unwrap().to_string()).collect()
}

fn why(v: &Value, part: &str) -> u64 {
    let all = v["skipped"].as_array().cloned().unwrap_or_default();
    all.iter().filter(|s| s["why"].as_str().unwrap().contains(part)).map(|s| s["count"].as_u64().unwrap()).sum()
}

// ------------------------------------------------------------------ one at a time

#[test]
fn a_new_portrait_takes_the_place_of_the_one_before() {
    let fx = photos();
    for (dir, text) in [("a", "one"), ("b", "two"), ("c", "three")] {
        fx.write(&format!("inbox/{dir}/face.png"), text);
    }
    let first = portrait(&fx, "0001", "inbox/a/face.png");
    let other = portrait(&fx, "0002", "inbox/c/face.png");
    let lines = fx.read(REGISTRY).lines().count();
    let audit = fx.read(".seogo/local/audit.jsonl").lines().count();
    let second = portrait(&fx, "0001", "inbox/b/face.png");
    assert_eq!(second["archived"], json!([first["id"]]), "{second}");
    // both lines in one write, so nothing can stop in between
    assert_eq!((fx.read(REGISTRY).lines().count(), fx.read(".seogo/local/audit.jsonl").lines().count()), (lines + 2, audit + 1));
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let name = |text: &str| format!("face-{}.png", &seogo::txn::sha256(text.as_bytes())[..8]);
    assert_eq!(active(&fx, "portrait"), [(id(&other), "0002".into(), name("three")), (id(&second), "0001".into(), name("two"))]);
    // the one before is kept, and can be used again
    assert_eq!(fx.read(&format!("people/0001-ada/portrait/{}", name("one"))), "one");
    // the same picture again is that one, not a second copy
    let again = |source| {
        write::resource_register(
            &fx.ws,
            &RegisterArgs { owner: "0001", kind: "portrait", path: None, source: Some(source), description: "" },
            &o(&hr(), "resource_register"),
        )
        .unwrap_err()
    };
    assert!(again("inbox/b/face.png").contains("is the portrait of 0001 already"));
    let e = again("inbox/a/face.png");
    assert!(e.contains(&id(&first)) && e.contains("status = \"active\" brings it back"), "{e}");
    let back = change(&fx, &[id(&first)], json!({}), Some("active")).unwrap();
    assert_eq!(back["archived"], json!([second["id"]]), "{back}");
    assert_eq!(active(&fx, "portrait").iter().map(|a| &a.0).collect::<BTreeSet<_>>(), BTreeSet::from([&id(&other), &id(&first)]));
    assert!(change(&fx, &[id(&first), id(&second)], json!({}), Some("active")).unwrap_err().contains("choose one"));
    assert!(change(&fx, &[id(&first)], json!({}), Some("archived")).unwrap_err().contains("only \"active\""));
}

/// Two PCs each choose a "face.png": two files, and no line speaks of the other's.
#[test]
fn portraits_of_two_pcs_have_files_of_their_own() {
    let (fx, other) = (photos(), photos());
    for (f, text) in [(&fx, "one"), (&other, "two")] {
        f.write("inbox/face.png", text);
        portrait(f, "0001", "inbox/face.png");
    }
    let (a, b) = (active(&fx, "portrait").remove(0), active(&other, "portrait").remove(0));
    assert_ne!(a.2, b.2);
    let file = |name: &str| format!("people/0001-ada/portrait/{name}");
    fx.write(&file(&b.2), &other.read(&file(&b.2)));
    fx.write(REGISTRY, &(fx.read(REGISTRY) + &other.read(REGISTRY)));
    let now = active(&fx, "portrait").remove(0);
    let lost = if now.0 == a.0 { &b } else { &a };
    write::resource_delete(&fx.ws, &lost.0, "x", true, &o(&hr(), "resource_delete")).unwrap();
    assert!(fx.root().join(file(&now.2)).is_file() && !fx.root().join(file(&lost.2)).is_file());
    assert_eq!(active(&fx, "portrait"), [now]);
}

/// A file that another line uses as well (written before names had the hash) is not deleted.
#[test]
fn a_file_of_two_lines_is_not_deleted() {
    let fx = photos();
    fx.write("people/a.png", "a");
    fx.write(REGISTRY, &(reg("r-1", "2026-01-05T10:00:00.000Z", "people/a.png") + &reg("r-2", "2026-01-05T11:00:00.000Z", "people/a.png")));
    let v = write::resource_delete(&fx.ws, "r-1", "x", true, &o(&hr(), "resource_delete")).unwrap();
    assert!(v["note"].as_str().unwrap().contains("r-2 uses it too"), "{v}");
    assert_eq!((fx.read("people/a.png"), active(&fx, "portrait").len()), ("a".into(), 1));
    let v = write::resource_delete(&fx.ws, "r-2", "x", true, &o(&hr(), "resource_delete")).unwrap();
    // r-1 is only archived, so it could still be wanted
    assert!(v["note"].is_string() && fx.root().join("people/a.png").is_file(), "{v}");
}

fn reg(id: &str, at: &str, path: &str) -> String {
    json!({"date": &at[..10], "recorded": at, "op": "register", "id": id, "owner": "0001", "owner_type": "person", "kind": "portrait", "path": path, "sha256": id, "bytes": 1, "mode": "copy"}).to_string() + "\n"
}

/// The clock of the other PC was ahead, or this one was set back: what is
/// chosen now still counts, here and on every PC.
#[test]
fn a_choice_counts_when_the_clock_is_behind() {
    let fx = photos();
    let (ten, later) = ("2099-01-01T10:00:00.000Z", "2099-01-01T10:05:00.000Z");
    let gone = json!({"date": "2099-01-01", "recorded": later, "op": "archive", "id": "r-1", "reason": "x"});
    fx.write(REGISTRY, &(reg("r-1", ten, "people/1.png") + &reg("r-2", later, "people/2.png") + &format!("{gone}\n")));
    let now = || active(&fx, "portrait").into_iter().map(|a| a.0).collect::<Vec<_>>();
    assert_eq!(now(), ["r-2"]);
    let v = change(&fx, &["r-1".into()], json!({}), Some("active")).unwrap();
    assert_eq!((now(), &v["archived"]), (vec!["r-1".to_string()], &json!(["r-2"])), "{v}");
    assert!(v["note"].as_str().unwrap().contains("not on this computer"), "{v}");
    // the same on a PC that got the lines in another order
    let mut lines: Vec<String> = fx.read(REGISTRY).lines().map(String::from).collect();
    lines.reverse();
    fx.write(REGISTRY, &(lines.join("\n") + "\n"));
    assert_eq!(now(), ["r-1"]);
    fx.write("inbox/face.png", "new");
    let id = portrait(&fx, "0001", "inbox/face.png")["id"].as_str().unwrap().to_string();
    assert_eq!(now(), [id.as_str()]);
    write::resource_delete(&fx.ws, &id, "x", false, &o(&hr(), "resource_delete")).unwrap();
    assert!(now().is_empty(), "{:?}", now());
}

/// One photo with a time far ahead does not take the others there.
#[test]
fn a_time_far_ahead_stays_with_its_file() {
    let fx = photos();
    let photo = |id: &str, at: &str| reg(id, at, &format!("media/{id}.png")).replace("portrait", "photo");
    fx.write(REGISTRY, &(photo("r-1", "2099-01-01T10:00:00.000Z") + &photo("r-2", "2026-01-05T10:00:00.000Z")));
    change(&fx, &["r-1".into(), "r-2".into()], json!({"scene": "sea"}), None).unwrap();
    let last: Vec<Value> = fx.read(REGISTRY).lines().skip(2).map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!((&last[0]["id"], &last[0]["recorded"]), (&json!("r-1"), &json!("2099-01-01T10:00:00.001Z")), "{last:?}");
    assert!(last[1]["id"] == "r-2" && last[1]["recorded"].as_str().unwrap() < "2099" && last[1]["date"].as_str().unwrap() < "2099", "{last:?}");
}

/// A value of a list is not left out because the server did not bring the new
/// settings into its snapshot yet: other rooms keep it from being idle.
#[test]
fn a_list_right_after_the_settings_changed_keeps_its_values() {
    use seogo::idle::{Scheduler, Settings};
    let fx = photos();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen(r#"fields = ["scene", "best"], "#, "", 1));
    fx.write("media/1.png", "one");
    fx.write("list.json", r#"{"photos":[{"path":"media/1.png","scene":"cafe"}]}"#);
    let ws = std::sync::Arc::new(seogo::store::Workspace::open(fx.root(), None).unwrap());
    let never = Duration::from_secs(3600);
    assert!(ws.set_scheduler(Scheduler::new(Settings { quiet: never, max_delay: never, full_check: never, watch: true })));
    assert!(seogo::watch::start(&ws, None).active());
    ws.snapshot().unwrap();
    let new = fx.read("seogo.toml").replacen("local_only = true, ", r#"local_only = true, fields = ["scene"], "#, 1);
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"list.json\"\nitems = \"photos[]\"\nfields = [\"scene\"]\n\n[wiki]\n";
    fx.write("seogo.toml", &new.replacen("\n[wiki]\n", catalog, 1));
    let m = Many { owner: Some("0001"), kind: "photo", from: From::Catalog("old"), description: "", fields: &Map::new() };
    let v = resources::register_many(&ws, &m, &o(&hr(), "resource_register"), LONG).unwrap();
    assert_eq!(v["registered"], 1, "{v}");
    assert!(fx.read(REGISTRY).contains(r#""scene": "cafe""#), "{}", fx.read(REGISTRY));
}

/// A list may write the names in other capitals than the disk: the write is
/// still what its preview showed.
#[cfg(windows)]
#[test]
fn a_list_with_other_capitals_is_written_as_it_was_shown() {
    let fx = photos();
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"list.json\"\nitems = \"photos[]\"\n\n[wiki]\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", catalog, 1));
    for i in 0..4 {
        fx.write(&format!("media/{i}.png"), &i.to_string());
    }
    fx.write("list.json", &json!({"photos": (0..4).map(|i| json!({"path": format!("MEDIA/{i}.PNG")})).collect::<Vec<_>>()}).to_string());
    for left in (0..4).rev() {
        let run = |dry_run| served(|| many(&fx, Some("0001"), From::Catalog("old"), json!({}), Duration::ZERO, dry_run).unwrap());
        let shown = run(true);
        let v = run(false);
        assert_eq!((&v["registered"], &v["left"], &v["first"]), (&json!(1), &json!(left), &shown["first"]), "{v}");
    }
}

/// One that lost in a merge does not come back when the one after it goes.
#[test]
fn a_portrait_that_lost_does_not_come_back() {
    let fx = photos();
    let two = reg("r-2", "2026-01-05T10:00:00.000Z", "people/2.png") + &reg("r-3", "2026-01-05T11:00:00.000Z", "people/3.png");
    fx.write(REGISTRY, &two);
    fx.write("inbox/face.png", "new");
    let v = portrait(&fx, "0001", "inbox/face.png");
    let mut before: Vec<&str> = v["archived"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    before.sort();
    assert_eq!(before, ["r-2", "r-3"], "{v}");
    assert!(!tools::check(&fx.ws).unwrap()["warnings"].to_string().contains("counts as archived"));
    write::resource_delete(&fx.ws, v["id"].as_str().unwrap(), "x", false, &o(&hr(), "resource_delete")).unwrap();
    assert!(active(&fx, "portrait").is_empty());
    // nor without a new one
    fx.write(REGISTRY, &two);
    write::resource_delete(&fx.ws, "r-3", "x", false, &o(&hr(), "resource_delete")).unwrap();
    assert!(active(&fx, "portrait").is_empty());
}

fn permutations(lines: &[String]) -> Vec<Vec<String>> {
    if lines.is_empty() {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for i in 0..lines.len() {
        let mut rest = lines.to_vec();
        let x = rest.remove(i);
        out.extend(permutations(&rest).into_iter().map(|mut p| {
            p.insert(0, x.clone());
            p
        }));
    }
    out
}

/// Two PCs chose a portrait each and the lines were merged: every PC has the
/// same one, wherever git put the lines and whatever the clocks said.
#[test]
fn after_a_merge_every_pc_has_the_same_portrait() {
    let reg = |id: &str, at: &str| {
        json!({"date": "2026-01-05", "recorded": at, "op": "register", "id": id, "owner": "0001", "owner_type": "person", "kind": "portrait", "path": format!("people/{id}.png"), "sha256": "x", "bytes": 1, "mode": "copy"}).to_string()
    };
    let archive = |id: &str, at: &str| json!({"date": "2026-01-05", "recorded": at, "op": "archive", "id": id, "reason": "x"}).to_string();
    let again = |id: &str, at: &str| json!({"date": "2026-01-05", "recorded": at, "op": "update", "id": id, "status": "active", "reason": null}).to_string();
    let cases = [
        // the one chosen later
        (vec![reg("r-1", "T10"), reg("r-3", "T11"), archive("r-1", "T11"), reg("r-2", "T12"), archive("r-1", "T12")], "r-2"),
        // at the same time: the greater id
        (vec![reg("r-1", "T10"), reg("r-3", "T11"), archive("r-1", "T11"), reg("r-2", "T11"), archive("r-1", "T11")], "r-3"),
        // the clock of the other PC was behind: archived "before" it was registered
        (vec![reg("r-1", "T10"), reg("r-2", "T09"), archive("r-1", "T09")], "r-2"),
        // the first one was chosen again
        (vec![reg("r-1", "T10"), reg("r-2", "T11"), archive("r-1", "T11"), again("r-1", "T12"), archive("r-2", "T12")], "r-1"),
        // while the other PC chose a third one
        (vec![reg("r-1", "T10"), reg("r-2", "T11"), archive("r-1", "T11"), again("r-1", "T12"), archive("r-2", "T12"), reg("r-3", "T13")], "r-3"),
    ];
    let fx = photos();
    for (lines, chosen) in cases {
        for p in permutations(&lines) {
            fx.write(REGISTRY, &(p.join("\n") + "\n"));
            // as another PC reads it
            let v = write::resource_list(&seogo::store::Workspace::open(fx.root(), None).unwrap(), None, Some("portrait"), None).unwrap();
            let a: Vec<&str> = v["resources"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
            assert_eq!(a, [chosen], "{p:#?}");
        }
    }
}

#[test]
fn check_names_a_portrait_that_only_counts_as_archived() {
    let fx = photos();
    let two = |id: &str| {
        json!({"date": "2026-01-05", "recorded": id, "op": "register", "id": id, "owner": "0001", "owner_type": "person", "kind": "portrait", "path": format!("people/{id}.png"), "mode": "copy"}).to_string()
    };
    fx.write(REGISTRY, &format!("{}\n{}\n", two("r-1"), two("r-2")));
    let warned = || {
        let v = tools::check(&fx.ws).unwrap();
        assert_eq!(v["errors"], json!([]), "{v}");
        v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("r-1 (portrait; r-2 was chosen later)"))
    };
    assert!(warned());
    write::resource_delete(&fx.ws, "r-1", "settled", false, &o(&hr(), "resource_delete")).unwrap();
    assert!(!warned());
    assert_eq!(active(&fx, "portrait").len(), 1);
}

// ------------------------------------------------------------------ values, finding, picking

#[test]
fn values_are_kept_and_found() {
    let fx = photos();
    for i in 0..4 {
        fx.write(&format!("media/{i}.png"), &i.to_string());
    }
    let e = photo(&fx, "0001", "media/0.png", json!({"scnee": "cafe"})).unwrap_err();
    assert!(e.contains("no field \"scnee\"") && e.contains("scene, best"), "{e}");
    assert!(photo(&fx, "0001", "media/0.png", json!({"scene": {"a": 1}})).unwrap_err().contains("give a text"));
    photo(&fx, "0001", "media/0.png", json!({"scene": "cafe", "best": true})).unwrap();
    photo(&fx, "0001", "media/1.png", json!({"scene": ["sea", "night"]})).unwrap();
    photo(&fx, "0002", "media/2.png", json!({"scene": "sea"})).unwrap();
    photo(&fx, "0002", "media/3.png", json!({})).unwrap();
    for (cond, want) in [
        (json!({"where": {"scene": "sea"}}), vec!["1.png", "2.png"]),
        (json!({"where": {"scene": "sea"}, "id": "0002"}), vec!["2.png"]),
        (json!({"where": {"best": true}}), vec!["0.png"]),
        (json!({"where": {"team": "01", "scene": "cafe"}}), vec!["0.png"]),
        (json!({"where": {"field": "scene", "exists": false}}), vec!["3.png"]),
    ] {
        let mut args = cond.clone();
        args["kind"] = json!("photo");
        assert_eq!(names(&ask(&fx, args).unwrap()), want, "{cond}");
    }
    let v = ask(&fx, json!({"kind": "photo", "where": {"best": true}})).unwrap();
    let r = &v["resources"][0];
    assert_eq!((&r["owner"], &r["name"], &r["scene"], &r["exists"]), (&json!("0001"), &json!("Ada Lovelace"), &json!("cafe"), &json!(true)));
    assert!(r["id"].as_str().unwrap().starts_with("r-") && r.get("sha256").is_none(), "{r}");
    // many at once, in one write
    let ids: Vec<String> = active(&fx, "photo").into_iter().map(|a| a.0).collect();
    let audit = fx.read(".seogo/local/audit.jsonl").lines().count();
    change(&fx, &ids[1..], json!({"scene": "park"}), None).unwrap();
    assert_eq!(fx.read(".seogo/local/audit.jsonl").lines().count(), audit + 1);
    assert_eq!(names(&ask(&fx, json!({"kind": "photo", "where": {"scene": "park"}})).unwrap()), ["1.png", "2.png", "3.png"]);
    assert!(change(&fx, &ids, json!({"mood": "x"}), None).unwrap_err().contains("no field"));
    // an archived one is found only when it is asked for
    write::resource_delete(&fx.ws, &ids[0], "old", false, &o(&hr(), "resource_delete")).unwrap();
    assert_eq!(ask(&fx, json!({"kind": "photo", "where": {"best": true}})).unwrap()["matches"], 0);
    assert_eq!(ask(&fx, json!({"kind": "photo", "where": {"best": true}, "status": "archived"})).unwrap()["matches"], 1);
}

#[test]
fn an_empty_answer_names_values_that_exist() {
    let fx = photos();
    let mut lines = String::new();
    for i in 0..60 {
        let scene = if i < 30 { "cafe".into() } else { format!("scene {i} {}", "x".repeat(200)) };
        let ev = json!({"date": "2026-01-05", "recorded": i.to_string(), "op": "register", "id": format!("r-{i}"), "owner": "0001", "owner_type": "person", "kind": "photo", "path": format!("media/{i}.png"), "scene": scene});
        lines += &format!("{ev}\n");
    }
    fx.write(REGISTRY, &lines);
    let v = ask(&fx, json!({"kind": "photo", "where": {"scene": "Coffee"}})).unwrap();
    let used = v["values"]["scene"].as_array().unwrap();
    assert_eq!((v["matches"].as_u64(), &used[0], used.len(), &used[20]), (Some(0), &json!("cafe"), 21, &json!("... and 11 more")), "{v}");
    assert!(v.to_string().len() < 2500, "{}", v.to_string().len());
    // nothing registered: nothing to name
    let v = ask(&fx, json!({"kind": "photo", "id": "0002", "where": {"scene": "cafe"}})).unwrap();
    assert!(v.get("values").is_none() && v["note"].as_str().unwrap().contains("no photo is registered"), "{v}");
    let e = ask(&fx, json!({"kind": "photo", "where": {"sha256": "x"}})).unwrap_err();
    assert!(e.contains("path, owner, id") || e.contains("it takes owner, id"), "{e}");
    assert!(ask(&fx, json!({"where": {"scene": "x"}})).unwrap_err().contains("portrait, photo, avatar, file"));
}

#[test]
fn picks_take_turns_and_only_what_is_here() {
    let fx = photos();
    for i in 0..30 {
        fx.write(&format!("media/ada/{i}.png"), &format!("a{i}"));
    }
    fx.write("media/bora/0.png", "b");
    folder(&fx, "0001", "media/ada");
    folder(&fx, "0002", "media/bora");
    let v = ask(&fx, json!({"kind": "photo", "pick": 2})).unwrap();
    let owners: BTreeSet<&str> = v["resources"].as_array().unwrap().iter().map(|r| r["owner"].as_str().unwrap()).collect();
    assert_eq!(owners.len(), 2, "one of each before two of one: {v}");
    let mut seen = BTreeSet::new();
    for _ in 0..29 {
        seen.extend(names(&ask(&fx, json!({"kind": "photo", "id": "0001", "pick": 1})).unwrap()));
    }
    assert_eq!(seen.len(), 29, "none twice while others are left");
    std::fs::remove_dir_all(fx.root().join("media/ada")).unwrap();
    assert_eq!(names(&ask(&fx, json!({"kind": "photo", "pick": 5})).unwrap()), ["0.png"]);
    // of somebody who left only when that person is asked for
    let leave = json!({"date": "2026-02-01", "op": "leave", "id": "0002", "reason": "x"});
    fx.write("people.jsonl", &format!("{}\n{leave}\n", fx.read("people.jsonl").trim_end()));
    assert_eq!(ask(&fx, json!({"kind": "photo", "pick": 5, "where": {"path": "bora"}})).unwrap()["matches"], 0);
    assert_eq!(names(&ask(&fx, json!({"kind": "photo", "id": "0002", "pick": 5})).unwrap()), ["0.png"]);
    assert_eq!(active(&fx, "photo").len(), 31);
}

/// A person with thousands of photos has a short record.
#[test]
fn a_node_says_how_many_files_it_has() {
    let fx = photos();
    let ev = |i: usize| json!({"date": "2026-01-05", "recorded": i.to_string(), "op": "register", "id": format!("r-{i}"), "owner": "0001", "owner_type": "person", "kind": "photo", "path": format!("media/{i}.png")});
    fx.write(REGISTRY, &(0..3000).map(|i| format!("{}\n", ev(i))).collect::<String>());
    write::resource_delete(&fx.ws, "r-0", "old", false, &o(&hr(), "resource_delete")).unwrap();
    let v = tools::get(&fx.ws, "0001", None, &[], &[]).unwrap();
    assert_eq!(v["resources"]["count"], json!({"photo": 2999}), "{v}");
    assert!(v["resources"]["hint"].as_str().unwrap().contains("resource_list with id=\"0001\""));
    assert!(v["relations"].get("<-resource_of").is_none() && v.to_string().len() < 5000, "{}", v.to_string().len());
    assert!(tools::get(&fx.ws, "0002", None, &[], &[]).unwrap().get("resources").is_none());
    // the resource itself still names its owner
    assert_eq!(tools::get(&fx.ws, "r-1", None, &[], &[]).unwrap()["relations"]["resource_of"], json!(["person:0001"]));
}

// ------------------------------------------------------------------ many at once

#[test]
fn a_folder_is_registered_in_one_write() {
    let fx = photos();
    for (p, t) in [
        ("ada/1.png", "1"),
        ("ada/sub/2.PNG", "2"),
        ("ada/copy-of-1.png", "1"),
        ("ada/old.png", "old"),
        ("ada/there.png", "there"),
        ("ada/index.json", "{}"),
        ("ada/.hidden.png", "h"),
        ("ada/.thumbs/3.png", "3"),
    ] {
        fx.write(&format!("media/{p}"), t);
    }
    photo(&fx, "0001", "media/ada/there.png", json!({})).unwrap();
    let old = photo(&fx, "0001", "media/ada/old.png", json!({})).unwrap()["id"].as_str().unwrap().to_string();
    write::resource_delete(&fx.ws, &old, "not good", false, &o(&hr(), "resource_delete")).unwrap();
    let (before, audit) = (fx.read(REGISTRY), fx.read(".seogo/local/audit.jsonl").lines().count());
    let dry = many(&fx, Some("0001"), From::Files("media/ada"), json!({"scene": "cafe"}), LONG, true).unwrap();
    assert_eq!((&dry["would_register"], &dry["dry_run"], fx.read(REGISTRY)), (&json!(2), &json!(true), before), "{dry}");
    let v = many(&fx, Some("0001"), From::Files("media/ada"), json!({"scene": "cafe"}), LONG, false).unwrap();
    assert_eq!((&v["registered"], &v["left"], &v["first"]), (&json!(2), &json!(0), &json!(["media/ada/1.png", "media/ada/sub/2.PNG"])), "{v}");
    assert_eq!((why(&v, "same content"), why(&v, "archived before"), why(&v, "already registered")), (1, 1, 1), "{v}");
    assert_eq!(fx.read(".seogo/local/audit.jsonl").lines().count(), audit + 1);
    assert_eq!(ask(&fx, json!({"kind": "photo", "where": {"scene": "cafe"}})).unwrap()["matches"], 2);
    // again: nothing is left to do, and nothing is written
    let n = fx.read(REGISTRY);
    let v = folder(&fx, "0001", "media/ada/");
    assert_eq!((&v["registered"], fx.read(REGISTRY)), (&json!(0), n), "{v}");
    // a pattern means pictures, unless it says something else
    let v = many(&fx, Some("0002"), From::Files("media/ada/*de*"), json!({}), LONG, false).unwrap();
    assert_eq!(v["registered"], 0, "{v}");
    let v = many(&fx, Some("0002"), From::Files("media/*/index.*"), json!({}), LONG, false).unwrap();
    assert_eq!(v["first"], json!(["media/ada/index.json"]), "{v}");
}

#[test]
fn closed_places_stay_closed() {
    let fx = photos();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[write]\n", "[write]\nprotected = [\"media/closed\"]\n", 1));
    fx.write("media/closed/1.png", "1");
    fx.write("media/open/2.png", "2");
    for bad in ["../x", ".git", ".seogo", "media/closed", "media/closed/*", "media/none"] {
        assert!(many(&fx, Some("0001"), From::Files(bad), json!({}), LONG, false).is_err(), "{bad}");
    }
    let v = folder(&fx, "0001", "media");
    assert_eq!(v["first"], json!(["media/open/2.png"]), "{v}");
    let none = Map::new();
    let m = |kind| Many { owner: Some("0001"), kind, from: From::Files("media/open"), description: "", fields: &none };
    for kind in ["portrait", "file"] {
        assert!(resources::register_many(&fx.ws, &m(kind), &o(&hr(), "resource_register"), LONG).is_err(), "{kind}");
    }
}

#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    let fx = photos();
    let outside = fx.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("1.png"), "1").unwrap();
    fx.write("media/2.png", "2");
    std::os::unix::fs::symlink(&outside, fx.root().join("media/link")).unwrap();
    std::os::unix::fs::symlink(outside.join("1.png"), fx.root().join("media/3.png")).unwrap();
    assert_eq!(folder(&fx, "0001", "media")["first"], json!(["media/2.png"]));
    assert!(many(&fx, Some("0001"), From::Files("media/link"), json!({}), LONG, false).is_err());
}

/// A call stops at its time or number, writes what it has, and the same call
/// goes on. Files that are there already do not keep it from getting on.
#[test]
fn the_same_call_goes_on() {
    let fx = photos();
    for i in 0..5 {
        fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
        fx.write(&format!("media/0-copy-{i}.png"), "photo 0");
    }
    folder(&fx, "0001", "media/0.p*");
    let mut left = 9;
    let mut done = 0;
    while left > 0 {
        let v = served(|| many(&fx, Some("0001"), From::Files("media"), json!({}), Duration::ZERO, false).unwrap());
        // each call reads one
        assert_eq!(v["left"], left - 1, "{v}");
        assert_eq!(v["next"].as_str().is_some_and(|n| n.contains("same call")), left > 1, "{v}");
        done += v["registered"].as_u64().unwrap();
        left -= 1;
    }
    assert_eq!(done, 4);
    let v = folder(&fx, "0001", "media");
    assert_eq!((&v["registered"], &v["left"], why(&v, "same content")), (&json!(0), &json!(0), 5), "{v}");
    // the number has a limit too
    for i in 0..resources::MOST + 3 {
        fx.write(&format!("lots/{i}.png"), &format!("lots {i}"));
    }
    let v = folder(&fx, "0001", "lots");
    assert_eq!((&v["registered"], &v["left"]), (&json!(resources::MOST), &json!(3)));
    assert_eq!(folder(&fx, "0001", "lots")["registered"], 3);
}

/// As a server runs it: the time to read has a limit.
fn served<T>(f: impl FnOnce() -> T) -> T {
    within(Gate::new(Duration::from_secs(30)), f)
}

/// What a preview showed is what the write after it does, also when the time
/// was not enough for all of them; and one approval is enough for it.
#[test]
fn a_write_is_what_its_preview_showed() {
    let fx = photos();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("confirm = [", "confirm = [\"resource_register\", ", 1));
    for i in 0..4 {
        fx.write(&format!("media/{i}.png"), &format!("photo {i}"));
    }
    let c = hr();
    let run = |code: Option<&str>| {
        let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("media"), description: "", fields: &Map::new() };
        served(|| resources::register_many(&fx.ws, &m, &Opts { confirm: code, ..o(&c, "resource_register") }, Duration::ZERO).unwrap())
    };
    for left in (0..4).rev() {
        let v = run(None);
        assert_eq!((&v["would_register"], &v["left"]), (&json!(1), &json!(left)), "{v}");
        assert_eq!(run(None)["confirm"], v["confirm"]);
        let code = v["confirm"].as_str().unwrap();
        seogo::approval::approve(fx.root(), code).unwrap();
        let done = run(Some(code));
        assert_eq!((&done["registered"], &done["left"], &done["first"]), (&json!(1), &json!(left), &v["first"]), "{done}");
    }
    // on the command line nobody waits: no limit
    for i in 0..4 {
        fx.write(&format!("more/{i}.png"), &format!("more {i}"));
    }
    let v = many(&fx, Some("0001"), From::Files("more"), json!({}), Duration::ZERO, true).unwrap();
    assert_eq!((&v["would_register"], &v["left"]), (&json!(4), &json!(0)), "{v}");
}

/// One file has one path in the registry, however a list or a call writes it.
#[test]
fn a_path_has_one_form() {
    let fx = photos();
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"media/index.json\"\nitems = \"photos[]\"\n\n[wiki]\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", catalog, 1));
    for i in 1..4 {
        fx.write(&format!("media/{i}.png"), &i.to_string());
    }
    let list = |paths: &[&str]| fx.write("media/index.json", &json!({"photos": paths.iter().map(|p| json!({"path": p})).collect::<Vec<_>>()}).to_string());
    list(&["media//1.png", "media/./2.png", "media/1.png", "./media/3.png/"]);
    let v = many(&fx, Some("0001"), From::Catalog("old"), json!({}), LONG, false).unwrap();
    assert_eq!((&v["registered"], &v["first"]), (&json!(3), &json!(["media/1.png", "media/2.png", "media/3.png"])), "{v}");
    // for another owner it is still the same file
    list(&["media//1.png", "media/2.png"]);
    let v = many(&fx, Some("0002"), From::Catalog("old"), json!({}), LONG, false).unwrap();
    assert_eq!((&v["registered"], why(&v, "already registered")), (&json!(0), 2), "{v}");
    assert!(photo(&fx, "0002", "media//3.png", json!({})).unwrap_err().contains("already registered"));
    fx.write("media/4.png", "4");
    photo(&fx, "0002", "./media//4.png", json!({})).unwrap();
    assert!(fx.read(REGISTRY).contains("\"media/4.png\""));
    // where the file system takes any case, the name on the disk counts
    if cfg!(windows) {
        let id = active(&fx, "photo").into_iter().find(|a| a.2 == "1.png").unwrap().0;
        write::resource_delete(&fx.ws, &id, "bad", false, &o(&hr(), "resource_delete")).unwrap();
        fx.write("media/5.png", "5");
        let v = folder(&fx, "0001", "MEDIA");
        assert_eq!((&v["first"], why(&v, "archived before")), (&json!(["media/5.png"]), 1), "{v}");
        list(&["MEDIA/1.PNG", "Media/2.png"]);
        let v = many(&fx, Some("0001"), From::Catalog("old"), json!({}), LONG, false).unwrap();
        assert_eq!((why(&v, "archived before"), why(&v, "already registered")), (1, 1), "{v}");
        fx.write("media/6.png", "6");
        photo(&fx, "0001", "MEDIA/6.PNG", json!({})).unwrap();
        assert!(!fx.read(REGISTRY).contains("MEDIA"));
    }
}

/// Files that another program holds have one reason together.
#[cfg(windows)]
#[test]
fn reasons_are_counted_and_not_listed() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = photos();
    let hold = |i: usize| {
        fx.write(&format!("media/{i}.png"), "x");
        std::fs::OpenOptions::new().read(true).share_mode(0).open(fx.root().join(format!("media/{i}.png"))).unwrap()
    };
    let _held: Vec<std::fs::File> = (0..40).map(hold).collect();
    let v = folder(&fx, "0001", "media");
    assert_eq!((v["skipped"].as_array().unwrap().len(), &v["skipped"][0]["count"]), (1, &json!(40)), "{v}");
}

/// Reading takes longer than a write may wait, holds no lock, and is not part
/// of that time.
#[test]
fn reading_holds_up_no_other_write() {
    let fx = photos();
    fx.write("media/1.png", "1");
    let root = fx.root().to_path_buf();
    fault::on("read_many", move || {
        drop(seogo::txn::write_lock(&root).unwrap());
        std::thread::sleep(Duration::from_millis(1500));
    });
    let v = within(Gate::new(Duration::from_secs(1)), || many(&fx, Some("0001"), From::Files("media"), json!({}), LONG, false)).unwrap();
    assert_eq!(v["registered"], 1, "{v}");
}

/// What happens to the files between reading and writing is seen.
#[test]
fn a_file_that_changed_meanwhile_is_left_out() {
    let fx = photos();
    for i in 1..4 {
        fx.write(&format!("media/{i}.png"), &i.to_string());
    }
    let (root, ws) = (fx.root().to_path_buf(), seogo::store::Workspace::open(fx.root(), None).unwrap());
    // the first file of the write itself is the registry
    fault::on("read_once", move || {
        std::fs::write(root.join("media/1.png"), "another picture").unwrap();
        // on its own thread: another program
        std::thread::spawn(move || {
            let c = hr();
            let a = RegisterArgs { owner: "0002", kind: "photo", path: Some("media/2.png"), source: None, description: "" };
            write::resource_register(&ws, &a, &o(&c, "resource_register")).unwrap();
        })
        .join()
        .unwrap();
    });
    let v = folder(&fx, "0001", "media");
    assert_eq!((&v["registered"], &v["first"]), (&json!(1), &json!(["media/3.png"])), "{v}");
    assert_eq!((why(&v, "changed while"), why(&v, "already registered")), (1, 1), "{v}");
    assert_eq!(active(&fx, "photo").len(), 2);
}

#[test]
fn a_list_of_something_else_is_taken_over() {
    let fx = photos();
    let catalog = "\n[[resources.catalogs]]\nname = \"old\"\nfile = \"media/index.json\"\nitems = \"people[].photos[]\"\nowner = \"id\"\nfields = [\"scene\", \"size\"]\n\n[wiki]\n";
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("\n[wiki]\n", catalog, 1));
    for i in 1..5 {
        fx.write(&format!("media/{i}.png"), &i.to_string());
    }
    let abs = fx.root().join("media/2.png").to_string_lossy().into_owned();
    let outside = fx.dir.path().join("x.png").to_string_lossy().into_owned();
    let list = json!({"people": [
        {"id": "0001", "photos": [{"path": "media/1.png", "scene": "cafe", "size": 3}, {"path": abs, "scene": "sea", "best": true}, {"path": outside, "scene": "sea"}]},
        {"id": "0002", "photos": [{"path": "media/3.png", "scene": "sea"}, {"path": "media/gone.png"}]},
        {"id": "9999", "photos": [{"path": "media/4.png"}]},
    ]})
    .to_string();
    fx.write("media/index.json", &list);
    // only one person
    let v = many(&fx, Some("0002"), From::Catalog("old"), json!({}), LONG, true).unwrap();
    assert_eq!(v["first"], json!(["media/3.png"]), "{v}");
    let v = many(&fx, None, From::Catalog("old"), json!({}), LONG, false).unwrap();
    assert_eq!((&v["registered"], &v["first"]), (&json!(3), &json!(["media/1.png", "media/2.png", "media/3.png"])), "{v}");
    assert_eq!((why(&v, "outside the workspace"), why(&v, "not on this computer"), why(&v, "its owner is not")), (1, 1, 1), "{v}");
    let v = ask(&fx, json!({"kind": "photo", "where": {"scene": "sea"}})).unwrap();
    assert_eq!(
        (names(&v), &v["resources"][0]["best"], &v["resources"][1]["owner"]),
        (vec!["2.png".into(), "3.png".into()], &json!(true), &json!("0002")),
        "{v}"
    );
    // the list and its files stay as they are
    assert_eq!((fx.read("media/index.json"), fx.read("media/1.png")), (list, "1".into()));
    let e = many(&fx, None, From::Catalog("older"), json!({}), LONG, false).unwrap_err();
    assert!(e.contains("no catalog \"older\"") && e.contains("there are: old"), "{e}");
}

/// The code of a preview holds for the same files, and not for others.
#[test]
fn many_can_need_an_approval() {
    let fx = photos();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("confirm = [", "confirm = [\"resource_register\", ", 1));
    fx.write("media/1.png", "1");
    let c = hr();
    let run = |code: Option<&str>| {
        let m = Many { owner: Some("0001"), kind: "photo", from: From::Files("media"), description: "", fields: &Map::new() };
        resources::register_many(&fx.ws, &m, &Opts { confirm: code, ..o(&c, "resource_register") }, LONG).unwrap()
    };
    let v = run(None);
    assert!(v["confirmation_required"].is_string() && v["would_register"] == 1, "{v}");
    let code = v["confirm"].as_str().unwrap().to_string();
    seogo::approval::approve(fx.root(), &code).unwrap();
    fx.write("media/2.png", "2");
    assert!(run(Some(&code))["confirmation_required"].is_string());
    std::fs::remove_file(fx.root().join("media/2.png")).unwrap();
    assert_eq!(run(Some(&code))["registered"], 1);
}

// ------------------------------------------------------------------ settings

#[test]
fn settings_that_cannot_work_are_refused() {
    let open = |kind: &str| {
        let fx = common::fixture();
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", &format!("kinds = [\n  {{ name = \"photo\", {kind} }},\n"), 1));
        seogo::store::Workspace::open(fx.root(), None).and_then(|w| w.snapshot().map(|_| ())).err().unwrap_or_default()
    };
    assert_eq!(open("fields = [\"scene\"]"), "");
    for bad in ["fields = [\"path\"]", "fields = [\"_x\"]", "owner_fields = [\"status\"]", "fields = [\"a\"], owner_fields = [\"a\"]"] {
        assert!(open(bad).contains("resources.kinds \"photo\""), "{bad}: {}", open(bad));
    }
}

/// Without `{file}` every portrait would have the same path.
#[test]
fn a_portrait_needs_a_name_of_its_own() {
    let fx = photos();
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("/portrait/{file}", "/portrait/face.png", 1));
    let e = seogo::store::Workspace::open(fx.root(), None).and_then(|ws| ws.config()).err().unwrap();
    assert!(e.contains("needs {file}"), "{e}");
}

/// Without the new settings agents are told nothing new.
#[test]
fn kinds_are_described_when_there_is_something_to_know() {
    assert!(tools::list_types(&common::fixture().ws).unwrap().get("resource_kinds").is_none());
    let v = tools::list_types(&photos().ws).unwrap();
    let kinds = v["resource_kinds"].as_array().unwrap();
    assert_eq!(kinds.len(), 2, "{v}");
    assert_eq!((&kinds[0]["single"], &kinds[1]["fields"]), (&json!(true), &json!(["scene", "best"])));
    assert!(kinds[1]["where"].as_array().unwrap().contains(&json!("team")));
}

// ------------------------------------------------------------------ in git or not

fn git(fx: &Fx, args: &[&str]) -> String {
    let o = std::process::Command::new("git").arg("-C").arg(fx.root()).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A repository where `extra` (copied, so seogo writes the file) and `photo`
/// stay out of git, and `portrait` belongs in it.
fn in_git() -> Fx {
    let fx = photos();
    let extra = "  { name = \"extra\", mode = \"copy\", store = \"{_path}/extra/{file}\", owner_types = [\"person\"], local_only = true },\n";
    let text =
        fx.read("seogo.toml").replacen("kinds = [\n", &format!("kinds = [\n{extra}"), 1).replacen("single = true }", "single = true, local_only = false }", 1);
    fx.write("seogo.toml", &text);
    fx.write(".gitignore", "/.seogo/local/\n/inbox/\n");
    git(&fx, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(&fx, &["config", k, v]);
    }
    git(&fx, &["add", "-A"]);
    git(&fx, &["commit", "-qm", "start"]);
    fx
}

fn extra(fx: &Fx, source: &str) -> Value {
    let a = RegisterArgs { owner: "0001", kind: "extra", path: None, source: Some(source), description: "" };
    write::resource_register(&fx.ws, &a, &o(&hr(), "resource_register")).unwrap()
}

fn git_warnings(fx: &Fx) -> Vec<String> {
    let v = tools::check(&fx.ws).unwrap();
    v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).filter(|w| w.contains("local_only")).collect()
}

/// A file that stays out of git is not committed even when nobody excluded it,
/// and the answer, the summary and `check` say so.
#[test]
fn a_commit_leaves_out_what_stays_out_of_git() {
    let fx = in_git();
    fx.write("inbox/one.png", "one");
    fx.write("inbox/face.png", "face");
    let r = extra(&fx, "inbox/one.png");
    assert!(r["git"].as_str().unwrap().contains("path = \"people/*/extra/**\", store = \"exclude\""), "{r}");
    assert!(portrait(&fx, "0001", "inbox/face.png")["git"].is_null());
    for dry_run in [true, false] {
        let c = write::commit(&fx.ws, dry_run).unwrap();
        assert_eq!(c["files"], json!([format!("people/0001-ada/portrait/face-{}.png", &seogo::txn::sha256(b"face")[..8]), REGISTRY]), "{c}");
        assert!(c["skipped"][0]["path"] == "people/0001-ada/extra/one.png" && c["skipped"][0]["why"].as_str().unwrap().contains("local_only"), "{c}");
    }
    let period = seogo::summary::period(None, None, 0, seogo::util::now_secs()).unwrap();
    let v = seogo::summary::collect(&fx.ws, period).unwrap();
    assert!(v["skipped"][0]["why"] == "kept_out" && v["skipped"][0]["now"] == true, "{}", v["skipped"]);
    // left out on purpose, not "changed outside seogo"
    let codes: Vec<_> = v["attention"].as_array().unwrap().iter().filter(|a| a["code"] == "kept_out" || a["code"] == "skipped").collect();
    assert!(codes.len() == 1 && codes[0]["code"] == "kept_out" && codes[0]["count"] == 1, "{codes:?}");
    let w = git_warnings(&fx);
    assert!(w.len() == 1 && w[0].contains("1 file(s) with local_only = true are not excluded from git: people/0001-ada/extra/one.png"), "{w:?}");

    // doctor sees nothing that waits for a commit, and says what to do
    let items = seogo::setup::doctor(&fx.ws)["items"].clone();
    let detail = |name: &str| items.as_array().unwrap().iter().find(|i| i["check"] == name).map(|i| i["detail"].as_str().unwrap().to_string());
    assert!(!detail("uncommitted").unwrap().contains("one.png"), "{items}");
    assert!(detail("commit skipped").unwrap().contains("left no file out"), "{items}");
    let kept = detail("kept out of git").unwrap();
    assert!(kept.contains("Add to .seogo/setup.toml: ") && kept.contains("local_only = false"), "{kept}");

    // only the registry is read for that: a folder that does not load is no matter,
    // and a registry that cannot be read does not pass for one without files
    let broken = ["people/0001-ada/PROFILE.md", REGISTRY].map(|f| (f, fx.read(f)));
    std::fs::write(fx.root().join("people/0001-ada/PROFILE.md"), b"\xff\xfe").unwrap();
    let other = seogo::store::Workspace::open(fx.root(), None).unwrap();
    assert!(other.snapshot().is_err());
    let v = seogo::summary::collect(&other, period).unwrap();
    let unknown = |v: &Value| v["unknown"].as_array().unwrap().iter().any(|u| u["what"] == "uncommitted");
    assert!(v["skipped"][0]["now"] == true && !unknown(&v), "{v}");
    std::fs::write(fx.root().join(REGISTRY), b"\xff\xfe").unwrap();
    let v = seogo::summary::collect(&other, period).unwrap();
    assert!(unknown(&v), "{v}");
    assert!(write::commit(&other, true).is_err());
    broken.iter().for_each(|(f, text)| fx.write(f, text));

    // the rule is written, but git does not have it: no second one is wanted
    for rule in ["path = \"people/0001-ada/extra/**\"", "kind = \"extra\""] {
        fx.write(".seogo/setup.toml", &format!("[[resources.tracking]]\n{rule}\nstore = \"exclude\"\n"));
        let w = git_warnings(&fx);
        assert!(w.len() == 1 && w[0].contains("have a rule in .seogo/setup.toml that is not in place yet: people/0001-ada/extra/one.png"), "{w:?}");
        assert!(w[0].contains("setup --apply") && !w[0].contains("Add to .seogo"), "{w:?}");
    }
    std::fs::remove_file(fx.root().join(".seogo/setup.toml")).unwrap();

    // the rule ends it
    fx.write(".gitignore", "/.seogo/local/\n/inbox/\n/people/0001-ada/extra/**\n");
    assert_eq!(git_warnings(&fx), [""; 0]);
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!((&c["files"], &c["skipped"]), (&json!([]), &json!([])), "{c}");
    assert!(write::commit_skipped(fx.root()).is_empty());
    fx.write("inbox/two.png", "two");
    assert!(extra(&fx, "inbox/two.png")["git"].is_null());
    assert!(!git(&fx, &["ls-files"]).contains("/extra/"));
}

/// Many of them are named with a few and their number, and are not read.
#[test]
fn many_files_left_out_are_counted() {
    let fx = in_git();
    for i in 0..7 {
        fx.write(&format!("inbox/{i}.png"), &i.to_string());
        extra(&fx, &format!("inbox/{i}.png"));
    }
    // nothing asks what is in them any more
    fx.write("people/0001-ada/extra/0.png", "changed by hand");
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!((c["skipped"].as_array().unwrap().len(), &c["more_kept_out"]), (3, &json!(4)), "{c}");
    assert!(c["skipped"].as_array().unwrap().iter().all(|s| s["why"].as_str().unwrap().contains("local_only")), "{c}");
    assert_eq!(write::commit_skipped(fx.root()).len(), 7);
}

/// On a disk that takes any case git may have other capitals.
#[cfg(windows)]
#[test]
fn a_file_that_git_has_with_other_capitals_is_in_git() {
    let fx = in_git();
    fx.write("Media/A.PNG", "a");
    git(&fx, &["add", "-A"]);
    git(&fx, &["commit", "-qm", "photo"]);
    std::fs::rename(fx.root().join("Media/A.PNG"), fx.root().join("Media/a.png")).unwrap();
    let r = photo(&fx, "0001", "Media/a.png", json!({})).unwrap();
    assert!(r["git"].as_str().unwrap().contains("in git already"), "{r}");
}

/// Someone who changes their mind gets the file into the next commit.
#[test]
fn a_file_left_out_is_committed_once_its_kind_belongs_in_git() {
    let fx = in_git();
    fx.write("inbox/one.png", "one");
    extra(&fx, "inbox/one.png");
    write::commit(&fx.ws, false).unwrap();
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("local_only = true", "local_only = false"));
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["files"], json!(["people/0001-ada/extra/one.png"]), "{c}");
}

#[test]
fn files_that_git_treats_otherwise_are_named() {
    let fx = in_git();
    fx.write("media/new/a.png", "a");
    fx.write("media/new/b [1].png", "b");
    fx.write("media/old.png", "old");
    git(&fx, &["add", "media/old.png"]);
    git(&fx, &["commit", "-qm", "old"]);
    // git has it already
    let r = photo(&fx, "0001", "media/old.png", json!({})).unwrap();
    assert!(r["git"].as_str().unwrap().contains("in git already: media/old.png"), "{r}");
    // many: one text for all, also in the preview
    for dry_run in [true, false] {
        let r = many(&fx, Some("0001"), From::Files("media/new"), json!({}), LONG, dry_run).unwrap();
        assert!(r["git"].as_str().unwrap().contains("2 file(s) with local_only = true are not excluded"), "{r}");
    }
    // of several folders one path for all is better than one rule each, when nothing else is there
    fx.write("media/more/c.png", "c");
    photo(&fx, "0001", "media/more/c.png", json!({})).unwrap();
    let rule = |r: &str| git_warnings(&fx).iter().any(|w| w.contains(&format!("[[resources.tracking]] {r}, store = \"exclude\"; then")));
    assert!(rule("path = \"media/**\""), "{:?}", git_warnings(&fx));
    fx.write("media/notes.md", "mine");
    assert!(rule("path = \"media/more/**\", store = \"exclude\" and [[resources.tracking]] path = \"media/new/**\""), "{:?}", git_warnings(&fx));
    fx.write("media/new/notes.md", "mine");
    assert!(rule("kind = \"photo\""), "{:?}", git_warnings(&fx));
    // belongs in git, but a rule catches it
    fx.write(".gitignore", "/.seogo/local/\n/inbox/\n/media/new/**\n/media/more/**\nportrait/\n");
    fx.write("inbox/face.png", "face");
    let r = portrait(&fx, "0001", "inbox/face.png");
    assert!(r["git"].as_str().unwrap().contains("local_only = false are excluded from git"), "{r}");
    let w = git_warnings(&fx);
    assert!(w.len() == 2 && w[0].contains("portrait/face-") && w[1].contains("media/old.png"), "{w:?}");
    // a kind that says nothing is not looked at
    fx.write("seogo.toml", &fx.read("seogo.toml").replace(", local_only = false", "").replace(", local_only = true", ""));
    assert_eq!(git_warnings(&fx), [""; 0]);
    assert!(!git(&fx, &["status", "--porcelain"]).contains("old.png"), "nothing is changed in git");
}

/// The photos of [`in_git`], where they belong in git.
fn photos_in_git() -> Fx {
    let fx = in_git();
    fx.write(
        "seogo.toml",
        &fx.read("seogo.toml").replace("local_only = true", "local_only = false").replacen("\npaths = [\"people", "\npaths = [\"media/**\", \"people", 1),
    );
    git(&fx, &["commit", "-qam", "settings"]);
    fx
}

fn in_head(fx: &Fx, path: &str) -> bool {
    !git(fx, &["ls-tree", "-r", "--name-only", "HEAD", "--", path]).is_empty()
}

/// seogo did not write a file that is only registered. When its kind belongs
/// in git, `seogo commit` takes it all the same, and nothing that lies next to it.
#[test]
fn a_registered_file_that_belongs_in_git_is_committed() {
    let fx = photos_in_git();
    for (name, text) in [("a", "a"), ("b", "b"), ("staged", "s"), ("mine", "m"), ("out", "o")] {
        fx.write(&format!("media/ada/{name}.png"), text);
    }
    fx.write(".gitignore", "/.seogo/local/\n/inbox/\n/media/ada/out.png\n");
    git(&fx, &["commit", "-qam", "ignore"]);
    let ids: Vec<Value> = ["a", "b", "staged", "out"].iter().map(|n| photo(&fx, "0001", &format!("media/ada/{n}.png"), json!({})).unwrap()).collect();
    assert!(
        ids[0]["git"].as_str().unwrap().contains("not in git yet") && ids[0]["git"].as_str().unwrap().contains("The next `seogo commit` takes"),
        "{}",
        ids[0]
    );
    assert!(ids[3]["git"].as_str().unwrap().contains("are excluded from git"), "{}", ids[3]);
    // another picture by now: nobody chose this one
    fx.write("media/ada/b.png", "B");
    git(&fx, &["add", "media/ada/staged.png"]);
    let c = write::commit(&fx.ws, true).unwrap();
    assert_eq!((&c["files"], &c["registered"]["first"]), (&json!([REGISTRY]), &json!(["media/ada/a.png", "media/ada/b.png"])), "{c}");
    let c = write::commit(&fx.ws, false).unwrap();
    let r = &c["registered"];
    assert!(c["ok"] == true && r["files"] == 1 && r["kinds"] == "1 photo" && r["size"] == "1 B" && r["first"] == json!(["media/ada/a.png"]), "{c}");
    assert!(r["skipped"][0]["why"].as_str().unwrap().contains("not the file that was registered") && r["skipped"][0]["first"] == "media/ada/b.png", "{c}");
    assert_eq!(["a", "b", "staged", "mine", "out"].map(|n| in_head(&fx, &format!("media/ada/{n}.png"))), [true, false, false, false, false]);
    assert!(in_head(&fx, REGISTRY));
    // what a person staged stays as it is, and what is in git is not named again
    assert_eq!(git(&fx, &["diff", "--cached", "--name-only"]).trim(), "media/ada/staged.png");
    assert!(git(&fx, &["log", "-1", "--format=%B"]).contains("registered files (1 photo): media/ada/a.png"));
    let c = write::commit(&fx.ws, false).unwrap();
    assert!(c["ok"] == true && c["registered"]["files"] == 0 && c["commit"].is_null(), "{c}");
    // the settings decide: a list of paths without them, or a kind that says nothing
    fx.write("media/ada/b.png", "b");
    let settings = fx.read("seogo.toml");
    fx.write("seogo.toml", &settings.replacen("\"media/**\", ", "", 1));
    assert!(git_warnings(&fx).iter().any(|w| w.contains("`[commit] paths` in seogo.toml does not list them")), "{:?}", git_warnings(&fx));
    assert_eq!(write::commit(&fx.ws, false).unwrap()["registered"]["files"], 0);
    fx.write("seogo.toml", &settings.replace(", local_only = false", ""));
    assert!(write::commit(&fx.ws, false).unwrap().get("registered").is_none());
    fx.write("seogo.toml", &settings);
    assert_eq!(write::commit(&fx.ws, false).unwrap()["registered"]["files"], 1);
}

/// `seogo doctor --fix` commits what it showed. Pictures that were only registered
/// are for the next `seogo commit`: a person who said yes did not see them.
#[test]
fn a_fix_commits_only_the_files_it_showed() {
    let fx = photos_in_git();
    for n in ["a", "b", "c"] {
        fx.write(&format!("media/ada/{n}.png"), n);
        photo(&fx, "0001", &format!("media/ada/{n}.png"), json!({})).unwrap();
    }
    let log = ".seogo/local/audit.jsonl";
    let (today, before) = (seogo::util::now_rfc3339(), seogo::util::rfc3339_days_ago(4));
    fx.write(log, &fx.read(log).replace(&format!("\"time\":\"{}", &today[..10]), &format!("\"time\":\"{}", &before[..10])));
    let plan = seogo::mend::plan(&fx.ws).unwrap();
    let shown = plan["fixes"].as_array().unwrap().iter().find(|f| f["code"] == "uncommitted").unwrap_or_else(|| panic!("{plan}")).clone();
    let head = git(&fx, &["rev-parse", "HEAD"]).trim().to_string();
    let v = seogo::mend::apply(&fx.ws, plan["plan"].as_str().unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let done = git(&fx, &["log", "--name-only", "--format=", &format!("{head}..HEAD")]);
    let mut done: Vec<&str> = done.lines().filter(|l| !l.is_empty() && !l.starts_with(".git")).collect();
    done.sort();
    assert_eq!((json!(done), &shown["count"]), (shown["names"].clone(), &json!(done.len())), "{plan}");
    assert_eq!(done, [REGISTRY]);
    let c = write::commit(&fx.ws, false).unwrap();
    assert!(c["registered"]["files"] == 3 && in_head(&fx, "media/ada/c.png"), "{c}");
}

/// With a broken list seogo does not know which files stay out of git: it
/// commits nothing. A folder that never had a list is not held up.
#[test]
fn a_broken_or_lost_list_of_files_stops_the_commit() {
    let fx = in_git();
    let commit = |dry: bool| write::commit(&fx.ws, dry).unwrap();
    fx.write("inbox/x.png", "x");
    fx.write("people/0002-bo/NOTES.md", "n");
    // nothing was ever registered here, and there is no list
    git(&fx, &["rm", "-q", "--ignore-unmatch", REGISTRY]);
    git(&fx, &["commit", "-q", "--allow-empty", "-m", "no list"]);
    assert_eq!(commit(false)["ok"], true);
    extra(&fx, "inbox/x.png");
    let list = fx.read(REGISTRY);
    let store = git(&fx, &["status", "--porcelain", "-uall"]).lines().find(|l| l.ends_with("x.png")).unwrap()[3..].to_string();
    let stops = |what: &str| {
        for dry in [true, false] {
            let c = commit(dry);
            assert!(c["ok"] == false && c["error"].as_str().unwrap().contains(what), "{what}: {c}");
        }
        assert!(!in_head(&fx, &store), "{what}");
    };
    for (text, what) in [
        (list[..list.len() - 20].to_string(), "cannot be used"),
        (format!("<<<<<<< HEAD\n{list}=======\n"), "cannot be used"),
        (list.replace("\"register\"", "\"update\""), "unknown resource"),
    ] {
        fx.write(REGISTRY, &text);
        stops(what);
    }
    // gone, and git never had it: seogo wrote it
    std::fs::remove_file(fx.root().join(REGISTRY)).unwrap();
    stops("is gone");
    // a line that a merge left twice says nothing else
    fx.write(REGISTRY, &format!("{list}{list}"));
    assert_eq!(commit(true)["ok"], true);
    fx.write(REGISTRY, &list);
    let c = commit(false);
    assert!(c["ok"] == true && in_head(&fx, REGISTRY) && !in_head(&fx, &store), "{c}");
    // git has it
    std::fs::remove_file(fx.root().join(REGISTRY)).unwrap();
    stops("is gone");
    assert!(tools::check(&fx.ws).unwrap()["errors"].to_string().contains("was there and is gone"));
    let plan = seogo::mend::plan(&fx.ws).unwrap();
    assert!(plan["ok"] == true && !plan.to_string().contains("uncommitted"), "{plan}");
    // no kind stays out of git: nothing can get in by mistake
    fx.write("seogo.toml", &fx.read("seogo.toml").replace(", local_only = true", ""));
    assert_eq!(commit(false)["ok"], true);
}

/// Somebody takes a picture out of git: it is not put in again while that waits
/// to be committed, and not counted.
#[test]
fn a_registered_file_that_somebody_takes_out_stays_out() {
    let fx = photos_in_git();
    for name in ["a", "b"] {
        fx.write(&format!("media/ada/{name}.png"), name);
        photo(&fx, "0001", &format!("media/ada/{name}.png"), json!({})).unwrap();
    }
    assert_eq!(write::commit(&fx.ws, false).unwrap()["registered"]["files"], 2);
    git(&fx, &["rm", "-q", "--cached", "media/ada/a.png"]);
    fx.write("media/ada/c.png", "c");
    photo(&fx, "0001", "media/ada/c.png", json!({})).unwrap();
    assert!(!git_warnings(&fx).iter().any(|w| w.contains("a.png")), "{:?}", git_warnings(&fx));
    for dry_run in [true, false] {
        let c = write::commit(&fx.ws, dry_run).unwrap();
        let r = &c["registered"];
        assert!(c["ok"] == true && r["files"] == 1 && r["first"] == json!(["media/ada/c.png"]), "{c}");
        let s = &r["skipped"][0];
        assert!(s["count"] == 1 && s["first"] == "media/ada/a.png" && s["why"].as_str().unwrap().contains("archive its registration"), "{c}");
    }
    assert!(in_head(&fx, "media/ada/a.png") && in_head(&fx, "media/ada/c.png"));
    assert_eq!(git(&fx, &["diff", "--cached", "--name-status"]).trim(), "D\tmedia/ada/a.png");
    // the way that is told keeps it out for good
    let id = write::resource_list(&fx.ws, Some("0001"), Some("photo"), None).unwrap()["resources"][0]["id"].as_str().unwrap().to_string();
    let who = common::hr();
    write::resource_delete(&fx.ws, &id, "private", false, &write::Opts { caller: &who, tool: "resource_delete", dry_run: false, confirm: None, date: None })
        .unwrap();
    git(&fx, &["commit", "-qm", "out"]);
    assert_eq!(write::commit(&fx.ws, false).unwrap()["ok"], true);
    assert!(!in_head(&fx, "media/ada/a.png"));
}

/// A file with the name of one that holds secrets goes to no other place,
/// registered or not.
#[test]
fn a_file_with_the_name_of_a_secret_is_not_committed() {
    let fx = photos_in_git();
    for name in [".env", "deploy.key", "a.png"] {
        fx.write(&format!("media/ada/{name}"), name);
        let r = photo(&fx, "0001", &format!("media/ada/{name}"), json!({})).unwrap();
        let says = r["git"].as_str().unwrap();
        assert_eq!(says.contains("The next `seogo commit` takes"), name == "a.png", "{r}");
        assert_eq!(says.contains("files with secrets"), name != "a.png", "{r}");
    }
    for dry_run in [true, false] {
        let c = write::commit(&fx.ws, dry_run).unwrap();
        let r = &c["registered"];
        assert!(c["ok"] == true && r["files"] == 1 && r["first"] == json!(["media/ada/a.png"]), "{c}");
        assert!(r["skipped"][0]["count"] == 2 && r["skipped"][0]["why"].as_str().unwrap().contains("files with secrets"), "{c}");
    }
    // a copied one, which seogo itself wrote
    fx.write("inbox/token.png", "t");
    let id = portrait(&fx, "0001", "inbox/token.png")["path"].as_str().unwrap().to_string();
    let c = write::commit(&fx.ws, false).unwrap();
    assert!(
        c["skipped"].as_array().unwrap().iter().any(|s| s["path"] == id.as_str() && s["why"].as_str().unwrap().contains("files with secrets")),
        "{id}: {c}"
    );
    assert!(!in_head(&fx, &id));
    // nor while the registry cannot be asked, which holds up nothing else
    fx.write("people/0009-new/draft.txt", "half\n");
    assert!(fx.ws.snapshot().is_err() && write::resource_list(&fx.ws, None, None, None).is_err());
    let c = write::commit(&fx.ws, false).unwrap();
    assert!(c["skipped"].as_array().unwrap().iter().any(|s| s["path"] == id.as_str()) && !in_head(&fx, &id), "{c}");
    assert_eq!([".env", "deploy.key", "a.png"].map(|n| in_head(&fx, &format!("media/ada/{n}"))), [false, false, true]);
}

/// Many of them: commits of a bounded size, and an answer that stays short.
#[test]
fn many_registered_files_are_committed_in_parts() {
    let fx = photos_in_git();
    for i in 0..620 {
        fx.write(&format!("media/ada/{i:04}.png"), &format!("photo {i}"));
    }
    while folder(&fx, "0001", "media/ada")["registered"].as_u64().is_some_and(|n| n > 0) {}
    let c = write::commit(&fx.ws, false).unwrap();
    let r = &c["registered"];
    assert!(c["ok"] == true && r["files"] == 620 && r["commits"].as_array().unwrap().len() == 2 && r.get("left").is_none(), "{c}");
    assert_eq!(c["commit"], r["commits"][1]);
    assert!(r["first"].as_array().unwrap().len() == 5 && r.to_string().len() < 500 && c["files"] == json!([REGISTRY]), "{c}");
    assert_eq!(git(&fx, &["ls-files", "media"]).lines().count(), 620);
    assert_eq!(git(&fx, &["status", "--porcelain"]), "");
    // the summary counts these commits too
    let period = seogo::summary::period(None, None, 0, seogo::util::now_secs()).unwrap();
    let v = seogo::summary::collect(&fx.ws, period).unwrap();
    assert_eq!(v["commits"].as_array().unwrap().iter().map(|c| c["files"].as_u64().unwrap()).sum::<u64>(), 621, "{}", v["commits"]);
}

#[test]
fn a_kind_says_what_it_is_used_for() {
    let fx = photos();
    let settings = fx.read("seogo.toml");
    let with = |entry: &str| {
        fx.write("seogo.toml", &settings.replacen("kinds = [\n", &format!("kinds = [\n  {{ name = \"face\", {entry} }},\n"), 1));
        seogo::store::Workspace::open(fx.root(), None).and_then(|ws| ws.config().map(|_| ())).err().unwrap_or_default()
    };
    assert_eq!(with("use = \"reference\""), "");
    assert!(with("use = \"faces\"").contains("is not one of: portrait, reference, photo"));
    assert!(with("use = \"portrait\"").contains("needs single = true"));
    assert!(with("use = \"photo\", mode = \"copy\", store = \"x/{file}\"").contains("needs mode = \"link\""));
    assert!(with("use = \"reference\" },\n  { name = \"body\", use = \"reference\"").contains("have the same `use`"));
}

#[test]
fn without_a_repository_nothing_is_said_of_git() {
    let fx = photos();
    fx.write("media/a.png", "a");
    assert!(photo(&fx, "0001", "media/a.png", json!({})).unwrap()["git"].is_null());
    assert_eq!(git_warnings(&fx), [""; 0]);
}
