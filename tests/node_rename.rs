//! `node_rename`: all of a name is changed or nothing, and only what is certainly
//! the name of the one who is meant.
mod common;
use common::Fx;
use seogo::perms::Caller;
use seogo::rename::{Change, Req, rename};
use seogo::store::Workspace;
use seogo::wiki::WriteOpts;
use seogo::write::Opts;
use seogo::{tools, undo};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const YUN: &str = "\u{C724}\u{D558}\u{B78C}";
const HARAM: &str = "\u{D558}\u{B78C}";
const GAON: &str = "\u{AC00}\u{C628}";
const YUN_GAON: &str = "\u{C724}\u{AC00}\u{C628}";

/// Photos that git would not have: in the folder of a person, and in one beside it.
const PHOTOS: [&str; 4] = [
    "people/0002-yun-haram/haram/haram-studio-1.webp",
    "assets/people/0002-yun-haram/yun-haram-representative.webp",
    "assets/people/0002-yun-haram/haram-2.webp",
    "assets/people/0001-oh-haram/oh-haram-representative.webp",
];

fn who() -> Caller {
    Caller { role: "admin".into(), room: "Home".into(), actor: "tester".into() }
}

fn fx_with(settings: impl Fn(String) -> String) -> Fx {
    common::isolate_state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    common::copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rename"), &root);
    let cfg = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
    std::fs::write(root.join("seogo.toml"), settings(cfg)).unwrap();
    let mut lines = String::new();
    for (n, p) in PHOTOS.iter().enumerate() {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, format!("photo {n}")).unwrap();
        let owner = if n == 3 { "0001" } else { "0002" };
        if n != 2 {
            let about = if n == 1 { format!("{YUN}\u{C758} \u{C0AC}\u{C9C4}") } else { "a photo".into() };
            lines += &format!(
                "{}\n",
                json!({"date": "2026-01-02", "recorded": format!("2026-01-02T09:00:0{n}Z"), "op": "register", "id": format!("r-{n}"), "owner": owner, "owner_type": "person", "kind": "photo", "path": p, "mode": "link", "description": about})
            );
        }
    }
    std::fs::write(root.join("resources.jsonl"), lines).unwrap();
    std::fs::create_dir_all(root.join("backup/0002-yun-haram")).unwrap();
    std::fs::write(root.join("backup/0002-yun-haram/haram.webp"), "old").unwrap();
    let ws = Workspace::open(&root, None).unwrap();
    Fx { ws, dir }
}

fn fx() -> Fx {
    fx_with(|c| c)
}

fn go(ws: &Workspace, r: &Req, confirm: Option<&str>) -> Result<Value, String> {
    let c = who();
    rename(ws, r, &|_, _| Ok(()), &Opts { caller: &c, tool: "node_rename", dry_run: false, confirm, date: None })
}

/// Files that were there before may have names that Windows cannot have. They go with their person,
/// and only a new name that is as bad stops it.
#[cfg(unix)]
#[test]
fn files_with_names_that_windows_cannot_have_go_along() {
    let t = fx();
    for (name, text) in [("why?.md", "Yun Haram"), ("haram?.md", "nothing")] {
        std::fs::write(t.root().join("people/0002-yun-haram").join(name), format!("# {name}\n\n{text}\n")).unwrap();
    }
    let ask = go(&t.ws, &yun(), None).unwrap();
    let code = ask["confirm"].as_str().unwrap_or_else(|| panic!("{ask}")).to_string();
    let v = go(&t.ws, &yun(), Some(&code)).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let after = tree(t.root());
    assert_eq!(text(&after, "people/0002-yun-gaon/gaon?.md"), "# gaon?.md\n\nnothing\n");
    assert_eq!(text(&after, "people/0002-yun-gaon/why?.md"), "# why?.md\n\nYun Gaon\n");
}

/// The folder that is called like somebody gets the new name itself, so that has to be one, too.
#[test]
fn a_folder_with_a_name_gets_none_that_windows_cannot_have() {
    let t = fx();
    let dir = t.root().join("photos").join(YUN);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.webp"), "a photo").unwrap();
    let line = json!({"date": "2026-01-02", "recorded": "2026-01-02T09:00:09Z", "op": "register", "id": "r-9", "owner": "0002", "owner_type": "person", "kind": "photo", "path": format!("photos/{YUN}/a.webp"), "mode": "link", "description": "a photo"});
    let registry = t.root().join("resources.jsonl");
    std::fs::write(&registry, std::fs::read_to_string(&registry).unwrap() + &format!("{line}\n")).unwrap();
    let ws = Workspace::open(t.root(), None).unwrap();
    let bad = format!("{YUN_GAON}?");
    let words = words(json!({ HARAM: GAON, "Yun Haram": "Yun Gaon", "haram": "gaon" }));
    let r =
        Req { changes: vec![Change { id: "0002".into(), name: Some(bad), slug: Some("yun-gaon".into()), words, ..Default::default() }], ..Default::default() };
    let before = tree(t.root());
    let e = go(&ws, &r, None).unwrap_err();
    assert!(e.contains("is no name for a file on Windows"), "{e}");
    assert_eq!(tree(t.root()), before);
    assert_eq!(done(&ws, &yun())["ok"], true);
    assert!(t.root().join("photos").join(YUN_GAON).join("a.webp").is_file());
}

fn words(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn yun() -> Req {
    let words = words(json!({ HARAM: GAON, "Yun Haram": "Yun Gaon", "haram": "gaon" }));
    Req {
        changes: vec![Change { id: "0002".into(), name: Some(YUN_GAON.into()), slug: Some("yun-gaon".into()), words, ..Default::default() }],
        ..Default::default()
    }
}

/// Preview, then the same with the code.
fn done(ws: &Workspace, r: &Req) -> Value {
    let v = go(ws, r, None).unwrap();
    let code = v["confirm"].as_str().unwrap_or_else(|| panic!("{v:#}"));
    let v = go(ws, r, Some(code)).unwrap();
    assert_eq!(v["ok"], true, "{v:#}");
    v
}

/// Every file but those of `.seogo`: path -> content.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn add(root: &Path, d: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == ".seogo" || rel == ".git" {
                continue;
            }
            if p.is_dir() {
                out.insert(format!("{rel}/"), vec![]);
                add(root, &p, out);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    add(root, root, &mut out);
    out
}

fn remember(ws: &Workspace, id: &str, text: &str) -> String {
    let c = who();
    let m = tools::NewMemory { owner: id, text, tags: &[], date: None, expires: None, source: "tool", dry_run: false, caller: Some(&c) };
    tools::memory_add(ws, m).unwrap()["item"]["id"].as_str().unwrap().into()
}

fn text(t: &BTreeMap<String, Vec<u8>>, p: &str) -> String {
    String::from_utf8(t.get(p).unwrap_or_else(|| panic!("no {p}: {:?}", t.keys())).clone()).unwrap()
}

/// What is there after a change: the same files as before but for these.
fn differs(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter().filter(|k| a.get(*k) != b.get(*k) && !k.starts_with("memories/.locks")).cloned().collect()
}

fn errors(ws: &Workspace) -> Value {
    tools::check(ws).unwrap()["errors"].clone()
}

fn memories(ws: &Workspace, owner: Option<&str>) -> String {
    tools::memory_list(ws, owner, &Default::default()).unwrap().to_string()
}

fn open(root: &Path) -> Workspace {
    Workspace::open(root, None).unwrap()
}

fn undo_last(ws: &Workspace) -> Result<Value, String> {
    let c = who();
    let v = undo::recent(ws, "Home", |_, _| true).unwrap();
    let id = v["writes"][0]["id"].as_str().unwrap_or_else(|| panic!("{v:#}")).to_string();
    once(ws, || undo::undo(ws, &id, &WriteOpts { caller: &c, dry_run: false, confirm: None }))
}

fn once(ws: &Workspace, f: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    use seogo::requests::{self, Request, Start};
    let r = Request::new(&requests::new_id(), "test", &Map::new()).unwrap();
    let Start::Run(t) = requests::start(ws, &r).unwrap() else { panic!("a new number") };
    let v = f();
    t.finish(v.is_err(), "{}");
    v
}

/// With a number of its own, as a call of a tool has one: only then it can be undone.
fn done_as_tool(ws: &Workspace, r: &Req) -> Value {
    once(ws, || Ok(done(ws, r))).unwrap()
}

#[test]
fn everything_that_says_the_name() {
    let fx = fx();
    let own = remember(&fx.ws, "0002", &format!("{HARAM}\u{C774}\u{B294} \u{CEE4}\u{D53C}\u{B97C} \u{C88B}\u{C544}\u{D55C}\u{B2E4}."));
    remember(&fx.ws, "0001", &format!("{YUN}\u{ACFC} \u{C774}\u{C57C}\u{AE30}\u{D588}\u{B2E4}."));
    let before = tree(fx.root());
    // nothing is written, and no code is given, before every word is said
    let mut r = yun();
    r.changes[0].words.clear();
    r.changes[0].slug = None;
    let v = go(&fx.ws, &r, None).unwrap();
    assert!(v["confirm"].is_null() && v["needs"].as_array().unwrap().len() == 4, "{v:#}");
    let v = go(&fx.ws, &yun(), None).unwrap();
    assert_eq!(v["changes"][0]["taken_for_no_name"], json!(["\u{AE30}\u{D68D} \u{B2F4}\u{B2F9}", "\u{AE30}\u{D68D}", "\u{D300}\u{C7A5}"]));
    assert_eq!(v["named_after"]["nodes"][0]["id"], "02");
    assert_eq!(v["lists"], json!(["docs/people.md"]));
    // the other one with this given name: their own card is no question
    let asked: Vec<&str> = v["choose"]["shown"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap_or("memory")).collect();
    assert_eq!(asked, ["people/0002-yun-haram/PROFILE.md", "people/0002-yun-haram/haram-profile.md", "rooms/01-home/ROOM.md", "memory"]);
    assert_eq!(differs(&before, &tree(fx.root())), Vec::<String>::new());

    let r = Req { choose: Some(json!([1, 2, 4])), ..yun() };
    let v = done(&fx.ws, &r);
    assert_eq!((&v["memories"], &v["not_chosen"]), (&json!(2), &json!(1)));
    let t = tree(fx.root());
    for (n, p) in [
        "people/0002-yun-gaon/gaon/gaon-studio-1.webp",
        "assets/people/0002-yun-gaon/yun-gaon-representative.webp",
        "assets/people/0002-yun-gaon/gaon-2.webp",
        PHOTOS[3],
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(text(&t, p), format!("photo {n}"));
    }
    assert!(!t.keys().any(|k| k.contains("0002-yun-haram") && !k.starts_with("backup/")), "{:?}", t.keys());
    assert_eq!(text(&t, "backup/0002-yun-haram/haram.webp"), "old");
    let profile = text(&t, "people/0002-yun-gaon/PROFILE.md");
    assert!(profile.contains(&format!("# SOUL \u{2014} {YUN_GAON} ({GAON})")) && profile.contains(&format!("{GAON}\u{C740} \u{C544}\u{CE68}")), "{profile}");
    assert_eq!(text(&t, "people/0001-oh-haram/PROFILE.md"), text(&before, "people/0001-oh-haram/PROFILE.md"));
    // a record of the past, an address, and a place that was not chosen
    assert!(text(&t, "people/0002-yun-gaon/2026-01-02-first-day.md").contains(YUN) && text(&t, "wiki/pages/2026-01-03-choice.md").contains(YUN));
    assert!(text(&t, "docs/choice.md").contains(&format!("{YUN_GAON}\u{C774} ")) && text(&t, "docs/choice.md").contains("yun-haram@example.com"));
    assert!(text(&t, "rooms/01-home/ROOM.md").contains(&format!("{HARAM}\u{C774} \u{BA3C}\u{C800}")));
    assert!(text(&t, "wiki/pages/sea.md").contains("(../../people/0002-yun-gaon/gaon-profile.md)"));
    let m = memories(&fx.ws, Some("0002"));
    assert!(
        m.contains(&own) && m.contains(&format!("{GAON}\u{C774}\u{B294}")) && m.contains(&format!("{YUN}\u{C5D0}\u{C11C} {YUN_GAON}\u{C73C}\u{B85C}")),
        "{m}"
    );
    assert_eq!(errors(&fx.ws), json!([]));
    assert_eq!(errors(&open(fx.root())), json!([]));
    let n = tools::get(&fx.ws, YUN, Some("person"), &[], &[]).unwrap();
    assert_eq!(n["id"], "0002");
    // where it is left can be counted later
    let left = seogo::rename::left(&fx.ws, "0002").unwrap();
    assert!(left["places"].as_u64().unwrap() >= 3, "{left:#}");
}

#[test]
fn it_goes_back_whole_and_forth_again() {
    let fx = fx();
    remember(&fx.ws, "0001", &format!("{YUN}\u{ACFC} \u{C774}\u{C57C}\u{AE30}\u{D588}\u{B2E4}."));
    let before = tree(fx.root());
    done_as_tool(&fx.ws, &yun());
    let after = tree(fx.root());
    // a script makes a list again: the rest goes back all the same
    fx.write("docs/people.md", "# mine\n");
    let v = undo_last(&fx.ws).unwrap();
    assert!(v["ok"] == true && v["lists"].as_str().unwrap().contains("docs/people.md"), "{v:#}");
    let back = tree(fx.root());
    let d: Vec<String> = differs(&before, &back).into_iter().filter(|k| !k.starts_with("memories/")).collect();
    assert_eq!(d, ["docs/people.md", "people.jsonl", "resources.jsonl"]);
    let m = memories(&fx.ws, None);
    assert!(m.contains(&format!("{YUN}\u{ACFC}")) && !m.contains(YUN_GAON), "{m}");
    assert_eq!(errors(&open(fx.root())), json!([]));
    assert_eq!(tools::get(&fx.ws, YUN_GAON, Some("person"), &[], &[]).unwrap()["id"], "0002");
    // undoing the undo
    fx.write("docs/people.md", &text(&before, "docs/people.md"));
    let v = undo_last(&fx.ws).unwrap();
    assert_eq!(v["ok"], true, "{v:#}");
    let d: Vec<String> = differs(&after, &tree(fx.root())).into_iter().filter(|k| !k.starts_with("memories/")).collect();
    assert_eq!(d, ["docs/people.md", "people.jsonl", "resources.jsonl"]);
    let m = memories(&fx.ws, None);
    assert!(m.contains(&format!("{YUN_GAON}\u{ACFC}")) && m.contains(&format!("{YUN}\u{C5D0}\u{C11C}")), "{m}");
    // what came since would be left alone in a folder that is nobody's
    fx.write("people/0002-yun-gaon/new.webp", "new");
    let e = undo_last(&fx.ws).unwrap_err();
    assert!(e.contains("new.webp came after it") && e.contains("node_rename with the old name"), "{e}");
}

/// Two who take each other's name and folder name at once.
#[test]
fn a_swap() {
    let fx = fx();
    fx.write("assets/people/0004-no-bada/no-bada-1.webp", "bada");
    let before = tree(fx.root());
    let one = |id: &str, name: &str, slug: &str, w: Value| Change {
        id: id.into(),
        name: Some(name.into()),
        slug: Some(slug.into()),
        words: words(w),
        ..Default::default()
    };
    let (bada, no_bada) = ("\u{BC14}\u{B2E4}", "\u{B178}\u{BC14}\u{B2E4}");
    let r = Req {
        changes: vec![
            one("0002", no_bada, "no-bada", json!({ HARAM: bada, "Yun Haram": "No Bada", "haram": "bada" })),
            one("0004", YUN, "yun-haram", json!({ bada: HARAM, "No Bada": "Yun Haram" })),
        ],
        ..Default::default()
    };
    let v = done_as_tool(&fx.ws, &r);
    assert_eq!(v["ok"], true);
    let t = tree(fx.root());
    assert!(text(&t, "people/0002-no-bada/NOTES.md").contains(no_bada) && text(&t, "people/0004-yun-haram/NOTES.md").contains(YUN));
    let list = text(&t, "docs/people.md");
    assert_eq!(list.lines().skip(2).collect::<Vec<_>>(), ["- \u{C624}\u{D558}\u{B78C}", &format!("- {no_bada}"), "- Hana Weber", &format!("- {YUN}")]);
    assert_eq!(errors(&open(fx.root())), json!([]));
    undo_last(&fx.ws).unwrap();
    let d: Vec<String> = differs(&before, &tree(fx.root())).into_iter().filter(|k| !k.starts_with("memories")).collect();
    assert_eq!(d, ["people.jsonl", "resources.jsonl"]);
}

fn cli(root: &Path) -> std::process::Command {
    let mut c = common::seogo();
    c.arg("--workspace").arg(root).args(["rename", "0002", "--name", YUN_GAON, "--slug", "yun-gaon"]);
    c.args(["--word", &format!("{HARAM}={GAON}"), "--word", "Yun Haram=Yun Gaon", "--word", "haram=gaon"]);
    c
}

fn answer(o: &std::process::Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{o:?}"))
}

/// Ended anywhere, everything is as before or, once the files are in place, as after.
#[test]
fn ended_at_every_step() {
    let steps = ["planned", "txn_move#1", "txn_move#4", "txn_move#5", "txn_move#8", "txn_folders", "rename_record", "rename_memory#1", "rename_memory#2"];
    let commits = ["txn_replace#1", "txn_replace#3"];
    let mut seen = (0, 0);
    for step in steps.iter().chain(&commits) {
        let fx = fx();
        remember(&fx.ws, "0001", &format!("{YUN}\u{ACFC} \u{C774}\u{C57C}\u{AE30}\u{D588}\u{B2E4}."));
        remember(&fx.ws, "0004", &format!("{YUN}\u{C744} \u{B9CC}\u{B0AC}\u{B2E4}."));
        let before = tree(fx.root());
        let code = answer(&cli(fx.root()).output().unwrap())["confirm"].as_str().unwrap().to_string();
        let o = cli(fx.root()).args(["--confirm", &code]).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
        assert!(!o.status.success(), "{step} is no step: {}", String::from_utf8_lossy(&o.stdout));
        // the next command puts it right
        let mut c = common::seogo();
        let o = c.arg("--workspace").arg(fx.root()).arg("check").output().unwrap();
        assert_eq!(answer(&o)["ok"], true, "{step}: {}", answer(&o));
        let ws = open(fx.root());
        remember(&ws, "0003", "Next.");
        assert_eq!(errors(&open(fx.root())), json!([]), "{step}");
        let t = tree(fx.root());
        let memories = memories(&ws, None);
        let d: Vec<String> = differs(&before, &t).into_iter().filter(|k| !k.starts_with("memories")).collect();
        if d.is_empty() {
            seen.0 += 1;
            assert!(!memories.contains(YUN_GAON), "{step}");
        } else {
            seen.1 += 1;
            assert!(!t.keys().any(|k| k.contains("0002-yun-haram") && !k.starts_with("backup/")), "{step}: {:?}", t.keys());
            assert_eq!(text(&t, "people/0002-yun-gaon/gaon/gaon-studio-1.webp"), "photo 0");
            assert_eq!(
                memories.matches(&format!("{YUN_GAON}\u{ACFC}")).count() + memories.matches(&format!("{YUN_GAON}\u{C744}")).count(),
                2,
                "{step}: {memories}"
            );
            assert_eq!(std::fs::read_dir(fx.root().join(".seogo/moves")).unwrap().count(), 1);
        }
        let rest: Vec<_> = std::fs::read_dir(fx.root().join(".seogo/local"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n.to_string_lossy().starts_with("rename-"))
            .collect();
        assert!(rest.is_empty(), "{step}: {rest:?}");
        assert!(!t.keys().any(|k| k.contains("seogo-move-") || k.ends_with(".seogo-tmp")), "{step}");
        // and it can be done
        if d.is_empty() {
            done(&ws, &yun());
        }
    }
    assert!(seen.0 >= 5 && seen.1 >= 3, "{seen:?}");
}

/// Nobody gets more by a name, and what is written needs its right.
#[test]
fn rights() {
    let fx = fx();
    let c = who();
    let o = |confirm| Opts { caller: &c, tool: "node_rename", dry_run: false, confirm, date: None };
    let may = |g: &str, _: Option<&str>| if g == "wiki" { Err("no wiki".to_string()) } else { Ok(()) };
    assert_eq!(rename(&fx.ws, &yun(), &may, &o(None)).unwrap_err(), "no wiki");
    // a folder that wants a yes for changes of a node wants it here too
    let gated = fx_with(|c| c + "\n[permissions]\nconfirm = [\"node_update\"]\n");
    let v = go(&gated.ws, &yun(), None).unwrap();
    let code = v["confirm"].as_str().unwrap();
    assert!(go(&gated.ws, &yun(), Some(code)).unwrap_err().contains("seogo approve"));
    seogo::approval::approve(gated.root(), code).unwrap();
    assert_eq!(go(&gated.ws, &yun(), Some(code)).unwrap()["ok"], true);
}

/// `me` is somebody whose memory stays on this PC.
fn with_private() -> Fx {
    let owner = "\n[[types]]\nname = \"owner\"\nlabel = \"{name}\"\n[[types.sources]]\nkind = \"inline\"\nrecords = [{ id = \"me\", name = \"Me\", memory = \"private\" }]\n";
    fx_with(|c| c.replace("owner_types = [\"person\"]\n\n[write]", "owner_types = [\"person\", \"owner\"]\n\n[write]") + owner)
}

/// Private memory: changed too, and nowhere but in its place.
#[test]
fn private_memory_is_only_counted() {
    let secret = "\u{BC24}\u{C5D0} \u{C6B4}\u{B2E4}";
    let fx = with_private();
    remember(&fx.ws, "me", &format!("{YUN}\u{C740} {secret}."));
    let v = go(&fx.ws, &yun(), None).unwrap();
    assert!(v["memories"]["private"]["count"] == 1 && !v.to_string().contains(secret), "{v:#}");
    done(&fx.ws, &yun());
    let m = memories(&fx.ws, Some("me"));
    assert!(m.contains(&format!("{YUN_GAON}\u{C740} {secret}")), "{m}");
    let audit = std::fs::read_to_string(fx.root().join(".seogo/local/audit.jsonl")).unwrap();
    assert!(!audit.contains(secret));
}

// ------------------------------------------------------------ two PCs

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct Two {
    a: Fx,
    b: PathBuf,
    _t: tempfile::TempDir,
}

/// Two PCs that share the folder; git does not have the photos, and each has them.
fn two() -> Two {
    let a = with_private();
    let t = tempfile::tempdir().unwrap();
    let id = |d: &Path| {
        [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")].iter().for_each(|(k, v)| drop(git(d, &["config", k, v])))
    };
    git(t.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    git(a.root(), &["init", "-q", "-b", "main"]);
    id(a.root());
    a.write(".gitignore", "/.seogo/local/\n*.webp\n/memories/me/\n");
    git(a.root(), &["add", "-A"]);
    git(a.root(), &["commit", "-q", "-m", "init"]);
    git(a.root(), &["remote", "add", "origin", t.path().join("remote.git").to_str().unwrap()]);
    git(a.root(), &["push", "-q", "-u", "origin", "main"]);
    git(t.path(), &["-c", "core.autocrlf=false", "clone", "-q", "remote.git", "b"]);
    let b = t.path().join("b");
    id(&b);
    for (n, p) in PHOTOS.iter().enumerate() {
        std::fs::create_dir_all(b.join(p).parent().unwrap()).unwrap();
        std::fs::write(b.join(p), format!("photo {n}")).unwrap();
    }
    Two { a, b, _t: t }
}

fn sync(root: &Path) -> Value {
    let v = seogo::sync::sync(&open(root), false).unwrap();
    assert_eq!(v["ok"], true, "{v:#}");
    git(root, &["push", "-q"]);
    v
}

const NEW_PHOTOS: [&str; 4] = [
    "people/0002-yun-gaon/gaon/gaon-studio-1.webp",
    "assets/people/0002-yun-gaon/yun-gaon-representative.webp",
    "assets/people/0002-yun-gaon/gaon-2.webp",
    PHOTOS[3],
];

#[test]
fn another_pc_moves_what_git_does_not_have() {
    let w = two();
    // on the other PC, somebody wrote a new file into the old folder meanwhile
    let b = open(&w.b);
    std::fs::write(w.b.join("assets/people/0002-yun-haram/haram-3.webp"), "three").unwrap();
    std::fs::write(w.b.join("people/0002-yun-haram/later.md"), "later\n").unwrap();
    git(&w.b, &["add", "-A"]);
    git(&w.b, &["commit", "-q", "-m", "later"]);
    remember(&b, "me", &format!("{YUN}\u{C740} \u{BC24}\u{C5D0} \u{C6B4}\u{B2E4}."));
    drop(b);
    let v = go(&w.a.ws, &yun(), None).unwrap();
    assert!(v["notice"].as_str().unwrap().contains("let every computer sync"), "{v:#}");
    done(&w.a.ws, &yun());
    sync(w.a.root());
    let v = sync(&w.b);
    let said = v.to_string();
    assert!(said.contains("went to the folder with the new name") && said.contains("people/0002-yun-haram -> "), "{v:#}");
    // what only that PC remembers is changed there, by a word of its own
    assert!(v.to_string().contains("1 memories that only this computer has"), "{v:#}");
    let b = open(&w.b);
    let mut r = Req { changes: vec![Change { id: "0002".into(), ..Default::default() }], scope: Some("memory".into()), ..Default::default() };
    let v = go(&b, &r, None).unwrap();
    assert!(v["memories"]["private"]["count"] == 1 && !v.to_string().contains("\u{BC24}\u{C5D0}"), "{v:#}");
    r.changes[0].id = YUN_GAON.into();
    let v = go(&b, &r, v["confirm"].as_str()).unwrap();
    assert_eq!(v["memories"], 1, "{v:#}");
    assert!(memories(&b, Some("me")).contains(&format!("{YUN_GAON}\u{C740}")));
    drop(b);
    let t = tree(&w.b);
    for (n, p) in NEW_PHOTOS.iter().enumerate() {
        assert_eq!(text(&t, p), format!("photo {n}"));
    }
    assert_eq!(text(&t, "assets/people/0002-yun-gaon/gaon-3.webp"), "three");
    assert_eq!(text(&t, "people/0002-yun-gaon/later.md"), "later\n");
    assert!(!t.keys().any(|k| k.contains("0002-yun-haram") && !k.starts_with("backup/")), "{:?}", t.keys());
    assert_eq!(errors(&open(&w.b)), json!([]));
    // one that comes into the old folder later, and one whose place is taken
    std::fs::create_dir_all(w.b.join("assets/people/0002-yun-haram")).unwrap();
    std::fs::write(w.b.join("assets/people/0002-yun-haram/haram-4.webp"), "four").unwrap();
    std::fs::write(w.b.join("assets/people/0002-yun-haram/haram-2.webp"), "another").unwrap();
    let v = sync(&w.b);
    assert!(v["warnings"].to_string().contains("moved-aside"), "{v:#}");
    let t = tree(&w.b);
    assert_eq!((text(&t, "assets/people/0002-yun-gaon/gaon-4.webp"), text(&t, NEW_PHOTOS[2])), ("four".into(), "photo 2".into()));
    assert!(!w.b.join("assets/people/0002-yun-haram").exists());
}

/// A record comes from whoever may push. It moves the folders of the one it is about, and
/// nothing out of or into a place that the config guards.
#[test]
fn a_record_of_another_pc_moves_only_what_is_of_whom_it_is_about() {
    let w = two();
    let settings =
        w.a.read("seogo.toml")
            .replace("[write]\nenabled = true", "[write]\nenabled = true\nprotected = [\"vault/locked\", \"assets/people/0002-yun-gaon/locked\"]");
    w.a.write("seogo.toml", &settings);
    w.a.write(".gitignore", &(w.a.read(".gitignore") + "/secret/\n/vault/\n*.key\n"));
    git(w.a.root(), &["commit", "-qam", "settings"]);
    git(w.a.root(), &["push", "-q"]);
    git(&w.b, &["pull", "-q"]);
    let theirs = ["secret/a.key", "vault/locked/b.key", "vault/c.key", "memories/me/d.txt", "assets/people/0002-yun-haram/locked/e.key"];
    for p in theirs {
        std::fs::create_dir_all(w.b.join(p).parent().unwrap()).unwrap();
        std::fs::write(w.b.join(p), p).unwrap();
    }
    done(&w.a.ws, &yun());
    let records = w.a.root().join(".seogo/moves");
    let own = std::fs::read_dir(&records).unwrap().next().unwrap().unwrap().path();
    let mut r: Value = serde_json::from_slice(&std::fs::read(&own).unwrap()).unwrap();
    // it may call any word a name of theirs
    let kind = r["words"][0]["kind"].clone();
    r["words"].as_array_mut().unwrap().extend([("secret", "open"), ("vault", "open")].map(|(a, b)| json!({"who": 0, "kind": kind, "old": a, "new": b})));
    let nodes = r["nodes"].clone();
    for (n, (from, to, files)) in [
        ("secret", "docs/open", json!({})),
        ("secret", "secret-open", json!({})),
        ("memories", "docs/open", json!({})),
        ("vault", "docs/open", json!({})),
        ("secret", "vault/locked", json!({"a.key": "new.key"})),
        ("secret", "docs/0002-yun-gaon", json!({})),
        ("vault", "0002-yun-gaon", json!({})),
        ("memories/me", "memories/0002", json!({})),
        // one that would make a name theirs, for the next one
        ("yun-haram", "secret", json!({})),
        ("secret", "yun-gaon", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        r["folders"] = json!([{"who": 0, "from": from, "to": to, "files": files}]);
        std::fs::write(records.join(format!("01ZZZZZZZZZZZZZZZZZZZZZZZ{n}.json")), r.to_string()).unwrap();
    }
    assert_eq!(nodes, json!(["person:0002"]));
    git(w.a.root(), &["add", "-A"]);
    git(w.a.root(), &["commit", "-qm", "records"]);
    sync(w.a.root());
    let v = sync(&w.b).to_string();
    for p in theirs {
        assert_eq!(std::fs::read_to_string(w.b.join(p)).unwrap_or_else(|_| panic!("{p} went away: {v}")), p);
    }
    assert!(v.contains("left where they are") && v.contains("secret"), "{v}");
    assert!(!w.b.join("docs/open").exists() && !w.b.join("0002-yun-gaon").exists() && !w.b.join("vault/locked/new.key").exists());
    // the photos of the one who has another name go along, those that nobody registered too
    let t = tree(&w.b);
    for (n, p) in NEW_PHOTOS.iter().enumerate() {
        assert_eq!(text(&t, p), format!("photo {n}"));
    }
    // it is said as long as they are there, and what was refused once is not known afterwards
    for _ in 0..2 {
        let v = sync(&w.b).to_string();
        assert!(v.contains("left where they are"), "{v}");
        for p in theirs {
            assert!(w.b.join(p).is_file(), "{p}: {v}");
        }
        assert!(!w.b.join("yun-gaon").exists());
    }
    // a record that is allowed brings a folder with their number and another word in it: that
    // word is no name of theirs in the next one, whether they come together or not
    let mut step = |id: &str, from: &str, to: &str| {
        r["folders"] = json!([{"who": 0, "from": from, "to": to, "files": {}}]);
        std::fs::write(records.join(format!("01ZZZZZZZZZZZZZZZZZZZZZZ{id}.json")), r.to_string()).unwrap();
        git(w.a.root(), &["add", "-A"]);
        git(w.a.root(), &["commit", "-qm", id]);
        sync(w.a.root());
        sync(&w.b).to_string()
    };
    step("AA", "zz/0002-haram", "zz/0002-secret");
    assert!(std::fs::read_to_string(w.b.join(".seogo/local/moves-names.json")).unwrap().contains("0002-secret"));
    step("AB", "secret", "0002-open");
    for _ in 0..2 {
        let v = sync(&w.b).to_string();
        assert!(v.contains("left where they are") && w.b.join("secret/a.key").is_file() && !w.b.join("0002-open").exists(), "{v}");
    }
}

/// a -> b -> a while the other PC sleeps, a -> b -> c, and the old name used by somebody new.
#[test]
fn several_changes_before_the_other_pc_looks() {
    let to = |name: &str, given: &str, slug: &str, old: (&str, &str, &str)| Req {
        changes: vec![Change {
            id: "0002".into(),
            name: Some(name.into()),
            slug: Some(slug.into()),
            words: words(json!({ old.0: given, old.1: old.2 })),
            fields: Map::new(),
            ty: None,
        }],
        ..Default::default()
    };
    let part = |r: Req, a: &str, b: &str| {
        let mut r = r;
        r.changes[0].words.insert(a.into(), json!(b));
        r
    };
    // back to the first name
    let w = two();
    done(&w.a.ws, &yun());
    sync(w.a.root());
    done(&w.a.ws, &part(to(YUN, HARAM, "yun-haram", (GAON, "Yun Gaon", "Yun Haram")), "gaon", "haram"));
    sync(w.a.root());
    sync(&w.b);
    let t = tree(&w.b);
    for (n, p) in PHOTOS.iter().enumerate() {
        assert_eq!(text(&t, p), format!("photo {n}"));
    }
    assert_eq!(errors(&open(&w.b)), json!([]));
    // a third name, and somebody new with the first one
    let w = two();
    done(&w.a.ws, &yun());
    let (sol, yun_sol) = ("\u{C194}", "\u{C724}\u{C194}");
    done(&w.a.ws, &part(to(yun_sol, sol, "yun-sol", (GAON, "Yun Gaon", "Yun Sol")), "gaon", "sol"));
    let docs = json!({"PROFILE.md": format!("# SOUL \u{2014} {YUN}\n\n- \u{C774}\u{B984}\u{D45C}: {YUN}\n")});
    let c = who();
    let o = Opts { caller: &c, tool: "node_create", dry_run: false, confirm: None, date: None };
    let fields = words(json!({"name": YUN, "tag": YUN, "slug": "yun-haram"}));
    seogo::write::node_create(&w.a.ws, "person", fields, words(docs), &o).unwrap();
    w.a.write("people/0005-yun-haram/haram.webp", "the new one");
    sync(w.a.root());
    sync(&w.b);
    let t = tree(&w.b);
    assert_eq!(text(&t, "people/0002-yun-sol/sol/sol-studio-1.webp"), "photo 0");
    assert_eq!(text(&t, "assets/people/0002-yun-sol/yun-sol-representative.webp"), "photo 1");
    assert!(t.contains_key("people/0005-yun-haram/PROFILE.md") && !w.b.join("people/0002-yun-haram").exists());
    assert_eq!(errors(&open(&w.b)), json!([]));
}

// what two PCs make of it (each of these went wrong once)

fn change(id: &str, name: &str, slug: Option<&str>, w: Value) -> Change {
    Change { id: id.into(), name: Some(name.into()), slug: slug.map(String::from), words: words(w), ..Default::default() }
}

/// [`two`] with more registered photos on both (path, text, owner), and more files in git
/// (`+`: lines at the end of one).
fn pair(photos: &[(&str, &str, &str)], more: &[(&str, &str)]) -> Two {
    let w = two();
    let write = |root: &Path, path: &str, text: &str| {
        let f = root.join(path);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    let mut lines = w.a.read("resources.jsonl");
    for (n, (path, text, owner)) in photos.iter().enumerate() {
        lines += &format!(
            "{}\n",
            json!({"date": "2026-01-02", "recorded": "2026-01-02T09:01:00Z", "op": "register", "id": format!("x-{n}"), "owner": owner, "owner_type": "person", "kind": "photo", "path": path, "mode": "link", "description": "p"})
        );
        write(w.a.root(), path, text);
        write(&w.b, path, text);
    }
    w.a.write("resources.jsonl", &lines);
    for (path, text) in more {
        match path.strip_prefix('+') {
            Some(path) => w.a.write(path, &(w.a.read(path) + text)),
            None => write(w.a.root(), path, text),
        }
    }
    git(w.a.root(), &["add", "-A"]);
    git(w.a.root(), &["commit", "-q", "--allow-empty", "-m", "more"]);
    git(w.a.root(), &["push", "-q"]);
    git(&w.b, &["pull", "-q"]);
    w
}

/// The registered photos with what is in them, and whose they are.
fn registered(root: &Path) -> BTreeMap<String, String> {
    let s = open(root).snapshot().unwrap();
    let all = s.graph.nodes.iter().filter(|n| n.fields.contains_key("owner_type"));
    all.map(|n| {
        let p = n.get_str("path");
        let text = std::fs::read_to_string(root.join(&p)).unwrap_or_else(|_| "not there".into());
        (format!("{} of {}: {p}", n.id, n.get_str("owner")), text)
    })
    .collect()
}

/// Both PCs sync; then each registered photo is there on both, with what was in it.
fn both_have_all(w: &Two, before: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    sync(w.a.root());
    sync(&w.b);
    let (a, b) = (registered(w.a.root()), registered(&w.b));
    assert_eq!(a, b);
    let of = |m: &BTreeMap<String, String>| m.iter().map(|(k, v)| (k.split(':').next().unwrap().to_string(), v.clone())).collect::<BTreeMap<_, _>>();
    assert_eq!(of(before), of(&a));
    for root in [w.a.root(), &w.b] {
        assert_eq!(errors(&open(root)), json!([]));
        assert!(!root.join(".seogo/local/moved-aside").exists());
    }
    a
}

/// A photo that somebody chose, or left out, or that no rule finds has the name on the
/// other PC that the register says.
#[test]
fn a_photo_has_the_same_name_on_every_pc() {
    let at = |m: &BTreeMap<String, String>, end: &str| assert!(m.keys().any(|k| k.ends_with(end)), "no {end}: {m:#?}");
    let check = |photos: &[(&str, &str, &str)], r: &dyn Fn(&Two) -> Req, ends: &[&str]| {
        let w = pair(photos, &[]);
        let before = registered(w.a.root());
        let r = r(&w);
        done(&w.a.ws, &r);
        let after = both_have_all(&w, &before);
        ends.iter().for_each(|e| at(&after, e));
    };
    let summer = "\u{D558}\u{B78C} \u{C5EC}\u{B984}.webp";
    // one that is asked about
    let choose = |w: &Two| {
        let v = go(&w.a.ws, &yun(), None).unwrap();
        let one = v["choose"]["shown"].as_array().unwrap().iter().find(|x| x["file"].as_str().is_some_and(|f| f.contains("haram2")));
        Req { choose: Some(json!([one.unwrap_or_else(|| panic!("{v:#}"))["n"]])), ..yun() }
    };
    check(&[("assets/people/0002-yun-haram/haram2.webp", "two", "0002")], &choose, &["/gaon2.webp"]);
    // one that is left out
    check(&[], &|_| Req { skip: vec![PHOTOS[1].into()], ..yun() }, &["/yun-haram-representative.webp"]);
    // a folder of a day
    check(&[("assets/people/0002-yun-haram/2026-01-yun-haram/a.webp", "a day", "0002")], &|_| yun(), &["0002-yun-gaon/2026-01-yun-haram/a.webp"]);
    // the folder keeps its name, and only the files in it change
    let in_faces = format!("assets/faces/0002/\u{C724}{summer}");
    check(
        &[("assets/faces/0002/yun-haram-1.webp", "one", "0002"), (&in_faces, "summer", "0002")],
        &|_| yun(),
        &["assets/faces/0002/yun-gaon-1.webp", "assets/faces/0002/\u{C724}\u{AC00}\u{C628} \u{C5EC}\u{B984}.webp"],
    );
    let in_people = format!("assets/people/0002-yun-haram/\u{C724}{summer}");
    let only_name = |_: &Two| Req {
        changes: vec![change("0002", YUN_GAON, Some("yun-haram"), json!({HARAM: GAON, "Yun Haram": null, "haram": null}))],
        ..Default::default()
    };
    check(&[(&in_people, "summer", "0002")], &only_name, &["0002-yun-haram/\u{C724}\u{AC00}\u{C628} \u{C5EC}\u{B984}.webp"]);
}

/// Where git does not have the registry it does not have the names of the photos either.
#[test]
fn names_that_git_does_not_have_stay_out_of_the_record() {
    let extra = [("assets/people/0002-yun-haram/haram2.webp", "two", "0002")];
    let w = pair(&extra, &[]);
    w.a.write(".gitignore", &(w.a.read(".gitignore") + "/resources.jsonl\n"));
    git(w.a.root(), &["rm", "-q", "--cached", "resources.jsonl"]);
    git(w.a.root(), &["commit", "-qam", "the registry stays here"]);
    let record = || {
        let one = std::fs::read_dir(w.a.root().join(".seogo/moves")).unwrap().next().unwrap().unwrap().path();
        std::fs::read_to_string(one).unwrap()
    };
    // one that nobody registered, and that only a person can tell
    w.a.write("assets/people/0002-yun-haram/haram3.webp", "three");
    let v = go(&w.a.ws, &yun(), None).unwrap();
    assert!(v["names_in_git"].is_null(), "{v:#}");
    let n = v["choose"]["shown"].as_array().unwrap().iter().find(|x| x["file"].as_str().is_some_and(|f| f.contains("haram3"))).unwrap()["n"].clone();
    let r = Req { choose: Some(json!([n])), ..yun() };
    let v = go(&w.a.ws, &r, None).unwrap();
    assert!(v["names_in_git"]["count"] == 1 && v["names_in_git"]["files"][0] == "assets/people/0002-yun-haram/haram3.webp", "{v:#}");
    let v = done(&w.a.ws, &r);
    assert_eq!(v["names_in_git"]["count"], 1, "{v:#}");
    let text = record();
    assert!(text.contains("haram3.webp") && text.contains("gaon3.webp"), "{text}");
    for name in ["studio", "representative", "haram-2", "haram2"] {
        assert!(!text.contains(name), "{name}: {text}");
    }
}

/// Two PCs that each have a registry of their own, as git does not have it.
fn two_registries(photos: &[(&str, &str, &str)]) -> Two {
    let w = pair(photos, &[]);
    let list = w.a.read("resources.jsonl");
    w.a.write(".gitignore", &(w.a.read(".gitignore") + "/resources.jsonl\n"));
    git(w.a.root(), &["rm", "-q", "--cached", "resources.jsonl"]);
    git(w.a.root(), &["commit", "-qam", "the registry stays here"]);
    git(w.a.root(), &["push", "-q"]);
    git(&w.b, &["pull", "-q"]);
    std::fs::write(w.b.join("resources.jsonl"), &list).unwrap();
    w
}

/// Also when the other PC hears of two changes at once.
#[test]
fn a_registry_follows_two_changes_at_once() {
    let w = two_registries(&[("assets/faces/0002/yun-haram-1.webp", "face", "0002")]);
    let of = |m: &BTreeMap<String, String>| m.iter().map(|(k, v)| (k.split(':').next().unwrap().to_string(), v.clone())).collect::<BTreeMap<_, _>>();
    let before = of(&registered(&w.b));
    done(&w.a.ws, &yun());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let second = Req {
        changes: vec![change("0002", "\u{C724}\u{C194}", Some("yun-sol"), json!({GAON: "\u{C194}", "Yun Gaon": "Yun Sol", "gaon": "sol"}))],
        ..Default::default()
    };
    done(&open(w.a.root()), &second);
    sync(w.a.root());
    sync(&w.b);
    let after = registered(&w.b);
    assert_eq!((&after, of(&after)), (&registered(w.a.root()), before));
    assert_eq!(after["x-0 of 0002: assets/faces/0002/yun-sol-1.webp"], "face", "{after:#?}");
}

/// What was moved is said also when the registry cannot be looked at then.
#[test]
fn a_registry_that_cannot_follow_does_not_hide_what_was_moved() {
    let w = two_registries(&[]);
    done(&w.a.ws, &yun());
    sync(w.a.root());
    git(&w.b, &["pull", "-q"]);
    let ws = open(&w.b);
    let config = w.b.join("seogo.toml");
    let (before, c) = (std::fs::read_to_string(&config).unwrap(), config.clone());
    seogo::txn::fault::on("moves_folder", move || std::fs::write(&c, "this is [ no config").unwrap());
    let said = seogo::moves::tidy(&ws, std::time::Duration::from_secs(5)).unwrap();
    assert!(said.contains("went to the folder with the new name") && said.contains("seogo.toml"), "{said}");
    std::fs::write(&config, before).unwrap();
    assert_eq!(seogo::moves::tidy(&open(&w.b), std::time::Duration::ZERO), None);
    assert_eq!(registered(&w.b), registered(w.a.root()));
}

/// The registry of the other PC with the hashes of its files.
fn with_hashes(w: &Two) {
    let with = |l: &str| {
        let mut l: Value = serde_json::from_str(l).unwrap();
        if let Ok(t) = std::fs::read(w.b.join(l["path"].as_str().unwrap_or("-"))) {
            l["sha256"] = json!(seogo::txn::sha256(&t));
        }
        format!("{l}\n")
    };
    let list = std::fs::read_to_string(w.b.join("resources.jsonl")).unwrap();
    std::fs::write(w.b.join("resources.jsonl"), list.lines().map(with).collect::<String>()).unwrap();
}

/// A photo that somebody changed in its place has another hash than its line. It is the one
/// that was moved all the same, also for whoever was stopped after that; what was in the new
/// place before is not.
#[test]
fn a_photo_that_was_changed_in_its_place_is_followed() {
    let w = two_registries(&[]);
    with_hashes(&w);
    for n in [0, 1] {
        std::fs::write(w.b.join(PHOTOS[n]), format!("brighter {n}")).unwrap();
    }
    let place = w.b.join(NEW_PHOTOS[1]);
    std::fs::create_dir_all(place.parent().unwrap()).unwrap();
    std::fs::write(&place, "another picture").unwrap();
    done(&w.a.ws, &yun());
    sync(w.a.root());
    git(&w.b, &["pull", "-q"]);
    // stopped when all of it is moved
    let ws = open(&w.b);
    let config = w.b.join("seogo.toml");
    let (before, c) = (std::fs::read_to_string(&config).unwrap(), config.clone());
    seogo::txn::fault::on("moves_folder", move || std::fs::write(&c, "this is [ no config").unwrap());
    assert!(seogo::moves::tidy(&ws, std::time::Duration::from_secs(5)).unwrap().contains("seogo.toml"));
    std::fs::write(&config, before).unwrap();
    let said = seogo::moves::tidy(&open(&w.b), std::time::Duration::ZERO).unwrap();
    assert!(said.contains(&format!("r-1 ({})", PHOTOS[1])) && !said.contains("r-0"), "{said}");
    assert!(said.contains("resource_register") && said.contains("resource_delete"), "{said}");
    let now = registered(&w.b);
    assert_eq!(now[&format!("r-0 of 0002: {}", NEW_PHOTOS[0])], "brighter 0", "{now:#?}");
    assert_eq!(now[&format!("r-1 of 0002: {}", PHOTOS[1])], "not there", "{now:#?}");
    // the one that was put aside is known when it comes to its place
    let aside = std::fs::read_dir(w.b.join(".seogo/local/moved-aside")).unwrap().map(|d| d.unwrap().path().join(PHOTOS[1])).find(|p| p.exists()).unwrap();
    std::fs::rename(aside, &place).unwrap();
    let v = sync(&w.b).to_string();
    let now = registered(&w.b);
    assert!(!v.contains("r-1 (") && now[&format!("r-1 of 0002: {}", NEW_PHOTOS[1])] == "brighter 1", "{v} {now:#?}");
    assert!(!w.b.join(".seogo/local/moves-registry").exists());
}

/// Another picture is in the new place: the line does not become its line. The hash of the line
/// says which file it is; without one, what was put aside does.
#[test]
fn a_registry_does_not_take_another_picture_for_its_photo() {
    another_picture(false);
}

#[test]
fn a_registry_with_hashes_knows_its_photo_by_them() {
    another_picture(true);
}

fn another_picture(hashed: bool) {
    let w = two_registries(&[]);
    if hashed {
        with_hashes(&w);
        // put aside another time: that says nothing about now
        let old = w.b.join(".seogo/local/moved-aside/before").join(PHOTOS[0]);
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(old, "of before").unwrap();
    }
    let place = w.b.join(NEW_PHOTOS[1]);
    std::fs::create_dir_all(place.parent().unwrap()).unwrap();
    std::fs::write(&place, "another picture").unwrap();
    done(&w.a.ws, &yun());
    sync(w.a.root());
    let (was, is) = (format!("r-1 of 0002: {}", PHOTOS[1]), format!("r-1 of 0002: {}", NEW_PHOTOS[1]));
    // said as long as it is so, and once in a sync
    for n in 0..2 {
        let v = sync(&w.b)["warnings"].to_string();
        assert_eq!((v.matches(&format!("r-1 ({})", PHOTOS[1])).count(), v.contains("their new place taken")), (1, n == 0), "{hashed}: {v}");
        let now = registered(&w.b);
        assert!(now[&was] == "not there" && !now.contains_key(&is), "{hashed}: {now:#?}");
        assert_eq!(now[&format!("r-0 of 0002: {}", NEW_PHOTOS[0])], "photo 0", "{hashed}: {now:#?}");
    }
    assert_eq!(seogo::moves::tidy(&open(&w.b), std::time::Duration::ZERO), None);
    // once also in a sync that receives something, whatever it is
    w.a.write("notes.txt", "one\n");
    git(w.a.root(), &["add", "notes.txt"]);
    git(w.a.root(), &["commit", "-qm", "a note"]);
    git(w.a.root(), &["push", "-q"]);
    let v = sync(&w.b)["warnings"].to_string();
    assert!(v.matches("the registry still").count() == 1 && w.b.join("notes.txt").exists(), "{hashed}: {v}");
    // nor when there is something else to say of the old folder
    let old = w.b.join("assets/people/0002-yun-haram");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("list.txt"), "a list\n").unwrap();
    git(&w.b, &["add", "assets/people/0002-yun-haram/list.txt"]);
    git(&w.b, &["commit", "-qm", "a list"]);
    for _ in 0..2 {
        let said = seogo::moves::tidy(&open(&w.b), std::time::Duration::ZERO).unwrap();
        assert!(said.contains("git has 1 file(s)") && !said.contains("the registry"), "{hashed}: {said}");
    }
    // a person puts the right one there
    let aside = std::fs::read_dir(w.b.join(".seogo/local/moved-aside")).unwrap().map(|d| d.unwrap().path().join(PHOTOS[1])).find(|p| p.exists()).unwrap();
    match hashed {
        // (a copy: only the hash says that it is the one)
        true => std::fs::write(&place, std::fs::read(&aside).unwrap()).unwrap(),
        false => std::fs::rename(&aside, &place).unwrap(),
    }
    let v = sync(&w.b).to_string();
    assert!(!v.contains("r-1 (") && registered(&w.b)[&is] == "photo 1", "{hashed}: {v}");
    assert!(!w.b.join(".seogo/local/moves-registry").exists());
}

/// The other PC has a registry of its own then, and nobody else can put the new paths into it.
#[test]
fn a_registry_that_git_does_not_have_follows_its_photos() {
    // (the second is in a folder that keeps its name)
    let w = two_registries(&[("assets/people/0002-yun-haram/yun-haram-summer.webp", "summer", "0002"), ("assets/faces/0002/yun-haram-1.webp", "face", "0002")]);
    let before = registered(&w.b);
    assert!(before.len() > 3 && before.values().all(|t| t != "not there"), "{before:#?}");
    done(&w.a.ws, &yun());
    sync(w.a.root());
    sync(&w.b);
    let after = registered(&w.b);
    assert_eq!(after, registered(w.a.root()));
    assert!(after.values().all(|t| t != "not there") && after.keys().any(|k| k.ends_with("yun-gaon-summer.webp")), "{after:#?}");
    assert_eq!(after["x-1 of 0002: assets/faces/0002/yun-gaon-1.webp"], "face");
    assert_eq!(errors(&open(&w.b)), json!([]));
    // once is enough
    let list = std::fs::read_to_string(w.b.join("resources.jsonl")).unwrap();
    sync(&w.b);
    assert_eq!(std::fs::read_to_string(w.b.join("resources.jsonl")).unwrap(), list);
    // whoever was stopped after the files moved goes on with the registry
    std::fs::write(w.b.join("resources.jsonl"), w.a.read("resources.jsonl").split_inclusive('\n').take(before.len()).collect::<String>()).unwrap();
    assert!(registered(&w.b).values().any(|t| t == "not there"));
    std::fs::write(w.b.join(".seogo/local/moves-registry"), "").unwrap();
    seogo::moves::tidy(&open(&w.b), std::time::Duration::ZERO);
    assert_eq!(registered(&w.b), after);
}

const FACES: [(&str, &str, &str); 2] = [("assets/faces/yun-haram/1.webp", "of 0002", "0002"), ("assets/faces/no-bada/1.webp", "of 0004", "0004")];

/// A folder without a number that two people would have one after the other: another PC
/// could not tell whose photos are in it.
#[test]
fn a_folder_that_somebody_else_has_is_not_taken() {
    let (bada, no_bada) = ("\u{BC14}\u{B2E4}", "\u{B178}\u{BC14}\u{B2E4}");
    let w = pair(&FACES, &[]);
    let before = tree(w.a.root());
    let swap = Req {
        changes: vec![
            change("0002", no_bada, Some("no-bada"), json!({HARAM: bada, "Yun Haram": "No Bada", "haram": "bada"})),
            change("0004", YUN, Some("yun-haram"), json!({bada: HARAM, "No Bada": "Yun Haram"})),
        ],
        ..Default::default()
    };
    let e = go(&w.a.ws, &swap, None).unwrap_err();
    assert!(e.contains("one after the other") && e.contains("assets/faces/no-bada"), "{e}");
    assert_eq!(tree(w.a.root()), before);
    // one after the other, but the other PC did not hear of the first
    let photos = registered(w.a.root());
    done(&w.a.ws, &yun());
    let mut second = Req { changes: vec![change("0004", YUN, Some("yun-haram"), json!({bada: HARAM, "No Bada": "Yun Haram"}))], ..Default::default() };
    let e = go(&w.a.ws, &second, None).unwrap_err();
    assert!(e.contains("Let every computer sync first") && e.contains("person 0002"), "{e}");
    // it did now, and the user says so
    both_have_all(&w, &photos);
    second.old_pcs = true;
    done(&w.a.ws, &second);
    let after = both_have_all(&w, &photos);
    assert_eq!(after["x-1 of 0004: assets/faces/yun-haram/1.webp"], "of 0004", "{after:#?}");
    // they sync without that: what another PC still has there stays, and it is said
    let w = pair(&FACES, &[]);
    done(&w.a.ws, &yun());
    done(&w.a.ws, &second);
    sync(w.a.root());
    let v = sync(&w.b);
    assert!(v["warnings"].to_string().contains("cannot tell whose they are"), "{v:#}");
    let there = w.b.join("assets/faces/yun-haram/1.webp");
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "of 0002");
    // and again until somebody looked after it
    let v = sync(&w.b);
    assert!(v["warnings"].to_string().contains("cannot tell whose they are"), "{v:#}");
    std::fs::rename(&there, w.b.join("assets/faces/yun-gaon-1.webp")).unwrap();
    std::fs::write(&there, "the photo of 0004").unwrap();
    let v = sync(&w.b);
    assert!(!v["warnings"].to_string().contains("cannot tell whose they are"), "{v:#}");
}

fn another_yun_gaon() -> (String, &'static str, String) {
    let hire = json!({"date": "2026-01-01", "recorded": "2026-01-01T09:00:05Z", "eid": "e0005", "op": "hire", "id": "0005", "folder": "0005-yun-gaon", "name": YUN_GAON, "tag": format!("x {YUN_GAON}"), "full": format!("{YUN_GAON} (Yun Gaon)")});
    (format!("{hire}\n"), "people/0005-yun-gaon/PROFILE.md", format!("# SOUL\n\n- \u{C774}\u{B984}\u{D45C}: x {YUN_GAON}\n"))
}

/// The folder it would become has files of somebody else in it.
#[test]
fn a_folder_with_files_in_it_is_not_joined() {
    let (hire, doc, text) = another_yun_gaon();
    let w = pair(&[FACES[0], ("assets/faces/yun-gaon/5.webp", "of 0005", "0005")], &[("+people.jsonl", &hire), (doc, &text)]);
    let before = tree(w.a.root());
    let e = go(&w.a.ws, &yun(), None).unwrap_err();
    assert!(e.contains("assets/faces/yun-gaon") && e.contains("Nothing was written") || e.contains("nothing was written"), "{e}");
    assert_eq!(tree(w.a.root()), before);
    // an empty one is no obstacle
    let w = pair(&FACES[..1], &[]);
    std::fs::create_dir_all(w.a.root().join("assets/faces/yun-gaon")).unwrap();
    let photos = registered(w.a.root());
    done(&w.a.ws, &yun());
    both_have_all(&w, &photos);
}

fn sol() -> Req {
    Req {
        changes: vec![change("0002", "\u{C724}\u{C194}", Some("yun-sol"), json!({HARAM: "\u{C194}", "Yun Haram": "Yun Sol", "haram": "sol"}))],
        ..Default::default()
    }
}

/// Another name on each PC. Whoever settles it by hand decides, and both get there.
#[test]
fn two_pcs_that_give_another_name_each() {
    let w = pair(&[], &[]);
    let photos = registered(w.a.root());
    done(&w.a.ws, &yun());
    sync(w.a.root());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    done(&open(&w.b), &sol());
    let v = seogo::sync::sync(&open(&w.b), false).unwrap();
    assert_eq!(v["ok"], false, "{v:#}");
    // by hand: all of this PC, on top of what came, with the lines of both in the ledger
    git(&w.b, &["merge", "-q", "-s", "ours", "--no-edit", "origin/main"]);
    let there = git(&w.b, &["show", "origin/main:people.jsonl"]);
    let here = std::fs::read_to_string(w.b.join("people.jsonl")).unwrap();
    let added: Vec<&str> = there.lines().filter(|l| !here.contains(l)).collect();
    assert_eq!(added.len(), 1, "{added:?}");
    let mut lines: Vec<&str> = here.lines().collect();
    let last = lines.pop().unwrap();
    std::fs::write(w.b.join("people.jsonl"), format!("{}\n{}\n{last}\n", lines.join("\n"), added[0])).unwrap();
    git(&w.b, &["checkout", "-q", "origin/main", "--", ".seogo/moves"]);
    git(&w.b, &["add", "-A"]);
    git(&w.b, &["commit", "-q", "-m", "settled by hand"]);
    sync(&w.b);
    let after = both_have_all(&w, &photos);
    assert!(after.keys().any(|k| k.contains("0002-yun-sol")), "{after:#?}");
    for root in [w.a.root(), &w.b] {
        let left: Vec<String> = tree(root).into_keys().filter(|k| k.contains("0002-yun-") && !k.contains("0002-yun-sol") && !k.starts_with("backup")).collect();
        assert_eq!(left, Vec::<String>::new());
    }
}

/// The same, and the line of one PC is taken out of the ledger. That PC still knows the name
/// that it gave, so the folders without a number go along too.
#[test]
fn the_ledger_may_forget_a_name_that_a_pc_gave() {
    let w = pair(&FACES[..1], &[]);
    let photos = registered(w.a.root());
    done(&w.a.ws, &yun());
    w.a.write("assets/faces/yun-gaon/2.webp", "nobody registered it");
    sync(w.a.root());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    done(&open(&w.b), &sol());
    assert_eq!(seogo::sync::sync(&open(&w.b), false).unwrap()["ok"], false);
    git(&w.b, &["merge", "-q", "-s", "ours", "--no-edit", "origin/main"]);
    git(&w.b, &["checkout", "-q", "origin/main", "--", ".seogo/moves"]);
    git(&w.b, &["add", "-A"]);
    git(&w.b, &["commit", "-q", "-m", "only the name of this PC"]);
    assert!(!std::fs::read_to_string(w.b.join("people.jsonl")).unwrap().contains("yun-gaon"));
    sync(&w.b);
    let v = sync(w.a.root());
    let t = tree(w.a.root());
    assert_eq!(text(&t, "assets/faces/yun-sol/1.webp"), "of 0002", "{v:#}");
    assert_eq!(text(&t, "assets/faces/yun-sol/2.webp"), "nobody registered it");
    assert!(!w.a.root().join("assets/faces/yun-gaon").exists() && !v.to_string().contains("left where they are"), "{v:#}");
    both_have_all(&w, &photos);
    // a PC that knows nothing of that name leaves the folder, and says so each time
    std::fs::remove_file(w.a.root().join(".seogo/local/moves-names.json")).unwrap();
    w.a.write("assets/faces/yun-gaon/3.webp", "late");
    for _ in 0..2 {
        let v = sync(w.a.root()).to_string();
        assert!(v.contains("left where they are") && v.contains("assets/faces/yun-gaon"), "{v}");
    }
    assert_eq!(w.a.read("assets/faces/yun-gaon/3.webp"), "late");
}

/// Another program makes files in the new folder while they are moved there: none is
/// written over, and what had no place is kept aside.
#[test]
fn a_file_that_comes_meanwhile_stays_on_the_other_pc() {
    let w = pair(&[], &[]);
    done(&w.a.ws, &yun());
    sync(w.a.root());
    let taken = w.b.join(NEW_PHOTOS[1]);
    let p = taken.clone();
    seogo::txn::fault::on("moves_file", move || {
        // (whichever file is the first: this one's place is taken before its turn or in it)
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "of another program").unwrap();
    });
    let v = sync(&w.b);
    assert_eq!(std::fs::read_to_string(&taken).unwrap(), "of another program");
    assert!(v["warnings"].to_string().contains("moved-aside"), "{v:#}");
    let aside = tree(&w.b.join(".seogo/local/moved-aside"));
    assert!(aside.values().any(|t| t == b"photo 1"), "{:?}", aside.keys());
}

/// A whole name of one word may be a word like any other: only where it can be nothing
/// else it is changed without asking.
#[test]
fn a_name_that_is_a_word_is_asked_about() {
    let hire = |id: &str, name: &str, slug: &str| {
        format!(
            "{}\n",
            json!({"date": "2026-01-01", "recorded": "2026-01-01T09:00:05Z", "eid": format!("e{id}"), "op": "hire", "id": id, "folder": format!("{id}-{slug}"), "name": name, "tag": format!("x {name}"), "full": name})
        )
    };
    let fx = fx();
    fx.write("people.jsonl", &(fx.read("people.jsonl") + &hire("0005", "Will", "will") + &hire("0006", "\u{D558}\u{B298}", "haneul")));
    for (folder, name) in [("0005-will", "Will"), ("0006-haneul", "\u{D558}\u{B298}")] {
        fx.write(&format!("people/{folder}/PROFILE.md"), &format!("# SOUL\n\n- \u{C774}\u{B984}\u{D45C}: x {name}\n"));
    }
    fx.write(
        "rooms.jsonl",
        &(fx.read("rooms.jsonl")
            + "{\"date\": \"2026-01-01\", \"op\": \"open\", \"id\": \"03\", \"folder\": \"03-meeting\", \"name\": \"\u{D68C}\u{C758}\"}\n"),
    );
    fx.write("rooms/03-meeting/ROOM.md", "# \u{D68C}\u{C758}\n");
    let texts = "Will you come? Will comes.\n\u{D558}\u{B298}\u{C740} \u{D30C}\u{B797}\u{B2E4}. \u{D558}\u{B298} \u{C0C9} \u{C637}.\n\u{D68C}\u{C758}\u{B97C} \u{C2DC}\u{C791}\u{D55C}\u{B2E4}. \u{D68C}\u{C758}\u{B294} \u{C5F4} \u{C2DC}\u{B2E4}.\nHome \u{D654}\u{BA74}\u{C744} \u{C5F0}\u{B2E4}. Go Home.\n";
    fx.write("docs/a.md", texts);
    fx.write("docs/b.md", "\u{C724}\u{D558}\u{B78C}\u{C740} \u{C628}\u{B2E4}. Yun Haram comes.\n");
    remember(&fx.ws, "0001", "\u{D558}\u{B298}\u{C744} \u{BCF4}\u{BA70} \u{AC78}\u{C5C8}\u{B2E4}. \u{D68C}\u{C758}\u{AC00} \u{AE38}\u{C5C8}\u{B2E4}.");
    let ws = open(fx.root());
    for c in [
        change("0005", "Max", Some("max"), json!({})),
        change("0006", "\u{BC14}\u{B78C}", Some("baram"), json!({})),
        change("03", "\u{AE30}\u{D68D}", Some("plan"), json!({})),
        change("01", "Studio", Some("studio"), json!({})),
    ] {
        let r = Req { changes: vec![c], ..Default::default() };
        let v = go(&ws, &r, None).unwrap();
        let of = |list: &str, path: &str| v[list]["shown"].as_array().into_iter().flatten().filter(|x| x["path"] == path).count();
        assert_eq!(of("lines", "docs/a.md"), 0, "changed without a question: {v:#}");
        assert!(of("choose", "docs/a.md") > 0, "{v:#}");
        assert_eq!(v["memories"]["shown"].as_array().map_or(0, Vec::len), 0, "{v:#}");
    }
    // in the text about them, and with a family name, it is certain
    let v = go(&ws, &Req { changes: vec![change("0006", "\u{BC14}\u{B78C}", Some("baram"), json!({}))], choose: Some(json!([])), ..Default::default() }, None)
        .unwrap();
    assert!(v["lines"].to_string().contains("people/0006-haneul/PROFILE.md"), "{v:#}");
    let v = go(&ws, &yun(), None).unwrap();
    assert!(v["lines"].to_string().contains("docs/b.md"), "{v:#}");
}

/// Records that seogo only reads keep the old name: that is said, and which relation ends.
#[test]
fn records_that_stay_are_named() {
    let add = "\n[[types]]\nname = \"team\"\nlabel = \"{title}\"\n[[types.sources]]\nkind = \"records\"\npath = \"teams.json\"\nkey = \"id\"\n\n[[relations]]\nkind = \"field\"\nname = \"led_by\"\nfrom = \"team\"\nto = \"person\"\nfield = \"lead\"\ntarget_field = \"name\"\n";
    let fx = fx();
    let teams = format!("[{{\"id\": \"t1\", \"title\": \"{YUN} \u{D300}\", \"lead\": \"{YUN}\"}}]\n");
    fx.write("teams.json", &teams);
    fx.write("seogo.toml", &(fx.read("seogo.toml") + add));
    let ws = open(fx.root());
    let v = go(&ws, &yun(), None).unwrap();
    assert!(v["stays"].to_string().contains("teams.json") && v["afterwards"].to_string().contains("teams.json"), "{v:#}");
    assert_eq!(v["lost_relations"], json!([{"relation": "led_by", "from": "team t1", "to": "person 0002"}]), "{v:#}");
    done(&ws, &yun());
    assert_eq!(fx.read("teams.json"), teams);
}

/// Another spelling of the same name in capitals and small letters: the photo is moved to
/// what is the same place on many systems.
#[test]
fn only_other_capitals() {
    let fx = fx();
    fx.write("people/0003-weber-hana/Hana Weber.webp", "h");
    let ws = open(fx.root());
    let r = Req { changes: vec![change("0003", "HANA Weber", Some("weber-hana"), json!({"Hana": "HANA", "hana": null}))], ..Default::default() };
    done_as_tool(&ws, &r);
    let names = || tree(fx.root()).into_keys().filter(|k| k.contains("Weber.webp")).collect::<Vec<_>>();
    assert_eq!(names(), ["people/0003-weber-hana/HANA Weber.webp"]);
    undo_last(&ws).unwrap();
    assert_eq!(names(), ["people/0003-weber-hana/Hana Weber.webp"]);
}

/// Ended while the photos were moved, and a new file came to an old place: nothing is
/// written over, and it is said where the photo is until then.
#[test]
fn a_new_file_in_the_old_place_of_a_photo() {
    let fx = fx();
    let code = answer(&cli(fx.root()).output().unwrap())["confirm"].as_str().unwrap().to_string();
    let o = cli(fx.root()).args(["--confirm", &code]).env("SEOGO_TEST_DIE", "txn_move#5@0").output().unwrap();
    assert!(!o.status.success());
    let gone: Vec<&str> = PHOTOS.into_iter().filter(|p| !fx.root().join(p).exists()).collect();
    assert!(!gone.is_empty());
    for p in &gone {
        fx.write(p, "saved anew");
    }
    let o = common::seogo()
        .arg("--workspace")
        .arg(fx.root())
        .args(["call", "memory_add", "--json", r#"{"id":"0003","text":"x","room":"Home","actor":"t"}"#])
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let all = tree(fx.root());
    let waiting: Vec<&String> = all.keys().filter(|k| k.contains(".seogo-move-")).collect();
    assert!(!o.status.success() && !waiting.is_empty(), "{said}");
    for w in waiting {
        assert!(said.contains(w.rsplit('/').next().unwrap()), "{w} is not named: {said}");
    }
    for p in gone {
        assert_eq!(fx.read(p), "saved anew");
        assert!(said.contains(p), "{p} is not named: {said}");
    }
}

/// Another program has a photo open: nothing is done, and it is said which one.
#[cfg(windows)]
#[test]
fn a_photo_that_is_open() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let fx = fx();
    let before = tree(fx.root());
    let code = go(&fx.ws, &yun(), None).unwrap()["confirm"].as_str().unwrap().to_string();
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(fx.root().join(PHOTOS[1])).unwrap();
    let e = go(&fx.ws, &yun(), Some(&code)).unwrap_err();
    assert!(e.contains("yun-haram-representative.webp"), "{e}");
    assert_eq!(differs(&before, &tree(fx.root())), Vec::<String>::new());
    drop(held);
    assert_eq!(go(&fx.ws, &yun(), Some(&code)).unwrap()["ok"], true);
}

/// A picture of the same size and time is in the new place, with and without a hash in the
/// registry: whether it is taken for the one that was moved.
fn same_size_and_time_in_the_new_place(same: bool) {
    for hashes in [true, false] {
        let w = two_registries(&[]);
        if hashes {
            with_hashes(&w);
        }
        let (old, place) = (w.b.join(PHOTOS[1]), w.b.join(NEW_PHOTOS[1]));
        std::fs::create_dir_all(place.parent().unwrap()).unwrap();
        let was = std::fs::read(&old).unwrap();
        std::fs::write(&place, if same { was.clone() } else { vec![b'x'; was.len()] }).unwrap();
        let at = std::fs::metadata(&old).unwrap().modified().unwrap();
        std::fs::File::options().write(true).open(&place).unwrap().set_modified(at).unwrap();
        done(&w.a.ws, &yun());
        sync(w.a.root());
        let v = sync(&w.b).to_string();
        let now = registered(&w.b);
        let path = if same { NEW_PHOTOS[1] } else { PHOTOS[1] };
        assert!(v.contains("r-1 (") != same && now.contains_key(&format!("r-1 of 0002: {path}")), "{hashes} {same}: {v} {now:#?}");
    }
}

/// It is not the one that was moved, as that is still where it was put aside.
#[test]
fn another_picture_with_the_same_size_and_time_is_not_followed() {
    same_size_and_time_in_the_new_place(false);
}

/// Another program had copied the picture there already.
#[test]
fn a_copy_of_the_picture_in_the_new_place_is_followed() {
    same_size_and_time_in_the_new_place(true);
}
