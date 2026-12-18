//! Recovery of interrupted writes: journals are checked before they are
//! acted on (H1), and a write reported as done is never undone later (H2).
use seogo::txn::{self, Context, Plan};
use std::path::{Path, PathBuf};

fn ctx(root: &Path) -> Context<'_> {
    Context { root, audit_log: ".seogo/audit.jsonl", actor: "t", room: "r", tool: "test", targets: vec![] }
}

/// A write that crashes after its renames, leaving a `committing` journal.
fn crash(root: &Path, rel: &str, data: &str) -> PathBuf {
    let mut plan = Plan::default();
    plan.put(root, rel, Some(data.as_bytes().to_vec())).unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || panic!("power cut"))));
    assert!(r.is_err());
    let dirs: Vec<_> = std::fs::read_dir(root.join(".seogo/local/txn")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(dirs.len(), 1);
    dirs[0].clone()
}

fn edit_journal(dir: &Path, f: impl FnOnce(&mut serde_json::Value)) {
    let p = dir.join("journal.json");
    let mut j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    f(&mut j);
    std::fs::write(p, j.to_string()).unwrap();
}

fn next_write(root: &Path) -> Result<serde_json::Value, String> {
    let mut p = Plan::default();
    p.put(root, "next.md", Some(b"next\n".to_vec()))?;
    p.apply(&ctx(root), || Ok(()))
}

/// Make `link` a directory link (a junction on Windows) to `target`.
fn dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().is_ok_and(|o| o.status.success())
    }
}

/// A journal path that leaves the workspace is refused; nothing outside is
/// touched and writes stay blocked until a person looks.
#[test]
fn journal_paths_outside_the_workspace_are_refused() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    let outside = base.path().join("outside.md");
    std::fs::write(&outside, "new\n").unwrap();
    let dir = crash(&root, "n.md", "new\n");
    edit_journal(&dir, |j| j["files"][0]["path"] = "../outside.md".into());
    let e = txn::recover(&root, ".seogo/audit.jsonl").unwrap_err();
    assert!(e.contains("will not act"), "{e}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "new\n");
    let e = next_write(&root).unwrap_err();
    assert!(e.contains("will not act"), "{e}");
    assert!(!root.join("next.md").exists());
    assert!(dir.join("journal.json").exists(), "journal kept for a person");
}

/// Staged and backup names come from seogo, not from the journal: a staged
/// name that points at another file is refused.
#[test]
fn journal_staged_names_are_rebuilt_not_trusted() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path();
    std::fs::write(root.join("victim.md"), "keep\n").unwrap();
    let dir = crash(root, "n.md", "new\n");
    edit_journal(&dir, |j| {
        j["state"] = "staging".into();
        j["files"][0]["tmp"] = "victim.md".into();
    });
    assert!(txn::recover(root, ".seogo/audit.jsonl").is_err());
    assert_eq!(std::fs::read_to_string(root.join("victim.md")).unwrap(), "keep\n");
    for (key, val) in [("backup", "../../../victim.md"), ("txn", "1-2-3")] {
        let d = tempfile::tempdir().unwrap();
        let dir = crash(d.path(), "n.md", "new\n");
        edit_journal(&dir, |j| {
            if key == "backup" {
                j["files"][0]["backup"] = val.into();
            } else {
                j["txn"] = val.into();
            }
        });
        assert!(txn::recover(d.path(), ".seogo/audit.jsonl").is_err(), "{key}");
    }
    // a new folder that is not a parent of a journal file
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("keep")).unwrap();
    let dir = crash(d.path(), "n.md", "new\n");
    edit_journal(&dir, |j| j["new_dirs"] = serde_json::json!(["keep"]));
    assert!(txn::recover(d.path(), ".seogo/audit.jsonl").is_err());
    assert!(d.path().join("keep").is_dir());
}

/// After a crash the parent folder is replaced by a link to a folder outside:
/// recovery does not follow it.
#[test]
fn recovery_does_not_follow_a_parent_replaced_by_a_link() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    let outside = base.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("a.md"), "new\n").unwrap();
    crash(&root, "sub/a.md", "new\n");
    std::fs::rename(root.join("sub"), base.path().join("moved")).unwrap();
    if !dir_link(&outside, &root.join("sub")) {
        eprintln!("links not permitted here; skipping");
        return;
    }
    assert!(txn::recover(&root, ".seogo/audit.jsonl").is_err());
    assert_eq!(std::fs::read_to_string(outside.join("a.md")).unwrap(), "new\n");
}

/// The journal folder itself must not be a link.
#[test]
fn a_linked_local_state_folder_blocks_writes() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir_all(root.join(".seogo/local")).unwrap();
    let outside = base.path().join("elsewhere");
    std::fs::create_dir(&outside).unwrap();
    if !dir_link(&outside, &root.join(".seogo/local/txn")) {
        eprintln!("links not permitted here; skipping");
        return;
    }
    let e = next_write(&root).unwrap_err();
    assert!(e.contains("link"), "{e}");
}

/// An unreadable journal blocks writes instead of being skipped.
#[test]
fn unreadable_journal_blocks_writes() {
    let d = tempfile::tempdir().unwrap();
    let dir = crash(d.path(), "n.md", "new\n");
    std::fs::write(dir.join("journal.json"), "{not json").unwrap();
    let e = next_write(d.path()).unwrap_err();
    assert!(e.contains("will not act"), "{e}");
    // a folder made just before the crash (no journal, nothing staged) is cleaned
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join(".seogo/local/txn/1-2-3")).unwrap();
    next_write(d.path()).unwrap();
    assert!(txn::leftovers(d.path()).is_empty());
}

/// H2: when the journal folder cannot be removed after the commit, the write
/// still succeeded and the next run does not roll it back.
#[test]
fn a_committed_write_is_not_rolled_back_when_cleanup_fails() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    txn::fault::set("cleanup");
    let r = plan.apply(&ctx(root), || Ok(())).unwrap();
    assert!(r["note"].as_str().unwrap().contains("committed"), "{r}");
    assert_eq!(txn::leftovers(root).len(), 1);
    let done = txn::recover(root, ".seogo/audit.jsonl").unwrap();
    assert!(done[0].contains("already committed"), "{done:?}");
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "new\n");
    assert!(txn::leftovers(root).is_empty());
    let log = std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap();
    assert!(!log.contains("rolled_back"), "{log}");
}

/// H2: if the commit cannot be recorded, the write is rolled back and fails.
#[test]
fn a_write_whose_commit_cannot_be_recorded_fails_and_rolls_back() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    txn::fault::set("mark_committed");
    let e = plan.apply(&ctx(root), || Ok(())).unwrap_err();
    assert!(e.contains("could not record the commit"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "old\n");
    assert!(txn::leftovers(root).is_empty());
    let log = std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap();
    assert!(log.contains("\"rolled_back\":true"), "{log}");
}
