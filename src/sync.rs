//! `seogo sync`: share a workspace between PCs through its git remote.
//!
//! Steps: update the managed `.gitattributes` block, commit seogo's own
//! changes (`seogo commit`), refuse if other uncommitted changes are left,
//! fetch and rebase onto the upstream branch (on a conflict the rebase is
//! aborted and the conflicting files are reported), then run `check` on the
//! result. If the merged result has check errors this PC did not have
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
    let left: Vec<String> = dirty(&root)?.into_iter().filter(|f| !(dry_run && (pending.contains(f) || blocks.contains(f)))).collect();
    let mut report = json!({
        "ok": true, "dry_run": dry_run, "upstream": up, "gitattributes_updated": attrs, "git_files_updated": blocks,
        "commit": commit, "warnings": warnings,
    });
    if let Some(n) = note {
        report["notes"] = json!([n]);
    }
    if !left.is_empty() {
        report["ok"] = json!(false);
        report["dirty"] = json!(left);
        report["message"] = json!("uncommitted changes that seogo did not write; commit or set them aside, then sync again");
        return Ok(report);
    }
    git(&root, &["fetch", "--no-tags", &remote, &format!("+refs/heads/{rbranch}:refs/remotes/{remote}/{rbranch}")])?;
    let incoming = count(&root, &format!("HEAD..{up}"))?;
    report["incoming"] = json!(incoming);
    if dry_run {
        report["outgoing"] = json!(count(&root, &format!("{up}..HEAD"))?);
        return Ok(report);
    }
    let _lock = take_over(&root, &report["commit"])?;
    let before = git(&root, &["rev-parse", "HEAD"])?;
    // errors this PC already had are not the merge's fault
    let check_errors = |ws: &Workspace| -> (Value, Vec<String>) {
        ws.invalidate();
        let v = crate::tools::check(ws).unwrap_or_else(|e| json!({"ok": false, "errors": [e]}));
        let errs =
            v["errors"].as_array().map(|a| a.iter().map(|e| e.as_str().map(String::from).unwrap_or_else(|| e.to_string())).collect()).unwrap_or_default();
        (v, errs)
    };
    let known = if incoming > 0 { check_errors(ws).1 } else { Vec::new() };
    if incoming > 0
        && let Err(e) = git(&root, &["rebase", "--no-autostash", &up])
    {
        let conflicts: Vec<String> = git(&root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(String::from).collect();
        let aborted = git(&root, &["rebase", "--abort"]).is_ok() || !rebasing(&root);
        report["ok"] = json!(false);
        report["conflicts"] = json!(conflicts);
        report["rebase_aborted"] = json!(aborted);
        report["head"] = json!(git(&root, &["rev-parse", "HEAD"])?);
        report["message"] = json!(format!(
            "the changes from {up} conflict with local commits; nothing was changed (HEAD is still {}). Resolve by hand: git pull --rebase, fix the files, git rebase --continue. ({e})",
            &before[..before.len().min(12)]
        ));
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
        report["ok"] = json!(false);
        report["message"] = json!(
            "the merged workspace does not pass check; fix the errors (for an id created on two PCs, give one a new id), commit, and sync again. Nothing was pushed"
        );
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
