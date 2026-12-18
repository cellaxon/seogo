//! `seogo sync` between two clones of one workspace through a local bare
//! remote: per-entry memory files merge, appended event lines merge, a
//! real conflict is reported and rolled back, an id created on both PCs is
//! caught by check, and nothing is pushed without being asked.

mod common;

use seogo::store::Workspace;
use seogo::{sync, tools, write};
use serde_json::{Map, json};
use std::path::{Path, PathBuf};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn identity(dir: &Path) {
    identity_crlf(dir, "false");
}

fn identity_crlf(dir: &Path, autocrlf: &str) {
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "core.autocrlf", autocrlf]);
}

/// (fixture, second clone root). The fixture is PC A; B is a clone.
fn two_pcs() -> (common::Fx, PathBuf, tempfile::TempDir) {
    two_pcs_crlf("false")
}

/// Two PCs with the given `core.autocrlf` (Git for Windows sets `true`).
fn two_pcs_crlf(autocrlf: &str) -> (common::Fx, PathBuf, tempfile::TempDir) {
    let fx = common::fixture();
    let a = fx.root().to_path_buf();
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    git(tmp.path(), &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
    git(&a, &["init", "-q", "-b", "main"]);
    identity_crlf(&a, autocrlf);
    std::fs::write(a.join(".gitignore"), "/.seogo/local/\n").unwrap();
    git(&a, &["add", "-A"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    git(&a, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&a, &["push", "-q", "-u", "origin", "main"]);
    let b = tmp.path().join("b");
    git(tmp.path(), &["clone", "-q", "-c", &format!("core.autocrlf={autocrlf}"), remote.to_str().unwrap(), b.to_str().unwrap()]);
    identity_crlf(&b, autocrlf);
    (fx, b, tmp)
}

fn remember(ws: &Workspace, owner: &str, text: &str) {
    let v = tools::memory_add(ws, tools::NewMemory { owner, text, source: "t", ..Default::default() }).unwrap();
    tools::audit_memory(ws, &common::hr(), "memory_add", owner, &[v["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
}

fn hire(ws: &Workspace, name: &str, slug: &str) -> String {
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_create", dry_run: false, confirm: None, date: None };
    let f = json!({"team": "01", "lead": false, "tag": format!("{} [Dev·Eng] {name}", &slug[..1].to_uppercase()), "name": name, "slug": slug});
    write::node_create(ws, "person", f.as_object().unwrap().clone(), Map::new(), &o).unwrap()["id"].as_str().unwrap().to_string()
}

#[test]
fn memories_from_two_pcs_merge_and_push_needs_a_request() {
    let (fx, b, _t) = two_pcs();
    let wb = Workspace::open(&b, None).unwrap();
    remember(&fx.ws, "0001", "Fact from A.");
    remember(&wb, "0001", "Fact from B.");
    let ra = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(ra["ok"], true, "{ra}");
    assert_eq!(ra["gitattributes_updated"], true, "{ra}");
    assert!(fx.read(".gitattributes").contains("/people.jsonl merge=union"));
    // sync alone never pushes
    assert_eq!(ra["outgoing"].as_u64().unwrap(), 2, "{ra}");
    assert!(ra.get("push").is_none());
    sync::push(&fx.ws).unwrap();
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], true, "{rb}");
    assert_eq!(rb["incoming"], 2, "{rb}");
    sync::push(&wb).unwrap();
    let ra = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(ra["ok"], true, "{ra}");
    for ws in [&fx.ws, &wb] {
        ws.invalidate();
        let texts: Vec<String> = tools::memory_list(ws, Some("0001"), &Default::default()).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_string())
            .collect();
        assert!(texts.contains(&"Fact from A.".into()) && texts.contains(&"Fact from B.".into()), "{texts:?}");
    }
    // tags are never pushed
    git(fx.root(), &["tag", "local-only"]);
    remember(&fx.ws, "0002", "Another.");
    sync::sync(&fx.ws, false).unwrap();
    sync::push(&fx.ws).unwrap();
    let remote = b.parent().unwrap().join("remote.git");
    assert_eq!(git(&remote, &["tag", "--list"]), "");
}

#[test]
fn event_lines_appended_on_both_pcs_merge_and_a_duplicate_id_fails_check() {
    let (fx, b, _t) = two_pcs();
    let wb = Workspace::open(&b, None).unwrap();
    // set up the merge rule first, as a team would
    let r = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    sync::push(&fx.ws).unwrap();
    sync::sync(&wb, false).unwrap();
    // both PCs change different people: the lines merge
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(&fx.ws, "0001", None, json!({"note": "from A"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
    write::node_update(&wb, "0002", None, json!({"note": "from B"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
    assert_eq!(sync::sync(&fx.ws, false).unwrap()["ok"], true);
    sync::push(&fx.ws).unwrap();
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], true, "{rb}");
    let note = |ws: &Workspace, id: &str| tools::get(ws, id, Some("person"), &["note".into()], &[]).unwrap()["fields"]["note"].clone();
    assert_eq!(note(&wb, "0001"), "from A");
    assert_eq!(note(&wb, "0002"), "from B");
    sync::push(&wb).unwrap();
    assert_eq!(sync::sync(&fx.ws, false).unwrap()["ok"], true);
    // both PCs hire someone before syncing: both pick 0005
    assert_eq!(hire(&fx.ws, "Ann Lee", "ann"), "0005");
    assert_eq!(hire(&wb, "Bob Kim", "bob"), "0005");
    // (the fixture's room file does not list the new hire, so check fails on
    // A too; push anyway to get A's line to B)
    let ra = sync::sync(&fx.ws, false).unwrap();
    assert!(ra["check"]["errors"].to_string().contains("Ann Lee"), "{ra}");
    sync::push(&fx.ws).unwrap();
    let head_b = git(&b, &["rev-parse", "HEAD"]);
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], false, "{rb}");
    let errs = rb["new_errors"].to_string();
    assert!(errs.contains("0005 is created again") && errs.contains("two PCs"), "{errs}");
    assert!(rb["message"].as_str().unwrap().contains("nothing was pushed"), "{rb}");
    // B is back where it was: its own 0005 and every read tool work
    assert_eq!(rb["rolled_back"], true, "{rb}");
    // (sync committed B's own hire first; the merge is undone)
    let ancestor =
        |a: &str, b2: &str| std::process::Command::new("git").args(["merge-base", "--is-ancestor", a, b2]).current_dir(&b).status().unwrap().success();
    assert!(ancestor(&head_b, "HEAD"));
    assert!(!ancestor("origin/main", "HEAD"), "the merge is undone");
    assert_eq!(rb["head"].as_str().unwrap(), git(&b, &["rev-parse", "HEAD"]));
    assert_eq!(git(&b, &["status", "--porcelain", "--untracked-files=no"]), "");
    let v = tools::get(&wb, "0005", Some("person"), &["name".into()], &[]).unwrap();
    assert_eq!(v["fields"]["name"], "Bob Kim", "{v}");
    assert!(git(&b, &["rev-parse", "origin/main"]) != head_b, "the fetched branch stays");
}

/// A bad line in an event log (here: an id created twice, as after a hand
/// merge) is skipped and reported by check; every read tool keeps working,
/// and a write that would add a new bad line is rolled back.
#[test]
fn a_bad_event_line_does_not_stop_the_read_tools() {
    let fx = common::fixture();
    let first = fx.read("people.jsonl").lines().next().unwrap().to_string();
    fx.write("people.jsonl", &format!("{}{first}\nnot json\n", fx.read("people.jsonl")));
    fx.ws.invalidate();
    let v = tools::get(&fx.ws, "0001", Some("person"), &["name".into()], &[]).unwrap();
    assert!(v["fields"]["name"].is_string(), "{v}");
    let c = tools::check(&fx.ws).unwrap();
    let errs = c["errors"].to_string();
    assert!(errs.contains("is created again") && errs.contains("people.jsonl"), "{errs}");
    // writes still work and are checked against the problems already there
    let c2 = common::hr();
    let o = write::Opts { caller: &c2, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(&fx.ws, "0002", None, json!({"note": "fine"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
}

#[test]
fn a_real_conflict_is_reported_and_nothing_changes() {
    let (fx, b, _t) = two_pcs();
    let wb = Workspace::open(&b, None).unwrap();
    assert_eq!(sync::sync(&fx.ws, false).unwrap()["ok"], true);
    sync::push(&fx.ws).unwrap();
    assert_eq!(sync::sync(&wb, false).unwrap()["ok"], true);
    // the same line of a hand-written file, changed on both PCs
    let f = "rooms/02-ops.md";
    let base = fx.read(f);
    let first = base.lines().next().unwrap().to_string();
    std::fs::write(fx.root().join(f), base.replacen(&first, "# changed on A", 1)).unwrap();
    git(fx.root(), &["commit", "-q", "-am", "A"]);
    std::fs::write(b.join(f), base.replacen(&first, "# changed on B", 1)).unwrap();
    git(&b, &["commit", "-q", "-am", "B"]);
    assert_eq!(sync::sync(&fx.ws, false).unwrap()["ok"], true);
    sync::push(&fx.ws).unwrap();
    let head = git(&b, &["rev-parse", "HEAD"]);
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], false, "{rb}");
    assert_eq!(rb["conflicts"], json!([f]), "{rb}");
    assert_eq!(rb["rebase_aborted"], true);
    assert_eq!(git(&b, &["rev-parse", "HEAD"]), head, "HEAD unchanged");
    assert!(std::fs::read_to_string(b.join(f)).unwrap().contains("changed on B"));
    assert_eq!(git(&b, &["status", "--porcelain", "--untracked-files=no"]), "");
}

#[test]
fn uncommitted_hand_edits_stop_the_sync_and_dry_run_changes_nothing() {
    let (fx, _b, _t) = two_pcs();
    remember(&fx.ws, "0001", "Pending.");
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let d = sync::sync(&fx.ws, true).unwrap();
    assert_eq!(d["ok"], true, "{d}");
    assert_eq!(d["commit"]["files"].as_array().unwrap().len(), 1, "{d}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);
    assert!(!fx.root().join(".gitattributes").exists());
    fx.write("rooms/02-ops.md", &(fx.read("rooms/02-ops.md") + "\nhand note\n"));
    let r = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["dirty"], json!(["rooms/02-ops.md"]), "{r}");
    // seogo's own change was still committed
    assert_ne!(git(fx.root(), &["rev-parse", "HEAD"]), head);
}

#[test]
fn cli_push_needs_confirmation() {
    let (fx, _b, _t) = two_pcs();
    remember(&fx.ws, "0001", "To share.");
    let run = |extra: &[&str]| {
        let mut args = vec!["--workspace", fx.root().to_str().unwrap(), "sync", "--push"];
        args.extend_from_slice(extra);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo")).args(&args).stdin(std::process::Stdio::null()).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&o.stderr)))
    };
    let r = run(&[]);
    assert_eq!(r["push"]["pushed"], false, "{r}");
    assert_eq!(git(fx.root(), &["rev-list", "--count", "origin/main..HEAD"]), "2");
    let r = run(&["--yes"]);
    assert_eq!(r["push"]["pushed"], true, "{r}");
    assert_eq!(git(fx.root(), &["rev-list", "--count", "origin/main..HEAD"]), "0");
}

/// A person's uncommitted edit of .gitattributes is never swept into the
/// block commit; a rename is reported by its new name; memory lock files
/// never show up in git (Neon N-7).
#[test]
fn sync_never_commits_a_persons_gitattributes_edit() {
    let (fx, _b, _t) = two_pcs();
    // the block is missing, and someone has edited the file by hand
    fx.write(".gitattributes", "*.psd binary\n");
    git(fx.root(), &["add", ".gitattributes"]);
    git(fx.root(), &["commit", "-q", "-m", "attrs"]);
    fx.write(".gitattributes", "*.psd binary\n*.ai binary\n");
    remember(&fx.ws, "0001", "Fact.");
    let r = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["dirty"], json!([".gitattributes"]), "{r}");
    assert!(r["warnings"].to_string().contains(".gitattributes has uncommitted changes"), "{r}");
    let committed = git(fx.root(), &["show", "HEAD:.gitattributes"]);
    assert!(!committed.contains("*.ai"), "the person's line was committed: {committed}");
    assert_eq!(fx.read(".gitattributes"), "*.psd binary\n*.ai binary\n", "left as the person wrote it");
    // the person commits; the next sync adds the block
    git(fx.root(), &["commit", "-q", "-am", "more attrs"]);
    let r = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert!(git(fx.root(), &["show", "HEAD:.gitattributes"]).contains("merge=union"));
    // a rename shows up under its new name
    git(fx.root(), &["mv", "rooms/02-ops.md", "rooms/02-ops-renamed.md"]);
    let r = sync::sync(&fx.ws, true).unwrap();
    assert_eq!(r["dirty"], json!(["rooms/02-ops-renamed.md"]), "{r}");
    git(fx.root(), &["mv", "rooms/02-ops-renamed.md", "rooms/02-ops.md"]);
    // memory locks exist but git does not see them
    assert!(fx.root().join("memories/.locks").is_dir());
    assert_eq!(git(fx.root(), &["status", "--porcelain", "--untracked-files=all"]), "");
}

/// A workspace in a subfolder of the repository: sync reports its own dirty
/// files with workspace-relative names and ignores the rest of the repository.
#[test]
fn sync_in_a_subfolder_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let fx = common::fixture();
    let ws_dir = repo.join("team");
    std::fs::create_dir_all(&repo).unwrap();
    let copy = std::process::Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(&repo).status().unwrap();
    assert!(copy.success());
    identity(&repo);
    fn cp(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                cp(&e.path(), &to.join(e.file_name()));
            } else {
                std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    }
    cp(fx.root(), &ws_dir);
    std::fs::write(repo.join("README.md"), "outside\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "/team/.seogo/local/\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let remote = tmp.path().join("remote.git");
    git(tmp.path(), &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
    git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&repo, &["push", "-q", "-u", "origin", "main"]);
    let ws = Workspace::open(&ws_dir, None).unwrap();
    std::fs::write(repo.join("README.md"), "outside, edited\n").unwrap();
    std::fs::write(ws_dir.join("rooms/02-ops.md"), "edited\n").unwrap();
    let r = sync::sync(&ws, true).unwrap();
    assert_eq!(r["dirty"], json!(["rooms/02-ops.md"]), "{r}");
}

/// With `core.autocrlf=true` (the Git for Windows default) git hands back
/// HEAD with CRLF line ends while seogo writes LF. A file seogo wrote and
/// committed, then changed again, is still committed, and a sync on the
/// other PC goes through.
#[test]
fn commit_and_sync_work_with_autocrlf() {
    let (fx, b, _t) = two_pcs_crlf("true");
    let wb = Workspace::open(&b, None).unwrap();
    let v = tools::memory_add(&fx.ws, tools::NewMemory { owner: "0001", text: "First.", source: "t", ..Default::default() }).unwrap();
    let id = v["item"]["id"].as_str().unwrap().to_string();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0001", &[&id], &Default::default()).unwrap();
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["files"].as_array().unwrap().len(), 1, "{c}");
    let before = tools::memory_files_before(&fx.ws, &[&id]);
    tools::memory_forget(&fx.ws, &id, "test", false).unwrap();
    tools::audit_memory(&fx.ws, &common::hr(), "memory_forget", "0001", &[&id], &before).unwrap();
    let c = write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["files"].as_array().unwrap().len(), 1, "{c}");
    assert_eq!(c["skipped"], json!([]), "{c}");
    // the event log, changed twice on A and once on B
    let c2 = common::hr();
    let o = write::Opts { caller: &c2, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(&fx.ws, "0001", None, json!({"note": "one"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
    let ra = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(ra["ok"], true, "{ra}");
    write::node_update(&fx.ws, "0001", None, json!({"note": "two"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
    let ra = sync::sync(&fx.ws, false).unwrap();
    assert_eq!(ra["ok"], true, "{ra}");
    assert_eq!(ra["commit"]["skipped"], json!([]), "{ra}");
    sync::push(&fx.ws).unwrap();
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], true, "{rb}");
    write::node_update(&wb, "0002", None, json!({"note": "from B"}).as_object().unwrap().clone(), Map::new(), &o).unwrap();
    let rb = sync::sync(&wb, false).unwrap();
    assert_eq!(rb["ok"], true, "{rb}");
    assert_eq!(rb["commit"]["skipped"], json!([]), "{rb}");
    assert_eq!(git(&b, &["status", "--porcelain", "--untracked-files=no"]), "");
}
