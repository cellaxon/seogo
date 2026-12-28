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
    assert!(doctor(&fx).contains("private memory is on this computer only") && !doctor(&fx).contains("private memory is on this computer only"));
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
            starter: some("one"),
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

// ------------------------------------------------------------ out of git, and a sync

type Texts = std::collections::BTreeMap<String, String>;

/// The entry files of the owner in this copy of the workspace.
fn texts(root: &Path) -> Texts {
    let files = std::fs::read_dir(root.join("memories").join(OWNER)).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into(), std::fs::read_to_string(&p).unwrap()))
        .collect()
}

/// The owner is not private yet: three entries in git, and another PC that has them.
fn from_before() -> (common::Fx, PathBuf, Vec<String>) {
    let fx = world(Markdown);
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen(", memory = \"private\"", "", 1));
    let ids = ["one", "two", "three"].map(|n| add(&fx, OWNER, &format!("Entry {n}.")));
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "entries"]);
    git(fx.root(), &["push", "-q"]);
    let other = fx.dir.path().join("other");
    git(fx.dir.path(), &["clone", "-q", "-c", "core.autocrlf=false", "remote.git", "other"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com")] {
        git(&other, &["config", k, v]);
    }
    (fx, other, ids.into())
}

/// As the advice of `seogo check` says: the mark and `git rm --cached` in one commit.
fn made_private(fx: &common::Fx) {
    let cfg = fx.read("seogo.toml");
    fx.write("seogo.toml", &cfg.replacen("name = \"Me, private\"", "name = \"Me, private\", memory = \"private\"", 1));
    let (_, check, _) = run(fx, &["check"], "");
    assert!(check["errors"].to_string().contains("in one commit"), "{check}");
    git(fx.root(), &["rm", "-r", "-q", "--cached", &format!("memories/{OWNER}")]);
    git(fx.root(), &["add", "seogo.toml"]);
    git(fx.root(), &["commit", "-q", "-m", "private from now on"]);
}

fn pushes(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "from there"]);
    git(dir, &["push", "-q"]);
}

fn nothing_set_aside(root: &Path) {
    for f in ["receive.json", "receive"] {
        assert!(!root.join(".seogo/local").join(f).exists(), "{f}");
    }
}

/// git would write the old files over the ignored ones and then delete them. All
/// stay, with the newest text, also what is written while the sync runs.
#[test]
fn entries_taken_out_of_git_stay_over_a_sync() {
    let (fx, other, ids) = from_before();
    made_private(&fx);
    ok(&fx, "memory_update", hr(&fx, json!({"id": ids[0], "text": "Zanzibar, the newest."})));
    let before = texts(fx.root());
    assert!(before.len() == 3 && before[&format!("{}.md", ids[0])].contains("newest"));
    pushes(&other, "notes.md", "x\n");
    let args = hr(&fx, json!({"id": OWNER, "text": "Zanzibar, meanwhile."})).to_string();
    let mut c = command(&fx);
    c.args(["call", "memory_add", "--json", &args]).env("SEOGO_TEST_LOCK_SECS", "100");
    // git takes seogo.toml away for a moment: who starts just then writes nothing and
    // tries again
    let writes = move || {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let o = c.output().unwrap();
            if o.status.success() {
                return;
            }
            assert!(std::time::Instant::now() < until, "{o:?}");
        }
    };
    let (tell, writer) = std::sync::mpsc::channel();
    seogo::txn::fault::on("sync_rebase", move || tell.send(std::thread::spawn(writes)).unwrap());
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let v = seogo::sync::sync(&ws, false).unwrap();
    assert!(v["ok"] == true && v["incoming"] == 1, "{v}");
    writer.recv().unwrap().join().unwrap();
    let mut after = texts(fx.root());
    let late: Vec<String> = after.keys().filter(|k| !before.contains_key(*k)).cloned().collect();
    assert!(late.len() == 1 && after.remove(&late[0]).unwrap().contains("meanwhile"), "{late:?}");
    assert_eq!(after, before);
    nothing_set_aside(fx.root());
    let v = cli(&fx, &["sync", "--push", "--yes"]);
    assert_eq!(v["push"]["pushed"], true, "{v}");
    assert_eq!(cli(&fx, &["check"])["ok"], true);
    assert_eq!(git(fx.root(), &["status", "--porcelain"]), "");
    assert!(!in_git(&fx, MARK));
}

/// The commit that takes them out comes from another PC: the files stay here too, as
/// they were last.
#[test]
fn a_pc_that_gets_the_commit_keeps_the_entries() {
    let (fx, other, ids) = from_before();
    // the last text that was in git
    ok(&fx, "memory_forget", hr(&fx, json!({"id": ids[1], "reason": "Not so any more."})));
    let last = texts(fx.root());
    git(fx.root(), &["commit", "-q", "-am", "one is over"]);
    git(fx.root(), &["push", "-q"]);
    made_private(&fx);
    cli(&fx, &["sync", "--push", "--yes"]);
    // it has a commit of its own that is not pushed
    std::fs::write(other.join("notes.md"), "x\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "own"]);
    assert_ne!(texts(&other), last);
    let ws = seogo::store::Workspace::open(&other, None).unwrap();
    let v = seogo::sync::sync(&ws, false).unwrap();
    assert!(v["ok"] == true && v["incoming"].as_u64() > Some(0), "{v}");
    assert_eq!(texts(&other), last);
    assert!(git(&other, &["ls-files", "memories"]).lines().all(|f| !f.contains(OWNER)));
    assert_eq!(git(&other, &["status", "--porcelain"]), "");
    nothing_set_aside(&other);
}

/// The sync ends in the middle: whatever comes next goes on with it. The entries are
/// there all the time, but nothing that was deleted for good comes back.
#[test]
fn an_ended_sync_is_gone_on_with() {
    std::thread::scope(|s| {
        for next in ["sync", "list", "purge", "write"] {
            s.spawn(move || ended(next));
        }
    });
}

fn ended(next: &str) {
    let (fx, other, ids) = from_before();
    made_private(&fx);
    ok(&fx, "memory_update", hr(&fx, json!({"id": ids[0], "text": "Zanzibar, the newest."})));
    let mut want = texts(fx.root());
    pushes(&other, "notes.md", "x\n");
    // before the folder changes, in the middle of it, and after it
    for step in if next == "write" { vec!["sync_rebase", "receive_file"] } else { vec!["receive_files"] } {
        let o = command(&fx).arg("sync").env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
        assert!(!o.status.success() && fx.root().join(".seogo/local/receive").is_dir(), "{next} {step}: {o:?}");
        assert_eq!(texts(fx.root()), want, "{next} {step}");
    }
    assert!(fx.root().join(".seogo/local/receive.json").is_file() && !git(fx.root(), &["log", "--format=%s"]).contains("from there"), "{next}");
    match next {
        "sync" => drop(cli(&fx, &["sync"])),
        "list" => assert_eq!(ok(&fx, "memory_list", json!({"id": OWNER}))["count"], 3),
        "purge" => {
            forget(&fx, &ids[0]);
            want.remove(&format!("{}.md", ids[0]));
            assert_eq!(anywhere(&fx), Vec::<String>::new());
        }
        _ => {
            ok(&fx, "memory_update", hr(&fx, json!({"id": ids[1], "text": "Zanzibar, later."})));
            let file = format!("{}.md", ids[1]);
            assert!(texts(fx.root())[&file].contains("later"));
            want.insert(file.clone(), texts(fx.root())[&file].clone());
        }
    }
    assert_eq!(texts(fx.root()), want, "{next}");
    nothing_set_aside(fx.root());
    assert_eq!(cli(&fx, &["sync"])["ok"], true);
    assert_eq!(texts(fx.root()), want, "{next}");
}

/// The merge does not work out, and HEAD goes back to where it was.
#[test]
fn entries_stay_when_a_sync_is_taken_back() {
    for conflict in [true, false] {
        let (fx, other, ids) = from_before();
        made_private(&fx);
        ok(&fx, "memory_update", hr(&fx, json!({"id": ids[0], "text": "Zanzibar, the newest."})));
        let before = texts(fx.root());
        // the other PC does not know yet: it changes an entry, or makes a new one
        let old = std::fs::read_to_string(other.join(format!("memories/{OWNER}/{}.md", ids[0]))).unwrap();
        let (id, text) = if conflict { (ids[0].clone(), old.replace("Entry", "The entry")) } else { ("m-new".into(), old.replace(&ids[0], "m-new")) };
        pushes(&other, &format!("memories/{OWNER}/{id}.md"), &text);
        let (_, v, _) = run(&fx, &["sync"], "");
        assert_eq!(v["ok"], false, "{v}");
        assert_eq!(if conflict { &v["rebase_aborted"] } else { &v["rolled_back"] }, true, "{v}");
        assert_eq!(texts(fx.root()), before, "{conflict}");
        nothing_set_aside(fx.root());
    }
}

/// The same on the PC that gets the commit: it has made an entry for the owner
/// meanwhile, and no rule ignores the files.
#[test]
fn a_pc_that_gets_the_commit_goes_back_as_it_was() {
    let (fx, other, ids) = from_before();
    made_private(&fx);
    git(fx.root(), &["push", "-q"]);
    let old = std::fs::read_to_string(other.join(format!("memories/{OWNER}/{}.md", ids[0]))).unwrap();
    std::fs::write(other.join(format!("memories/{OWNER}/m-new.md")), old.replace(&ids[0], "m-new")).unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "a new entry"]);
    let before = texts(&other);
    let ws = seogo::store::Workspace::open(&other, None).unwrap();
    let v = seogo::sync::sync(&ws, false).unwrap();
    assert_eq!(v["rolled_back"], true, "{v}");
    assert_eq!(texts(&other), before);
    assert_eq!(git(&other, &["status", "--porcelain"]), "");
    assert!(!other.join(format!("memories/{OWNER}/.gitignore")).exists());
    nothing_set_aside(&other);
}

/// A purge that has begun is never answered with "nothing was written", however long
/// the disk takes.
#[test]
fn a_slow_purge_says_that_it_was_made() {
    for store in [Markdown, Sqlite] {
        let fx = world(store);
        let id = add(&fx, OWNER, &format!("a word about {MARK}"));
        let (_server, _) = serve_as(&fx, "state", |c| c.env("SEOGO_TEST_SLOW", "1500").spawn().unwrap());
        let mut args = hr(&fx, json!({"id": id, "purge": true, "reason": "a test"}));
        args["confirm"] = ok(&fx, "memory_forget", args.clone())["confirm"].clone();
        let there = || ok(&fx, "memory_list", json!({"id": OWNER}))["count"] == 1;
        // a busy PC: it did not begin in time, and then it really changed nothing
        let made = (0..5).any(|_| {
            let begun = std::time::Instant::now();
            let (code, v, err) = call(&fx, "memory_forget", &args, &[]);
            if v["error"]["code"] == "not_accepted" {
                std::thread::sleep(std::time::Duration::from_secs(5));
                assert!(there(), "{store:?}: {v}");
                return false;
            }
            assert!(code == 0 && v["purged"] == json!([id]), "{store:?}: {v} {err}");
            assert!(begun.elapsed() > std::time::Duration::from_secs(5), "{store:?}: too fast to show anything");
            true
        });
        assert!(made && !there(), "{store:?}");
    }
}

/// A sync of another process is just changing the folder: a server starts meanwhile.
#[test]
fn a_server_does_not_wait_for_a_sync_that_runs() {
    let (fx, other, _) = from_before();
    pushes(&other, "notes.md", "x\n");
    let o = command(&fx).arg("sync").env("SEOGO_TEST_DIE", "receive_file@0").output().unwrap();
    let under_way = fx.root().join(".seogo/local/receive.json");
    assert!(!o.status.success() && under_way.exists(), "{o:?}");
    // (who takes the lock goes on with it)
    let lock = seogo::txn::lock_file(&fx.root().join(".seogo/local/write.lock"), std::time::Duration::from_secs(5)).unwrap();
    let begun = std::time::Instant::now();
    // (a server that would wait does so for this long)
    let (_server, _) = serve_as(&fx, "state", |s| s.env("SEOGO_TEST_LOCK_SECS", "60").spawn().unwrap());
    assert!(begun.elapsed() < std::time::Duration::from_secs(40), "{:?}", begun.elapsed());
    assert!(under_way.exists());
    drop(lock);
    assert_eq!(ok(&fx, "memory_list", json!({"id": OWNER}))["count"], 3);
    assert!(!under_way.exists() && fx.read("notes.md") == "x\n");
}

/// An owner that is private no longer: its folder still keeps new entries out of git,
/// and that is said.
#[test]
fn an_owner_that_is_public_again_is_named_while_its_folder_is_closed() {
    let fx = world(Markdown);
    add(&fx, OWNER, "Likes tea.");
    let warned = |fx: &common::Fx| cli(fx, &["check"])["warnings"].to_string().contains("keeps memory out of git, but its owner is not private");
    assert!(!warned(&fx));
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen(", memory = \"private\"", "", 1));
    assert!(warned(&fx));
    std::fs::remove_file(fx.root().join("memories").join(OWNER).join(".gitignore")).unwrap();
    assert!(!warned(&fx));
}

/// A PC that got the folder by git has no private memory: doctor says how to bring it.
#[test]
fn doctor_on_another_pc_says_how_private_memory_gets_there() {
    let fx = world(Markdown);
    let says = |fx: &common::Fx| {
        let (_, v, _) = run(fx, &["doctor"], "");
        let items = v["items"].as_array().or(v["checks"].as_array()).unwrap_or_else(|| panic!("{v}")).clone();
        items.iter().any(|i| i.to_string().contains("git does not bring it"))
    };
    assert!(!says(&fx), "there is no other PC");
    fx.write(".seogo/pcs/0a1b2c3d.toml", "format = \"seogo-pc/1\"\nseogo = \"0.5.0\"\nsince = \"2026-01-05\"\n");
    assert!(says(&fx));
    add(&fx, OWNER, "Likes tea.");
    assert!(!says(&fx));
}

/// A sync was ended and cannot go on: an export that may miss the newest texts is not
/// made, and nothing is deleted for good.
#[test]
fn a_sync_that_cannot_go_on_is_not_passed_over() {
    let (fx, other, ids) = from_before();
    made_private(&fx);
    let want = texts(fx.root());
    pushes(&other, "notes.md", "x\n");
    let o = command(&fx).arg("sync").env("SEOGO_TEST_DIE", "receive_files@0").output().unwrap();
    assert!(!o.status.success() && texts(fx.root()) == want, "{o:?}");
    let out = fx.dir.path().join("copy");
    let to = format!("markdown:{}", out.display());
    let export = || run(&fx, &["export", "--private-only", "--to", &to], "");
    let warned = || cli(&fx, &["check"])["warnings"].to_string().contains("did not end");
    // git is at work
    let git_works = fx.root().join(".git/rebase-merge");
    std::fs::create_dir(&git_works).unwrap();
    assert!(warned());
    let (code, v, err) = export();
    assert!(code != 0 && format!("{v}{err}").contains("nothing was exported: this folder is just being put"), "{v} {err}");
    let (code, v, err) = call(&fx, "memory_forget", &hr(&fx, json!({"id": ids[0], "purge": true, "reason": "a test"})), &[]);
    assert!(code == 0 || format!("{v}{err}").contains("nothing was written"), "{v} {err}");
    let mut args = hr(&fx, json!({"id": ids[0], "purge": true, "reason": "a test"}));
    if let Some(c) = v["confirm"].as_str() {
        args["confirm"] = json!(c);
        let (code, v, err) = call(&fx, "memory_forget", &args, &[]);
        assert!(code != 0 && format!("{v}{err}").contains("nothing was written"), "{v} {err}");
    }
    std::fs::remove_dir(&git_works).unwrap();
    let (code, v, err) = export();
    assert!(code == 0 && v["target_entries_after"] == 3, "{v} {err}");
    assert_eq!(texts(fx.root()), want);
    assert!(!warned());
    nothing_set_aside(fx.root());
}

/// What comes from another PC is in no commit yet that `check` could look at here: a
/// file in the place of private memory, or an entry with the id of a private one.
#[test]
fn a_private_place_or_id_from_another_pc_does_not_come() {
    let (fx, other, ids) = from_before();
    made_private(&fx);
    git(fx.root(), &["push", "-q"]);
    let entry = std::fs::read_to_string(other.join(format!("memories/{OWNER}/{}.md", ids[0]))).unwrap();
    git(&other, &["pull", "-q"]);
    let want = texts(fx.root());
    let receives = || run(&fx, &["sync", "--receive"], "").1;
    let sends = |file: &str, text: &str| {
        std::fs::create_dir_all(other.join(file).parent().unwrap()).unwrap();
        std::fs::write(other.join(file), text).unwrap();
        git(&other, &["add", "-f", file]);
        git(&other, &["commit", "-q", "-m", "from there"]);
        git(&other, &["push", "-q"]);
    };
    sends(&format!("memories/{OWNER}/m-new.md"), &entry.replace(&ids[0], "m-new"));
    let v = receives();
    assert!(v["ok"] == false && v["message"].as_str().unwrap().contains("a place of private memory here"), "{v}");
    git(&other, &["rm", "-q", "-f", &format!("memories/{OWNER}/m-new.md")]);
    let public = entry.replace(OWNER, "me");
    sends(&format!("memories/me/{}.md", ids[1]), &public.replace(&ids[0], &ids[1]));
    let v = receives();
    assert!(v["ok"] == false && v["message"].as_str().unwrap().contains("another one comes with the same id"), "{v}");
    assert_eq!((texts(fx.root()), git(fx.root(), &["status", "--porcelain"])), (want, String::new()));
}

/// The daily summary is posted in a chat. It has no name of a private owner or of
/// a file of theirs, whatever is wrong there and wherever it is said; only that something is.
#[test]
fn a_summary_names_nothing_private() {
    let fx = world(Markdown);
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    let folder = format!("memories/{OWNER}");
    let entry = fx.read(&format!("{folder}/{id}.md"));
    // a copy with a name of a person, one that cannot be read, and one that got into git
    fx.write(&format!("{folder}/Qarnixol diary.md"), &entry);
    fx.write(&format!("{folder}/01MAPTAVYWH6VV0TN0PRKB127R.md"), "no head");
    git(fx.root(), &["add", "-f", &format!("{folder}/{id}.md")]);
    fx.write(
        ".seogo/local/commit-failed.json",
        &json!({"error": format!("cannot open {folder}/Qarnixol diary.md"), "first": seogo::util::now_rfc3339(), "last": seogo::util::now_rfc3339(), "count": 1}).to_string(),
    );
    let server = serve(&fx);
    // (on a busy disk the summary does not wait for the check, and says what the last one found)
    ok(&fx, "workspace_check", json!({}));
    let v = cli(&fx, &["summary", "--format", "json"]);
    let of = |code: &str| v["attention"].as_array().unwrap().iter().find(|a| a["code"] == code).unwrap_or_else(|| panic!("{code}: {v}")).clone();
    let errors = of("check_errors");
    assert!(errors["private"].as_u64().unwrap() >= 3 && errors["private"] == errors["count"], "{errors}");
    assert_eq!(of("commit_failed")["detail"], "(private)");
    let mut texts = vec![v.to_string(), fx.read(".seogo/local/check-last.json")];
    for lang in ["en", "ko"] {
        let (code, t, err) = run(&fx, &["summary", "--lang", lang], "");
        assert_eq!(code, 0, "{err}");
        assert!(t.as_str().unwrap().contains("`seogo check`"), "{t}");
        texts.push(t.to_string());
    }
    for t in texts {
        for no in [OWNER, "Qarnixol", "Zanzibar", &id, "01MAPTAVYWH6VV0TN0PRKB127R", "Me, private"] {
            assert!(!t.contains(no), "{no}: {t}");
        }
    }
    // for the person at this PC they are named
    let (_, v, _) = run(&fx, &["check"], "");
    assert!(v["errors"].to_string().contains("Qarnixol"), "{v}");
    drop(server);
    // the error about broken settings shows a line of them
    let cfg = fx.read("seogo.toml");
    let line = cfg.lines().position(|l| l.contains(OWNER)).unwrap();
    let broken: Vec<String> = cfg.lines().enumerate().map(|(n, l)| if n == line { format!("{l} , \"") } else { l.to_string() }).collect();
    fx.write("seogo.toml", &broken.join("\n"));
    let (code, v, err) = run(&fx, &["summary"], "");
    assert!(code != 0 && err.contains(&format!("(line {})", line + 1)) && err.contains("`seogo check`"), "{err}");
    assert!(!err.contains(OWNER) && !v.to_string().contains(OWNER), "{err}");
    let (_, v, err) = run(&fx, &["check"], "");
    assert!(format!("{v}{err}").contains(OWNER), "{err}");
}

/// The weekly look counts memories to tidy up, and leaves out those of a private owner, also in the number.
#[test]
fn the_weekly_look_does_not_count_private_memories() {
    let fx = world(Markdown);
    let old = |owner: &str, text: &str| ok(&fx, "memory_add", hr(&fx, json!({"id": owner, "text": text, "expires": "2026-01-01"})));
    old(OWNER, "The Zanzibar matter.");
    let tidy = || {
        let (_, v, err) = run(&fx, &["summary", "--days", "7", "--needs-look", "--format", "json"], "");
        assert!(v["attention"].is_array() && !v.to_string().contains("Zanzibar") && !v.to_string().contains(OWNER), "{v} {err}");
        v["attention"].as_array().unwrap().iter().find(|a| a["code"] == "memory_tidy").cloned()
    };
    assert_eq!(tidy(), None);
    old("0001", "The lift is out of order.");
    assert_eq!(tidy(), Some(json!({"code": "memory_tidy", "count": 1, "expired": 1, "duplicates": 0})));
}

// ------------------------------------------ a list of deleted entries that cannot be read

/// Where a workspace with Markdown entries notes what was deleted for good.
const DELETED: &str = "memories/.locks/purged";

/// Make a list unreadable as text and keep what it says.
fn damage(list: &Path) {
    let mut b = std::fs::read(list).unwrap();
    b.extend_from_slice(b"\xff\xfe\n");
    std::fs::write(list, b).unwrap();
}

/// The next deletion must not forget the earlier ones: it stops, or keeps them.
#[test]
fn a_list_that_cannot_be_read_is_not_written_anew() {
    let fx = world(Markdown);
    let (first, second) = (add(&fx, OWNER, "The Zanzibar matter."), add(&fx, OWNER, "Zanzibar again."));
    forget(&fx, &first);
    let list = fx.root().join(DELETED);
    damage(&list);
    let ask = ok(&fx, "memory_forget", hr(&fx, json!({"id": second, "reason": "asked to", "purge": true})));
    let args = hr(&fx, json!({"id": second, "reason": "asked to", "purge": true, "confirm": ask["confirm"]}));
    let (code, v, _) = call(&fx, "memory_forget", &args, &[]);
    assert!(holds(&std::fs::read(&list).unwrap(), &first), "the deletion of the first entry was forgotten (code {code}): {v}");
    let there = fx.root().join("memories").join(OWNER).join(format!("{second}.md")).exists();
    assert_eq!(there, code != 0, "deleted when it says so, and only then: {v}");
}

/// A workspace with a mirror that may have private entries, and one that is in both.
fn mirrored_entry() -> (common::Fx, PathBuf, String) {
    let fx = world(Markdown);
    let nas = fx.dir.path().join("nas");
    std::fs::create_dir_all(&nas).unwrap();
    fx.write(".seogo/setup.toml", "[resources.mirror]\nenabled = true\n[[resources.tracking]]\npath = \"memories/me-private/**\"\nstore = \"exclude\"\n");
    let local = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let local = fx.dir.path().join("config/workspaces").join(local);
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", nas.to_string_lossy().replace('\\', "/"))).unwrap();
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    cli(&fx, &["mirror", "--private", "yes"]);
    assert_eq!(cli(&fx, &["mirror"])["private"]["to_mirror"], 1);
    // another PC deletes it for good: there is only its id left in the mirror
    let there = nas.join("memories").join(OWNER);
    std::fs::remove_file(there.join(format!("{id}.md"))).unwrap();
    std::fs::write(there.join("purged"), format!("{id}\n")).unwrap();
    let m = cli(&fx, &["mirror"]);
    assert_eq!((&m["private"]["deleted_elsewhere"], files_with(&nas, MARK).len()), (&json!([id]), 0), "{m}");
    (fx, there.join("purged"), id)
}

#[test]
fn an_entry_deleted_elsewhere_stays_out_of_a_mirror_whose_list_is_damaged() {
    let (fx, list, id) = mirrored_entry();
    damage(&list);
    let (_, m, _) = run(&fx, &["mirror"], "");
    assert_eq!(files_with(&fx.dir.path().join("nas"), MARK), Vec::<String>::new(), "it is in the mirror again: {m}");
    assert!(holds(&std::fs::read(&list).unwrap(), &id));
}

/// As a cloud program does it while it brings the file up to date.
#[cfg(windows)]
#[test]
fn an_entry_deleted_elsewhere_stays_out_of_a_mirror_whose_list_is_in_use() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let (fx, list, _) = mirrored_entry();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&list).unwrap();
    let (_, m, _) = run(&fx, &["mirror"], "");
    assert_eq!(files_with(&fx.dir.path().join("nas"), MARK), Vec::<String>::new(), "it is in the mirror again: {m}");
    assert!(m.to_string().contains("purged"), "it says which list: {m}");
    // it is the mirror that waits, and not who writes here
    let more = add(&fx, OWNER, "Something else.");
    // the next run is like every other
    drop(held);
    let v = cli(&fx, &["mirror"]);
    assert!(v["private"]["deleted_elsewhere"].is_array() && v["private"]["to_mirror"] == 1 && v["private"]["problems"].is_null(), "{v}");
    // one that can be read and not written is waited for too
    ok(&fx, "memory_forget", {
        let args = |confirm: Value| hr(&fx, json!({"id": more, "reason": "asked to", "purge": true, "confirm": confirm}));
        args(ok(&fx, "memory_forget", args(Value::Null))["confirm"].clone())
    });
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&list).unwrap();
    let v = cli(&fx, &["mirror"]);
    assert!(v["private"]["problems"][0].as_str().is_some_and(|p| p.contains("left out")) && v["error"].is_null(), "{v}");
    drop(held);
    cli(&fx, &["mirror"]);
    assert!(holds(&std::fs::read(&list).unwrap(), &more));
}

#[test]
fn a_copy_brings_nothing_back_when_the_list_cannot_be_read() {
    let fx = world(Markdown);
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    let copy = format!("markdown:{}", fx.dir.path().join("copy").to_string_lossy());
    cli(&fx, &["export", "--private-only", "--to", &copy]);
    forget(&fx, &id);
    damage(&fx.root().join(DELETED));
    let store = format!("markdown:{}", fx.root().join("memories").display());
    let (code, v, _) = run(&fx, &["migrate", "--from", &copy, "--to", &store, "--merge"], "");
    assert_eq!(anywhere(&fx), Vec::<String>::new(), "it is back (code {code}): {v}");
}

/// The entries go to another store, and with them the word of what was deleted.
#[test]
fn what_was_deleted_is_known_after_a_change_of_the_store() {
    let config = |kind: &str, path: &str| format!("backend = \"{kind}\"\npath = \"{path}\"");
    for (store, from, to) in [
        (Markdown, ("markdown", "memories"), ("markdown", "notes")),
        (Markdown, ("markdown", "memories"), ("sqlite", "mem.db")),
        (Sqlite, ("sqlite", "mem.db"), ("markdown", "notes")),
    ] {
        let fx = world(store);
        fx.write(".gitignore", &(std::fs::read_to_string(fx.root().join(".gitignore")).unwrap_or_default() + "\n/mem.db*\n"));
        let id = add(&fx, OWNER, "The Zanzibar matter.");
        add(&fx, OWNER, "Something else.");
        let copy = format!("markdown:{}", fx.dir.path().join("copy").to_string_lossy());
        cli(&fx, &["export", "--private-only", "--to", &copy]);
        forget(&fx, &id);
        let [old, new] = [from, to].map(|(kind, path)| format!("{kind}:{}", fx.root().join(path).display()));
        cli(&fx, &["migrate", "--from", &old, "--to", &new]);
        let before = fx.read("seogo.toml");
        let after = before.replacen(&config(from.0, from.1), &config(to.0, to.1), 1);
        assert_ne!(before, after);
        fx.write("seogo.toml", &after);
        let v = cli(&fx, &["migrate", "--from", &copy, "--to", &new, "--merge"]);
        assert_eq!((&v["purged_before"], anywhere(&fx)), (&json!(1), Vec::<String>::new()), "{from:?} {to:?}: it is back: {v}");
        assert!(!files_with(fx.root(), "Something else.").is_empty(), "{from:?} {to:?}");
    }
}

/// A line of an ended server that cannot be read may have a private text: it stays on this PC,
/// and who deletes the entry hears of it.
#[test]
fn lines_that_could_not_be_read_go_nowhere_and_are_named() {
    let fx = world(Sqlite);
    let nas = fx.dir.path().join("nas");
    std::fs::create_dir_all(&nas).unwrap();
    fx.write(".seogo/setup.toml", "[resources.mirror]\nenabled = true\n[[resources.tracking]]\npath = \"**/*.jsonl\"\nstore = \"exclude\"\n");
    let local = fx.dir.path().join("config/workspaces").join(seogo::local::path(fx.root()).file_name().unwrap());
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, format!("[mirror]\npath = \"{}\"\n", nas.to_string_lossy().replace('\\', "/"))).unwrap();
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    let damaged = ".locks/mem.db.damaged.jsonl";
    fx.write(damaged, "{\"text\": \"The Zanzibar matter.\n");
    fx.write("other.jsonl", "{}\n");
    assert!(!git(fx.root(), &["status", "--porcelain", "-uall"]).contains("damaged"));
    cli(&fx, &["mirror"]);
    assert!(nas.join("other.jsonl").exists() && !nas.join(".locks").exists());
    let v = forget(&fx, &id);
    assert!(v["left"].to_string().contains("damaged.jsonl") && v["notes"].to_string().contains("delete it"), "{v}");
    assert!(fx.root().join(damaged).exists());
}

/// A store of another PC, where an entry was deleted for good that is alive here. Its file may
/// still lie there, with a newer text.
fn deleted_there_alive_here(store: Store) -> (common::Fx, String, [String; 2]) {
    let fx = world(store);
    fx.write(".gitignore", &(std::fs::read_to_string(fx.root().join(".gitignore")).unwrap_or_default() + "\n/mem.db*\n"));
    let id = add(&fx, OWNER, "The Zanzibar matter.");
    add(&fx, OWNER, "Something else.");
    let copy = fx.dir.path().join("copy");
    let from = format!("markdown:{}", copy.to_string_lossy());
    cli(&fx, &["export", "--private-only", "--to", &from]);
    std::fs::create_dir_all(copy.join(".locks")).unwrap();
    std::fs::write(copy.join(".locks/purged"), format!("{id}\n")).unwrap();
    let to = match store {
        Sqlite => format!("sqlite:{}", fx.root().join("mem.db").display()),
        _ => format!("markdown:{}", fx.root().join("memories").display()),
    };
    (fx, id, [from, to])
}

/// Taking in what that store has neither deletes the one here nor closes it, and says so.
#[test]
fn a_list_from_elsewhere_deletes_nothing_that_is_alive_here() {
    for (store, file_left) in [(Markdown, false), (Markdown, true), (Sqlite, false), (Sqlite, true)] {
        let (fx, id, [from, to]) = deleted_there_alive_here(store);
        let file = fx.dir.path().join("copy").join(OWNER).join(format!("{id}.md"));
        if file_left {
            let t = std::fs::read_to_string(&file).unwrap();
            let line = t.lines().find(|l| l.contains("updated")).unwrap();
            std::fs::write(&file, t.replace(line, &line.replace("202", "209")).replace("matter", "newer matter")).unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        let v = cli(&fx, &["migrate", "--from", &from, "--to", &to, "--merge"]);
        assert_eq!((&v["target_entries_after"], &v["deleted_elsewhere"]), (&json!(2), &json!([id])), "{store:?} {file_left}: {v}");
        assert!(v["next"].as_str().is_some_and(|n| n.contains("still here")), "{v}");
        let now = ok(&fx, "memory_list", json!({"id": OWNER})).to_string();
        assert!(now.contains("The Zanzibar matter."), "{store:?} {file_left}: {now}");
        ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter, again."})));
        // with --force the target gets what the source has, and with it the word of the deletion
        let v = cli(&fx, &["migrate", "--from", &from, "--to", &to, "--force"]);
        assert_eq!((&v["target_entries_after"], &v["deleted_elsewhere"]), (&json!(1), &Value::Null), "{v}");
        std::fs::remove_file(fx.dir.path().join("copy/.locks/purged")).unwrap();
        let v = cli(&fx, &["migrate", "--from", &from, "--to", &to, "--merge"]);
        assert_eq!(v["target_entries_after"], 1, "it is back: {v}");
    }
}

/// Deleted for good on both PCs, but its file stayed here (another program had it open): it goes
/// now, and nobody is told that it is still here.
#[test]
fn what_was_deleted_on_both_sides_is_not_still_here() {
    for store in [Markdown, Sqlite] {
        let (fx, id, [from, to]) = deleted_there_alive_here(store);
        let locks = match store {
            Sqlite => seogo::memory::sqlite_mem::state_dir(&fx.root().join("mem.db")),
            _ => fx.root().join("memories/.locks"),
        };
        std::fs::create_dir_all(&locks).unwrap();
        std::fs::write(locks.join("purged"), format!("{id}\n")).unwrap();
        let v = cli(&fx, &["migrate", "--from", &from, "--to", &to, "--merge"]);
        assert_eq!((&v["target_entries_after"], &v["deleted_elsewhere"], &v["next"]), (&json!(1), &Value::Null, &Value::Null), "{store:?}: {v}");
        let now = ok(&fx, "memory_list", json!({"id": OWNER})).to_string();
        assert!(!now.contains("Zanzibar") && now.contains("Something else."), "{store:?}: {now}");
    }
}

/// Ended before the target was written: what is alive here is not closed.
#[test]
fn a_migration_that_was_ended_closes_nothing_that_is_alive_here() {
    for (store, how) in [(Markdown, "--merge"), (Markdown, "--force"), (Sqlite, "--merge"), (Sqlite, "--force")] {
        let (fx, id, [from, to]) = deleted_there_alive_here(store);
        let o = command(&fx).args(["migrate", "--from", &from, "--to", &to, how]).env("SEOGO_TEST_DIE", "migrate_read@0").output().unwrap();
        assert!(!o.status.success(), "{store:?} {how}: it was not ended");
        ok(&fx, "memory_update", hr(&fx, json!({"id": id, "text": "The Zanzibar matter, again."})));
    }
}
