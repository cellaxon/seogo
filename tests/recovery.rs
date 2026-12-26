//! Recovery of interrupted writes: journals are checked before they are
//! acted on (H1), and a write reported as done is never undone later (H2).
use seogo::txn::{self, Context, Plan};
use std::path::{Path, PathBuf};

fn ctx(root: &Path) -> Context<'_> {
    Context { root, audit_log: ".seogo/audit.jsonl", actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] }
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

/// A new file gets its place in one step, and where the file system cannot do that in
/// two. A write that ends right there leaves nothing of itself.
#[test]
fn a_new_file_does_not_stay_from_a_write_that_ended_there() {
    for (at_once, point) in [(true, "txn_put"), (false, "txn_linked"), (false, "txn_put")] {
        if !at_once && cfg!(windows) {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"), "before\n").unwrap();
        let mut plan = Plan::default();
        plan.put(root, "a.md", Some(b"after\n".to_vec())).unwrap();
        plan.put(root, "new/b.md", Some(b"new\n".to_vec())).unwrap();
        if !at_once {
            txn::fault::set("no_rename_new");
        }
        txn::fault::on(point, || panic!("power cut"));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || Ok(())))).is_err(), "{point}");
        assert_eq!(std::fs::read_to_string(root.join("new/b.md")).unwrap(), "new\n", "{point}");
        next_write(root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "before\n", "{point}");
        assert!(!root.join("new").exists(), "{point}: the new file stayed");
        assert_eq!(std::fs::read_dir(root).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().contains("tmp")).count(), 0);
    }
}

#[test]
fn a_name_that_is_taken_meanwhile_is_not_written_over() {
    for at_once in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mut plan = Plan::default();
        plan.put(&root, "b.md", Some(b"new\n".to_vec())).unwrap();
        if !at_once {
            txn::fault::set("no_rename_new");
        }
        let b = root.join("b.md");
        txn::fault::on("txn_swap", move || std::fs::write(b, "of a person\n").unwrap());
        assert!(plan.apply(&ctx(&root), || Ok(())).is_err());
        assert_eq!(std::fs::read_to_string(root.join("b.md")).unwrap(), "of a person\n");
    }
}

/// Two files take each other's place in one step, and what came out is looked at. What
/// people save in that moment stays, the newest one, also when the program ends there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn what_is_saved_while_two_files_change_places_stays() {
    for (twice, ends) in [(false, false), (true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.md"), "before\n").unwrap();
        let mut plan = Plan::default();
        plan.put(root, "a.md", Some(b"after\n".to_vec())).unwrap();
        let (one, two) = (root.join("a.md"), root.join("a.md"));
        txn::fault::on("txn_swap", move || std::fs::write(one, "first\n").unwrap());
        txn::fault::on("txn_exchanged", move || {
            assert!(!ends, "power cut");
            if twice {
                std::fs::write(two, "second\n").unwrap();
            }
        });
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || Ok(()))));
        assert!(if ends { r.is_err() } else { r.is_ok_and(|r| r.is_err()) });
        next_write(root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), if twice { "second\n" } else { "first\n" }, "{twice} {ends}");
        assert!(!std::fs::read_dir(root).unwrap().flatten().any(|f| f.file_name().to_string_lossy().contains("tmp")));
    }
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

/// Removes a link made by `dir_link`, not what it points to. A Unix
/// symlink is a file (`rmdir` on it fails with "Not a directory"); a Windows
/// junction is removed as a folder.
fn remove_dir_link(link: &Path) {
    #[cfg(unix)]
    std::fs::remove_file(link).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
}

/// What a kill leaves next to a file is removed, also when it was cut in the
/// middle and is not the text the journal speaks of. Files of others stay.
#[test]
fn half_written_staged_files_are_removed() {
    for (state, name, text) in [("staging", "0", "new\n"), ("staging", "0", "ne"), ("committing", "restore-0123456789abcdef", "ol")] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.md"), "old\n").unwrap();
        let dir = crash(root, "sub/a.md", "new\n");
        edit_journal(&dir, |j| j["state"] = state.into());
        if state == "staging" {
            // nothing was replaced yet
            std::fs::write(root.join("sub/a.md"), "old\n").unwrap();
        }
        let left = root.join(format!("sub/.seogo-tmp-{}-{name}", dir.file_name().unwrap().to_string_lossy()));
        let other = root.join("sub/.seogo-tmp-9-9-9-0");
        std::fs::write(&left, text).unwrap();
        std::fs::write(&other, "other").unwrap();
        txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("sub/a.md")).unwrap(), "old\n");
        assert!(!left.exists() && other.exists(), "{state} {name} {text}");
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
    let e = txn::recover(&root, ".seogo/audit.jsonl", &[]).unwrap_err();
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
    assert!(txn::recover(root, ".seogo/audit.jsonl", &[]).is_err());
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
        assert!(txn::recover(d.path(), ".seogo/audit.jsonl", &[]).is_err(), "{key}");
    }
    // a new folder that is not a parent of a journal file
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("keep")).unwrap();
    let dir = crash(d.path(), "n.md", "new\n");
    edit_journal(&dir, |j| j["new_dirs"] = serde_json::json!(["keep"]));
    assert!(txn::recover(d.path(), ".seogo/audit.jsonl", &[]).is_err());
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
    assert!(txn::recover(&root, ".seogo/audit.jsonl", &[]).is_err());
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
    let done = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap();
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

/// The journal says `committed` but may not be on disk, and cannot be made to say
/// otherwise: the old files are not put back, or a kill on the way would leave them
/// for a write that counts.
#[test]
fn a_commit_that_cannot_be_taken_back_is_left_as_it_is() {
    let d = tempfile::tempdir().unwrap();
    // (the names of the points are for every thread: only this folder)
    let root = d.path().canonicalize().unwrap();
    let root = root.as_path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    txn::fault::set_in("flush_committed", root);
    txn::fault::set_in("mark_taken_back", root);
    let e = plan.apply(&ctx(root), || Ok(())).unwrap_err();
    assert!(e.contains("nor that it is taken back"), "{e}");
    assert_eq!((std::fs::read_to_string(root.join("a.md")).unwrap().as_str(), txn::leftovers(root).len()), ("new\n", 1));
    // the journal still says `committed`, so the next write finishes it
    txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap();
    assert_eq!((std::fs::read_to_string(root.join("a.md")).unwrap().as_str(), txn::leftovers(root).len()), ("new\n", 0));
    assert!(!std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap().contains("\"rolled_back\":true"));
}

/// A rollback that cannot be noted in the audit log is not finished: the
/// journal stays until it is, or the log would say that the write is in place.
#[test]
fn a_rollback_is_only_done_when_the_audit_log_says_so() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let log = || std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    // a failed write, then a crash
    for crashed in [false, true] {
        let before = log_len(root);
        let mut plan = Plan::default();
        plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
        if crashed {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || panic!("power cut"))));
            assert!(r.is_err());
            txn::fault::set("rollback_note");
            txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
        } else {
            txn::fault::set("rollback_note");
            let e = plan.apply(&ctx(root), || Err("no".into())).unwrap_err();
            assert!(e.contains("could not be recorded"), "{e}");
        }
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "old\n");
        assert_eq!((txn::leftovers(root).len(), log_len(root)), (1, before + 1));
        // a person may change the file meanwhile; the next one notes it
        std::fs::write(root.join("a.md"), "by hand\n").unwrap();
        txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap();
        assert!(txn::leftovers(root).is_empty());
        assert!(log().lines().last().unwrap().contains("\"rolled_back\":true"), "{}", log());
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "by hand\n");
        std::fs::write(root.join("a.md"), "old\n").unwrap();
    }
}

fn log_len(root: &std::path::Path) -> usize {
    std::fs::read_to_string(root.join(".seogo/audit.jsonl")).map_or(0, |t| t.lines().count())
}

// ------------------------------------------------------------------ A: temporary files never write through a link

/// Re-review A: a hard link placed at the name the old code used for the
/// restore copy (`.seogo-tmp-<txn>-18446744073709551615`) must not let the
/// rollback write the backup into the linked file outside the workspace.
#[test]
fn restore_does_not_write_through_a_planted_hard_link() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("probe.md"), "backup\n").unwrap();
    let outside = base.path().join("outside.md");
    std::fs::write(&outside, "keep\n").unwrap();
    let dir = crash(&root, "probe.md", "new\n");
    let txn_id = dir.file_name().unwrap().to_string_lossy().to_string();
    std::fs::hard_link(&outside, root.join(format!(".seogo-tmp-{txn_id}-{}", usize::MAX))).unwrap();
    let done = txn::recover(&root, ".seogo/audit.jsonl", &[]).unwrap();
    assert!(done[0].contains("rolled back"), "{done:?}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(root.join("probe.md")).unwrap(), "backup\n");
}

/// Re-review A: saving a journal never opens an existing `journal.json.tmp`
/// (here a hard link to a file outside the workspace).
#[test]
fn journal_save_does_not_write_through_a_planted_hard_link() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    let outside = base.path().join("outside.md");
    std::fs::write(&outside, "keep\n").unwrap();
    let dir = crash(&root, "n.md", "seogo\n");
    // a person's edit makes the rollback fail, so the journal is saved again
    std::fs::write(root.join("n.md"), "a person typed this\n").unwrap();
    std::fs::hard_link(&outside, dir.join("journal.json.tmp")).unwrap();
    // the rollback does not finish; the journal is saved as rollback_failed
    let _ = txn::recover(&root, ".seogo/audit.jsonl", &[]);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("journal.json")).unwrap()).unwrap();
    assert_eq!(j["state"], "rollback_failed");
}

/// Re-review A: a backup or journal that is a link is not followed.
#[test]
fn linked_backup_or_journal_is_not_followed() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let secret = base.path().join("secret.md");
    std::fs::write(&secret, "outside content\n").unwrap();
    let dir = crash(&root, "a.md", "new\n");
    std::fs::remove_file(dir.join("0")).unwrap();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&secret, dir.join("0")).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&secret, dir.join("0")).is_ok();
    if !linked {
        eprintln!("symlinks not permitted here; skipping");
        return;
    }
    assert!(txn::recover(&root, ".seogo/audit.jsonl", &[]).is_err());
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "new\n", "outside content not copied in");
    // a linked journal is refused too
    let d = tempfile::tempdir().unwrap();
    let dir = crash(d.path(), "n.md", "new\n");
    let real = d.path().join("j.json");
    std::fs::rename(dir.join("journal.json"), &real).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, dir.join("journal.json")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&real, dir.join("journal.json")).unwrap();
    let e = txn::recover(d.path(), ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("not a plain file"), "{e}");
    assert!(d.path().join("n.md").exists());
}

// ------------------------------------------------------------------ B: a failed rollback blocks writes

/// Re-review B: a rollback that cannot finish during recovery blocks writes,
/// right away and after a restart, until a person removes the journal.
#[test]
fn a_failed_rollback_blocks_writes_now_and_after_restart() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let dir = crash(root, "n.md", "seogo\n");
    std::fs::write(root.join("n.md"), "a person typed this\n").unwrap();
    let e = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("rollback incomplete") && e.contains("writes are blocked"), "{e}");
    let e = next_write(root).unwrap_err();
    assert!(e.contains("did not finish"), "{e}");
    assert!(!root.join("next.md").exists());
    // a restart (another recovery) still refuses
    let e = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("did not finish"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("n.md")).unwrap(), "a person typed this\n");
    // a person compares, then removes the folder: writes work again
    std::fs::remove_dir_all(&dir).unwrap();
    next_write(root).unwrap();
}

/// Re-review B: a rollback that fails inside the write itself blocks the next write.
#[test]
fn a_rollback_that_fails_during_a_write_blocks_the_next_write() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    let path = root.join("a.md");
    let e = plan
        .apply(&ctx(root), || {
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("x"), "x").unwrap();
            Err("boom".into())
        })
        .unwrap_err();
    assert!(e.contains("backup kept"), "{e}");
    let e = next_write(root).unwrap_err();
    assert!(e.contains("writes are blocked"), "{e}");
}

/// Re-review B: when some journals were finished before another one stopped
/// the run, the error says what was done instead of "nothing was changed".
#[test]
fn the_blocking_error_lists_what_was_already_done() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let first = crash(root, "a.md", "new\n");
    // a second, failed rollback in a folder sorted after the first
    let second = root.join(".seogo/local/txn/99999999-1-1");
    std::fs::create_dir(&second).unwrap();
    std::fs::write(root.join("b.md"), "a person typed this\n").unwrap();
    std::fs::write(second.join("0"), "old b\n").unwrap();
    let j = serde_json::json!({"txn": "99999999-1-1", "state": "rollback_failed", "files": [{"path": "b.md", "tmp": null, "backup": "0", "after": null}], "new_dirs": []});
    std::fs::write(second.join("journal.json"), j.to_string()).unwrap();
    let e = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(!e.contains("nothing was changed"), "{e}");
    assert!(e.contains("finished before stopping") && e.contains("rolled back"), "{e}");
    assert!(!first.exists());
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "old\n");
}

/// Re-review A: a backup that is a hard link to a file elsewhere is not read
/// (its content would be copied into the workspace), on Windows too.
#[test]
fn hard_linked_backup_is_not_read() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let secret = base.path().join("secret.md");
    std::fs::write(&secret, "outside content\n").unwrap();
    let dir = crash(&root, "a.md", "new\n");
    std::fs::remove_file(dir.join("0")).unwrap();
    std::fs::hard_link(&secret, dir.join("0")).unwrap();
    let e = txn::recover(&root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("not a plain file"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "new\n", "outside content not copied in");
}

/// The audit log is never appended to through a hard link to a file elsewhere.
#[test]
fn audit_log_is_not_appended_through_a_hard_link() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    std::fs::create_dir_all(root.join(".seogo")).unwrap();
    let outside = base.path().join("outside.log");
    std::fs::write(&outside, "keep\n").unwrap();
    std::fs::hard_link(&outside, root.join(".seogo/audit.jsonl")).unwrap();
    let e = next_write(&root).unwrap_err();
    assert!(e.contains("hard link"), "{e}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    assert!(!root.join("next.md").exists());
}

// ------------------------------------------------------------------ 0.1.1: review round 4

/// Review 4, M2: recovery honours the workspace's own protected paths
/// (`[write] protected`, the config file), not only the built-in ones. A
/// journal that names one is not acted on: the file and the backup stay as
/// they are and writes are blocked until a person looks.
#[test]
fn recovery_honours_the_workspace_protected_paths() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("guard.md"), "old\n").unwrap();
    let dir = crash(root, "guard.md", "new\n");
    let protected = vec!["guard.md".to_string()];
    let e = txn::recover(root, ".seogo/audit.jsonl", &protected).unwrap_err();
    assert!(e.contains("protected path guard.md") && e.contains("will not act"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("guard.md")).unwrap(), "new\n", "not restored");
    assert_eq!(std::fs::read_to_string(dir.join("0")).unwrap(), "old\n", "backup kept");
    // a new file the crashed write created is not removed either
    let d2 = tempfile::tempdir().unwrap();
    let dir2 = crash(d2.path(), "keep/new.md", "new\n");
    let e = txn::recover(d2.path(), ".seogo/audit.jsonl", &["keep".to_string()]).unwrap_err();
    assert!(e.contains("protected path keep"), "{e}");
    assert!(d2.path().join("keep/new.md").exists() && dir2.exists());
    // the same journal without the protection is rolled back as usual
    assert!(txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap()[0].contains("rolled back"));
    assert_eq!(std::fs::read_to_string(root.join("guard.md")).unwrap(), "old\n");
    // and a write never touches a protected path given in the context
    let mut plan = Plan::default();
    plan.put(root, "guard.md", Some(b"x\n".to_vec())).unwrap();
    let c = Context { protected: &protected, ..ctx(root) };
    assert!(plan.apply(&c, || Ok(())).unwrap_err().contains("protected"));
}

/// Review 4, M3: a journal folder without `journal.json` is removed only
/// when its name is a transaction id and it holds nothing but plain journal
/// save files; anything else (a folder at a save name, an unknown name, a
/// folder that is not a transaction id) stays and blocks writes.
#[test]
fn folders_without_a_journal_are_removed_only_when_they_hold_save_files() {
    let txn_dir = |root: &Path| root.join(".seogo/local/txn");
    // the reviewer's case: a person's folder with a sub-folder at a save name
    let d = tempfile::tempdir().unwrap();
    let keep = txn_dir(d.path()).join("manual/journal.json.tmp-human/keep");
    std::fs::create_dir_all(&keep).unwrap();
    let e = txn::recover(d.path(), ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("no journal"), "{e}");
    assert!(keep.exists(), "nothing below it was deleted");
    for (folder, name, removed) in [
        ("1-2-3", "journal.json.tmp-0123456789abcdef", true),
        // the save name of development builds before 0.1.0
        ("2-3-4", "journal.json.tmp", true),
        ("3-4-5", "journal.json.tmp-human", false),
        ("4-5-6", "journal.json.tmp-0123456789ABCDEF", false),
        ("5-6-7", "journal.json.tmp-0123456789abcdef0", false),
        ("manual", "journal.json.tmp-0123456789abcdef", false),
    ] {
        let d = tempfile::tempdir().unwrap();
        let dir = txn_dir(d.path()).join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), "{}").unwrap();
        // review 0.1.1, L3: check and doctor say the same as recovery does
        let status = &txn::leftover_status(d.path(), &[])[0].1;
        assert_eq!(*status == txn::Leftover::CleanupPending, removed, "{folder}/{name}: {status:?}");
        assert_eq!(matches!(status, txn::Leftover::NeedsPerson(_)), !removed, "{folder}/{name}: {status:?}");
        let r = txn::recover(d.path(), ".seogo/audit.jsonl", &[]);
        assert_eq!(r.is_ok(), removed, "{folder}/{name}: {r:?}");
        assert_eq!(dir.exists(), !removed, "{folder}/{name}");
    }
    // a save file next to anything else: kept
    let d = tempfile::tempdir().unwrap();
    let dir = txn_dir(d.path()).join("6-7-8");
    std::fs::create_dir_all(dir.join("journal.json.tmp-0123456789abcdef")).unwrap();
    assert!(txn::recover(d.path(), ".seogo/audit.jsonl", &[]).is_err());
    assert!(dir.join("journal.json.tmp-0123456789abcdef").is_dir());
}

/// Review 4, M5: when the link count of a file cannot be read, seogo does
/// not read a backup or journal through it and does not append to the audit
/// log (the lookup failure is injected).
#[test]
fn an_unreadable_link_count_is_not_a_single_name() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    txn::append_audit(root, ".seogo/audit.jsonl", &serde_json::json!({"n": 1})).unwrap();
    txn::fault::set("link_count");
    let e = txn::append_audit(root, ".seogo/audit.jsonl", &serde_json::json!({"n": 2})).unwrap_err();
    assert!(e.contains("not a plain file with one name"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap().lines().count(), 1);
    // a journal is not read either: recovery stops, nothing is rolled back
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let dir = crash(root, "a.md", "new\n");
    txn::fault::set("link_count");
    let e = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("not a plain file"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "new\n");
    assert!(dir.exists());
    // backups go through the same check (`read_regular`) as the journal
    let jp = dir.join("journal.json");
    assert!(seogo::util::one_name(&std::fs::File::open(&jp).unwrap()));
    txn::fault::set("link_count");
    assert!(!seogo::util::one_name(&std::fs::File::open(&jp).unwrap()), "a failed lookup is not one name");
}

/// Review 4, low: what each leftover folder means. A finished write whose
/// folder could not be removed blocks nothing; an interrupted write is
/// rolled back by the next write; a failed rollback needs a person. The
/// blocking error says memory entries are not blocked.
#[test]
fn leftover_folders_are_told_apart() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    txn::fault::set("cleanup");
    plan.apply(&ctx(root), || Ok(())).unwrap();
    let s = txn::leftover_status(root, &[]);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].1, txn::Leftover::CleanupPending);
    txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap();
    let dir = crash(root, "n.md", "seogo\n");
    assert_eq!(txn::leftover_status(root, &[])[0].1, txn::Leftover::Recoverable);
    assert!(matches!(&txn::leftover_status(root, &["n.md".to_string()])[0].1, txn::Leftover::NeedsPerson(w) if w.contains("protected")));
    std::fs::write(root.join("n.md"), "a person typed this\n").unwrap();
    let e = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(e.contains("memory entries are not"), "{e}");
    assert!(matches!(&txn::leftover_status(root, &[])[0].1, txn::Leftover::NeedsPerson(w) if w.contains("did not finish")));
    assert!(dir.exists());
}

/// Review 4, M1: every local state folder on the way must be a real folder.
#[test]
fn local_state_folders_must_not_be_links() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("ws");
    let sink = base.path().join("sink");
    std::fs::create_dir_all(root.join(".seogo/local")).unwrap();
    std::fs::create_dir(&sink).unwrap();
    assert!(txn::local_folder(&root, &["approvals"], false).is_ok(), "a missing folder is fine without create");
    let made = txn::local_folder(&root, &["approvals"], true).unwrap();
    assert!(made.is_dir());
    std::fs::remove_dir(&made).unwrap();
    if !dir_link(&sink, &made) {
        eprintln!("directory links not permitted here; skipping");
        return;
    }
    for create in [false, true] {
        let e = txn::local_folder(&root, &["approvals"], create).unwrap_err();
        assert!(e.contains("is a link"), "{e}");
    }
    remove_dir_link(&made);
    assert!(sink.is_dir(), "only the link was removed");
    // `.seogo/local` itself
    // (it has a `.gitignore`)
    std::fs::remove_dir_all(root.join(".seogo").join("local")).unwrap();
    assert!(dir_link(&sink, &root.join(".seogo").join("local")));
    assert!(txn::local_folder(&root, &[], true).unwrap_err().contains("is a link"));
    assert!(txn::write_lock(&root).is_err());
    assert_eq!(std::fs::read_dir(&sink).unwrap().count(), 0, "nothing was written outside");
}
