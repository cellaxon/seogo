//! `seogo sync --receive`: what other PCs pushed comes into the folder without a
//! question, never at the cost of what a person did here, and however it is ended.

mod common;
#[path = "common/running.rs"]
mod running;

use seogo::store::Workspace;
use seogo::{receive, sync, tools, write};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const NOTES: &str = "people/0002-bora/NOTES.md";

fn git_out(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git").args(args).current_dir(dir).stdin(Stdio::null()).output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = git_out(dir, args);
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

fn status(dir: &Path) -> String {
    git(dir, &["status", "--porcelain"])
}

fn identity(dir: &Path, autocrlf: &str) {
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", autocrlf)] {
        git(dir, &["config", k, v]);
    }
}

/// This PC, and another one that shares the folder through a remote. Each made its first sync.
struct Two {
    fx: common::Fx,
    b: PathBuf,
    t: tempfile::TempDir,
}

fn two_with(autocrlf: &str, change: impl Fn(&common::Fx)) -> Two {
    let fx = common::fixture();
    change(&fx);
    let (a, t) = (fx.root().to_path_buf(), tempfile::tempdir().unwrap());
    git(t.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    git(&a, &["init", "-q", "-b", "main"]);
    identity(&a, autocrlf);
    fx.write(".gitignore", "/.seogo/local/\n*.png\n");
    fx.write("many/one.md", "1\n");
    fx.write("many/two.md", "2\n");
    git(&a, &["add", "-A"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    git(&a, &["remote", "add", "origin", t.path().join("remote.git").to_str().unwrap()]);
    git(&a, &["push", "-q", "-u", "origin", "main"]);
    let b = t.path().join("b");
    git(t.path(), &["clone", "-q", "-c", &format!("core.autocrlf={autocrlf}"), "remote.git", "b"]);
    identity(&b, autocrlf);
    Two { fx, b, t }
}

fn two() -> Two {
    two_with("false", |_| {})
}

impl Two {
    fn a(&self) -> &Path {
        self.fx.root()
    }

    /// The other PC changes, adds or (None) deletes files, and pushes. Its commit.
    fn pushes(&self, files: &[(&str, Option<&str>)]) -> String {
        git(&self.b, &["pull", "-q", "--rebase"]);
        for (f, text) in files {
            let p = self.b.join(f);
            match text {
                Some(t) => {
                    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                    std::fs::write(p, t).unwrap();
                }
                None => std::fs::remove_file(p).unwrap(),
            }
        }
        self.sends()
    }

    fn sends(&self) -> String {
        git(&self.b, &["add", "-A"]);
        git(&self.b, &["commit", "-q", "-m", "from there"]);
        git(&self.b, &["push", "-q"]);
        head(&self.b)
    }

    fn receives(&self) -> Value {
        let v = receive::receive(&self.fx.ws).unwrap();
        assert!(!self.a().join(".git/index.lock").exists());
        assert_eq!(git(self.a(), &["worktree", "list"]).lines().count(), 1, "the copy stayed");
        for f in ["receive.json", "receive"] {
            assert!(!self.a().join(".seogo/local").join(f).exists(), "{f} stayed: {v}");
        }
        v
    }

    fn gets(&self, commits: u64) -> Value {
        let v = self.receives();
        assert!(v["ok"] == true && v["received"] == commits, "{v}");
        assert_eq!(status(self.a()), "", "{v}");
        v
    }

    /// Nothing comes, nothing is changed, and `why` is in the text.
    fn refuses(&self, why: &str) -> Value {
        let look = || {
            let a = self.a();
            let tracked = git(a, &["diff", "HEAD"]);
            (head(a), git(a, &["rev-parse", "origin/main"]), git(a, &["branch", "--show-current"]), status(a), tracked, git(a, &["ls-files", "-s"]))
        };
        let before = look();
        let v = self.receives();
        assert!(v["ok"] == false && v["message"].as_str().unwrap().contains(why), "{why}: {v}");
        assert_eq!(look(), before, "{v}");
        v
    }

    /// seogo writes something on this PC.
    fn writes(&self, text: &str) {
        remember(&self.fx.ws, "0001", text);
    }

    fn remembers(&self, text: &str) -> bool {
        self.fx.ws.invalidate();
        let v = tools::memory_list(&self.fx.ws, Some("0001"), &Default::default()).unwrap();
        v["items"].as_array().unwrap().iter().any(|m| m["text"] == text)
    }

    fn cli(&self) -> std::process::Command {
        let mut c = common::seogo();
        c.arg("--workspace").arg(self.a()).stdin(Stdio::null());
        c
    }

    /// `seogo sync --receive`, ended at a step.
    fn dies(&self, step: &str) {
        let o = self.cli().args(["sync", "--receive"]).env("SEOGO_TEST_DIE", format!("{step}@0")).output().unwrap();
        assert!(o.status.code() == Some(3) || o.status.code().is_none(), "{step} is not reached: {}", String::from_utf8_lossy(&o.stdout));
    }
}

fn remember(ws: &Workspace, owner: &str, text: &str) {
    let v = tools::memory_add(ws, tools::NewMemory { owner, text, source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(ws, &common::hr(), "memory_add", owner, &[v["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
}

fn note(ws: &Workspace, text: &str) -> Result<Value, String> {
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(ws, "0002", None, json!({"note": text}).as_object().unwrap().clone(), Map::new(), &o)
}

// ------------------------------------------------------------ what comes

/// The remote has nothing new: no lock, no commit, and no mark of git is touched.
#[test]
fn nothing_new_changes_nothing() {
    let w = two();
    w.writes("Waits for its commit.");
    let look = || (head(w.a()), git(w.a(), &["for-each-ref"]), status(w.a()), w.a().join(".git/FETCH_HEAD").exists());
    let before = look();
    {
        let _somebody_writes = seogo::writer::hold(w.a(), std::time::Duration::from_secs(5)).unwrap();
        let ws = Workspace::open(w.a(), None).unwrap();
        // on another thread the lock would be waited for
        let v = std::thread::scope(|s| s.spawn(|| receive::receive(&ws).unwrap()).join().unwrap());
        assert!(v["ok"] == true && v["received"] == 0, "{v}");
    }
    assert_eq!(look(), before);
    assert!(!before.3);
}

#[test]
fn what_others_pushed_comes_and_is_named() {
    let w = two();
    let new = w.pushes(&[(NOTES, Some("# Ops\n\nnewer\n")), ("many/new/three.md", Some("3\n")), ("many/two.md", None)]);
    let v = w.gets(1);
    assert_eq!((head(w.a()), git(w.a(), &["rev-parse", "origin/main"])), (new.clone(), new));
    assert_eq!(v["files"], json!(["many/new/three.md", "many/two.md", NOTES]));
    assert_eq!((w.fx.read(NOTES), w.fx.read("many/new/three.md"), w.a().join("many/two.md").exists()), ("# Ops\n\nnewer\n".into(), "3\n".into(), false));
    assert!(v["notes"].to_string().contains("open these files again"), "{v}");
    // a person's `git push --force-with-lease` relies on what they fetched
    assert!(!w.a().join(".git/FETCH_HEAD").exists());
    assert!(!git(w.a(), &["for-each-ref"]).contains("refs/seogo"));
    let summary = |lang: &str| {
        let o = w.cli().args(["summary", "--lang", lang]).output().unwrap();
        String::from_utf8(o.stdout).unwrap()
    };
    let text = summary("en");
    assert!(text.contains("Came from other computers: 1 commits, 3 files.") && text.contains(NOTES) && text.contains("Open these files again"), "{text}");
    assert!(!text.contains("receive"), "it is no write of a room: {text}");
    assert!(summary("ko").contains(NOTES));
    // the settings of the server are read when it starts
    let cfg = std::fs::read_to_string(w.b.join("seogo.toml")).unwrap();
    w.pushes(&[("seogo.toml", Some(&cfg.replace("port = 47821", "port = 47822")))]);
    let v = w.gets(1);
    assert!(v["notes"].to_string().contains("[server]"), "{v}");
    assert!(summary("en").contains("started again"));
    // and a folder that is put back does not take what stayed out
    assert_eq!(w.gets(0)["received"], 0);
}

/// What seogo committed here goes on top, again and again, without a push. A
/// commit gets another id every time, and is still known as seogo's.
#[test]
fn commits_of_seogo_move_as_often_as_needed() {
    let w = two();
    for n in 1..=3 {
        w.writes(&format!("Fact {n}."));
        if n == 2 {
            assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
        }
        let new = w.pushes(&[(NOTES, Some(&format!("# Ops\n\n{n}\n")))]);
        w.gets(1);
        assert_eq!(git(w.a(), &["rev-list", "--count", "origin/main..HEAD"]), n.to_string());
        assert_eq!(git(w.a(), &["merge-base", "HEAD", "origin/main"]), new);
    }
    assert!((1..=3).all(|n| w.remembers(&format!("Fact {n}."))));
    // both PCs in turn: nobody answers the other one with a commit
    let wb = Workspace::open(&w.b, None).unwrap();
    let mut r = sync::sync(&w.fx.ws, false).unwrap();
    sync::push_into(&w.fx.ws, &mut r);
    assert_eq!(r["push"]["pushed"], true, "{r}");
    for _ in 0..3 {
        assert_eq!(receive::receive(&wb).unwrap()["ok"], true);
        assert_eq!(receive::receive(&w.fx.ws).unwrap()["received"], 0);
    }
    assert_eq!(head(&w.b), head(w.a()));
}

/// Line ends as git writes them on this PC, and the right to run a file.
#[test]
fn files_come_as_git_checks_them_out() {
    let w = two_with("true", |_| {});
    w.pushes(&[(".gitattributes", Some("*.sh text eol=lf\n")), ("run.sh", Some("one\ntwo\n")), (NOTES, Some("# Ops\nx\n"))]);
    w.gets(1);
    assert_eq!((w.fx.read("run.sh"), w.fx.read(NOTES)), ("one\ntwo\n".into(), "# Ops\r\nx\r\n".into()));
    git(&w.b, &["update-index", "--chmod=+x", "run.sh"]);
    git(&w.b, &["commit", "-q", "-m", "it can be run"]);
    git(&w.b, &["push", "-q"]);
    w.gets(1);
    assert!(git(w.a(), &["ls-files", "-s", "run.sh"]).starts_with("100755"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(w.a().join("run.sh")).unwrap().permissions().mode() & 0o111, 0o111);
    }
}

/// The workspace is a folder of a repository: the files beside it change too.
#[test]
fn a_folder_of_a_repository_brings_the_rest_along() {
    let (fx, t) = (common::fixture(), tempfile::tempdir().unwrap());
    let repo = t.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    common::copy_dir(fx.root(), &repo.join("team"));
    std::fs::write(repo.join("README.md"), "old\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "/team/.seogo/local/\n").unwrap();
    git(t.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    git(&repo, &["init", "-q", "-b", "main"]);
    identity(&repo, "false");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", t.path().join("remote.git").to_str().unwrap()]);
    git(&repo, &["push", "-q", "-u", "origin", "main"]);
    git(t.path(), &["clone", "-q", "remote.git", "b"]);
    let b = t.path().join("b");
    identity(&b, "false");
    let ws = Workspace::open(&repo.join("team"), None).unwrap();
    remember(&ws, "0001", "Fact from here.");
    std::fs::write(b.join("README.md"), "new\n").unwrap();
    std::fs::write(b.join("team").join(NOTES), "# Ops\n\nnew\n").unwrap();
    git(&b, &["commit", "-q", "-am", "both"]);
    git(&b, &["push", "-q"]);
    let v = receive::receive(&ws).unwrap();
    assert!(v["ok"] == true && v["received"] == 1, "{v}");
    assert_eq!(std::fs::read_to_string(repo.join("README.md")).unwrap(), "new\n");
    assert_eq!(std::fs::read_to_string(repo.join("team").join(NOTES)).unwrap(), "# Ops\n\nnew\n");
    assert_eq!((status(&repo), git(&repo, &["rev-list", "--count", "origin/main..HEAD"])), (String::new(), "1".into()));
    // a change beside the workspace is a person's too
    std::fs::write(b.join("README.md"), "newer\n").unwrap();
    git(&b, &["commit", "-q", "-am", "once more"]);
    git(&b, &["push", "-q"]);
    std::fs::write(repo.join("README.md"), "mine\n").unwrap();
    let v = receive::receive(&ws).unwrap();
    assert!(v["ok"] == false && v["message"].as_str().unwrap().contains("README.md"), "{v}");
    assert_eq!(std::fs::read_to_string(repo.join("README.md")).unwrap(), "mine\n");
}

// ------------------------------------------------------------ what a person did here

#[test]
fn commits_of_a_person_keep_their_ids() {
    let w = two();
    w.pushes(&[("many/new.md", Some("n\n"))]);
    // it looks like one of seogo
    w.fx.write("many/one.md", "by hand\n");
    git(w.a(), &["commit", "-q", "-am", "seogo: 2026-01-01 changes (1 audit entries, 1 files)"]);
    w.refuses("is of a person and not pushed");
    // what a person runs puts them on top, and they stay the person's
    let r = sync::sync(&w.fx.ws, false).unwrap();
    assert!(r["ok"] == true && w.fx.read("many/new.md") == "n\n", "{r}");
    w.pushes(&[("many/new.md", Some("m\n"))]);
    w.refuses("is of a person and not pushed");
    git(w.a(), &["reset", "-q", "--hard", "origin/main"]);
    git(w.a(), &["checkout", "-q", "-b", "side", "HEAD~1"]);
    w.fx.write("many/side.md", "s\n");
    git(w.a(), &["add", "many/side.md"]);
    git(w.a(), &["commit", "-q", "-m", "side"]);
    git(w.a(), &["checkout", "-q", "main"]);
    git(w.a(), &["merge", "-q", "--no-ff", "-m", "both", "side"]);
    w.refuses("is a merge and not pushed");
}

#[test]
fn changes_of_a_person_stop_it_and_stay() {
    let w = two();
    w.pushes(&[("many/new.md", Some("n\n")), ("many/pic.md", Some("p\n"))]);
    // not one of the files that come
    w.fx.write("many/one.md", "by hand\n");
    w.refuses("many/one.md");
    git(w.a(), &["add", "many/one.md"]);
    w.refuses("many/one.md");
    git(w.a(), &["reset", "-q", "--hard"]);
    // a new one, where one comes
    w.fx.write("many/new.md", "mine\n");
    w.refuses("many/new.md");
    assert_eq!(w.fx.read("many/new.md"), "mine\n");
    // also one that git ignores
    std::fs::rename(w.a().join("many/new.md"), w.a().join("many/pic.md")).unwrap();
    w.fx.write(".git/info/exclude", "pic.md\nx.md\n");
    w.refuses("many/pic.md");
    assert_eq!(w.fx.read("many/pic.md"), "mine\n");
    std::fs::remove_file(w.a().join("many/pic.md")).unwrap();
    // others are in nobody's way, and stay
    w.fx.write("many/mine.md", "mine\n");
    w.fx.write("many/x.md", "ignored\n");
    let v = w.receives();
    assert!(v["ok"] == true && status(w.a()) == "?? many/mine.md", "{v}");
    assert_eq!((w.fx.read("many/mine.md"), w.fx.read("many/x.md")), ("mine\n".into(), "ignored\n".into()));
}

#[test]
fn work_that_is_under_way_stops_it() {
    let w = two();
    let old = head(w.a());
    w.pushes(&[("many/new.md", Some("n\n"))]);
    for (file, what) in [("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick")] {
        w.fx.write(&format!(".git/{file}"), &format!("{old}\n"));
        w.refuses(what);
        std::fs::remove_file(w.a().join(".git").join(file)).unwrap();
    }
    std::fs::create_dir(w.a().join(".git/rebase-merge")).unwrap();
    w.refuses("rebase");
    std::fs::remove_dir(w.a().join(".git/rebase-merge")).unwrap();
    git(w.a(), &["checkout", "-q", "--detach"]);
    assert!(receive::receive(&w.fx.ws).unwrap()["message"].as_str().unwrap().contains("not on a branch"));
    git(w.a(), &["checkout", "-q", "main"]);
    // the remote was written anew
    git(&w.b, &["commit", "-q", "--amend", "-m", "another one"]);
    git(&w.b, &["push", "-q", "--force"]);
    w.gets(1);
    git(&w.b, &["commit", "-q", "--amend", "-m", "once more"]);
    git(&w.b, &["push", "-q", "--force"]);
    w.refuses("written anew");
}

/// Commits that somebody took out of the remote do not come back, also when the
/// remote-tracking branch does not tell any more that they were there. The commands
/// in the text lead out of it.
#[test]
fn what_was_taken_out_on_the_remote_stays_out() {
    std::thread::scope(|s| {
        // whose commit it is, whether git keeps a reflog, and what a person decides
        for (ours, reflog, keep) in [(true, true, false), (true, false, false), (false, true, false), (false, false, true)] {
            s.spawn(move || {
                let which = format!("ours {ours}, reflog {reflog}, keep {keep}");
                let w = two();
                if !reflog {
                    git(w.a(), &["config", "core.logAllRefUpdates", "false"]);
                }
                let shares = |text: &str| {
                    w.writes(text);
                    let mut r = sync::sync(&w.fx.ws, false).unwrap();
                    sync::push_into(&w.fx.ws, &mut r);
                    assert_eq!(r["push"]["pushed"], true, "{r}");
                };
                shares("First.");
                git(&w.b, &["pull", "-q"]);
                let base = head(&w.b);
                if ours {
                    shares("Taken out later.");
                } else {
                    w.pushes(&[("many/secret.md", Some("Taken out later.\n"))]);
                    w.gets(1);
                }
                // written here since, and not pushed
                w.writes("Stays.");
                assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
                git(&w.b, &["reset", "-q", "--hard", &base]);
                std::fs::write(w.b.join("many/one.md"), "anew\n").unwrap();
                git(&w.b, &["commit", "-q", "-am", "without it"]);
                git(&w.b, &["push", "-q", "--force"]);
                w.refuses("written anew");
                git(w.a(), &["fetch", "-q"]);
                let v = w.refuses("written anew");
                let before = head(w.a());
                let r = sync::sync(&w.fx.ws, false).unwrap();
                assert!(r["ok"] == false && r["message"].as_str().unwrap().contains("written anew"), "{which}: {r}");
                assert_eq!((head(w.a()), sync::sync(&w.fx.ws, true).unwrap()["ok"].clone()), (before, json!(false)), "{which}");
                let text = v["message"].as_str().unwrap().to_string();
                let run = |starts: &str| {
                    let c = text.split('`').skip(1).step_by(2).find(|c| c.starts_with(starts)).unwrap_or_else(|| panic!("no {starts}: {text}"));
                    git(w.a(), &c.split(' ').skip(1).collect::<Vec<_>>())
                };
                assert!(!run("git log").is_empty());
                run(if keep { "git rebase --no-fork-point" } else { "git rebase --onto" });
                let r = sync::sync(&w.fx.ws, false).unwrap();
                assert_eq!(r["ok"], true, "{which}: {r}");
                let there = if ours { w.remembers("Taken out later.") } else { w.a().join("many/secret.md").exists() };
                assert_eq!((there, w.remembers("Stays."), w.fx.read("many/one.md")), (keep, true, "anew\n".into()), "{which}");
            });
        }
    });
}

/// A folder that was only cloned knows of the remote just what git noted there.
#[test]
fn what_was_taken_out_stays_out_of_a_folder_that_was_only_cloned() {
    for (reflog, fetched) in [(true, false), (true, true), (false, false)] {
        let which = format!("reflog {reflog}, fetched {fetched}");
        let w = two();
        let base = head(&w.b);
        w.pushes(&[("many/secret.md", Some("Taken out later.\n"))]);
        let url = git(&w.b, &["remote", "get-url", "origin"]);
        let c = w.b.with_file_name("cloned");
        git(&w.b, &["clone", "-q", &url, c.to_str().unwrap()]);
        for (k, v) in [("user.name", "c"), ("user.email", "c@example.com"), ("core.logAllRefUpdates", if reflog { "true" } else { "false" })] {
            git(&c, &["config", k, v]);
        }
        if !reflog {
            std::fs::remove_dir_all(c.join(".git/logs")).unwrap();
        }
        let ws = seogo::store::Workspace::open(&c, None).unwrap();
        git(&w.b, &["reset", "-q", "--hard", &base]);
        std::fs::write(w.b.join("many/one.md"), "anew\n").unwrap();
        git(&w.b, &["commit", "-q", "-am", "without it"]);
        git(&w.b, &["push", "-q", "--force"]);
        let there = head(&w.b);
        if fetched {
            git(&c, &["fetch", "-q"]);
            let v = receive::receive(&ws).unwrap();
            assert!(v["ok"] == false && v["message"].as_str().unwrap().contains("written anew"), "{which}: {v}");
        }
        // also the second time, when the fetch of the first one moved everything
        for _ in 0..2 {
            let mut r = sync::sync(&ws, false).unwrap();
            assert!(r["ok"] == false && r["message"].as_str().unwrap().contains("written anew"), "{which}: {r}");
            sync::push_into(&ws, &mut r);
            assert_eq!(git(&w.b, &["ls-remote", "origin", "refs/heads/main"]).split_whitespace().next().unwrap(), there, "{which}");
        }
    }
}

/// The program that signs opens a window.
#[test]
fn commits_that_are_signed_are_not_moved() {
    let w = two();
    git(w.a(), &["config", "commit.gpgsign", "true"]);
    git(w.a(), &["config", "gpg.program", "no-such-program"]);
    w.pushes(&[("many/new.md", Some("n\n"))]);
    w.gets(1);
    w.writes("Would have to move.");
    w.pushes(&[("many/new.md", Some("m\n"))]);
    w.refuses("commit.gpgsign");
}

#[test]
fn a_conflict_or_a_new_error_changes_nothing_and_is_not_tried_again() {
    let w = two();
    w.writes("Of this PC.");
    note(&w.fx.ws, "from here").unwrap();
    git(w.a(), &["config", "merge.default", "text"]);
    let people = std::fs::read_to_string(w.b.join("people.jsonl")).unwrap();
    // git's own merge of the end of a file, without the rule of seogo
    let line = r#"{"id": "0002", "type": "change", "date": "2026-01-02", "note": "from there"}"#;
    w.pushes(&[("people.jsonl", Some(&format!("{}\n{line}\n", people.trim_end())))]);
    let first = w.receives();
    assert!(first["ok"] == false && first["message"].as_str().unwrap().contains("people.jsonl"), "{first}");
    assert_eq!((status(w.a()), w.fx.read("people.jsonl").contains("from there")), (String::new(), false));
    // the same two commits: known without another copy
    let tried = || {
        let seen = std::rc::Rc::new(std::cell::Cell::new(false));
        let s = seen.clone();
        seogo::txn::fault::on("receive_copy", move || s.set(true));
        (w.receives(), seen.get())
    };
    let (again, copied) = tried();
    assert!(!copied && again["message"] == first["message"], "{again}");
    // (the one that was not reached)
    let w = two();
    git(&w.b, &["pull", "-q", "--rebase"]);
    w.pushes(&[(NOTES, Some("# Ops\n\n[[broken\n")), ("people.jsonl", Some(&(people.clone() + "{\"half\": \n")))]);
    let v = w.refuses("does not pass `seogo check`");
    assert!(v["message"].as_str().unwrap().contains("people.jsonl"), "{v}");
    let ok = || w.fx.ws.config().is_ok() && tools::check(&w.fx.ws).unwrap()["ok"] == true;
    assert!(ok());
    // corrected there: it comes
    w.pushes(&[("people.jsonl", Some(&people))]);
    w.gets(2);
    assert!(ok());
    // an error that was here before is no reason
    let broken = people.clone() + "{\"half\": \n";
    git(w.a(), &["checkout", "-q", "main"]);
    w.fx.write("people.jsonl", &broken);
    git(w.a(), &["commit", "-q", "-am", "broken here"]);
    git(w.a(), &["push", "-q"]);
    w.pushes(&[("many/new.md", Some("n\n"))]);
    w.gets(1);
}

#[test]
fn what_cannot_be_done_file_by_file_is_left_to_git() {
    let w = two();
    let blob = git(&w.b, &["hash-object", "-w", "many/one.md"]);
    let puts = |mode: &str, id: &str, path: &str| {
        git(&w.b, &["update-index", "--add", "--cacheinfo", &format!("{mode},{id},{path}")]);
        git(&w.b, &["commit", "-q", "-m", path]);
        git(&w.b, &["push", "-q"]);
    };
    let back = || {
        git(&w.b, &["reset", "-q", "--hard", "HEAD~1"]);
        git(&w.b, &["push", "-q", "--force"]);
    };
    for (mode, id, path, why) in [
        ("120000", blob.as_str(), "many/link", "symbolic link"),
        ("160000", &head(&w.b), "many/module", "submodule"),
        ("100644", &blob, "many/ONE.md", "differ only in capitals"),
        ("100644", &blob, ".seogo/local/own-commits.json", "keeps for this computer"),
        ("100644", &blob, ".SEOGO/Local/x", "keeps for this computer"),
    ] {
        puts(mode, id, path);
        w.refuses(why);
        // the same for what a person runs, which says how it is done
        let r = sync::sync(&w.fx.ws, false).unwrap();
        let said = r["message"].as_str().unwrap();
        // (never how to bring in by hand what no PC should get)
        let there = why.contains("keeps for this computer");
        assert!(r["ok"] == false && said.contains("git pull --rebase") != there && said.contains("on the computer that made it") == there, "{r}");
        back();
        git(w.a(), &["fetch", "-q", "origin", "+main:refs/remotes/origin/main"]);
        git(w.a(), &["reset", "-q", "--hard", "origin/main"]);
    }
    // a file becomes a folder
    git(&w.b, &["rm", "-q", "many/one.md"]);
    std::fs::create_dir_all(w.b.join("many/one.md")).unwrap();
    std::fs::write(w.b.join("many/one.md/x.md"), "x\n").unwrap();
    w.sends();
    w.refuses("a file on one side and a folder on the other");
    std::fs::remove_dir_all(w.b.join("many/one.md")).unwrap();
    std::fs::write(w.b.join("many/one.md"), "1\n").unwrap();
    w.sends();
    // git was told not to have every file here
    git(w.a(), &["update-index", "--skip-worktree", NOTES]);
    w.refuses("sparse checkout");
    git(w.a(), &["update-index", "--no-skip-worktree", NOTES]);
    w.gets(2);
}

/// Files that another PC can have and Windows cannot: said before anything is changed.
#[test]
fn a_name_that_windows_does_not_have_is_refused_there() {
    let w = two();
    let blob = git(&w.b, &["hash-object", "-w", "many/one.md"]);
    let from = head(&w.b);
    let mut bad = Vec::new();
    for name in ["what?.md", "a*b.md", "a<b.md", "a>b.md", "a|b.md", "a\"b.md", "bell\u{7}.md", "COM\u{B9}", "lpt\u{B2}.txt", "COM1.md", "what?/x.md"] {
        // git for Windows does not take such a path into its index
        let mut c = std::process::Command::new("git");
        c.args(["-c", "core.protectNTFS=false", "fast-import", "--quiet", "--force"]).current_dir(&w.b).stdin(Stdio::piped());
        let mut c = c.spawn().unwrap();
        let path = format!("many/{name}").replace('"', "\\\"");
        let text =
            format!("commit refs/heads/main\ncommitter T <t@example.com> 1700000000 +0000\ndata 1\nx\nfrom {from}\nM 100644 {blob} \"{path}\"\n\ndone\n");
        std::io::Write::write_all(&mut c.stdin.take().unwrap(), text.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success(), "{name}");
        git(&w.b, &["push", "-q", "--force", "origin", "main"]);
        let before = (head(w.a()), status(w.a()));
        let v = receive::receive(&w.fx.ws).unwrap();
        let said = v["message"].as_str().is_some_and(|m| m.contains(if name == "COM1.md" { "reserved device name" } else { "cannot be on Windows" }));
        let as_it_was = (head(w.a()), status(w.a())) == before && !w.a().join(".seogo/local/receive.json").exists();
        // the others can have such files, but for one that no PC takes
        let refused = cfg!(windows) || name == "COM1.md";
        if (refused && !(said && as_it_was)) || (!refused && v["ok"] != true) {
            bad.push(format!("{name:?}: {v}"));
        }
        git(w.a(), &["reset", "-q", "--hard", &from]);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Seen before anything is written: later all writes would have to wait for it.
#[cfg(windows)]
#[test]
fn a_file_that_a_program_has_open_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let w = two();
    w.pushes(&[("many/one.md", Some("newer\n")), (NOTES, Some("# Ops\n\nnewer\n"))]);
    let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(w.a().join(NOTES)).unwrap();
    let v = w.receives();
    assert!(v["ok"] == false && w.fx.read("many/one.md") == "1\n", "{v}");
    assert!(v["message"].as_str().unwrap().contains(NOTES), "{v}");
    drop(open);
    w.gets(1);
}

/// Nobody sits there: neither a question nor a hook of the person.
#[test]
fn it_asks_nothing_and_runs_no_hook() {
    let w = two();
    let marks = w.t.path().join("marks");
    std::fs::create_dir_all(&marks).unwrap();
    let script = |path: &Path, name: &str| {
        let mark = marks.join(name).to_string_lossy().replace('\\', "/");
        std::fs::write(path, format!("#!/bin/sh\ntouch '{mark}'\necho x\n")).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    std::fs::create_dir_all(w.a().join(".git/hooks")).unwrap();
    for h in ["post-checkout", "pre-rebase", "post-rewrite", "post-merge", "reference-transaction"] {
        script(&w.a().join(".git/hooks").join(h), h);
    }
    // (the last one also runs for a branch that seogo moves with its own commit)
    std::fs::remove_file(w.a().join(".git/hooks/reference-transaction")).unwrap();
    w.writes("Moves.");
    w.pushes(&[("many/new.md", Some("n\n"))]);
    w.gets(1);
    // a remote that wants a name and a password
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            running::read_http(&mut s);
            use std::io::Write as _;
            let _ = write!(s, "HTTP/1.1 401 x\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    git(w.a(), &["remote", "set-url", "origin", &format!("http://127.0.0.1:{port}/x.git")]);
    git(w.a(), &["config", "credential.helper", ""]);
    let ask = w.t.path().join("ask.sh");
    script(&ask, "asked");
    let begun = std::time::Instant::now();
    let o = w.cli().args(["sync", "--receive"]).env("GIT_ASKPASS", &ask).env("SSH_ASKPASS", &ask).output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["ok"] == false && o.status.code() == Some(1) && begun.elapsed().as_secs() < 60, "{v}");
    let left: Vec<_> = std::fs::read_dir(&marks).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
}

// ------------------------------------------------------------ out of git, and still here

const PICTURE: &str = "people/0001-ada/face.jpg";

/// A file goes out of git and stays with everybody, byte by byte; one that is
/// deleted goes.
#[test]
fn a_file_that_goes_out_of_git_stays_on_both_pcs() {
    let bytes = "\u{0}not a text\r\n\n";
    // `receives`: which command brings it
    for by_hand in [false, true] {
        let w = two();
        let wb = Workspace::open(&w.b, None).unwrap();
        w.pushes(&[(PICTURE, Some(bytes)), ("many/gone.md", Some("g\n"))]);
        w.gets(1);
        // a rule of this PC alone does not count
        w.fx.write(".git/info/exclude", "gone.md\n");
        // out of git on the other PC, while something comes from here
        w.fx.write("many/two.md", "from here\n");
        git(w.a(), &["commit", "-q", "-am", "from here"]);
        git(w.a(), &["push", "-q"]);
        let rules = std::fs::read_to_string(w.b.join(".gitignore")).unwrap();
        std::fs::write(w.b.join(".gitignore"), rules + "*.jpg\n").unwrap();
        git(&w.b, &["rm", "-q", "--cached", PICTURE]);
        git(&w.b, &["rm", "-q", "many/gone.md"]);
        git(&w.b, &["add", ".gitignore"]);
        git(&w.b, &["commit", "-q", "-m", "without the picture"]);
        let mut r = sync::sync(&wb, false).unwrap();
        assert!(r["ok"] == true && r["incoming"] == 1, "{r}");
        assert_eq!(std::fs::read_to_string(w.b.join(PICTURE)).unwrap(), bytes);
        sync::push_into(&wb, &mut r);
        assert_eq!(r["push"]["pushed"], true, "{r}");
        // and here
        let v = if by_hand { sync::sync(&w.fx.ws, false).unwrap() } else { w.receives() };
        assert!(v["ok"] == true && v["left"] == json!([PICTURE]), "{v}");
        for root in [w.a(), &w.b] {
            assert_eq!(std::fs::read_to_string(root.join(PICTURE)).unwrap(), bytes);
            assert!(!root.join("many/gone.md").exists());
            assert_eq!((status(root), git(root, &["ls-files", PICTURE])), (String::new(), String::new()));
        }
        if !by_hand {
            let o = w.cli().args(["summary", "--lang", "en"]).output().unwrap();
            let text = String::from_utf8(o.stdout).unwrap();
            assert!(text.contains("still on this computer") && text.contains(PICTURE), "{text}");
        }
    }
}

/// It was changed there and then taken out: the newest text stays, not the one from here.
#[test]
fn the_newest_text_stays() {
    let w = two();
    w.pushes(&[("many/a.txt", Some("old\n")), ("many/b.txt", Some("old\n"))]);
    w.gets(1);
    std::fs::write(w.b.join("many/a.txt"), "newest\n").unwrap();
    git(&w.b, &["commit", "-q", "-am", "newer"]);
    std::fs::write(w.b.join(".gitignore"), "/.seogo/local/\n*.png\n*.txt\n").unwrap();
    git(&w.b, &["rm", "-q", "--cached", "many/a.txt", "many/b.txt"]);
    w.sends();
    let v = w.gets(2);
    assert_eq!((w.fx.read("many/a.txt"), w.fx.read("many/b.txt")), ("newest\n".into(), "old\n".into()), "{v}");
    assert_eq!(v["left"], json!(["many/a.txt", "many/b.txt"]));
}

/// The settings say that a kind of file is not for git; no rule of git does.
#[test]
fn a_registered_file_stays_by_the_settings() {
    let set = |fx: &common::Fx| {
        let cfg = fx.read("seogo.toml");
        let kind = "{ name = \"avatar\", mode = \"link\", owner_types = [\"person\"]";
        assert!(cfg.contains(kind), "{cfg}");
        fx.write("seogo.toml", &cfg.replacen(kind, &format!("{kind}, local_only = true"), 1));
        fx.write("pics/x.dat", "x\n");
        let args = running::hr(fx, json!({"kind": "avatar", "id": "0001", "path": "pics/x.dat"}));
        let (code, v, err) = running::call(fx, "resource_register", &args, &[]);
        assert!(code == 0, "{v} {err}");
    };
    let w = two_with("false", set);
    assert_eq!(git(w.a(), &["ls-files", "pics"]), "pics/x.dat");
    git(&w.b, &["rm", "-q", "--cached", "pics/x.dat"]);
    git(&w.b, &["commit", "-q", "-m", "not for git"]);
    git(&w.b, &["push", "-q"]);
    let v = w.receives();
    assert!(v["left"] == json!(["pics/x.dat"]) && w.fx.read("pics/x.dat") == "x\n", "{v}");
    assert_eq!(git(w.a(), &["ls-files", "pics"]), "");
}

// ------------------------------------------------------------ ended in the middle

/// The steps at which a receive can be ended, in their order. `#n`: before the n-th file.
const STEPS: [&str; 14] = [
    "receive_copy",
    "sync_copy",
    "receive_look",
    "receive_ref",
    "receive_note",
    "receive_file#1",
    "receive_file#2",
    "receive_file#3",
    "receive_file#4",
    "receive_files",
    "receive_branch",
    "receive_moved",
    "receive_index",
    "receive_done",
];

/// This PC has commits of its own that move, and four files change.
fn before_the_end() -> (Two, String) {
    let w = two();
    w.writes("Answered before.");
    let new = w.pushes(&[
        ("many/one.md", Some("one from there\n")),
        ("many/new.md", Some("new from there\n")),
        (NOTES, Some("# Ops\n\nfrom there\n")),
        ("many/two.md", None),
    ]);
    (w, new)
}

fn all_there(w: &Two, new: &str, step: &str) {
    assert_eq!(status(w.a()), "", "{step}");
    assert_eq!(git(w.a(), &["merge-base", "HEAD", "origin/main"]), new, "{step}");
    assert_eq!((w.fx.read("many/one.md"), w.fx.read("many/new.md")), ("one from there\n".into(), "new from there\n".into()), "{step}");
    assert!(w.fx.read(NOTES).contains("from there") && !w.a().join("many/two.md").exists(), "{step}");
    assert!(w.remembers("Answered before."), "{step}");
    assert_eq!(git(w.a(), &["worktree", "list"]).lines().count(), 1, "{step}");
    assert!(!git(w.a(), &["for-each-ref"]).contains("refs/seogo") && git_out(w.a(), &["fsck", "--connectivity-only"]).status.success(), "{step}");
}

/// Wherever it is ended: the next write is accepted, the folder, HEAD and the index
/// are at the new commit in the end, and no answered write is lost.
#[test]
fn an_ended_receive_is_gone_on_with() {
    std::thread::scope(|s| {
        for part in [&STEPS[..4], &STEPS[4..8], &STEPS[8..11], &STEPS[11..]] {
            s.spawn(move || {
                for step in part {
                    let (w, new) = before_the_end();
                    w.dies(step);
                    // no file is half written
                    let one = w.fx.read("many/one.md");
                    assert!(["1\n", "one from there\n"].contains(&one.as_str()), "{step}: {one:?}");
                    let begun = w.a().join(".seogo/local/receive.json").exists();
                    let at = STEPS.iter().position(|x| x == step).unwrap();
                    assert_eq!(begun, (5..13).contains(&at), "{step}");
                    // a write comes first, on whatever is there now
                    note(&w.fx.ws, "right after").unwrap_or_else(|e| panic!("{step}: {e}"));
                    assert!(!w.a().join(".seogo/local/receive.json").exists(), "{step}");
                    if at >= 5 {
                        // it is all there before the write
                        assert_eq!(w.fx.read("many/one.md"), "one from there\n", "{step}");
                        assert_eq!(status(w.a()), "M people.jsonl", "{step}");
                    }
                    let v = w.receives();
                    assert!(v["ok"] == true, "{step}: {v}");
                    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true, "{step}");
                    all_there(&w, &new, step);
                    assert!(w.fx.read("people.jsonl").contains("right after"), "{step}");
                    // the commits that moved are still known as seogo's
                    w.pushes(&[("many/new.md", Some("once more\n"))]);
                    let v = w.gets(1);
                    assert!(w.fx.read("many/new.md") == "once more\n", "{step}: {v}");
                }
            });
        }
    });
}

/// Another command, a server and a person's sync go on with it too, and what only
/// reads does it when nobody else writes.
#[test]
fn whoever_comes_next_goes_on() {
    std::thread::scope(|s| {
        for next in ["check", "commit", "sync", "flush", "summary"] {
            s.spawn(move || {
                let (w, new) = before_the_end();
                w.dies("receive_file#2");
                let o = w.cli().arg(next).output().unwrap();
                assert!(o.status.success(), "{next}: {}", String::from_utf8_lossy(&o.stdout));
                assert!(!w.a().join(".seogo/local/receive.json").exists(), "{next}");
                assert!(w.fx.read(NOTES).contains("from there"), "{next}");
                if next != "sync" {
                    all_there(&w, &new, next);
                }
            });
        }
    });
    // while somebody writes, it says so and reads what is there
    let (w, new) = before_the_end();
    w.dies("receive_file#2");
    let lock = seogo::txn::lock_file(&w.a().join(".seogo/local/write.lock"), std::time::Duration::from_secs(5)).unwrap();
    let o = w.cli().args(["memory", "list"]).output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success() && said.contains("is just being put at a newer commit"), "{said}");
    drop(lock);
    // ended a second time while it goes on
    let o = w.cli().arg("commit").env("SEOGO_TEST_DIE", "receive_file#3@0").output().unwrap();
    assert!(!o.status.success());
    let o = w.cli().arg("commit").output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    all_there(&w, &new, "twice");
}

// ------------------------------------------------------------ what happened in between

/// A person fetched meanwhile: what they know is newer, and stays.
#[test]
fn a_fetch_in_between_is_not_taken_back() {
    let (w, new) = before_the_end();
    w.dies("receive_files");
    let newer = w.pushes(&[("many/new.md", Some("newer\n"))]);
    git(w.a(), &["fetch", "-q"]);
    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
    assert_eq!((git(w.a(), &["rev-parse", "origin/main"]), git(w.a(), &["merge-base", "HEAD", "origin/main"])), (newer, new));
    assert_eq!((status(w.a()), w.fx.read("many/new.md")), (String::new(), "new from there\n".into()));
    w.gets(1);
}

/// A person changed one of the files, or deleted it: theirs stays, the rest comes.
#[test]
fn a_file_changed_in_between_stays_a_persons() {
    for deleted in [false, true] {
        let (w, new) = before_the_end();
        w.dies("receive_ref");
        w.dies("receive_file#1");
        if deleted {
            std::fs::remove_file(w.a().join("many/one.md")).unwrap();
        } else {
            w.fx.write("many/one.md", "by hand\n");
        }
        note(&w.fx.ws, "goes on").unwrap();
        assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
        assert_eq!(status(w.a()), if deleted { "D many/one.md" } else { "M many/one.md" });
        assert_eq!((w.fx.read("many/new.md"), git(w.a(), &["merge-base", "HEAD", "origin/main"])), ("new from there\n".into(), new));
        if !deleted {
            assert_eq!(w.fx.read("many/one.md"), "by hand\n");
        }
        let said = || {
            let o = w.cli().args(["doctor"]).output().unwrap();
            let v: Value = serde_json::from_slice(&o.stdout).unwrap();
            v["items"].as_array().unwrap().iter().any(|i| i["code"] == "receive_theirs" && i["detail"].as_str().unwrap().contains("many/one.md"))
        };
        assert!(said());
        git(w.a(), &["checkout", "-q", "--", "many/one.md"]);
        assert!(!said());
    }
}

/// HEAD is somewhere else: nothing more is touched and nothing written, and the
/// commands in the text lead out of it.
#[test]
fn another_commit_or_branch_in_between_is_for_a_person() {
    std::thread::scope(|s| {
        for (branch, take) in [(true, true), (true, false), (false, true), (false, false)] {
            s.spawn(move || {
                let (w, _) = before_the_end();
                w.dies("receive_file#2");
                let which = format!("branch {branch}, take {take}");
                if branch {
                    // the same commit
                    git(w.a(), &["checkout", "-q", "-b", "side"]);
                } else {
                    git(w.a(), &["commit", "-q", "--allow-empty", "-m", "by hand"]);
                }
                let look = || (head(w.a()), status(w.a()), w.fx.read(NOTES));
                let before = look();
                let e = note(&w.fx.ws, "not now").unwrap_err();
                assert!(e.contains("nothing was written") && e.contains(NOTES), "{which}: {e}");
                assert_eq!(look(), before, "{which}");
                let o = w.cli().arg("doctor").output().unwrap();
                let text = String::from_utf8_lossy(&o.stdout).into_owned();
                assert!(text.contains("receive_stopped") && text.contains("git reset --hard"), "{which}: {text}");
                let o = w.cli().args(["summary", "--lang", "en"]).output().unwrap();
                assert!(String::from_utf8_lossy(&o.stdout).contains("only partly at the newer state"), "{which}");
                // the commands it names
                let named: Vec<&str> = e.split('`').skip(1).step_by(2).collect();
                let run = |starts: &str| {
                    let c = named.iter().find(|c| c.starts_with(starts)).unwrap_or_else(|| panic!("{which}: no {starts} in {e}"));
                    git(w.a(), &c.split(' ').skip(1).collect::<Vec<_>>());
                };
                if take {
                    if branch {
                        run("git switch");
                    }
                    run("git reset --hard");
                } else {
                    std::fs::remove_file(w.a().join(".seogo/local/receive.json")).unwrap();
                    git(w.a(), &["checkout", "-q", "HEAD", "--", "."]);
                }
                note(&w.fx.ws, "works again").unwrap_or_else(|e| panic!("{which}: {e}"));
                assert_eq!(take, w.fx.read(NOTES).contains("from there"), "{which}");
                if take {
                    assert_eq!(status(w.a()), "M people.jsonl", "{which}");
                }
            });
        }
    });
}

/// A program opened a file after the look: nothing is written until it is closed,
/// and then it goes on.
#[cfg(windows)]
#[test]
fn a_file_opened_in_between_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let (w, new) = before_the_end();
    w.dies("receive_file#1");
    let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(w.a().join(NOTES)).unwrap();
    let e = note(&w.fx.ws, "not now").unwrap_err().replace('\\', "/");
    // (or it looked at the changed files before it went on with them)
    assert!((e.contains("nothing was written") || e.contains("cannot be read")) && e.contains(NOTES), "{e}");
    drop(open);
    assert!(!w.fx.read("people.jsonl").contains("not now"));
    // (what could not be read is looked at again after a pause)
    let begun = std::time::Instant::now();
    while let Err(e) = note(&w.fx.ws, "now") {
        assert!(e.contains("cannot be read") && begun.elapsed() < std::time::Duration::from_secs(20), "{e}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
    all_there(&w, &new, "opened");
}

/// Another git holds the index, or left its lock: the files and HEAD are right,
/// and the index follows as soon as it is free.
#[test]
fn a_locked_index_follows_later() {
    let (w, new) = before_the_end();
    w.dies("receive_file#1");
    let lock = w.a().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    note(&w.fx.ws, "beside the lock").unwrap();
    assert!(!w.a().join(".seogo/local/receive.json").exists() && w.fx.read(NOTES).contains("from there"));
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
    all_there(&w, &new, "locked");
}

/// seogo writes right before the folder changes: it is done once more, with that in it.
#[test]
fn a_write_of_seogo_in_between_comes_along() {
    let (w, new) = before_the_end();
    let root = w.a().to_path_buf();
    seogo::txn::fault::on("sync_copy", move || {
        note(&Workspace::open(&root, None).unwrap(), "just now").unwrap();
    });
    let v = w.gets(1);
    assert!(w.fx.read("people.jsonl").contains("just now"), "{v}");
    all_there(&w, &new, "just now");
}

/// A person saves a file of those that come, at any moment: their text stays.
#[test]
fn a_file_saved_at_the_last_moment_stays() {
    const POINTS: [&str; 7] = ["receive_look", "receive_read", "receive_ref", "receive_note", "receive_file", "swap#1", "swap#2"];
    std::thread::scope(|s| {
        for by_hand in [false, true] {
            for file in ["many/one.md", "many/new.md"] {
                s.spawn(move || {
                    for point in POINTS {
                        let (w, _) = before_the_end();
                        let (path, (tell, saved)) = (w.a().join(file), std::sync::mpsc::channel());
                        // (on Windows a file that is being replaced cannot be saved, and the program hears that)
                        let save = move || tell.send(std::fs::write(&path, "by a person\n").is_ok()).unwrap();
                        match point {
                            "swap#1" => seogo::txn::fault::on("txn_swap", save),
                            "swap#2" => seogo::txn::fault::on("txn_swap", || seogo::txn::fault::on("txn_swap", save)),
                            p => seogo::txn::fault::on(p, save),
                        }
                        let v = if by_hand { sync::sync(&w.fx.ws, false) } else { receive::receive(&w.fx.ws) }.unwrap();
                        let kept = w.fx.read(file);
                        let which = format!("{point} {file} {by_hand}: {kept:?} {v}");
                        let said_no = !saved.try_recv().unwrap();
                        assert!(!said_no || (cfg!(windows) && point.starts_with("swap")), "{which}");
                        assert!(said_no || kept == "by a person\n", "{which}");
                        assert!(!w.a().join(".seogo/local/receive").exists(), "{which}");
                    }
                });
            }
        }
    });
}

/// The new commit is made and checked while others write: only the change of the
/// folder itself makes them wait.
#[test]
fn a_sync_makes_nobody_wait_while_it_copies() {
    let (w, new) = before_the_end();
    let (tell, writes) = std::sync::mpsc::channel();
    for point in ["sync_copy", "sync_rebase"] {
        let (root, tell) = (w.a().to_path_buf(), tell.clone());
        seogo::txn::fault::on(point, move || {
            let free = std::thread::spawn(move || {
                let lock = seogo::writer::hold(&root, std::time::Duration::ZERO).map(drop);
                lock.map(|()| note(&Workspace::open(&root, None).unwrap(), point).unwrap())
            });
            tell.send(free.join().unwrap().map(|_| ())).unwrap();
        });
    }
    let r = sync::sync(&w.fx.ws, false).unwrap();
    assert_eq!((r["ok"].clone(), writes.try_iter().collect::<Vec<_>>()), (json!(true), vec![Ok(()), Ok(())]), "{r}");
    assert!(w.fx.read("people.jsonl").contains("sync_rebase"), "{r}");
    all_there(&w, &new, "sync");
}

/// Somebody writes each time the new commit is made. The last time they wait for the
/// sync, and not the sync for them.
#[test]
fn a_sync_ends_where_somebody_always_writes() {
    let (w, new) = before_the_end();
    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    fn next(root: std::path::PathBuf, n: usize, all: std::sync::Arc<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>>) {
        seogo::txn::fault::on("sync_copy", move || {
            let (tell, done) = std::sync::mpsc::channel();
            let r = root.clone();
            let one = std::thread::spawn(move || {
                let text = format!("round {n}");
                while note(&Workspace::open(&r, None).unwrap(), &text).is_err() {}
                let _ = tell.send(());
            });
            all.lock().unwrap().push(one);
            // (the last one is not done before the sync is)
            let _ = done.recv_timeout(std::time::Duration::from_secs(if n < 3 { 60 } else { 1 }));
            next(root, n + 1, all);
        });
    }
    next(w.a().to_path_buf(), 1, writes.clone());
    let r = sync::sync(&w.fx.ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    let writes = std::mem::take(&mut *writes.lock().unwrap());
    // (the last ones are of a look at the result)
    assert!(r["committed_again"].as_array().is_some_and(|c| c.len() == 2) && writes.len() >= 3, "{r}");
    writes.into_iter().for_each(|t| t.join().unwrap());
    let log = w.fx.read("people.jsonl");
    assert!((1..=3).all(|n| log.contains(&format!("round {n}"))), "{log}");
    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
    all_there(&w, &new, "always");
}

/// It was ended when the branch was there already, and an older seogo or a person
/// committed on top of that: it ends by itself.
#[test]
fn a_commit_on_top_of_what_came_is_no_obstacle() {
    let (w, new) = before_the_end();
    w.dies("receive_moved");
    git(w.a(), &["reset", "-q"]);
    git(w.a(), &["commit", "-q", "--allow-empty", "-m", "by hand"]);
    note(&w.fx.ws, "goes on").unwrap();
    assert_eq!(write::commit(&w.fx.ws, false).unwrap()["ok"], true);
    all_there(&w, &new, "on top");
}

/// git's lock was left, and nothing newer comes: the index follows all the same.
#[test]
fn the_index_follows_when_nothing_new_comes() {
    let w = two();
    w.pushes(&[("many/one.md", Some("one from there\n"))]);
    let lock = w.a().join(".git/index.lock");
    let l = lock.clone();
    seogo::txn::fault::on("receive_moved", move || std::fs::write(l, "").unwrap());
    assert_eq!(receive::receive(&w.fx.ws).unwrap()["received"], 1);
    std::fs::remove_file(&lock).unwrap();
    assert_ne!(status(w.a()), "");
    w.gets(0);
}

/// The note of what is still to do cannot be read: nothing is written, and the text
/// says what a person can do.
#[test]
fn a_broken_note_is_for_a_person() {
    let (w, _) = before_the_end();
    w.dies("receive_file#2");
    w.fx.write(".seogo/local/receive.json", "{\"branch\": ");
    let e = note(&w.fx.ws, "not now").unwrap_err();
    assert!(e.contains("Look at `git status`") && e.contains("Then delete") && e.contains("receive.json"), "{e}");
    std::fs::remove_file(w.a().join(".seogo/local/receive.json")).unwrap();
    git(w.a(), &["checkout", "-q", "--", "."]);
    git(w.a(), &["clean", "-q", "-f", "many"]);
    note(&w.fx.ws, "works again").unwrap();
    assert_eq!(sync::sync(&w.fx.ws, false).unwrap()["ok"], true);
    assert!(w.fx.read(NOTES).contains("from there"));
}

// ------------------------------------------------------------ by itself

/// However it fails, `doctor` says so until it works again.
#[test]
fn an_error_is_remembered() {
    let w = two_with("false", |fx| fx.write(".seogo/setup.toml", "schema_version = 1\n[server]\nautostart = false\n"));
    let o = w.cli().args(["setup", "--apply", "--yes", "--receive", "30"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let refused = || {
        let o = w.cli().arg("doctor").output().unwrap();
        String::from_utf8_lossy(&o.stdout).contains("receive_refused")
    };
    let local = w.a().join(".seogo/local");
    w.gets(0);
    assert!(!refused());
    // no lock can be made there, and what an ended one left cannot be removed
    std::fs::remove_file(local.join("receive.lock")).unwrap();
    std::fs::create_dir(local.join("receive.lock")).unwrap();
    assert!(receive::receive(&w.fx.ws).is_err() && refused());
    std::fs::remove_dir(local.join("receive.lock")).unwrap();
    w.gets(0);
    assert!(!refused());
    std::fs::write(local.join("receive"), "").unwrap();
    assert!(receive::receive(&w.fx.ws).unwrap()["ok"] == false && refused());
    std::fs::remove_file(local.join("receive")).unwrap();
    w.gets(0);
    assert!(!refused());
}

/// `seogo setup --receive` shows what it means and asks; the setting is on this PC only.
#[test]
fn it_is_turned_on_by_a_person() {
    let w = two_with("false", |fx| fx.write(".seogo/setup.toml", "schema_version = 1\n[server]\nautostart = false\n"));
    let setup = |args: &[&str]| -> Value {
        let o = w.cli().arg("setup").args(args).output().unwrap();
        serde_json::from_slice(&o.stdout).unwrap_or_else(|_| json!({"error": String::from_utf8_lossy(&o.stderr)}))
    };
    let kept = || {
        let d = common::isolate_state().join("workspaces");
        let files = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
        let key = seogo::local::workspace_file(w.a(), "receive.toml");
        files.filter(|p| p.file_name() == key.file_name()).map(|p| std::fs::read_to_string(p).unwrap()).next()
    };
    for bad in ["4", "1441", "on", ""] {
        assert!(setup(&["--receive", bad])["error"].as_str().unwrap().contains("5 to 1440"), "{bad}");
    }
    let plan = setup(&["--receive", "30"]);
    let text = plan["actions"][0]["detail"].as_str().unwrap();
    assert_eq!((plan["actions"].as_array().unwrap().len(), kept()), (1, None), "{plan}");
    for says in ["without asking", "rules, rooms and settings", "No HTTP server", "does not push"] {
        assert!(text.contains(says), "{says}: {text}");
    }
    assert!(plan["next"].as_str().unwrap().contains("--receive \"30\" --plan"), "{plan}");
    let done = setup(&["--apply", "--receive", "30", "--plan", plan["plan"].as_str().unwrap()]);
    assert!(done["ok"] == true && kept().unwrap().contains("every_minutes = 30"), "{done}");
    assert_eq!(status(w.a()), "");
    assert_eq!(setup(&["--receive", "30"])["actions"][0]["status"], "ok");
    let item = |code: &str| {
        let o = w.cli().arg("doctor").output().unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        v["items"].as_array().unwrap().iter().find(|i| i["code"] == code).cloned()
    };
    // nobody does it as long as no server runs
    let receive = item("receive").unwrap();
    assert!(receive["status"] == "warn" && receive["detail"].as_str().unwrap().contains("none runs"), "{receive}");
    // what is in the way is said until it is gone
    w.pushes(&[("many/new.md", Some("n\n"))]);
    w.fx.write("many/one.md", "by hand\n");
    w.refuses("many/one.md");
    let first = item("receive_refused").unwrap()["detail"].clone();
    w.refuses("many/one.md");
    assert_eq!(item("receive_refused").unwrap()["detail"], first, "since when it is so");
    let o = w.cli().args(["summary", "--lang", "en"]).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("has not come into this folder since"));
    git(w.a(), &["checkout", "-q", "--", "many/one.md"]);
    w.gets(1);
    assert!(item("receive_refused").is_none());
    assert_eq!(setup(&["--apply", "--yes", "--receive", "off"])["ok"], true);
    assert!(kept().is_none() && item("receive").is_none());
}

/// The server does it, also when it or its helper is ended in the middle. While
/// somebody writes, it waits.
#[test]
fn the_server_receives_by_itself() {
    let w = two();
    let set = |fx: &common::Fx| {
        let o = running::command(fx).args(["setup", "--apply", "--yes", "--receive", "5"]).stdin(Stdio::null()).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    w.fx.write(".git/info/exclude", "/.seogo/setup.toml\n");
    w.fx.write(".seogo/setup.toml", "schema_version = 1\n[server]\nautostart = false\n");
    set(&w.fx);
    let state = w.a().join(".seogo/local/receive-state.json");
    let asked = || std::fs::read_to_string(&state).is_ok_and(|t| serde_json::from_str::<Value>(&t).unwrap()["asked"].is_number());
    let soon = |what: &str, f: &dyn Fn() -> bool| {
        let begun = std::time::Instant::now();
        while !f() {
            assert!(begun.elapsed().as_secs() < 90, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    w.pushes(&[("many/one.md", Some("one from there\n")), ("many/new.md", Some("n\n"))]);
    // calls ran a moment ago (it has just started)
    let (server, _) = running::serve(&w.fx);
    soon("it does not look", &asked);
    assert!(serde_json::from_str::<Value>(&std::fs::read_to_string(&state).unwrap()).unwrap()["waits_since"].is_number());
    drop(server);
    assert_eq!(w.fx.read("many/one.md"), "1\n");
    // its helper ends in the middle, and the server with it
    std::fs::remove_file(&state).unwrap();
    let quiet = |c: &mut std::process::Command| c.env("SEOGO_TEST_QUIET", "0").env("SEOGO_TEST_DIE", "receive_file#2@0").spawn().unwrap();
    let (mut server, _) = running::serve_as(&w.fx, "state", quiet);
    soon("nothing begins", &|| w.a().join(".seogo/local/receive.json").exists());
    let _ = server.0.kill();
    let _ = server.0.wait();
    // the next one goes on before it reads the folder
    let (_server, _) = running::serve(&w.fx);
    soon("it does not go on", &|| !w.a().join(".seogo/local/receive.json").exists());
    assert_eq!((w.fx.read("many/one.md"), w.fx.read("many/new.md"), status(w.a())), ("one from there\n".into(), "n\n".into(), String::new()));
    let (code, v, err) = running::call(&w.fx, "node_update", &running::hr(&w.fx, json!({"type": "person", "id": "0002", "fields": {"note": "after"}})), &[]);
    assert!(code == 0, "{v} {err}");
}

/// A server of another version, and an update that runs: the settings that come may
/// be for one of them only.
#[test]
fn another_version_of_the_server_stops_it() {
    let w = two();
    w.pushes(&[("many/new.md", Some("n\n"))]);
    let port = running::other_program(&w.fx, |_, s| running::respond(s, 200, &json!({"version": "0.0.1"})));
    let _lock = running::instance_lock(&w.fx);
    running::token(&w.fx);
    let o = running::command(&w.fx).args(["sync", "--receive"]).stdin(Stdio::null()).output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["ok"] == false && v["message"].as_str().unwrap().contains("is seogo 0.0.1"), "{port}: {v}");
    assert!(!w.a().join("many/new.md").exists());
}

/// How long a write waits while a receive goes on in a big folder (3,000 notes and
/// 300 pictures of 1 MB). A measurement, so it is only run by hand. It asks for the
/// lock again and again and writes nothing: somebody who writes all the time makes a
/// receive wait for its next turn.
#[test]
#[ignore = "a measurement"]
fn how_long_writes_wait_in_a_big_folder() {
    let w = two_with("false", |fx| {
        let line = "a line of a note that somebody wrote some time ago\n";
        for i in 0..3000 {
            fx.write(&format!("many/{:02}/note-{i}.md", i % 60), &format!("{i}\n{}", line.repeat(80)));
        }
        let mut x = 88172645463325252u64;
        for i in 0..300 {
            let bytes: Vec<u8> = (0..131072)
                .flat_map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x.to_le_bytes()
                })
                .collect();
            let p = fx.root().join(format!("pictures/{i}.jpg"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
    });
    for (round, files) in [(0, 0), (1, 1), (2, 20), (3, 600)] {
        let texts: Vec<(String, String)> = (0..files).map(|i| (format!("many/{:02}/note-{i}.md", i % 60), format!("round {round} {i}\n"))).collect();
        if files > 0 {
            w.pushes(&texts.iter().map(|(f, t)| (f.as_str(), Some(t.as_str()))).collect::<Vec<_>>());
        }
        note(&w.fx.ws, &format!("before round {round}")).unwrap();
        let began = std::time::Instant::now();
        let mut child = (files > 0).then(|| w.cli().args(["sync", "--receive"]).stdout(Stdio::piped()).spawn().unwrap());
        let mut waits = Vec::new();
        while match &mut child {
            Some(c) => c.try_wait().unwrap().is_none(),
            None => waits.len() < 50,
        } {
            let t = std::time::Instant::now();
            drop(seogo::writer::hold(w.a(), std::time::Duration::from_secs(60)).unwrap());
            waits.push(t.elapsed().as_millis());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let took = began.elapsed().as_millis();
        let said = child.map(|c| String::from_utf8_lossy(&c.wait_with_output().unwrap().stdout).into_owned()).unwrap_or_default();
        waits.sort();
        let n = waits.len();
        println!("{files} files: {took} ms, {n} times, median {} ms, longest {:?} ms", waits[n / 2], &waits[n.saturating_sub(4)..]);
        assert!(files == 0 || said.contains("\"ok\": true"), "{said}");
    }
}
