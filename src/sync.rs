//! `seogo sync`: share a workspace between PCs through its git remote.
//!
//! Steps: update the managed `.gitattributes` block, commit seogo's own
//! changes (`seogo commit`), fetch and rebase onto the upstream branch (on a
//! conflict the rebase is aborted and the conflicting files are reported), then
//! run `check` on the result. Uncommitted changes of others stay as they are:
//! they stop the sync only when the remote has new commits, because then a
//! rebase is needed; otherwise they are named and the commits can be pushed. If the merged result has check errors this PC did not have
//! before, HEAD goes back to where it was (the fetched remote branch stays)
//! and the new errors are reported. Pushing is a separate step that the caller confirms (`push`).
//! Tags are never pushed.

use crate::store::Workspace;
use crate::write::git;
use serde_json::{Value, json};

/// The upstream of the current branch: (remote, remote branch, "remote/branch").
fn upstream(root: &std::path::Path) -> Result<(String, String, String), String> {
    let branch = git(root, &["symbolic-ref", "--short", "-q", "HEAD"]).map_err(|_| "not on a branch (detached HEAD); check out a branch first".to_string())?;
    let up = git(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
        .map_err(|_| format!("branch {branch} has no upstream; set one with `git branch --set-upstream-to=<remote>/<branch>`"))?;
    let remote = git(root, &["config", &format!("branch.{branch}.remote")])?;
    let merge = git(root, &["config", &format!("branch.{branch}.merge")])?;
    let rbranch = merge.strip_prefix("refs/heads/").unwrap_or(&merge).to_string();
    Ok((remote, rbranch, up))
}

fn count(root: &std::path::Path, range: &str) -> Result<u64, String> {
    git(root, &["rev-list", "--count", range])?.parse::<u64>().map_err(|e| e.to_string())
}

/// Tracked files of the workspace with uncommitted changes (staged or not).
fn dirty(root: &std::path::Path) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = crate::write::status_paths(root, &["status", "--porcelain=v1", "-z", "--untracked-files=no", "--", "."])?.into_iter().collect();
    v.sort();
    Ok(v)
}

fn rebasing(root: &std::path::Path) -> bool {
    let gd = git(root, &["rev-parse", "--git-dir"]).unwrap_or_default();
    let gd = root.join(gd);
    gd.join("rebase-merge").exists() || gd.join("rebase-apply").exists()
}

/// The writer lock for a step after the local commit, whose error says what
/// is done already.
fn take_over(root: &std::path::Path, commit: &Value) -> Result<crate::writer::Held, String> {
    crate::writer::hold(root, crate::txn::command_wait()).map_err(|e| {
        let done = commit["commit"].as_str().map_or("nothing was committed".to_string(), |c| format!("the local commit {c} is made"));
        format!("{e}; {done}, and nothing was pulled into the workspace. Sync again later")
    })
}

/// Most times seogo's own changes are committed again under the lock.
const ROUNDS: usize = 3;

/// Commit what seogo wrote after the first commit, with the writer lock held,
/// so that no other seogo can add to it. Returns the tracked files that are
/// still changed: the changes of others.
fn commit_rest(ws: &Workspace, report: &mut Value) -> Result<Vec<String>, String> {
    let cfg = ws.config()?;
    let mut again = Vec::new();
    let mut left = dirty(&ws.root)?;
    for _ in 0..ROUNDS {
        if left.is_empty() {
            break;
        }
        let c = crate::write::commit_held(ws, &cfg, false, Vec::new())?;
        if c["ok"] == false {
            report["commit_refused"] = c["error"].clone();
            break;
        }
        if !c["commit"].is_string() {
            break;
        }
        again.push(json!({"commit": c["commit"], "files": c["files"]}));
        left = dirty(&ws.root)?;
    }
    if !again.is_empty() {
        report["committed_again"] = json!(again);
    }
    Ok(left)
}

/// Note the files that keep their uncommitted changes. True when the sync
/// cannot go on with them.
fn leave(report: &mut Value, left: &[String], incoming: u64) -> bool {
    if left.is_empty() {
        return false;
    }
    report["dirty"] = json!(left);
    let refused = report["commit_refused"].as_str().map(String::from);
    if let Some(why) = refused {
        report["ok"] = json!(false);
        report["message"] = json!(format!("seogo's own changes could not be committed: {why}"));
        return true;
    }
    if incoming > 0 {
        report["ok"] = json!(false);
        report["message"] = json!(format!(
            "uncommitted changes that seogo did not write; commit or set them aside, then sync again (the remote has {incoming} new commit(s), so a rebase is needed; nothing was pulled or pushed)"
        ));
        return true;
    }
    let names = left.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let more = if left.len() > 10 { ", ..." } else { "" };
    warn(
        report,
        format!("{} file(s) have uncommitted changes that seogo does not commit; they were left as they are and are in no commit: {names}{more}", left.len()),
    );
    false
}

fn warn(report: &mut Value, w: String) {
    if let Some(a) = report["warnings"].as_array_mut() {
        a.push(json!(w));
    }
}

fn errors_of(check: &Value) -> Vec<String> {
    check["errors"].as_array().map(|a| a.iter().map(|e| e.as_str().map(String::from).unwrap_or_else(|| e.to_string())).collect()).unwrap_or_default()
}

/// Whether the files as committed (HEAD) pass the check, without the
/// uncommitted changes around them. They are written to a folder of their own in the
/// per-PC state folder; neither the workspace nor git's index is touched.
fn head_passes(ws: &Workspace) -> Result<bool, String> {
    let io = |e: std::io::Error| e.to_string();
    let base = crate::server::state_dir().join("sync-check").join(crate::server::instance_key(&ws.root));
    let clear = || match std::fs::remove_dir_all(&base) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)),
        _ => Ok(()),
    };
    clear()?;
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&base).map_err(io)?;
    let passes = || -> Result<bool, String> {
        let index = base.join("index");
        let env = [("GIT_INDEX_FILE", index.as_path())];
        crate::write::git_env(&ws.root, &["read-tree", "HEAD"], &env)?;
        let to = base.join("files");
        let prefix = format!("--prefix={}/", crate::util::display_path(&to).replace('\\', "/"));
        crate::write::git_env(&ws.root, &["checkout-index", "-q", "-a", &prefix], &env)?;
        let root = to.join(git(&ws.root, &["rev-parse", "--show-prefix"])?);
        let config = match ws.config_path.strip_prefix(&ws.root) {
            Ok(rel) => root.join(rel),
            Err(_) => ws.config_path.clone(),
        };
        let committed = Workspace::open(&root, Some(&config))?;
        let v = crate::tools::check(&committed);
        committed.close_memory();
        Ok(v?["ok"] == true)
    };
    let r = passes();
    let _ = clear();
    r
}

/// Commit, pull with rebase and check. Never pushes.
pub fn sync(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    let root = ws.root.clone();
    git(&root, &["rev-parse", "--git-dir"]).map_err(|_| "the workspace is not in a git repository".to_string())?;
    if rebasing(&root) {
        return Err("a rebase is already in progress; finish or abort it first (git rebase --continue / --abort)".into());
    }
    let (remote, rbranch, up) = upstream(&root)?;
    let cfg = ws.config()?;
    let mut warnings: Vec<String> = Vec::new();
    if let Some(m) = cfg.memory.as_ref().filter(|m| m.backend == "sqlite")
        && git(&root, &["ls-files", "--", &m.path]).is_ok_and(|o| !o.is_empty())
    {
        warnings.push(format!(
            "the memory database {} is tracked by git, which cannot merge it; after this commit run `git rm --cached {}` and commit that",
            m.path, m.path
        ));
    }
    // the managed blocks: only in files without someone's uncommitted edits,
    // so a sync commit never carries a person's change
    let before = dirty(&root)?;
    let wanted = crate::setup::ensure_blocks(ws, true)?;
    let untracked_with_content = |f: &str| {
        root.join(f).is_file()
            && git(&root, &["ls-files", "--", f]).unwrap_or_default().is_empty()
            && std::fs::metadata(root.join(f)).is_ok_and(|m| m.len() > 0)
    };
    let (held, blocks): (Vec<String>, Vec<String>) = wanted.into_iter().partition(|f| before.contains(f) || untracked_with_content(f));
    for f in &held {
        warnings.push(format!("{f} has uncommitted changes; commit them first, then sync updates its seogo block"));
    }
    let commit = crate::write::commit(ws, dry_run)?;
    // memory that could not be exported must not be left behind silently
    if commit["memory_export"]["error"].is_string() {
        return Ok(
            json!({"ok": false, "dry_run": dry_run, "commit": commit, "warnings": warnings, "message": "the memory store could not be exported; nothing was committed or fetched"}),
        );
    }
    warnings.extend(commit["memory_export"]["ignored"].as_str().map(String::from));
    let note = commit["memory_export"]["auto_included"].as_str().map(String::from);
    let mut blocks = blocks;
    if !dry_run && !blocks.is_empty() {
        // from the update to the commit under the write lock; a file a person
        // changed meanwhile is held, and the commit takes exactly what was written
        let _lock = take_over(&root, &commit)?;
        let now = dirty(&root)?;
        let (late, ok): (Vec<String>, Vec<String>) = blocks.into_iter().partition(|f| now.contains(f) || untracked_with_content(f));
        for f in &late {
            warnings.push(format!("{f} changed while syncing; commit it first, then sync updates its seogo block"));
        }
        let written = crate::setup::ensure_blocks_in(ws, &ok)?;
        blocks = written.iter().map(|(f, _)| f.clone()).collect();
        if !written.is_empty() {
            let files: Vec<(String, Option<Vec<u8>>)> = written.into_iter().map(|(f, t)| (f, Some(t.into_bytes()))).collect();
            crate::write::commit_paths(&root, &files, "seogo: update the managed .gitignore/.gitattributes blocks\n")?;
        }
    }
    let attrs = !blocks.is_empty();
    // in a dry run seogo's own files are not committed yet
    let pending: Vec<String> = commit["files"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let mut report = json!({
        "ok": true, "dry_run": dry_run, "upstream": up, "gitattributes_updated": attrs, "git_files_updated": blocks,
        "commit": commit, "warnings": warnings,
    });
    if let Some(n) = note {
        report["notes"] = json!([n]);
    }
    crate::txn::fault::run("sync_committed");
    git(&root, &["fetch", "--no-tags", &remote, &format!("+refs/heads/{rbranch}:refs/remotes/{remote}/{rbranch}")])?;
    if dry_run {
        let incoming = count(&root, &format!("HEAD..{up}"))?;
        report["incoming"] = json!(incoming);
        report["outgoing"] = json!(count(&root, &format!("{up}..HEAD"))?);
        if report["commit"]["ok"] == false {
            report["commit_refused"] = report["commit"]["error"].clone();
        }
        let left: Vec<String> = dirty(&root)?.into_iter().filter(|f| !pending.contains(f) && !blocks.contains(f)).collect();
        leave(&mut report, &left, incoming);
        return Ok(report);
    }
    // from here on no other seogo writes; what one wrote since the commit above
    // is committed first
    let _lock = take_over(&root, &report["commit"])?;
    let left = commit_rest(ws, &mut report)?;
    let incoming = count(&root, &format!("HEAD..{up}"))?;
    report["incoming"] = json!(incoming);
    if leave(&mut report, &left, incoming) {
        return Ok(report);
    }
    let before = git(&root, &["rev-parse", "HEAD"])?;
    // errors this PC already had are not the merge's fault
    let check_errors = |ws: &Workspace| -> (Value, Vec<String>) {
        ws.invalidate();
        let v = crate::tools::check(ws).unwrap_or_else(|e| json!({"ok": false, "errors": [e]}));
        let errs = errors_of(&v);
        (v, errs)
    };
    let known = if incoming > 0 { check_errors(ws).1 } else { Vec::new() };
    crate::txn::fault::run("sync_rebase");
    if incoming > 0
        && let Err(e) = git(&root, &["rebase", "--no-autostash", &up])
    {
        let conflicts: Vec<String> = git(&root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(String::from).collect();
        let aborted = git(&root, &["rebase", "--abort"]).is_ok() || !rebasing(&root);
        report["ok"] = json!(false);
        report["conflicts"] = json!(conflicts);
        report["rebase_aborted"] = json!(aborted);
        report["head"] = json!(git(&root, &["rev-parse", "HEAD"])?);
        let head = &before[..before.len().min(12)];
        // no conflict: git did not start. Say why, not that something conflicts
        let late = if conflicts.is_empty() { dirty(&root)? } else { Vec::new() };
        report["message"] = json!(if !conflicts.is_empty() {
            format!(
                "the changes from {up} conflict with local commits; nothing was changed (HEAD is still {head}). Resolve by hand: git pull --rebase, fix the files, git rebase --continue. ({e})"
            )
        } else if !late.is_empty() {
            report["dirty"] = json!(late);
            format!(
                "files were changed while syncing, not by seogo; nothing was pulled or pushed (HEAD is still {head}). Commit or set them aside, then sync again. ({e})"
            )
        } else {
            format!("git could not rebase onto {up}; nothing was changed (HEAD is still {head}). ({e})")
        });
        return Ok(report);
    }
    let (check, errs) = check_errors(ws);
    let new_errors: Vec<&String> = errs.iter().filter(|e| !known.contains(e)).collect();
    if incoming > 0 && !new_errors.is_empty() {
        // the merged result breaks the workspace: go back to where this PC
        // was, so every tool keeps working; the fetched remote branch stays
        let reset = git(&root, &["reset", "-q", "--keep", &before]);
        ws.invalidate();
        report["ok"] = json!(false);
        report["rolled_back"] = json!(reset.is_ok());
        report["new_errors"] = json!(new_errors);
        report["check"] = check;
        report["head"] = json!(git(&root, &["rev-parse", "HEAD"])?);
        report["outgoing"] = json!(count(&root, &format!("{up}..HEAD"))?);
        report["message"] = json!(match reset {
            Ok(_) => format!(
                "the changes from {up} together with this PC's commits do not pass check (see new_errors). This PC is back at {} and nothing was pushed. For an id created on two PCs, give the one made here a new id, commit and sync again; errors that come from {up} alone are fixed on the PC that made them",
                &before[..before.len().min(12)]
            ),
            Err(e) => format!("the merged workspace does not pass check and going back to {before} failed ({e}); run `git reset --keep {before}` by hand"),
        });
        return Ok(report);
    }
    let outgoing = count(&root, &format!("{up}..HEAD"))?;
    report["outgoing"] = json!(outgoing);
    report["head"] = json!(git(&root, &["rev-parse", "HEAD"])?);
    if check["ok"] != true {
        // someone's half-finished edit does not hold up what is committed
        let committed = if left.is_empty() { Ok(false) } else { head_passes(ws) };
        if committed == Ok(true) {
            warn(&mut report, format!("the uncommitted changes do not pass check (the commits do): {}", errs.join("; ")));
        } else {
            report["ok"] = json!(false);
            report["message"] = json!(
                "the merged workspace does not pass check; fix the errors (for an id created on two PCs, give one a new id), commit, and sync again. Nothing was pushed"
            );
            if let Err(e) = committed {
                warn(&mut report, format!("the committed files could not be checked without the uncommitted changes: {e}"));
            }
        }
    }
    report["check"] = check;
    // excluded files travel through the per-PC mirror folder, if one is set
    if report["ok"] == true
        && let Ok(Some(setup)) = crate::setup::load(&root)
        && setup.resources.mirror.as_ref().is_some_and(|m| m.enabled)
    {
        report["mirror"] = crate::setup::mirror(ws, false).unwrap_or_else(|e| json!({"error": e}));
    }
    Ok(report)
}

/// Push the current branch to its upstream (no tags, no force).
pub fn push(ws: &Workspace) -> Result<Value, String> {
    let (remote, rbranch, up) = upstream(&ws.root)?;
    let n = count(&ws.root, &format!("{up}..HEAD"))?;
    if n == 0 {
        return Ok(json!({"pushed": false, "commits": 0, "note": "nothing to push"}));
    }
    git(&ws.root, &["push", "--no-follow-tags", &remote, &format!("HEAD:refs/heads/{rbranch}")])?;
    Ok(json!({"pushed": true, "commits": n, "to": up}))
}

/// [`push`] after a sync, noted in its report. A push that fails (the remote
/// refuses it, or has new commits since the fetch) loses nothing.
pub fn push_into(ws: &Workspace, report: &mut Value) {
    match push(ws) {
        Ok(v) => report["push"] = v,
        Err(e) => {
            report["ok"] = json!(false);
            report["push"] = json!({"pushed": false, "error": e});
            report["message"] = json!("the push failed (see push.error); the commits stay on this PC. When the remote has new commits, sync again");
        }
    }
}
