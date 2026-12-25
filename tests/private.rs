//! Private memory (`memory = "private"` on the record of an owner): its text is
//! looked for everywhere a workspace keeps something, git included.

mod common;
#[path = "common/repository.rs"]
mod repository;
#[path = "common/running.rs"]
mod running;

use repository::{git, repository};
use running::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const OWNER: &str = "me-private";
/// In every private text, and nowhere else.
const MARK: &str = "Zanzibar";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Store {
    Markdown,
    /// With a server that answers a write before it is in the files.
    Early,
    Sqlite,
}
use Store::*;

/// Where the entry files are that git may have.
fn folder(s: Store) -> &'static str {
    if s == Sqlite { "mem-export" } else { "memories" }
}

/// The fixture with a public owner `me` and a private one.
fn world(s: Store) -> common::Fx {
    let mut fx = repository();
    let types = format!(
        "[[types]]\nname = \"me\"\n[[types.sources]]\nkind = \"inline\"\nrecords = [\n  {{ id = \"me\", name = \"Me\" }},\n  {{ id = \"{OWNER}\", name = \"Me, private\", memory = \"private\" }},\n]\n\n[[relations]]\n"
    );
    let mut cfg = fx.read("seogo.toml").replacen("[[relations]]\n", &types, 1).replacen(
        "owner_types = [\"person\"]\nallowed",
        "owner_types = [\"person\", \"me\"]\nallowed",
        1,
    );
    if s == Sqlite {
        cfg = cfg.replacen("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"mem.db\"", 1);
    }
    fx.write("seogo.toml", &cfg);
    git(fx.root(), &["commit", "-q", "-am", "owners"]);
    git(fx.root(), &["push", "-q"]);
    if s == Early {
        let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
        let local = fx.dir.path().join("config").join("workspaces").join(name);
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, "[accept]\nmode = \"async\"\n").unwrap();
    }
    fx.ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    fx
}

fn ok(fx: &common::Fx, tool: &str, args: Value) -> Value {
    let (code, v, err) = call(fx, tool, &args, &[]);
    assert_eq!(code, 0, "{tool}: {v} {err}");
    v
}

fn add(fx: &common::Fx, owner: &str, text: &str) -> String {
    let v = ok(fx, "memory_add", hr(fx, json!({"id": owner, "text": text})));
    v["item"]["id"].as_str().unwrap().to_string()
}

fn cli(fx: &common::Fx, args: &[&str]) -> Value {
    let (code, v, err) = run(fx, args, "");
    assert_eq!(code, 0, "{args:?}: {v} {err}");
    v
}

fn holds(data: &[u8], what: &str) -> bool {
    data.windows(what.len()).any(|w| w.eq_ignore_ascii_case(what.as_bytes()))
}

/// Every file below `dir` that has `what` in its bytes, by its path from there.
fn files_with(dir: &Path, what: &str) -> Vec<String> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() { walk(&e.path(), out) } else { out.push(e.path()) }
        }
    }
    let mut all = Vec::new();
    walk(dir, &mut all);
    // (a lock another process holds cannot be read on Windows, and has nothing in it)
    all.retain(|p| std::fs::read(p).is_ok_and(|b| holds(&b, what)));
    let mut v: Vec<String> = all.iter().map(|p| p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/")).collect();
    v.sort();
    v
}

/// Whatever git has: every object, also one that no commit names, and what is
/// staged; here and in the remote.
fn in_git(fx: &common::Fx, what: &str) -> bool {
    [fx.root().to_path_buf(), fx.dir.path().join("remote.git")].iter().any(|d| {
        let o = std::process::Command::new("git").args(["cat-file", "--batch-all-objects", "--batch"]).current_dir(d).output().unwrap();
        assert!(o.status.success() && !o.stdout.is_empty());
        holds(&o.stdout, what)
    })
}

fn messages(fx: &common::Fx) -> String {
    git(fx.root(), &["log", "--all", "--format=%B"])
}

#[test]
fn a_private_entry_is_in_no_commit_and_no_message() {
    std::thread::scope(|s| {
        for store in [Markdown, Early, Sqlite] {
            s.spawn(move || stays_out(store));
        }
    });
}

fn stays_out(store: Store) {
    let fx = world(store);
    let server = (store != Markdown).then(|| serve(&fx));
    let public = add(&fx, "me", "Likes green tea.");
    let v = ok(&fx, "memory_add", hr(&fx, json!({"id": OWNER, "text": "The Zanzibar matter."})));
    assert_eq!(v["private"], true, "{v}");
    // it is not answered before it is in place: no log ever has it
    assert_ne!(v["status"], "accepted", "{v}");
    let id = v["item"]["id"].as_str().unwrap().to_string();
    let v = ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter is settled."})));
    // no older text is kept as an entry
    assert_eq!((v["item"]["id"].as_str().unwrap(), &v["archived"]), (id.as_str(), &Value::Null), "{v}");
    let other = add(&fx, OWNER, "Zanzibar again.");
    ok(&fx, "memory_forget", hr(&fx, json!({"id": other, "reason": "Zanzibar is over"})));

    let c = cli(&fx, &["commit"]);
    assert_eq!(c["ok"], true, "{store:?} {c}");
    let all = c.to_string();
    assert!(!all.contains(MARK) && !all.contains(OWNER), "{store:?} {c}");
    let s = cli(&fx, &["sync", "--push", "--yes"]);
    assert_eq!((&s["ok"], &s["push"]["pushed"]), (&json!(true), &json!(true)), "{store:?} {s}");
    assert!(!in_git(&fx, MARK), "{store:?}");
    let messages = messages(&fx);
    assert!(!messages.contains(OWNER) && !messages.contains(&id), "{store:?} {messages}");
    // the rest goes on, the rules too, and nothing is left over
    let tracked = git(fx.root(), &["ls-files"]);
    assert!(tracked.contains(&format!("{}/me/{public}.md", folder(store))) && !tracked.contains(&format!("{OWNER}/")), "{store:?} {tracked}");
    assert!(git(fx.root(), &["show", "HEAD:.gitignore"]).contains(&format!("/{}/{OWNER}/", folder(store))));
    assert_eq!(git(fx.root(), &["status", "--porcelain"]), "", "{store:?}");
    drop(server);

    // a person adds everything: with either rule alone, and with both gone after
    // seogo has made them again
    let staged = || {
        git(fx.root(), &["add", "-A"]);
        let v = git(fx.root(), &["ls-files"]);
        git(fx.root(), &["reset", "-q", "--hard"]);
        v
    };
    let inner = fx.root().join(folder(store)).join(OWNER).join(".gitignore");
    fx.write(".gitignore", "/.seogo/local/\n/mem.db*\n");
    assert!(!staged().contains(&format!("{OWNER}/")), "{store:?}");
    std::fs::remove_file(&inner).unwrap();
    assert!(!staged().contains(&format!("{OWNER}/")), "{store:?}");
    fx.write(".gitignore", "/.seogo/local/\n/mem.db*\n!/memories/**\n");
    add(&fx, OWNER, "Zanzibar once more.");
    assert!(inner.is_file());
    assert!(!in_git(&fx, MARK), "{store:?}");
    assert!(!staged().contains(&format!("{OWNER}/")), "{store:?}");
}

/// Without any rule seogo still commits none of it, says so, and closes the folder.
#[test]
fn without_a_rule_seogo_leaves_it_out_and_says_so() {
    let fx = world(Markdown);
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    std::fs::remove_file(fx.root().join("memories").join(OWNER).join(".gitignore")).unwrap();
    fx.write(".gitignore", "/.seogo/local/\n");
    let check = cli(&fx, &["check"]);
    assert!(check["warnings"].to_string().contains("no rule keeps private memory out of git"), "{check}");
    let c = cli(&fx, &["commit"]);
    assert!(c["notes"].to_string().contains("no rule keeps private memory out of git"), "{c}");
    assert!(!in_git(&fx, MARK) && !messages(&fx).contains(OWNER));
    assert_eq!(git(fx.root(), &["status", "--porcelain", "--untracked-files=all", "memories"]), "");
    // the file as an older seogo committed it, or `git add -f`
    let file = format!("memories/{OWNER}/{id}.md");
    git(fx.root(), &["add", "-f", &file]);
    git(fx.root(), &["commit", "-q", "-m", "by hand"]);
    let (_, check, _) = run(&fx, &["check"], "");
    assert!(check["ok"] == false && check["errors"].to_string().contains("private memory are in git"), "{check}");
    // it is not changed there either: `git commit -a` would take the new text
    let (code, v, _) = call(&fx, "memory_update", &hr(&fx, json!({"id": id, "text": "Zanzibar two."})), &[]);
    assert!(code != 0 && v.to_string().contains("nothing was written"), "{v}");
    assert!(!fx.read(&file).contains("two"));
    let push = |fx: &common::Fx| run(fx, &["sync", "--push", "--yes"], "").1;
    assert_ne!(push(&fx)["push"]["pushed"], true);
    // taken out of git, but the commit before is not pushed yet
    git(fx.root(), &["rm", "-q", "--cached", &file]);
    git(fx.root(), &["commit", "-q", "-m", "out"]);
    let v = push(&fx);
    assert!(v["push"]["error"].as_str().is_some_and(|e| e.contains("not pushed yet has private memory")), "{v}");
    assert!(!holds(&std::process::Command::new("git").args(["log", "-p"]).current_dir(fx.dir.path().join("remote.git")).output().unwrap().stdout, MARK));
    git(fx.root(), &["reset", "-q", "--soft", "origin/main"]);
    git(fx.root(), &["commit", "-q", "--allow-empty", "-m", "anew"]);
    assert_eq!(push(&fx)["push"]["pushed"], true);
    assert_eq!(ok(&fx, "memory_list", json!({"id": OWNER}))["count"], 1);
}

/// The word does nothing on a record that is not in `seogo.toml`: such an owner
/// gets no memory rather than a public one.
#[test]
fn an_owner_that_only_looks_private_gets_nothing() {
    let fx = world(Markdown);
    let cfg = fx.read("seogo.toml").replacen("owner_types = [\"person\", \"me\"]", "owner_types = [\"person\", \"room\"]", 1);
    fx.write("seogo.toml", &cfg.replacen("{ id = \"home\", room_name = \"Home\" }", "{ id = \"home\", room_name = \"Home\", memory = \"PRIVATE\" }", 1));
    let v = ok(&fx, "memory_add", hr(&fx, json!({"id": "home", "text": "Any capitals do."})));
    assert_eq!(v["private"], true, "{v}");
    fx.write("rooms/01-dev.md", &fx.read("rooms/01-dev.md").replacen("- Room name:", "- Memory: private\n- Room name:", 1));
    let cfg = fx.read("seogo.toml").replacen(
        "extract = [{ field = \"room_name\"",
        "extract = [{ field = \"memory\", pattern = '^- Memory:\\s*(.+)$' }, { field = \"room_name\"",
        1,
    );
    fx.write("seogo.toml", &cfg);
    let (code, v, _) = call(&fx, "memory_add", &hr(&fx, json!({"id": "01", "text": "The Zanzibar matter."})), &[]);
    assert!(code != 0 && v.to_string().contains("nothing was written"), "{v}");
    assert_eq!(files_with(&fx.root().join("memories"), MARK), Vec::<String>::new());
    let (_, check, _) = run(&fx, &["check"], "");
    assert!(check["errors"].to_string().contains("has no effect there"), "{check}");
}

/// The text everywhere but in git: workspace, state, log and settings folders.
fn anywhere(fx: &common::Fx) -> Vec<String> {
    let mut v = files_with(fx.dir.path(), MARK);
    v.retain(|p| !p.starts_with("copy/") && !p.starts_with("nas/"));
    v
}

fn forget(fx: &common::Fx, id: &str) -> Value {
    let ask = ok(fx, "memory_forget", hr(fx, json!({"id": id, "reason": "asked to", "purge": true})));
    assert!(ask["confirmation_required"].is_string() && !ask.to_string().contains(MARK), "{ask}");
    assert!(!anywhere(fx).is_empty());
    ok(fx, "memory_forget", hr(fx, json!({"id": id, "reason": "asked to", "purge": true, "confirm": ask["confirm"]})))
}

#[test]
fn a_purged_entry_is_nowhere_and_stays_away() {
    std::thread::scope(|s| {
        for store in [Markdown, Early, Sqlite] {
            s.spawn(move || goes_for_good(store));
        }
    });
}

fn goes_for_good(store: Store) {
    let fx = world(store);
    let private = fx.read("seogo.toml");
    // written while the owner was not private yet: with older texts as entries of
    // their own, and with an accept log in the log and in a file of its own
    fx.write("seogo.toml", &private.replacen(", memory = \"private\"", "", 1));
    let mut server = (store != Markdown).then(|| serve(&fx));
    let first = hr(&fx, json!({"id": OWNER, "text": "The Zanzibar matter.", "request_id": "first-zz-1"}));
    let v = ok(&fx, "memory_add", first.clone());
    if store == Early {
        assert_eq!(v["status"], "accepted", "{v}");
    }
    let v = ok(&fx, "memory_update", hr(&fx, json!({"id": v["item"]["id"], "text": "The Zanzibar matter, again."})));
    assert!(v["archived"].is_object(), "{v}");
    let id = v["item"]["id"].as_str().unwrap().to_string();
    fx.write("seogo.toml", &private);
    ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter \"settled\"\nin two lines."})));
    let keep = add(&fx, OWNER, "Something else.");
    // one that waits to be added
    let e = seogo::pending::MemoryEntry {
        owner: OWNER.into(),
        text: "The Zanzibar matter.".into(),
        date: "2026-01-05".into(),
        source: "t".into(),
        room: "HR".into(),
        actor: "t".into(),
        ..Default::default()
    };
    seogo::pending::enqueue(fx.root(), &e, "busy").unwrap();

    // a public one is in git: that cannot be taken back
    let public = add(&fx, "me", "Likes green tea.");
    let (code, v, _) = call(&fx, "memory_forget", &hr(&fx, json!({"id": public, "reason": "x", "purge": true})), &[]);
    assert!(code != 0 && v.to_string().contains("only entries of a private owner"), "{v}");
    let (_, v, _) = call(&fx, "memory_forget", &hr(&fx, json!({"id": id, "reason": "x", "purge": true, "confirm": "000000000000"})), &[]);
    assert!(v["confirmation_required"].is_string() && v["purged"].is_null(), "{v}");

    let v = forget(&fx, &id);
    assert_eq!(v["purged"].as_array().map(Vec::len), Some(2), "{store:?} {v}");
    assert!(v["left"].is_null() && v["notes"].is_null(), "{store:?} {v}");
    assert_eq!(anywhere(&fx), Vec::<String>::new(), "{store:?}");
    // the client did not see its answer and asks again
    let v = ok(&fx, "memory_add", first);
    assert_eq!((&v["purged"], &v["repeated"]), (&json!(true), &json!(true)), "{store:?} {v}");
    cli(&fx, &["sync"]);
    if server.take().is_some() {
        server = Some(serve(&fx));
    }
    cli(&fx, &["memory", "pending", "--apply"]);
    let v = ok(&fx, "memory_list", json!({"id": OWNER, "status": "all"}));
    assert_eq!((&v["count"], &v["items"][0]["id"]), (&json!(1), &json!(keep)), "{store:?} {v}");
    assert_eq!(anywhere(&fx), Vec::<String>::new(), "{store:?}");
    assert!(!in_git(&fx, MARK));
    // a second time cleans again and says that there was nothing
    let v = ok(&fx, "memory_forget", hr(&fx, json!({"id": id, "reason": "x", "purge": true})));
    assert_eq!(v["already"], json!(id), "{v}");
    drop(server);
}

/// A copy in the mirror needs a word of its own, follows a change, and goes with the entry.
#[test]
fn the_mirror_has_a_private_entry_only_when_allowed() {
    let fx = world(Markdown);
    let nas = fx.dir.path().join("nas");
    std::fs::create_dir_all(&nas).unwrap();
    fx.write(".seogo/setup.toml", "[resources.mirror]\nenabled = true\n[[resources.tracking]]\npath = \"memories/me-private/**\"\nstore = \"exclude\"\n");
    let local = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let local = fx.dir.path().join("config/workspaces").join(local);
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", nas.to_string_lossy().replace('\\', "/"))).unwrap();
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    let old = fx.read(&format!("memories/{OWNER}/{id}.md"));
    // doctor says once that there is no copy
    let doctor = |fx: &common::Fx| run(fx, &["doctor"], "").1.to_string();
    assert!(doctor(&fx).contains("private memory is on this PC only") && !doctor(&fx).contains("private memory is on this PC only"));
    let m = cli(&fx, &["mirror"]);
    assert_eq!((&m["private"]["allowed"], files_with(&nas, MARK).len()), (&json!(false), 0), "{m}");
    cli(&fx, &["mirror", "--private", "yes"]);
    assert_eq!(cli(&fx, &["mirror"])["private"]["to_mirror"], 1);
    ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter is settled."})));
    let m = cli(&fx, &["mirror"]);
    assert_eq!((&m["private"]["to_mirror"], &m["differ"]), (&json!(1), &json!([])), "{m}");
    let copy = nas.join("memories").join(OWNER).join(format!("{id}.md"));
    assert!(std::fs::read_to_string(&copy).unwrap().contains("is settled"));
    // a lost entry comes back from there
    std::fs::remove_file(fx.root().join("memories").join(OWNER).join(format!("{id}.md"))).unwrap();
    assert_eq!(cli(&fx, &["mirror"])["private"]["from_mirror"], 1);
    // one that was deleted for good does not, also when another PC puts it there again
    let v = forget(&fx, &id);
    assert!(v["left"].is_null() && files_with(&nas, MARK).is_empty(), "{v}");
    std::fs::write(&copy, old).unwrap();
    cli(&fx, &["sync"]);
    assert_eq!((files_with(&nas, MARK), anywhere(&fx)), (Vec::new(), Vec::new()));
    assert_eq!(ok(&fx, "memory_list", json!({"id": OWNER, "status": "all"}))["count"], 0);
}

#[test]
fn an_export_has_private_entries_only_when_asked_for_them() {
    for store in [Markdown, Sqlite] {
        let fx = world(store);
        let id = add(&fx, OWNER, "The Zanzibar matter.");
        add(&fx, "me", "Likes green tea.");
        let to = |n: &str| format!("markdown:{}", fx.dir.path().join("copy").join(n).to_string_lossy());
        let v = cli(&fx, &["export", "--to", &to("all")]);
        assert_eq!((&v["left_out"], files_with(&fx.dir.path().join("copy"), MARK).len()), (&json!(1), 0), "{v}");
        let v = cli(&fx, &["export", "--private-only", "--to", &to("mine")]);
        assert_eq!(v["target_entries_after"], 1, "{v}");
        assert_eq!(files_with(&fx.dir.path().join("copy"), MARK), [format!("mine/{OWNER}/{id}.md")]);
        // on this PC it was deleted since: the copy does not bring it back
        forget(&fx, &id);
        let store = if store == Sqlite {
            format!("sqlite:{}", fx.root().join("mem.db").display())
        } else {
            format!("markdown:{}", fx.root().join("memories").display())
        };
        let v = cli(&fx, &["migrate", "--from", &to("mine"), "--to", &store, "--merge"]);
        assert_eq!(v["purged_before"], 1, "{v}");
        assert_eq!(anywhere(&fx), Vec::<String>::new());
    }
}

/// A server that has the entry in memory, with a change that is not in the file yet,
/// does not write it back after another process deleted it for good.
#[test]
fn a_server_that_still_has_a_purged_entry_drops_it() {
    use seogo::memory::sqlite::SqliteStore;
    use seogo::memory::sqlite_mem::MemSqliteStore;
    use seogo::memory::{Backend as _, Change, MemoryItem};
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("mem.db");
    let item = |text: &str, n: u32| MemoryItem {
        id: "x-1".into(),
        owner: OWNER.into(),
        text: text.into(),
        tags: vec![],
        date: "2026-01-05".into(),
        created: "t1".into(),
        updated: format!("t{n}"),
        status: "active".into(),
        source: String::new(),
        reason: String::new(),
        expires: String::new(),
    };
    let server = MemSqliteStore::open(&db).unwrap();
    server.apply(OWNER, &[Change::Insert(item("The Zanzibar matter.", 1))]).unwrap();
    server.sync_now().unwrap();
    let change = Change::Replace { item: item("The Zanzibar matter, again.", 2), old: Box::new(item("The Zanzibar matter.", 1)) };
    server.apply(OWNER, &[change]).unwrap();
    std::fs::write(d.path().join(".locks/purged"), "x-1\n").unwrap();
    let file = SqliteStore::open(&db).unwrap();
    file.purge(OWNER, &["x-1".into()]).unwrap();
    // what waits is no entry for others either
    assert!(file.accepted().unwrap().0.is_empty());
    server.sync_now().unwrap();
    assert!(server.all().unwrap().is_empty() && file.all().unwrap().is_empty());
    file.purge(OWNER, &["x-1".into()]).unwrap();
    assert_eq!(files_with(d.path(), MARK), Vec::<String>::new());
    // nor does the next server take it from the file of one that was killed
    server.apply(OWNER, &[Change::Insert(item("The Zanzibar matter.", 3))]).unwrap();
    server.abandon();
    assert!(!files_with(d.path(), MARK).is_empty());
    assert!(MemSqliteStore::open(&db).unwrap().all().unwrap().is_empty());
    assert_eq!(files_with(d.path(), MARK), Vec::<String>::new());
}

/// Every answer that nobody asked this owner's memory for: at most it says that there is some.
#[test]
fn no_list_and_no_search_shows_a_private_text() {
    std::thread::scope(|s| {
        for store in [Markdown, Early, Sqlite] {
            s.spawn(move || shows_nothing(store));
        }
    });
}

fn shows_nothing(store: Store) {
    let fx = world(store);
    let bundle = "\n[[bundles]]\nname = \"mine\"\ntarget = \"room\"\n[[bundles.cases]]\nmembers_all = \"me\"\nmemories = true\nitem_heading = \"## {name}\"\n";
    fx.write("seogo.toml", &(fx.read("seogo.toml") + bundle));
    let _server = (store != Markdown).then(|| serve(&fx));
    let public = add(&fx, "me", "Likes green tea.");
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    // the same twice, and one that is over
    add(&fx, OWNER, "Zanzibar tickets.");
    let other = add(&fx, OWNER, "Zanzibar tea.");
    ok(&fx, "memory_forget", hr(&fx, json!({"id": other, "reason": "Zanzibar is over"})));
    ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter is settled."})));

    // (a read must see the writes that were answered early)
    let ask = |tool: &str, args: Value| {
        let (_, v, err) = call(&fx, tool, &args, &[]);
        let all = format!("{v}{err}");
        assert!(!all.contains("invalid param") && !all.contains("unknown tool"), "{tool} {args}: {all}");
        // what was asked for comes back in some answers, in the words of the question
        assert!(!all.contains("Zanzibar matter") && !all.contains("Zanzibar t") && !all.contains("Zanzibar is"), "{store:?} {tool} {args}: {all}");
        v
    };
    let undo = ask("workspace_undo", hr(&fx, json!({})));
    assert!(undo.to_string().contains(&format!("{OWNER}: 1 private memory")) && undo.to_string().contains("green tea"), "{undo}");
    for tool in ["node_search", "memory_search"] {
        let v = ask(tool, json!({"text": "Zanzibar"}));
        assert!(v["count"] == 0 && v["private_note"].as_str().is_some_and(|n| n.contains(OWNER)), "{store:?} {tool}: {v}");
        let v = ask(tool, json!({"text": "green"}));
        assert_eq!(v["count"], 1, "{store:?} {tool}: {v}");
    }
    let v = ask("memory_list", json!({"status": "all"}));
    assert_eq!((&v["count"], &v["items"][0]["id"]), (&json!(1), &json!(public)), "{store:?} {v}");
    let v = ask("node_get", json!({"type": "memory", "docs": ["text"]}));
    assert_eq!(v["count"], 1, "{store:?} {v}");
    ask("node_get", json!({"type": "memory", "filter": {"not": {"owner": "me"}}, "docs": ["text"]}));
    ask("node_get", json!({"id": "Zanzibar"}));
    ask("node_get", json!({"id": OWNER}));
    ask("node_related", json!({"id": OWNER, "depth": 3}));
    ask("context_bundle", json!({"name": "mine", "target": "home"}));
    ask("memory_add", hr(&fx, json!({"id": "nobody-zz", "text": "x"})));
    ask("workspace_guide", json!({"topic": "interview"}));
    ask("workspace_guide", json!({}));
    ask("workspace_check", json!({}));
    ask("workspace_types", json!({}));
    ask("node_query", json!({"type": "memory", "fields": ["text"]}));
    for args in [
        &["memory", "review"][..],
        &["summary"],
        &["summary", "--json"],
        &["doctor"],
        &["check"],
        &["commit", "--dry-run"],
        &["memory", "list"],
        &["search", "Zanzibar"],
    ] {
        let (_, v, err) = run(&fx, args, "");
        assert!(!format!("{v}{err}").contains(MARK), "{store:?} {args:?}: {v} {err}");
    }
    assert_eq!(cli(&fx, &["memory", "review"])["private"][OWNER], 3);
    let text = seogo::tools::bundle(&fx.ws, "mine", "home", &["me".into(), OWNER.into()], &[]).unwrap();
    assert!(text.contains("green tea") && !text.contains(MARK) && text.contains("private, not shown here"), "{text}");

    // who names the owner gets them
    assert_eq!(ok(&fx, "memory_search", json!({"text": "Zanzibar", "id": OWNER}))["count"], 2, "{store:?}");
    let filter = json!({"owner": [OWNER, "me"]});
    assert_eq!(ok(&fx, "node_search", json!({"text": "Zanzibar", "type": "memory", "filter": filter}))["count"], 3, "{store:?}");
    assert_eq!(ok(&fx, "node_get", json!({"type": "memory", "id": id, "docs": ["text"]}))["id"], json!(id));

    // on this PC it is in the store, and until it is deleted for good in what undoes and repeats a write
    let place = |p: &String| {
        let state = p.contains("/undo/") || p.contains("/requests/");
        state || p.contains(&format!("memories/{OWNER}/")) || p.contains("/mem.db")
    };
    let elsewhere: Vec<String> = anywhere(&fx).into_iter().filter(|p| !place(p)).collect();
    assert_eq!(elsewhere, Vec::<String>::new(), "{store:?}");
    cli(&fx, &["sync"]);
    assert!(!in_git(&fx, MARK));
}

/// Somebody adds a new folder to git at once, before the first memory: the
/// database and the private folder are left out from the start.
#[test]
fn a_new_folder_has_the_rules_before_the_first_entry() {
    common::isolate_state();
    for (backend, folder) in [("markdown", "memories"), ("sqlite", "memory-export")] {
        let d = tempfile::tempdir().unwrap();
        let some = |s: &str| Some(s.to_string());
        let o = seogo::server::InitOptions {
            preset: some("personas"),
            starter: some("yes"),
            lang: some("en"),
            access: some("full"),
            private: some("yes"),
            memory: some(backend),
            port: some("47999"),
            ..Default::default()
        };
        seogo::server::init_options(d.path(), &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
        git(d.path(), &["init", "-q"]);
        let staged = || {
            git(d.path(), &["add", "-A"]);
            git(d.path(), &["ls-files"])
        };
        let before = staged();
        assert!(before.contains("seogo.toml") && !before.contains("memory.db"), "{before}");
        let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
        let add = |owner, text| seogo::tools::memory_add(&ws, seogo::tools::NewMemory { owner, text, source: "t", ..Default::default() }).unwrap();
        assert_eq!(add("user-private", "The Zanzibar matter.")["private"], true);
        assert!(std::fs::read_to_string(d.path().join(".gitignore")).unwrap().contains(&format!("/{folder}/user-private/")));
        assert_eq!(staged(), before);
    }
}
