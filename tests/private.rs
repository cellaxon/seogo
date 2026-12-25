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
