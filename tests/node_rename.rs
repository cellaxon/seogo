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
    assert!(v["notice"].as_str().unwrap().contains("let every PC sync"), "{v:#}");
    done(&w.a.ws, &yun());
    sync(w.a.root());
    let v = sync(&w.b);
    assert!(v.to_string().contains("went to the folder with the new name"), "{v:#}");
    // what only that PC remembers is changed there, by a word of its own
    assert!(v.to_string().contains("1 memories that only this PC has"), "{v:#}");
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
