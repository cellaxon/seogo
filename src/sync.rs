//! `seogo sync`: share a workspace between PCs through its git remote.
//!
//! Steps: update the managed `.gitattributes` block, commit seogo's own
//! changes (`seogo commit`), fetch, put this PC's commits on top of those of the
//! upstream branch in a copy (on a conflict the files are reported), run `check` there,
//! bring the workspace to that commit ([`crate::receive`], [`crate::swap`]), then
//! put the wiki log and index right, note the seogo of this PC ([`crate::pcs`]) and run `check` on the result. Uncommitted changes of others stay as they are:
//! they stop the sync only when the remote has new commits, because then a
//! rebase is needed; otherwise they are named and the commits can be pushed.
//! Only a commit that passes the check by itself, without such changes around
//! it, is pushed, and only that commit. If the merged result has check errors this PC did not have
//! before, the workspace stays as it was (the fetched remote branch stays too)
//! and the new errors are reported. Pushing is a separate step that the caller confirms (`push`).
//! Tags are never pushed.

use crate::git::{changed_and_same, file_in, git, git_busy, git_names, merge_base, note_same, rebasing};
use crate::receive::{Got, prepare};
use crate::store::Workspace;
use crate::swap::No;
use crate::util::nfc;
use serde_json::{Value, json};

/// The upstream of the current branch: (remote, remote branch, "remote/branch").
pub(crate) fn upstream(root: &std::path::Path) -> Result<(String, String, String), String> {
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
    Ok(changed_and_same(root)?.0)
}

/// What is in the workspace and in no commit.
#[derive(Default)]
struct Left {
    tracked: Vec<String>,
    /// Without ignored files. A folder without a tracked file counts as one (`x/`).
    untracked: Vec<String>,
}

impl Left {
    fn look(root: &std::path::Path, whole_folders: bool) -> Result<Left, String> {
        let mut args = vec!["ls-files", "--others", "--exclude-standard", "-z"];
        if whole_folders {
            args.extend(["--directory", "--no-empty-directory"]);
        }
        let untracked = git_names(root, &[&args[..], &["--", "."]].concat())?;
        Ok(Left { tracked: dirty(root)?, untracked })
    }

    fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.untracked.is_empty()
    }
}

/// Tracked files whose changes git was told not to show (`git update-index
/// --assume-unchanged`, `--skip-worktree`).
fn hidden(root: &std::path::Path) -> Result<bool, String> {
    Ok(git(root, &["ls-files", "-v", "--", "."])?.lines().any(|l| l.starts_with(|c: char| c.is_ascii_lowercase() || c == 'S')))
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
/// so that no other seogo can add to it. Returns what is still in no commit:
/// the changes of others. The error says why seogo's own cannot be committed.
fn commit_rest(ws: &Workspace, report: &mut Value) -> Result<Left, String> {
    let cfg = ws.config()?;
    let mut again = Vec::new();
    let mut left = Left::look(&ws.root, true)?;
    let mut refused = None;
    for _ in 0..ROUNDS {
        if left.is_empty() {
            break;
        }
        let c = crate::commit::commit_held(ws, &cfg, false, Vec::new())?;
        if c["commit"].is_string() {
            again.push(json!({"commit": c["commit"], "files": c["files"]}));
        }
        if c["ok"] == false {
            refused = Some(c["error"].as_str().unwrap_or("seogo commit failed").to_string());
            break;
        }
        if !c["commit"].is_string() {
            break;
        }
        left = Left::look(&ws.root, true)?;
    }
    if !again.is_empty() {
        // (of the rounds before too)
        let before = report["committed_again"].as_array().cloned().unwrap_or_default();
        report["committed_again"] = json!([before, again].concat());
    }
    refused.map_or(Ok(left), Err)
}

/// End the sync here: nothing is pushed.
fn stop(mut report: Value, message: impl Into<String>) -> Result<Value, String> {
    report["ok"] = json!(false);
    report["message"] = json!(message.into());
    Ok(report)
}

/// Where git's lock on the index is, when there is one.
pub(crate) fn index_lock_path(root: &std::path::Path) -> Option<std::path::PathBuf> {
    Some(root.join(git(root, &["rev-parse", "--git-path", "index.lock"]).ok()?))
}

/// git's lock on the index, if it is there.
pub(crate) fn index_lock(root: &std::path::Path) -> Option<String> {
    index_lock_path(root).filter(|p| p.exists()).map(|p| crate::util::display_path(&p))
}

/// Why the commits up to `tip` cannot be pushed, when one of them deletes files
/// that are still there. Asked with the writer lock held.
fn lost(root: &std::path::Path, up: &str, tip: &str, report: &mut Value) -> Result<Option<String>, String> {
    let lost = crate::held::lost(root, up, tip)?;
    let Some((c, what)) = lost.first() else { return Ok(None) };
    // a commit without any file would name them all
    let short = |(c, w): &crate::held::Held| json!({"commit": c, "count": w.len(), "files": w.iter().take(10).collect::<Vec<_>>()});
    report["deleted_but_there"] = json!(lost.iter().map(short).collect::<Vec<_>>());
    Ok(Some(crate::held::lost_advice(c, what)))
}

/// Name the changes that are in no commit.
fn name_left(report: &mut Value, left: &Left) {
    if left.is_empty() {
        return;
    }
    let mut all = [&left.tracked[..], &left.untracked[..]].concat();
    all.sort();
    if report["dirty"] == json!(all) {
        return;
    }
    report["dirty"] = json!(all);
    if !left.untracked.is_empty() {
        report["untracked"] = json!(left.untracked);
    }
    let names = all.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let more = if all.len() > 10 { ", ..." } else { "" };
    warn(
        report,
        format!(
            "{} file(s) have uncommitted changes that seogo does not commit (new files too); they were left as they are and are in no commit: {names}{more}",
            all.len()
        ),
    );
}

/// Why the sync cannot go on beside these changes, if so.
fn in_the_way(left: &Left, incoming: u64) -> Option<String> {
    (incoming > 0 && !left.tracked.is_empty()).then(|| {
        format!(
            "uncommitted changes that seogo did not write; commit or set them aside, then sync again (the remote has {incoming} new commit(s), so a rebase is needed; nothing was pulled or pushed)"
        )
    })
}

/// (the same is said once, whatever part of the sync finds it again)
fn warn(report: &mut Value, w: String) {
    if let Some(a) = report["warnings"].as_array_mut()
        && !a.iter().any(|had| had == w.as_str())
    {
        a.push(json!(w));
    }
}

fn errors_of(check: &Value) -> Vec<String> {
    check["errors"].as_array().map(|a| a.iter().map(|e| e.as_str().map(String::from).unwrap_or_else(|| e.to_string())).collect()).unwrap_or_default()
}

/// The check errors of the files as they are in `commit`, without anything
/// around them. No writer has to wait.
fn errors_in(ws: &Workspace, commit: &str) -> Result<Vec<String>, String> {
    let copy = crate::copy::Copy::make(&ws.root, commit)?;
    crate::txn::fault::run("sync_copy");
    copy.errors(ws)
}

/// What became of [`pull`].
enum Pulled {
    /// The folder is there.
    Yes,
    No(String),
    /// Something was written or committed meanwhile, and nothing was done.
    Again,
}

/// Bring the workspace to a commit that has those of `up` too. The new commit is made
/// and checked without the writer lock (it takes as long as copying the folder), and
/// `lock` is taken again to change the files.
/// The lock is free while the new commit is made, but not the `last` time: where somebody
/// writes every few seconds it would never be done.
fn pull(ws: &Workspace, before: &str, up: &str, lock: &mut Option<crate::writer::Held>, last: bool, report: &mut Value) -> Result<Pulled, String> {
    let head = &before[..before.len().min(12)];
    let not = |why: String| Ok(Pulled::No(format!("nothing was pulled or pushed (HEAD is still {head}): {why}")));
    let names = |f: &[String]| format!("{}{}", f[..f.len().min(10)].join(", "), if f.len() > 10 { ", ..." } else { "" });
    // (inside it they were looked at before)
    let top = crate::swap::top(&ws.root)?;
    let (elsewhere, same) = changed_and_same(&top)?;
    note_same(&top, &same)?;
    if !elsewhere.is_empty() {
        return not(format!("the repository has uncommitted changes outside this workspace: {}. Commit or set them aside, then sync again", names(&elsewhere)));
    }
    let there = git(&ws.root, &["rev-parse", up])?;
    if !last {
        drop(lock.take());
    }
    let next = match prepare(ws, before, &there).inspect(|g| {
        if !matches!(g, Got::Ready(_)) {
            let _ = crate::swap::clear(&ws.root);
        }
    }) {
        Ok(Got::Ready(n)) => n,
        Ok(Got::Conflict(files, e)) => {
            report["conflicts"] = json!(files);
            report["rebase_aborted"] = json!(true);
            return Ok(Pulled::No(if files.is_empty() {
                format!("git could not rebase onto {up}; nothing was changed (HEAD is still {head}). ({e})")
            } else {
                format!(
                    "the changes from {up} conflict with local commits; nothing was changed (HEAD is still {head}). Resolve by hand: git pull --rebase, fix the files, git rebase --continue. ({e})"
                )
            }));
        }
        Ok(Got::Errors(errors, _)) => {
            report["rolled_back"] = json!(true);
            report["new_errors"] = json!(errors);
            report["check"] = json!({"ok": false, "errors": errors});
            return Ok(Pulled::No(format!(
                "the changes from {up} together with this computer's commits do not pass check (see new_errors). This computer is still at {head} and nothing was pushed. For an id created on two computers, give the one made here a new id, commit and sync again; errors that come from {up} alone are fixed on the computer that made them"
            )));
        }
        Ok(Got::Unfit(u)) => return not(format!("{}. seogo does not do that{}. Then sync again", u.why, crate::receive::by_hand(&u))),
        Ok(Got::InTheWay(files)) => {
            return not(format!(
                "new files of {up} would go where files are that git does not have here: {}. Move them away or add them to git, then sync again",
                names(&files)
            ));
        }
        Err(e) => return not(e),
    };
    crate::txn::fault::run("sync_rebase");
    if lock.is_none() {
        *lock = Some(take_over(&ws.root, &report["commit"])?);
    }
    let done = match crate::receive::bring(ws, *next, "sync", up, None) {
        Ok(d) => d,
        Err(no) => {
            // when the change of the folder had begun, whoever writes next goes on with it
            if let Some(w) = crate::swap::waiting(&ws.root) {
                return Ok(Pulled::No(match no {
                    No::Failed(e) => e,
                    _ => w,
                }));
            }
            crate::swap::clear(&ws.root)?;
            return match no {
                No::Changed(_) | No::Moved => Ok(Pulled::Again),
                No::InTheWay(files) => not(format!(
                    "new files of {up} would go where files are that git does not have here: {}. Move them away or add them to git, then sync again",
                    names(&files)
                )),
                No::Open(files) => not(format!("another program has files open that change: {}. Close them there, then sync again", names(&files))),
                No::Failed(e) => not(e),
            };
        }
    };
    if !done.left.is_empty() {
        report["left"] = json!(done.left);
        warn(report, crate::receive::left_note(&done.left));
    }
    done.follow.into_iter().for_each(|f| warn(report, f));
    if !done.theirs.is_empty() {
        warn(report, crate::receive::theirs_note(&done.theirs));
    }
    Ok(Pulled::Yes)
}

/// After a merge by lines the wiki log and index are not always right
/// ([`crate::wiki::log_again`], [`crate::wiki::index_again`]): put them right and
/// commit that. A page that `git pull` brought is not in the index either when a
/// write came right after, so the index is looked at whenever this PC has commits
/// to push. One that has none makes no commit, so two PCs do not go on answering
/// each other. The error says why the files are in no commit. `ours` is HEAD
/// before the rebase, None without one.
fn wiki_again(ws: &Workspace, up: &str, ours: Option<&str>, left: &Left, report: &mut Value) -> Result<(), String> {
    let (root, cfg) = (&ws.root, ws.config()?);
    // a person's unfinished change of a page or of the settings is not for a commit
    let unfinished = left.tracked.iter().any(|f| f.ends_with(".md") || f.ends_with(".toml"));
    if unfinished || crate::gitfiles::wiki_files(&cfg).is_empty() || count(root, &format!("{up}..HEAD"))? == 0 {
        return Ok(());
    }
    let protected = crate::write::protected_paths(ws, &cfg);
    if !crate::txn::recover_locked(root, &cfg.write.audit_log, &protected)?.is_empty() {
        ws.invalidate();
    }
    // by the name in one form: a folder of macOS can have another than git
    let in_git: std::collections::HashMap<String, String> =
        git_names(root, &["ls-files", "-z", "--", "."])?.into_iter().map(|f| (nfc(&f).into_owned(), f)).collect();
    let may = |f: &&String| in_git.contains_key(&*nfc(f)) && crate::commit::takes(&cfg, f) && crate::txn::protected(f, &protected).is_none();
    let w = cfg.wiki.as_ref();
    let mut plan = crate::txn::Plan::default();
    if let (Some(ours), Some(log)) = (ours, w.and_then(|w| w.log.as_ref()).filter(may)) {
        // A log that cannot be read is an error, or its lines would be taken for
        // deleted. So would they when a PC does not have the file: it has another
        // name there, and git merged the lines all the same. Then, and when it is
        // not text, the log is left alone. The common commit may be without.
        let at = |commit: &str| file_in(root, commit, log).map(|b| b.map(String::from_utf8));
        let base = merge_base(root, ours, up)?.map_or(Ok(None), |b| at(&b))?.unwrap_or(Ok(String::new()));
        if let (Some(Ok(ours)), Some(Ok(theirs)), Ok(base), Some(Ok(merged))) = (at(ours)?, at(up)?, base, at("HEAD")?) {
            crate::wiki::log_again(ws, &mut plan, log, &crate::wiki::Logs { ours, theirs, base, merged })?;
        }
    }
    if let Some(index) = w.and_then(|w| w.index.as_ref()).filter(may) {
        // a workspace that does not load is for the check to report
        let _ = crate::wiki::index_again(ws, &mut plan, index, &in_git);
    }
    plan.files.retain(|f| f.before != f.after);
    if plan.files.is_empty() {
        return Ok(());
    }
    let targets: Vec<String> = plan.files.iter().map(|f| f.rel.clone()).collect();
    let ctx =
        crate::txn::Context { root, audit_log: &cfg.write.audit_log, actor: "seogo", room: "", tool: "sync", targets: targets.clone(), protected: &protected };
    plan.apply_locked(&ctx, || Ok(()))?;
    ws.invalidate();
    let files: Vec<(String, Option<Vec<u8>>)> = plan.files.into_iter().map(|f| (f.rel, f.after)).collect();
    let done = crate::commit::commit_paths(root, &files, "seogo: put the wiki log and index right after a merge\n")?;
    report["wiki_commit"] = json!({"commit": done.head, "files": targets});
    if let Some(w) = crate::commit::behind(root, &done.index_kept) {
        warn(report, w);
    }
    done.held.map_or(Ok(()), Err)
}

/// The files whose block of seogo is not current: those that nobody else is
/// changing, so that a commit never carries a person's change, and the others.
pub(crate) fn blocks_to_write(ws: &Workspace) -> Result<(Vec<String>, Vec<String>), String> {
    let wanted = crate::setup::ensure_blocks(ws, true)?;
    if wanted.is_empty() || git(&ws.root, &["rev-parse", "--git-dir"]).is_err() {
        return Ok((wanted, Vec::new()));
    }
    let now = dirty(&ws.root)?;
    Ok(wanted.into_iter().partition(|f| !now.contains(f) && !untracked_with_content(&ws.root, f)))
}

fn untracked_with_content(root: &std::path::Path, f: &str) -> bool {
    root.join(f).is_file() && git(root, &["ls-files", "--", f]).unwrap_or_default().is_empty() && std::fs::metadata(root.join(f)).is_ok_and(|m| m.len() > 0)
}

/// What [`write_blocks`] did.
#[derive(Default)]
pub(crate) struct Written {
    pub files: Vec<String>,
    /// Somebody changed these meanwhile: they are as they were.
    pub late: Vec<String>,
    pub warnings: Vec<String>,
    /// Why the change is not committed.
    pub held: Option<String>,
}

/// Bring the block of seogo in these files up to date, and commit exactly that.
/// The caller has the write lock, from the update to the commit.
pub(crate) fn write_blocks(ws: &Workspace, files: &[String]) -> Result<Written, String> {
    let root = &*ws.root;
    if git(root, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        let files = crate::setup::ensure_blocks_in(ws, files)?.into_iter().map(|(f, _)| f).collect();
        return Ok(Written { files, ..Default::default() });
    }
    if let Some(what) = git_busy(root)? {
        return Err(format!("a {what} is in progress"));
    }
    let now = dirty(root)?;
    let (late, ok): (Vec<String>, Vec<String>) = files.iter().cloned().partition(|f| now.contains(f) || untracked_with_content(root, f));
    let written = crate::setup::ensure_blocks_in(ws, &ok)?;
    let mut out = Written { files: written.iter().map(|(f, _)| f.clone()).collect(), late, ..Default::default() };
    if !written.is_empty() {
        let files: Vec<(String, Option<Vec<u8>>)> = written.into_iter().map(|(f, t)| (f, Some(t.into_bytes()))).collect();
        let done = crate::commit::commit_paths(root, &files, "seogo: update the managed .gitignore/.gitattributes blocks\n")?;
        out.warnings.extend(crate::commit::behind(root, &done.index_kept));
        out.held = done.held;
    }
    Ok(out)
}

/// Commit, pull with rebase and check. Never pushes.
pub fn sync(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    crate::git::places_once(|| all_but_push(ws, dry_run))
}

fn all_but_push(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    let root = ws.root.clone();
    git(&root, &["rev-parse", "--git-dir"]).map_err(|_| "the workspace is not in a git repository".to_string())?;
    if rebasing(&root) {
        // ended in the middle (the PC went off), git leaves its lock: with it --abort
        // fails too, and --continue would commit files that are half changed
        return Err(match index_lock(&root) {
            Some(lock) => format!(
                "a rebase is already in progress, and git's lock on the index is there: a git is running, or it was ended in the middle and the files may be partly new and partly old. Make sure that no git is running; then delete {lock}; then run `git rebase --abort` (not --continue). That also takes back changes made to the files meanwhile: look at `git status` and `git diff` first"
            ),
            None => "a rebase is already in progress; finish or abort it first (git rebase --continue / --abort)".into(),
        });
    }
    let (remote, rbranch, up) = upstream(&root)?;
    let _turn = if dry_run { None } else { Some(crate::receive::turn(&root, true)?) };
    if !dry_run {
        crate::copy::clear_old(&root);
        crate::swap::clear(&root)?;
    }
    let busy = |what: &str| format!("a {what} is in progress; finish or abort it, then sync again. seogo leaves it alone, and nothing was pulled or pushed");
    if let Some(what) = git_busy(&root)? {
        let mut report = json!({"ok": false, "dry_run": dry_run, "upstream": up, "in_progress": what, "warnings": []});
        name_left(&mut report, &Left::look(&root, true)?);
        return stop(report, busy(what));
    }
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
    if !dry_run {
        warnings.extend(crate::moves::tidied(ws, crate::txn::command_wait()));
        warnings.extend(crate::commit::behind(&root, &crate::commit::catch_up(&root)?));
    }
    let (blocks, held) = blocks_to_write(ws)?;
    for f in &held {
        warnings.push(format!("{f} has uncommitted changes; commit them first, then sync updates its seogo block"));
    }
    let commit = crate::commit::commit(ws, dry_run)?;
    // memory that could not be exported must not be left behind silently
    if commit["memory_export"]["error"].is_string() {
        return Ok(
            json!({"ok": false, "dry_run": dry_run, "commit": commit, "warnings": warnings, "message": "the memory store could not be exported; nothing was committed or fetched"}),
        );
    }
    warnings.extend(commit["memory_export"]["ignored"].as_str().map(String::from));
    match crate::saver::conflicts(&root).len() {
        0 => {}
        n => {
            warnings.push(format!("{n} conflict(s) of answered writes with someone else's changes wait in .seogo/local/conflicts/; they are not in the files (write_resolve settles them)"))
        }
    }
    let included: Vec<&str> = [&commit["memory_export"], &commit].iter().filter_map(|c| c["auto_included"].as_str()).collect();
    let included = json!(included);
    let mut blocks = blocks;
    // why seogo's own changes are not committed as they should be
    let mut refused = (commit["ok"] == false).then(|| commit["error"].as_str().unwrap_or("seogo commit failed").to_string());
    if !dry_run && !blocks.is_empty() && refused.is_none() {
        // from the update to the commit under the write lock; a file a person
        // changed meanwhile is held, and the commit takes exactly what was written
        let _lock = take_over(&root, &commit)?;
        if let Some(what) = git_busy(&root)? {
            return stop(json!({"dry_run": dry_run, "upstream": up, "in_progress": what, "commit": commit, "warnings": warnings}), busy(what));
        }
        let w = write_blocks(ws, &blocks)?;
        for f in &w.late {
            warnings.push(format!("{f} changed while syncing; commit it first, then sync updates its seogo block"));
        }
        warnings.extend(w.warnings);
        (blocks, refused) = (w.files, w.held);
    }
    let attrs = !blocks.is_empty();
    // in a dry run seogo's own files are not committed yet
    let pending: Vec<String> = commit["files"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let mut report = json!({
        "ok": true, "dry_run": dry_run, "upstream": up, "gitattributes_updated": attrs, "git_files_updated": blocks,
        "commit": commit, "warnings": warnings,
    });
    if included != json!([]) {
        report["notes"] = included;
    }
    if let Some(why) = refused {
        name_left(&mut report, &Left::look(&root, true)?);
        return stop(report, format!("nothing was pulled or pushed: {why}"));
    }
    crate::txn::fault::run("sync_committed");
    crate::receive::about_to_fetch(&root, &up);
    git(&root, &["fetch", "--no-tags", &remote, &format!("+refs/heads/{rbranch}:refs/remotes/{remote}/{rbranch}")])?;
    if dry_run {
        let incoming = count(&root, &format!("HEAD..{up}"))?;
        report["incoming"] = json!(incoming);
        report["outgoing"] = json!(count(&root, &format!("{up}..HEAD"))?);
        let mut left = Left::look(&root, false)?;
        for v in [&mut left.tracked, &mut left.untracked] {
            v.retain(|f| !pending.contains(f) && !blocks.contains(f));
        }
        name_left(&mut report, &left);
        let there = git(&root, &["rev-parse", &up])?;
        let gone = crate::receive::taken_out(&root, &up, &there)?;
        if !gone.is_empty() {
            report["taken_out"] = json!(gone);
            return stop(report, crate::receive::taken_out_note(&gone, &up, &there));
        }
        return match in_the_way(&left, incoming) {
            Some(why) => stop(report, why),
            None => Ok(report),
        };
    }
    let mut round = 0;
    let (lock, left, before, incoming) = loop {
        round += 1;
        // no other seogo writes now; what one wrote since the commit above is committed first
        let mut lock = Some(take_over(&root, &report["commit"])?);
        if let Some(what) = git_busy(&root)? {
            report["in_progress"] = json!(what);
            name_left(&mut report, &Left::look(&root, true)?);
            return stop(report, busy(what));
        }
        if upstream(&root)?.2 != up {
            return stop(report, "another branch was checked out while syncing; nothing was pulled or pushed. Sync again");
        }
        let left = match commit_rest(ws, &mut report) {
            Ok(l) => l,
            Err(why) => {
                name_left(&mut report, &Left::look(&root, true)?);
                return stop(report, format!("nothing was pulled or pushed: seogo's own changes could not be committed: {why}"));
            }
        };
        let incoming = count(&root, &format!("HEAD..{up}"))?;
        report["incoming"] = json!(incoming);
        name_left(&mut report, &left);
        if let Some(why) = in_the_way(&left, incoming) {
            if round == 1 {
                return stop(report, why);
            }
            report["conflicts"] = json!([]);
            report["rebase_aborted"] = json!(true);
            return stop(report, "files were changed while syncing, not by seogo; nothing was pulled or pushed. Commit or set them aside, then sync again");
        }
        let there = git(&root, &["rev-parse", &up])?;
        let gone = crate::receive::taken_out(&root, &up, &there)?;
        if !gone.is_empty() {
            report["taken_out"] = json!(gone);
            return stop(report, format!("nothing was pulled or pushed: {}", crate::receive::taken_out_note(&gone, &up, &there)));
        }
        crate::held::settle(&root, Some(&up))?;
        let held = crate::held::between(&root, &up, "HEAD")?;
        if let Some((c, what)) = held.first() {
            report["held_commits"] = json!(held.iter().map(|(c, w)| json!({"commit": c, "files": w})).collect::<Vec<_>>());
            let why = crate::held::advice(c, what);
            return stop(report, format!("nothing was pulled or pushed: {why}"));
        }
        if let Some(why) = lost(&root, &up, "HEAD", &mut report)? {
            return stop(report, format!("nothing was pulled or pushed: {why}"));
        }
        let before = git(&root, &["rev-parse", "HEAD"])?;
        if incoming == 0 {
            crate::txn::fault::run("sync_rebase");
            break (lock, left, before, incoming);
        }
        match pull(ws, &before, &up, &mut lock, round >= ROUNDS, &mut report)? {
            Pulled::Yes => break (lock, left, before, incoming),
            Pulled::Again if round < ROUNDS => continue,
            Pulled::Again => {
                return stop(report, "something was written or committed again and again while syncing; nothing was pulled or pushed. Sync again");
            }
            Pulled::No(why) => {
                report["head"] = json!(git(&root, &["rev-parse", "HEAD"])?);
                report["outgoing"] = json!(count(&root, &format!("{up}..HEAD"))?);
                return stop(report, why);
            }
        }
    };
    crate::receive::has_been(&root, &up, &git(&root, &["rev-parse", &up])?);
    crate::txn::fault::run("sync_rebased");
    // (once: reading the folder again takes long on a hard disk)
    ws.invalidate();
    let wiki = wiki_again(ws, &up, (incoming > 0).then_some(before.as_str()), &left, &mut report);
    // with other commits, never alone. When it cannot be written the sync goes on
    if wiki.is_ok() && count(&root, &format!("{up}..HEAD"))? > 0 {
        match crate::pcs::note(ws) {
            Ok(Some((c, behind))) => {
                report["pc_commit"] = c;
                behind.into_iter().for_each(|w| warn(&mut report, w));
            }
            Ok(None) => {}
            Err(e) => warn(&mut report, format!("which seogo this computer has was not written down for the others: {e}")),
        }
    }
    // this commit is checked, and only this one may be pushed
    let head = git(&root, &["rev-parse", "HEAD"])?;
    crate::receive::settled(&root);
    report["outgoing"] = json!(count(&root, &format!("{up}..{head}"))?);
    report["head"] = json!(head);
    if let Err(why) = wiki {
        report["check"] = crate::tools::check(ws).unwrap_or_else(|e| json!({"ok": false, "errors": [e]}));
        return stop(report, format!("nothing was pushed: the wiki log and index were not put right after the merge: {why}"));
    }
    // one that came after the first look. Later the lock is free, and a file that
    // was deleted on purpose may be made again
    if let Some(why) = lost(&root, &up, &head, &mut report)? {
        return stop(report, format!("nothing was pushed: {why}"));
    }
    drop(lock);
    let check = crate::tools::check(ws).unwrap_or_else(|e| json!({"ok": false, "errors": [e]}));
    let errs = errors_of(&check);
    crate::txn::fault::run("sync_checked");
    // the check above read the files of the workspace. They are those of the
    // commit only when nothing else is there, still now
    let same = left.is_empty() && Left::look(&root, true)?.is_empty() && !hidden(&root)? && git(&root, &["rev-parse", "HEAD"])? == head;
    let failed = |report: Value, errors: &[String]| {
        stop(
            report,
            format!(
                "the merged workspace does not pass check; fix the errors (for an id created on two computers, give one a new id), commit, and sync again. Nothing was pushed: {}",
                errors.join("; ")
            ),
        )
    };
    let passes = check["ok"] == true;
    report["check"] = check;
    if same {
        if !passes {
            return failed(report, &errs);
        }
    } else {
        match errors_in(ws, &head) {
            Ok(e) if e.is_empty() => {
                report["commit_check"] = json!({"ok": true});
                if !passes {
                    warn(&mut report, format!("the uncommitted changes do not pass check (the commits do): {}", errs.join("; ")));
                }
            }
            Ok(e) => {
                report["commit_check"] = json!({"ok": false, "errors": e});
                if !passes {
                    return failed(report, &e);
                }
                let m = format!(
                    "the files as committed do not pass check, only together with the uncommitted changes or with files git ignores (those are not in `dirty` or `untracked`); commit those too, then sync again. Nothing was pushed: {}",
                    e.join("; ")
                );
                return stop(report, m);
            }
            Err(e) => return stop(report, format!("the committed files could not be checked without the uncommitted changes, so nothing was pushed: {e}")),
        }
    }
    // excluded files travel through the per-PC mirror folder, if one is set
    if let Ok(Some(setup)) = crate::setup::load(&root)
        && setup.resources.mirror.as_ref().is_some_and(|m| m.enabled)
    {
        crate::txn::fault::run("sync_mirror");
        // also what was answered since the commit: the mirror may have an older
        // file for a name that waits
        let saved = ws.save_waiting_writes().and_then(|w| match w.left {
            Some(l) => Err(format!("answered writes could not be saved before it: {}", l["error"].as_str().unwrap_or("`seogo flush` says why"))),
            None => Ok(()),
        });
        let mirror = saved.and_then(|()| take_over(&root, &report["commit"])).and_then(|_lock| crate::setup::mirror(ws, false, false));
        if mirror.is_err() {
            crate::setup::note_mirror(&root, &mirror);
        }
        report["mirror"] = mirror.unwrap_or_else(|e| json!({"error": e}));
        // the commits are done and can be pushed, but not everything is
        if let Some(e) = report["mirror"]["error"].as_str() {
            let text = format!("the mirror is not complete: {e}. The commits are not affected; `seogo mirror` runs it again");
            if let Some(w) = report["warnings"].as_array_mut() {
                w.push(json!(text));
            }
        }
    }
    if let Some(why) = crate::private::holds_push(&root, &cfg, &up, &head)? {
        warn(&mut report, format!("a push would be refused: {why}"));
    } else {
        add_plan(ws, &mut report, &head, &up);
    }
    Ok(report)
}

/// Most commits a push plan names.
const SHOWN: usize = 20;

/// Put what a push of `head` would send where into the report of a sync. The
/// sync is done without it, so a plan that cannot be made is a warning.
fn add_plan(ws: &Workspace, report: &mut Value, head: &str, up: &str) {
    match push_plan(ws, head, up) {
        Ok(Some(p)) => report["push_plan"] = p,
        Ok(None) => {}
        Err(e) => {
            if let Some(w) = report["warnings"].as_array_mut() {
                w.push(json!(format!("what a push would send cannot be shown: {}", crate::runs::plain_addresses(&e))));
            }
        }
    }
}

/// What a push of `head` sends where, and its code. None: nothing to push.
fn push_plan(ws: &Workspace, head: &str, up: &str) -> Result<Option<Value>, String> {
    if crate::txn::fault::hit("push_plan") {
        return Err("injected failure".into());
    }
    let n = count(&ws.root, &format!("{up}..{head}"))?;
    if n == 0 {
        return Ok(None);
    }
    let target = Target::now(&ws.root, up)?;
    let code = target.code(head);
    let settings = ws.config()?.settings.clone();
    let hide = |t: &str| crate::secrets::hide_secrets(t.to_string(), &settings);
    let log = git(&ws.root, &["log", &format!("--max-count={SHOWN}"), "--format=%h %s", &format!("{up}..{head}")])?;
    let mut hidden = 0;
    let newest: Vec<String> = log
        .lines()
        .map(|l| {
            // the id stays, so that the commit can be looked at
            let (id, title) = l.split_once(' ').unwrap_or((l, ""));
            let (title, h) = hide(title);
            hidden += h;
            format!("{id} {title}")
        })
        .collect();
    let mut next = format!("show the person who owns this workspace what goes where; after a yes run `seogo sync --push --plan {code}`");
    if n > SHOWN as u64 {
        next.push_str(&format!(". `newest` has only the last {SHOWN} of the {n} commits: say so"));
    }
    if hidden > 0 {
        next.push_str(&format!(". The titles of {hidden} commit(s) look like a secret and are not shown: look at those commits before a push"));
    }
    let remotes: Vec<String> = target.urls.iter().map(|u| hide(u).0).collect();
    Ok(Some(json!({"plan": code, "to": up, "remotes": remotes, "commits": n, "newest": newest, "next": next})))
}

/// Where a push goes, and what is there.
struct Target {
    folder: String,
    up: String,
    /// Every address git pushes to, without a name, a password or a token.
    urls: Vec<String>,
    there: String,
}

impl Target {
    fn now(root: &std::path::Path, up: &str) -> Result<Target, String> {
        let (remote, ..) = upstream(root)?;
        // a remote can have several, and a push goes to all of them
        let urls = git(root, &["remote", "get-url", "--push", "--all", &remote])?;
        Ok(Target {
            folder: crate::util::display_path(root),
            up: up.into(),
            urls: urls.lines().map(crate::runs::plain_addresses).collect(),
            there: git(root, &["rev-parse", up])?,
        })
    }

    /// The code of a push there. The id of its newest commit stands for all before it.
    fn code(&self, commit: &str) -> String {
        let plan = json!([self.folder, self.up, self.urls, self.there, commit]);
        crate::txn::sha256(plan.to_string().as_bytes())[..32].to_string()
    }
}

/// `seogo sync --push --plan <code>`: push exactly what was shown. Commits made
/// since then stay on this PC. When that push is not possible any more (the
/// remote has new commits, another branch or remote), nothing is pushed and
/// the report has the new plan. The code says that both are the same, not that
/// a person agreed.
pub fn push_shown(ws: &Workspace, report: &mut Value, code: &str) {
    let (Some(head), Some(up)) = (report["head"].as_str().map(String::from), report["upstream"].as_str().map(String::from)) else {
        return push_into(ws, report);
    };
    let shown = || -> Result<Option<String>, String> {
        let target = Target::now(&ws.root, &up)?;
        let ids = git(&ws.root, &["rev-list", &format!("{up}..{head}")])?;
        Ok(ids.lines().find(|c| target.code(c) == code).map(String::from))
    };
    if report["ok"] == true && report["outgoing"] == 0 {
        report["push"] = json!({"pushed": false, "commits": 0, "note": "nothing to push"});
        return;
    }
    match shown() {
        Ok(Some(commit)) => {
            push_commit(ws, report, &commit, &up);
            // what came after it is a plan of its own
            if report["ok"] == true {
                add_plan(ws, report, &head, &up);
            }
        }
        Ok(None) => {
            report["ok"] = json!(false);
            report["push"] = json!({"pushed": false, "error": "this is not the push of that code: something changed since, or the code is wrong"});
            report["message"] = json!("nothing was pushed; show the new `push_plan`");
        }
        Err(e) => note_push(report, Err(e)),
    }
}

/// Push `commit`, which a sync has checked with the writer lock held, to `up`,
/// the upstream it was checked for (no tags, no force). Commits made since stay on this PC.
pub fn push(ws: &Workspace, commit: &str, up: &str) -> Result<Value, String> {
    crate::git::places_once(|| push_now(ws, commit, up))
}

fn push_now(ws: &Workspace, commit: &str, up: &str) -> Result<Value, String> {
    let (remote, rbranch, now) = upstream(&ws.root)?;
    if now != up {
        return Err(format!("another branch was checked out since the check (its upstream is {now}, not {up})"));
    }
    git(&ws.root, &["merge-base", "--is-ancestor", commit, "HEAD"]).map_err(|_| format!("the checked commit {commit} is not on the branch any more"))?;
    if let Some((c, what)) = crate::held::between(&ws.root, up, commit)?.first() {
        return Err(crate::held::advice(c, what));
    }
    if let Some(why) = crate::private::holds_push(&ws.root, &*ws.config()?, up, commit)? {
        return Err(why);
    }
    let n = count(&ws.root, &format!("{up}..{commit}"))?;
    if n == 0 {
        return Ok(json!({"pushed": false, "commits": 0, "note": "nothing to push"}));
    }
    git(&ws.root, &["push", "--no-follow-tags", &remote, &format!("{commit}:refs/heads/{rbranch}")])?;
    crate::receive::has_been(&ws.root, up, commit);
    Ok(json!({"pushed": true, "commits": n, "to": up}))
}

/// [`push`] after a sync, noted in its report. A push that fails (the remote
/// refuses it, or has new commits since the fetch) loses nothing.
pub fn push_into(ws: &Workspace, report: &mut Value) {
    match (report["ok"] == true, report["head"].as_str().map(String::from), report["upstream"].as_str().map(String::from)) {
        (true, Some(head), Some(up)) => push_commit(ws, report, &head, &up),
        _ => note_push(report, Err("the sync did not finish".into())),
    }
}

fn push_commit(ws: &Workspace, report: &mut Value, commit: &str, up: &str) {
    note_push(report, push(ws, commit, up));
}

fn note_push(report: &mut Value, pushed: Result<Value, String>) {
    match pushed {
        Ok(v) => {
            report["push"] = v;
            // it is carried out
            if let Some(r) = report.as_object_mut() {
                r.remove("push_plan");
            }
        }
        Err(e) => {
            report["ok"] = json!(false);
            report["push"] = json!({"pushed": false, "error": crate::runs::plain_addresses(&e)});
            report["message"] = json!("the push failed (see push.error); the commits stay on this computer. When the remote has new commits, sync again");
        }
    }
}
