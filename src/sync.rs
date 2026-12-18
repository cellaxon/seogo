//! `seogo sync`: share a workspace between PCs through its git remote.
//!
//! Steps: update the managed `.gitattributes` block, commit seogo's own
//! changes (`seogo commit`), refuse if other uncommitted changes are left,
//! fetch and rebase onto the upstream branch (on a conflict the rebase is
//! aborted and the conflicting files are reported), then run `check` on the
//! result. Pushing is a separate step that the caller confirms (`push`).
//! Tags are never pushed.

use crate::store::Workspace;
use crate::write::{git, git_run};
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

/// Tracked files with uncommitted changes (staged or not).
fn dirty(root: &std::path::Path) -> Result<Vec<String>, String> {
    let raw = git_run(root, &["status", "--porcelain=v1", "-z", "--untracked-files=no"], &[])?;
    Ok(String::from_utf8_lossy(&raw).split('\0').filter(|r| r.len() > 3).map(|r| r[3..].to_string()).collect())
}

fn rebasing(root: &std::path::Path) -> bool {
    let gd = git(root, &["rev-parse", "--git-dir"]).unwrap_or_default();
    let gd = root.join(gd);
    gd.join("rebase-merge").exists() || gd.join("rebase-apply").exists()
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
    if cfg.memory.as_ref().is_some_and(|m| m.backend == "sqlite") {
        warnings
            .push("the sqlite memory store is one binary file that git cannot merge; run `seogo export` and commit the Markdown copy before syncing".into());
    }
    let blocks = crate::setup::ensure_blocks(ws, dry_run)?;
    let attrs = !blocks.is_empty();
    let commit = crate::write::commit(ws, dry_run)?;
    if attrs && !dry_run {
        let mut args = vec!["add", "--"];
        args.extend(blocks.iter().map(String::as_str));
        git(&root, &args)?;
        let mut args = vec!["commit", "-q", "-m", "seogo: update the managed .gitignore/.gitattributes blocks", "--"];
        args.extend(blocks.iter().map(String::as_str));
        git(&root, &args)?;
    }
    // in a dry run seogo's own files are not committed yet
    let pending: Vec<String> = commit["files"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let left: Vec<String> = dirty(&root)?.into_iter().filter(|f| !(dry_run && (pending.contains(f) || blocks.contains(f)))).collect();
    let mut report = json!({
        "ok": true, "dry_run": dry_run, "upstream": up, "gitattributes_updated": attrs, "git_files_updated": blocks,
        "commit": commit, "warnings": warnings,
    });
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
    let _lock = crate::txn::write_lock(&root)?;
    let before = git(&root, &["rev-parse", "HEAD"])?;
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
    ws.invalidate();
    let check = match crate::tools::check(ws) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "errors": [e]}),
    };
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
