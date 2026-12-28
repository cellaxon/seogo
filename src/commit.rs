//! `seogo commit`: which files seogo changed (by the audit log and the memory
//! store), a commit of exactly those, and git's index after it. What a hook adds
//! to such a commit is [`crate::held`]; sharing it is [`crate::sync`].

use crate::config::Config;
use crate::fail::{Fail, Kind};
use crate::git::{
    Entry, batches, expected_blob, expected_blobs, git, git_busy, git_changed, git_env, git_input, git_run, index_blobs, matches_head, not_busy,
    starts_with_head, tree_blobs,
};
use crate::store::Workspace;
use crate::util::{self, value_str};
use crate::write::protected_paths;
use crate::{held, txn};
use serde_json::{Map, Value, json};
use std::path::Path;

/// What [`commit_paths`] did.
pub(crate) struct Committed {
    /// New short HEAD.
    pub head: String,
    /// Paths whose real index entry was left alone because someone staged
    /// something for them while the commit was built.
    pub index_kept: Vec<String>,
    /// Why the index of the commit was not made from the person's ([`IndexFrom::Head`]).
    pub index_from_head: Option<String>,
    /// Why the commit must not be pushed: a hook put more in it ([`crate::held`]).
    pub held: Option<String>,
}

/// Why a file is left out that nobody has to look at: the settings say so.
pub(crate) const NOT_IN_PATHS: &str = "not in commit.paths";

/// Why a file of a kind with `local_only = true` is left out.
pub(crate) const KEPT_OUT: &str = "its kind stays out of git (local_only), and no rule excludes it";

/// How many of these the answer of a commit names.
const KEPT_OUT_NAMED: usize = 3;

/// Names of the indexes seogo makes for its git commands, in `.seogo/local`.
const OWN_INDEX: &str = "commit-index";
/// How long one that a stopped seogo left is kept.
const OWN_INDEX_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// An index for one commit. Its name is used once: git leaves a lock next to an
/// index when it is ended, and that must not be in the way of the next commit;
/// and a `git commit` that outlived its seogo (a slow hook) may still need its own
/// (without it, it would commit that every file is gone).
struct OwnIndex(std::path::PathBuf);

impl OwnIndex {
    fn new(local: &Path) -> OwnIndex {
        // a full path: git reads a relative one from the top of the repository,
        // not from the workspace (and a \\?\ path breaks git on Windows)
        OwnIndex(std::path::PathBuf::from(util::display_path(&local.join(format!("{OWN_INDEX}-{}", util::random_hex())))))
    }

    /// Remove it after its last git command, unless that may still run.
    fn done<T>(self, last: &Result<T, Fail>) {
        if !matches!(last, Err(e) if e.is(Kind::StillRuns)) {
            self.remove();
        }
    }

    fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

/// Indexes and locks of indexes that a stopped seogo left, each with its age.
fn left_indexes(local: &Path) -> Vec<(std::path::PathBuf, std::time::Duration)> {
    let files = std::fs::read_dir(local).into_iter().flatten().flatten();
    files
        .filter(|e| e.file_name().to_string_lossy().starts_with(OWN_INDEX))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((e.path(), m.modified().ok()?.elapsed().unwrap_or_default()))
        })
        .collect()
}

/// Lock files that were left when git or seogo was ended.
pub(crate) struct LeftLocks {
    /// In git's own folder. They stop every commit, and only a person can
    /// tell whether they are still needed.
    pub of_git: Vec<std::path::PathBuf>,
    /// Files of seogo's own indexes. They stop nothing.
    pub own: usize,
}

/// Those that are older than a git command of seogo can be.
pub(crate) fn left_locks(root: &Path) -> Result<LeftLocks, String> {
    let old = |t: std::time::Duration| t > 2 * crate::git::GIT_TIMEOUT;
    let mut names: Vec<String> = ["index", "HEAD", "packed-refs", "config"].map(String::from).into();
    names.extend(git(root, &["symbolic-ref", "-q", "HEAD"]).ok());
    let mut of_git = Vec::new();
    for n in names {
        let p = root.join(git(root, &["rev-parse", "--git-path", &format!("{n}.lock")])?);
        if std::fs::metadata(&p).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(old)) {
            of_git.push(p);
        }
    }
    let own = left_indexes(&txn::local_dir(root)).into_iter().filter(|(_, t)| old(*t)).count();
    Ok(LeftLocks { of_git, own })
}

/// Commit exactly these workspace-relative files with `msg`. Each file comes
/// with the content that was checked (None = deleted); the commit is built
/// in a temporary index (the HEAD seen at the start + these files) and is
/// made only if what git added is exactly that content and nothing else in
/// the whole repository differs from that HEAD (also outside a workspace in
/// a subfolder), so an edit between the check and `git add` is never
/// committed. The new commit must have that HEAD as its parent: if another
/// commit landed just before it, the branch is put back (compare-and-swap)
/// and nothing is committed; a commit that lands after it stays
/// ([`settle_own_commit`]: no one else's commit is ever taken off the
/// branch). Afterwards the real index follows the new HEAD only
/// for paths whose entry nobody changed in the meantime, checked and reset
/// while seogo holds git's index lock.
///
/// During a merge, rebase, cherry-pick or revert of a person nothing is
/// committed: `git commit` would make it the end of that.
pub(crate) fn commit_paths(root: &Path, files: &[(String, Option<Vec<u8>>)], msg: &str) -> Result<Committed, String> {
    not_busy(root)?;
    held::settle(root, None)?;
    let local = txn::local_folder(root, &[], true)?;
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    let old_head = git(root, &["rev-parse", "HEAD"])?;
    // repository-relative names of these paths (the workspace may be a
    // subfolder of the repository)
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let expected = expected_blobs(root, &prefix, files)?;
    let before_index = index_blobs(root, &paths, &[])?;
    for (p, _) in left_indexes(&local).into_iter().filter(|(_, age)| *age > OWN_INDEX_KEPT) {
        let _ = std::fs::remove_file(p);
    }
    let full: std::collections::HashSet<String> = paths.iter().map(|p| format!("{prefix}{p}")).collect();
    let index = OwnIndex::new(&local);
    let env = [("GIT_INDEX_FILE", index.0.as_path())];
    let build = |from: IndexFrom| -> Result<String, Fail> {
        fill_own_index(root, &prefix, &old_head, &paths, &index, &env, from)?;
        txn::fault::run("commit_before_add");
        for b in batches(&paths) {
            git_env(root, &[&["add", "-A", "--"], b.as_slice()].concat(), &env)?;
        }
        let added = index_blobs(root, &paths, &env)?;
        for p in &paths {
            // a plain file (not a link or a submodule) with the checked content
            let got = added.get(*p).filter(|(mode, _)| mode == "100644" || mode == "100755").map(|(_, b)| b);
            if got != expected[*p].as_ref() || (got.is_none() && added.contains_key(*p)) {
                return Err(format!("{p} changed while it was being committed; nothing committed").into());
            }
        }
        // nothing else changed: no path under these (a deleted file that
        // became a folder), no other path anywhere in the repository
        let wanted: std::collections::HashSet<&str> = paths.iter().copied().collect();
        if let Some(extra) = added.keys().find(|k| !wanted.contains(k.as_str())) {
            return Err(format!("{extra} appeared while the commit was built; nothing committed").into());
        }
        // the tree seogo's commit gets: what is in it, and how that commit is found afterwards
        let tree = git_env(root, &["write-tree"], &env)?;
        let raw = git_run(root, &["diff-tree", "-r", "--no-renames", "--name-only", "-z", &old_head, &tree], &[])?;
        if let Some(extra) = String::from_utf8_lossy(&raw).split('\0').find(|s| !s.is_empty() && !full.contains(*s)) {
            return Err(format!("{extra} (repository path) appeared while the commit was built; nothing committed").into());
        }
        Ok(tree)
    };
    let mut index_from_head = None;
    let result = (|| {
        // what a copy of the person's index brings along may be more than seogo
        // knows of. When anything is wrong with it, HEAD alone decides
        let tree = match build(IndexFrom::Copy) {
            Err(e) if !e.stopped() => {
                index.remove();
                let tree = build(IndexFrom::Head)?;
                index_from_head = Some(e.text.trim_end_matches("; nothing committed").to_string());
                tree
            }
            built => built?,
        };
        if git(root, &["rev-parse", "HEAD"])? != old_head {
            return Err("HEAD moved while the commit was built (another commit); nothing committed".into());
        }
        txn::fault::run("commit_before_commit");
        // the message goes on standard input: no file is written
        let action = held::begin(root, &old_head, msg, full.iter().cloned().collect())?;
        let env = [env[0], ("GIT_REFLOG_ACTION", Path::new(&action))];
        txn::fault::run("commit_noted");
        not_busy(root).map_err(Fail::from).and_then(|()| git_input(root, &["commit", "-q", "-F", "-"], &env, Some(msg.as_bytes()))).map_err(|e| {
            let made = git(root, &["rev-parse", "HEAD"]).is_ok_and(|h| h != old_head);
            // one that was stopped keeps its note: should the commit be there after
            // all, the next run looks at what is in it ([`held::settle`])
            if e.stopped() {
                return if made {
                    Fail { text: format!("{e}; a commit was made meanwhile, the next `seogo commit` or `seogo sync` looks at it"), ..e }
                } else {
                    e
                };
            }
            if !made {
                let _ = held::cancel(root);
            }
            e
        })?;
        txn::fault::run("commit_after_commit");
        Ok(settle_own_commit(root, &old_head, &tree)?)
    })();
    index.done(&result);
    let ours = result?;
    crate::runs::made(&ours, files.len(), index_from_head.as_deref());
    // (without the note it only counts as a person's)
    let _ = crate::own::note(root, [ours.as_str()]);
    let old_tree = tree_blobs(root, &old_head, &paths)?;
    let new_tree = tree_blobs(root, &ours, &paths)?;
    let index_kept = reset_index_locked(root, &local, &paths, |p, now| {
        // mode and blob: an index entry whose mode alone changed is kept
        now == before_index.get(p) && (now == old_tree.get(p) || now == new_tree.get(p))
    })?;
    // before the note of the commit goes: a seogo that is stopped until then left the
    // index to [`held::settle`]. (Not written: the file looks like a person's change)
    let _ = note_behind(root, |notes| {
        for p in &paths {
            let had = before_index.get(*p);
            // it was behind already, or had what HEAD had: nobody staged anything
            let ours = notes.get(*p).map_or(had == old_tree.get(*p), |n| n.as_ref() == had);
            match ours && had != new_tree.get(*p) && index_kept.iter().any(|k| k == p) {
                true => drop(notes.insert(p.to_string(), had.cloned())),
                false => drop(notes.remove(*p)),
            }
        }
    });
    // last: until then the note tells the next seogo that this one was stopped.
    // While it is not known what the commit holds, it stays and is looked at before a push
    let what = held::finish(root, &ours).map_err(|e| format!("commit {ours} was made, but not checked: {e}"))?;
    let held = (!what.is_empty()).then(|| held::advice(&ours, &what));
    Ok(Committed { head: git(root, &["rev-parse", "--short", &ours])?, index_kept, index_from_head, held })
}

/// Said when the index did not follow a commit of seogo.
pub(crate) fn behind(root: &Path, files: &[String]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let lock = git(root, &["rev-parse", "--git-path", "index.lock"]).unwrap_or_else(|_| ".git/index.lock".into());
    let why = match root.join(&lock).exists() {
        true => format!("Another git holds the index. The next `seogo sync` puts that right; if no git runs any more, delete {lock} first"),
        false => "Another git held the index, or someone staged it. The next `seogo sync` puts the first right".into(),
    };
    Some(format!("committed, but `git status` still shows as changed: {}. {why}", files.join(", ")))
}

/// The files whose entry in git's index did not follow a commit of seogo, with that
/// entry (None: there was none): `.seogo/local/index-behind.json`. Without the note
/// they look the same as what a person did (`git rm --cached` of a new file).
type Behind = std::collections::BTreeMap<String, Option<Entry>>;

/// Read the note, change it, and write it when it is another one then.
fn note_behind(root: &Path, change: impl FnOnce(&mut Behind)) -> Result<(), String> {
    let old = read_behind(root)?;
    let mut new = old.clone();
    change(&mut new);
    if new == old {
        return Ok(());
    }
    let file = txn::local_folder(root, &[], true)?.join(BEHIND);
    if new.is_empty() {
        return std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", util::display_path(&file)));
    }
    util::replace_file(&file, serde_json::to_string(&new).map_err(|e| e.to_string())?.as_bytes())
}

const BEHIND: &str = "index-behind.json";

fn read_behind(root: &Path) -> Result<Behind, String> {
    let text = std::fs::read_to_string(txn::local_folder(root, &[], false)?.join(BEHIND)).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// Let the index follow the commits of seogo it could not follow at the time
/// ([`Committed::index_kept`]), where it still has what was there then and HEAD has
/// the file as it is. Such a file would look like a change of a person and stop a
/// sync. Only noted files: what a person takes out of the index stays out.
/// Gives the files that are still behind.
pub(crate) fn catch_up(root: &Path) -> Result<Vec<String>, String> {
    follow_now(root)?;
    let noted = read_behind(root)?;
    if noted.is_empty() {
        return Ok(Vec::new());
    }
    let all: Vec<&str> = noted.keys().map(String::as_str).collect();
    let (now, head) = (index_blobs(root, &all, &[])?, tree_blobs(root, "HEAD", &all)?);
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    // the others were put right, or staged, by a person
    let ours: Vec<&str> = all.into_iter().filter(|p| now.get(*p) == noted[*p].as_ref() && now.get(*p) != head.get(*p)).collect();
    let mut paths: Vec<&str> = Vec::new();
    for p in &ours {
        let disk = expected_blobs(root, &prefix, &[(p.to_string(), std::fs::read(root.join(p)).ok())])?;
        if head.get(*p).map(|(_, b)| b) == disk[*p].as_ref() {
            paths.push(p);
        }
    }
    let kept = match paths.is_empty() {
        true => Vec::new(),
        false => reset_index_locked(root, &txn::local_folder(root, &[], true)?, &paths, |p, now| now == noted[p].as_ref())?,
    };
    note_behind(root, |n| n.retain(|p, _| ours.contains(&p.as_str()) && (kept.contains(p) || !paths.contains(&p.as_str()))))?;
    Ok(kept)
}

/// Commits the folder was put at while git's index was in use ([`crate::swap`]):
/// {from, to, paths}, with paths of the repository.
const FOLLOWS: &str = "index-follows.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct Follows {
    from: String,
    to: String,
    paths: Vec<String>,
}

fn read_follows(root: &Path) -> Result<Vec<Follows>, String> {
    let text = std::fs::read_to_string(txn::local_folder(root, &[], false)?.join(FOLLOWS)).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

/// The index could not go along from one commit to the other: note it for [`follow_now`].
pub(crate) fn follows_later(root: &Path, from: &str, to: &str, paths: &[String]) -> Result<(), String> {
    let mut all = read_follows(root)?;
    match all.last_mut() {
        Some(f) if f.to == to => {}
        // it did not follow the one before either
        Some(f) if f.to == from => {
            f.to = to.into();
            f.paths.extend(paths.iter().cloned());
            f.paths.sort();
            f.paths.dedup();
        }
        _ => all.push(Follows { from: from.into(), to: to.into(), paths: paths.to_vec() }),
    }
    write_follows(root, &all)
}

fn write_follows(root: &Path, all: &[Follows]) -> Result<(), String> {
    let file = txn::local_folder(root, &[], true)?.join(FOLLOWS);
    if all.is_empty() {
        return std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", util::display_path(&file)));
    }
    util::replace_file(&file, serde_json::to_string(all).map_err(|e| e.to_string())?.as_bytes())
}

/// Else a file that came looks like a change of a person that takes it back.
fn follow_now(root: &Path) -> Result<(), String> {
    let mut all = read_follows(root)?;
    if all.is_empty() {
        return Ok(());
    }
    // in their order: an entry is of the first, or of one after it
    while let Some(f) = all.first() {
        if !index_follows(root, &f.from, &f.to, &f.paths).unwrap_or(true) {
            break;
        }
        all.remove(0);
    }
    write_follows(root, &all)
}

/// How seogo's index for a commit is made.
#[derive(PartialEq)]
enum IndexFrom {
    /// As a copy of the person's, for the size and time git noted there for each
    /// file: `git commit` reads every file of the repository whose entry has none,
    /// which takes minutes on a busy hard disk.
    Copy,
    /// From HEAD alone: slow, and always right.
    Head,
}

/// Fill seogo's index for a commit with `head`. Whatever else a copied index has
/// (staged content, conflicts) becomes as in `head`.
fn fill_own_index(root: &Path, prefix: &str, head: &str, paths: &[&str], index: &OwnIndex, env: &[(&str, &Path)], from: IndexFrom) -> Result<(), Fail> {
    if from == IndexFrom::Head {
        return git_env(root, &["read-tree", head], env).map(|_| ());
    }
    // a sparse index has one entry for a whole folder; the entries below need each file
    let full = ["-c", "index.sparse=false"];
    let real = root.join(git(root, &["rev-parse", "--git-path", "index"])?);
    txn::fault::run("commit_index_copy");
    std::fs::copy(&real, &index.0).map_err(|e| format!("{}: {e}", util::display_path(&real)))?;
    git_env(root, &[&full[..], &["read-tree", "--reset", head]].concat(), env)?;
    // the files to commit get new entries, without a time and without marks
    // (skip-worktree, assume-unchanged): `git add` has to read them. An entry
    // is replaced and not removed: it has the mode, which Windows files do not
    let own = tree_blobs(root, head, paths)?;
    let mut entries: Vec<u8> = own.iter().flat_map(|(p, (mode, blob))| format!("{mode} {blob}\t{prefix}{p}\0").into_bytes()).collect();
    // so do empty files: `git add -N` makes an entry for an empty file that is
    // marked as not there, and `read-tree` keeps the mark where HEAD has an
    // empty file as well. The commit would delete it. (Bytes: a name need not be UTF-8)
    let empty = git_input(root, &["hash-object", "--stdin"], &[], Some(b""))?;
    let empty = empty.trim_ascii();
    let all = git_run(root, &["ls-files", "-s", "-z", "--full-name", "--", ":/"], env)?;
    for e in all.split_inclusive(|b| *b == 0) {
        // "<mode> <blob> <stage>\t<path>"
        if e.split(|b| *b == b' ').nth(1) == Some(empty) {
            entries.extend(e);
        }
    }
    git_input(root, &[&full[..], &["update-index", "-z", "--index-info"]].concat(), env, Some(&entries)).map(|_| ())
}

/// After `git commit`: find seogo's own commit among the commits made since
/// `old_head` (on the first-parent line of HEAD) by its `tree`, and return
/// its id if it was built on `old_head`. Other commits are never taken off
/// the branch:
/// - seogo's commit on `old_head`, others on top of it: success.
/// - seogo's commit on another commit (one landed just before it, so it
///   would undo that one) and still the branch tip: the branch is put back
///   to that commit (compare-and-swap on the tip) and nothing is committed.
/// - the same, with more commits already on top of seogo's: the branch is
///   left as it is and the error says what to check.
fn settle_own_commit(root: &Path, old_head: &str, tree: &str) -> Result<String, String> {
    let range = format!("{old_head}..HEAD");
    let log = git(root, &["log", "--first-parent", "--format=%H %T %P", "-n", "1000", &range])?;
    // newest first: (commit, tree, first parent)
    let commits: Vec<(&str, &str, &str)> = log
        .lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((f.next()?, f.next()?, f.next().unwrap_or("")))
        })
        .collect();
    // the oldest commit with that tree: a later empty commit on top of it has the same tree
    let found = commits.iter().rev().find(|(_, t, _)| *t == tree).copied().or_else(|| {
        // a hook changed what was committed: still ours if it is the only new commit, on old_head
        (commits.len() == 1 && commits[0].2 == old_head).then_some(commits[0])
    });
    let Some((ours, _, parent)) = found else {
        return Err(format!("seogo's commit was made but cannot be found on the branch since {old_head}; the branch was left as it is: check `git log`"));
    };
    if parent == old_head {
        return Ok(ours.to_string());
    }
    if commits[0].0 == ours {
        // built on another commit that landed first: it would undo that
        // one. Put the branch back, only if it still points at seogo's commit.
        git(root, &["update-ref", "-m", "seogo: undo a commit built on an older HEAD", "HEAD", parent, ours])
            .map_err(|e| format!("HEAD moved while the commit was built and seogo's commit {ours} could not be undone ({e}); check `git log`"))?;
        return Err("HEAD moved while the commit was built (another commit); nothing committed".into());
    }
    Err(format!(
        "HEAD moved while the commit was built: seogo's commit {ours} was made on {parent}, not on {old_head}, and may undo its changes; other commits are already on top, so the branch was left as it is. Check `git log` (`git revert {ours}` undoes seogo's commit)"
    ))
}

/// File names as they are: `*` and `[` in a name match no other file.
fn literal() -> (&'static str, &'static Path) {
    ("GIT_LITERAL_PATHSPECS", Path::new("1"))
}

/// Which of these paths cannot get an entry in an index (its entries under them
/// are `now`) without git dropping others that a person staged: something is
/// staged below the path as if it were a folder, or a file is staged where one of
/// its folders would be. Entries of `paths` that `follow` HEAD as well are no
/// such others: HEAD has the one or the other, so they go in the same step.
fn taken<'a>(
    root: &Path,
    paths: &[&'a str],
    now: &std::collections::HashMap<String, Entry>,
    env: &[(&str, &Path)],
    follow: impl Fn(&str) -> bool,
) -> Result<std::collections::HashSet<&'a str>, Fail> {
    let going: std::collections::HashSet<&str> = paths.iter().copied().filter(|p| follow(p)).collect();
    let folders = |p: &'a str| p.match_indices('/').map(move |(i, _)| &p[..i]);
    let below: std::collections::HashSet<&str> =
        now.keys().filter(|k| !going.contains(k.as_str())).flat_map(|k| k.match_indices('/').map(|(i, _)| &k[..i])).collect();
    // (a name with a line end would be two questions)
    let ask: std::collections::BTreeSet<&str> = paths.iter().flat_map(|p| folders(p)).filter(|f| !f.contains('\n')).collect();
    let mut files = std::collections::HashSet::new();
    if !ask.is_empty() {
        let input: String = ask.iter().map(|f| format!(":./{f}\n")).collect();
        let raw = git_input(root, &["cat-file", "--batch-check"], env, Some(input.as_bytes()))?;
        // a folder is no entry of an index: "missing"
        let answers = String::from_utf8_lossy(&raw);
        files.extend(ask.into_iter().zip(answers.lines()).filter(|(f, a)| !a.ends_with(" missing") && !going.contains(f)).map(|(f, _)| f));
    }
    Ok(paths.iter().copied().filter(|p| below.contains(p) || folders(p).any(|f| files.contains(f))).collect())
}

/// Let the real index follow HEAD (`git reset -- <path>`) for the paths
/// `nobody_changed` accepts, and return the others. The check and the reset
/// run on a copy of the index while seogo holds git's own `index.lock`, and
/// the copy then replaces the index, so a `git add` cannot slip in between
/// (it waits for or fails on the lock). If the lock is held by someone else
/// for long, every path is kept as it is.
fn reset_index_locked(root: &Path, local: &Path, paths: &[&str], nobody_changed: impl Fn(&str, Option<&Entry>) -> bool) -> Result<Vec<String>, String> {
    let real = root.join(git(root, &["rev-parse", "--git-path", "index"])?);
    let mut lock_name = real.clone().into_os_string();
    lock_name.push(".lock");
    let lock_path = std::path::PathBuf::from(lock_name);
    let start = std::time::Instant::now();
    let mut lock = loop {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(f) => break f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && start.elapsed() < std::time::Duration::from_secs(5) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(_) => return Ok(paths.iter().map(|p| p.to_string()).collect()),
        }
    };
    let own = OwnIndex::new(local);
    let copy = own.0.clone();
    let env = [("GIT_INDEX_FILE", copy.as_path()), literal()];
    // (kept paths, whether the copy was written to the lock file)
    let result = (|| -> Result<(Vec<String>, bool), Fail> {
        match std::fs::copy(&real, &copy) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", util::display_path(&real)).into()),
        }
        txn::fault::run("index_locked");
        let now = index_blobs(root, paths, &env)?;
        let taken = taken(root, paths, &now, &env, |p| nobody_changed(p, now.get(p)))?;
        let (reset, kept): (Vec<&str>, Vec<&str>) = paths.iter().partition(|p| !taken.contains(**p) && nobody_changed(p, now.get(**p)));
        let kept = kept.into_iter().map(String::from).collect();
        if reset.is_empty() {
            return Ok((kept, false));
        }
        for b in batches(&reset) {
            git_env(root, &[&["reset", "-q", "--"], b.as_slice()].concat(), &env)?;
        }
        use std::io::Write as _;
        let data = std::fs::read(&copy).map_err(|e| format!("{}: {e}", util::display_path(&copy)))?;
        lock.write_all(&data).and_then(|_| lock.sync_all()).map_err(|e| format!("{}: {e}", util::display_path(&lock_path)))?;
        Ok((kept, true))
    })();
    drop(lock);
    own.done(&result);
    // the lock file becomes the index (as git itself does); otherwise it goes.
    // On Windows another program reading the index can make the rename fail
    // for a moment, so it is retried (git does too). If it still fails, the
    // commit stands and the index is left as it was: every path is kept.
    let done = match result {
        Ok((kept, true)) => {
            let mut tries = 0;
            loop {
                let r = if txn::fault::hit("index_rename") { Err(std::io::Error::other("injected failure")) } else { std::fs::rename(&lock_path, &real) };
                match r {
                    Ok(()) => break Ok(kept),
                    Err(_) if tries < 20 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Err(_) => break Ok(paths.iter().map(|p| p.to_string()).collect()),
                }
            }
        }
        other => other.map(|(kept, _)| kept),
    };
    if std::fs::symlink_metadata(&lock_path).is_ok() {
        let _ = std::fs::remove_file(&lock_path);
    }
    Ok(done?)
}

/// Let the real index follow a commit whose seogo was stopped before it did
/// that: the entries of `paths` (repository paths) that still are what they
/// were in `from`, the HEAD before `commit`. Anything else was staged by a
/// person and stays. The paths can be anywhere in the repository. False =
/// git's index was in use.
pub(crate) fn index_follows(root: &Path, from: &str, commit: &str, paths: &[String]) -> Result<bool, String> {
    if paths.is_empty() {
        return Ok(true);
    }
    let top = std::path::PathBuf::from(git(root, &["rev-parse", "--show-toplevel"])?);
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let (old, new, head) = (tree_blobs(&top, from, &paths)?, tree_blobs(&top, commit, &paths)?, tree_blobs(&top, "HEAD", &paths)?);
    let index = index_blobs(&top, &paths, &[literal()])?;
    let mut behind: Vec<&str> =
        paths.into_iter().filter(|p| index.get(*p) == old.get(*p) && index.get(*p) != head.get(*p) && head.get(*p) == new.get(*p)).collect();
    let taken = taken(&top, &behind, &index, &[], |_| true)?;
    behind.retain(|p| !taken.contains(p));
    if behind.is_empty() {
        return Ok(true);
    }
    let local = txn::local_folder(root, &[], true)?;
    Ok(reset_index_locked(&top, &local, &behind, |p, now| now == old.get(p))?.is_empty())
}

/// Whether a staged index entry (that differs from HEAD) is exactly what
/// seogo wrote: for a deletion, no entry at all (`git add -A` of the
/// deletion); otherwise the expected blob with the mode HEAD has (100644
/// for a new file).
fn staged_as_written(index: Option<&Entry>, head: Option<&Entry>, want: Option<String>) -> bool {
    match (index, want) {
        (None, None) => true,
        (Some((mode, blob)), Some(want)) => *blob == want && Some(mode) == head.map(|(m, _)| m).or(Some(&"100644".to_string())),
        _ => false,
    }
}

/// Whether `[commit] paths` has this file. Private memory never is, whatever it says.
pub(crate) fn takes(cfg: &Config, path: &str) -> bool {
    if crate::private::has(cfg, path) {
        return false;
    }
    let globs = &cfg.commit.paths;
    globs.is_empty() || globs.iter().filter_map(|p| util::glob_regex(p).ok()).any(|g| g.is_match(path))
}

/// Whether a file that seogo wrote belongs into its commits: `[commit] paths`
/// has it, or it is the config or `.gitignore`. Of those seogo writes only who the
/// keeper is ([`crate::keeper`]) and the rules for private memory
/// ([`crate::private::rules_in_place`]), and left out they would stop every sync.
fn commits(ws: &Workspace, cfg: &Config, path: &str) -> bool {
    takes(cfg, path)
        || path == ".gitignore"
        || crate::moves::is_file(path)
        || ws.config_path.strip_prefix(&ws.root).is_ok_and(|r| r.to_string_lossy().replace('\\', "/") == path)
}

fn commit_state_path(root: &Path) -> std::path::PathBuf {
    txn::local_dir(root).join("commit-state.json")
}

/// A note when the export folder `dir` is committed although `[commit] paths`
/// does not list it. None when it is listed, or git ignores it.
pub(crate) fn export_auto_included(root: &Path, cfg: &Config, dir: &str) -> Option<String> {
    let globs: Vec<regex::Regex> = cfg.commit.paths.iter().filter_map(|p| util::glob_regex(p).ok()).collect();
    let listed = globs.is_empty() || globs.iter().any(|g| g.is_match(&format!("{dir}/x/x.md")));
    (!listed && !export_ignored(root, dir)).then(|| {
        format!(
            "{dir}/ is committed although [commit] paths does not list it: it holds the memory entries; to keep them out of git, ignore /{dir}/ in .gitignore"
        )
    })
}

/// Whether git ignores new entry files in the export folder `dir`.
pub(crate) fn export_ignored(root: &Path, dir: &str) -> bool {
    git(root, &["check-ignore", "-q", "--no-index", &format!("{dir}/x/x.md")]).is_ok()
}

/// The entry files of a store whose own file is not committed.
#[derive(Default)]
struct MemoryFiles {
    /// Files to commit, with the content that was checked.
    files: Vec<(String, Option<Vec<u8>>)>,
    skipped: Vec<Value>,
    report: Option<Value>,
}

/// Export the memory store ([`crate::memory::export`]) and list the files
/// git does not have yet. A file is committed when it says exactly what the
/// store says, whoever wrote it: also one a crash left uncommitted.
fn export_memory(ws: &Workspace, cfg: &Config, dry_run: bool) -> Result<MemoryFiles, String> {
    let mut out = MemoryFiles::default();
    let Some(dir) = cfg.memory.as_ref().and_then(|m| m.export_dir()) else { return Ok(out) };
    // during a rebase the files belong to git
    if git_busy(&ws.root)?.is_some() || git(&ws.root, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        out.report = Some(json!({"note": "not exported: a merge or rebase is in progress, or no branch is checked out"}));
        return Ok(out);
    }
    let Some(svc) = ws.memory()? else { return Ok(out) };
    let Some(r) = svc.backend.export(dry_run)? else { return Ok(out) };
    let mut report = r.to_json();
    report["dir"] = json!(dir);
    if export_ignored(&ws.root, &dir) {
        report["ignored"] = json!(format!("git ignores {dir}/, so memory is not committed; change the ignore rule"));
    }
    // `[commit] paths` does not hold memory back; an ignore rule does
    if let Some(note) = export_auto_included(&ws.root, cfg, &dir) {
        report["auto_included"] = json!(note);
    }
    let mut changed: std::collections::BTreeSet<String> = git_changed(&ws.root, std::slice::from_ref(&dir))?.into_iter().collect();
    if dry_run {
        let written: Vec<String> = r.written.iter().map(|f| format!("{dir}/{f}")).collect();
        // git status leaves ignored files out by itself; these are not written
        // yet (git answers with an error when it ignores none)
        let ignored = git_input(&ws.root, &["check-ignore", "-z", "--stdin"], &[], Some(written.join("\0").as_bytes())).unwrap_or_default();
        let ignored = String::from_utf8_lossy(&ignored);
        let ignored: std::collections::HashSet<&str> = ignored.split('\0').collect();
        changed.extend(written.iter().filter(|f| !ignored.contains(f.as_str())).cloned());
    }
    for path in changed {
        let Some(want) = path.strip_prefix(&format!("{dir}/")).and_then(|f| r.current.get(f)) else { continue };
        let data = std::fs::read(ws.root.join(&path)).ok();
        let says = data.as_deref().and_then(crate::memory::export::Exported::digest_of);
        if dry_run || says.as_ref() == Some(want) {
            out.files.push((path, data));
        } else {
            out.skipped.push(json!({"path": path, "why": "changed by someone else after seogo wrote it"}));
        }
    }
    // HEAD can have the content already while git's index has something else:
    // `git status` names the file, but there is nothing to commit
    let paths: Vec<&str> = out.files.iter().map(|(p, _)| p.as_str()).collect();
    let (index, head) = (index_blobs(&ws.root, &paths, &[])?, tree_blobs(&ws.root, "HEAD", &paths).unwrap_or_default());
    let mut files = Vec::new();
    for (p, data) in std::mem::take(&mut out.files) {
        // in a dry run the new content is not written yet
        let later = dry_run && p.strip_prefix(&format!("{dir}/")).is_some_and(|f| r.written.iter().any(|w| w == f));
        let same = !later
            && match head.get(&p) {
                Some((_, blob)) if index.get(&p) != head.get(&p) => expected_blob(&ws.root, &p, data.as_deref())?.as_ref() == Some(blob),
                _ => false,
            };
        if !same {
            files.push((p, data));
        }
    }
    out.files = files;
    out.report = Some(report);
    Ok(out)
}

/// Files the last `seogo commit` left out because someone changed them:
/// path -> {why, first, last} (RFC 3339 times it was first and last left out).
pub fn commit_skipped(root: &Path) -> Map<String, Value> {
    std::fs::read_to_string(commit_state_path(root))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["skipped"].as_object().cloned())
        .unwrap_or_default()
}

/// Whether a commit here saw entries of the audit log.
pub(crate) fn saw_writes(root: &Path) -> Result<bool, String> {
    let path = commit_state_path(root);
    let failed = |e: String| format!("{}: {e}", util::display_path(&path));
    let state: Value = match std::fs::read(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r.map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())).map_err(failed)?,
    };
    let some = |k: &str| state[k].as_object().is_some_and(|o| !o.is_empty());
    Ok(state["last_id"].is_string() || state["last_line"].as_u64().is_some_and(|n| n > 0) || some("pending") || some("skipped"))
}

/// Most entries of [`Noted::starts`]: the first and the newest are kept.
const MAX_STARTS: usize = 1000;

/// A file seogo wrote since the last commit, by the audit log.
struct Noted {
    /// The content before each write of seogo since the last change of someone
    /// else. If HEAD has one of them, everything since then is seogo's: what
    /// was in the file before is committed (or gone). One with CRLF is there a
    /// second time, as [`crate::git::LF`].
    starts: Vec<Option<String>>,
    /// The content seogo last wrote.
    after: Option<String>,
    /// Someone changed it between two seogo writes.
    gap: bool,
    /// When seogo first wrote it.
    first: Option<String>,
}

/// The audit log since the last `seogo commit`.
struct SinceCommit {
    /// What that commit remembered.
    state: Value,
    /// Hash of the first line and number of entries of the whole log.
    first_sha: String,
    entries: usize,
    last_id: Option<String>,
    /// The entries since then, without writes that were rolled back.
    new: Vec<Value>,
    files: std::collections::BTreeMap<String, Noted>,
    /// The last write of the list of registered files, of the whole log, left one there.
    registry: bool,
    notes: Vec<String>,
}

fn since_commit(ws: &Workspace, cfg: &Config) -> Result<SinceCommit, String> {
    // state from before the .seogo/local split is read once
    let state: Value = std::fs::read_to_string(commit_state_path(&ws.root))
        .or_else(|_| std::fs::read_to_string(ws.root.join(".seogo/commit-state.json")))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(json!({}));
    let text = crate::audit::text(&ws.root.join(&cfg.write.audit_log))?;
    let mut entries: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let first_sha = text.lines().next().map(|l| txn::sha256(l.as_bytes())).unwrap_or_default();
    let list = cfg.resources.as_ref().map(|r| r.registry.as_str());
    let back: std::collections::HashSet<&str> = entries.iter().filter(|e| e["rolled_back"] == true).filter_map(|e| e["txn"].as_str()).collect();
    let stayed = |e: &&Value| e["rolled_back"] != true && !e["txn"].as_str().is_some_and(|t| back.contains(t));
    let mut written = entries.iter().rev().filter(stayed).flat_map(|e| e["files"].as_array().into_iter().flatten());
    let registry = list.is_some_and(|l| written.find(|f| f["path"] == l).is_some_and(|f| f["after"].is_string()));
    let mut notes = Vec::new();
    let start = if let Some(id) = state["last_id"].as_str() {
        match entries.iter().position(|e| e["id"].as_str() == Some(id)) {
            Some(i) => i + 1,
            None => {
                notes.push("the audit log no longer has the last entry seen; reading it from the start".to_string());
                0
            }
        }
    } else if let Some(n) = state["last_line"].as_u64() {
        // older state: a line count
        if n as usize > entries.len() || state["first_line"].as_str().is_some_and(|f| f != first_sha) {
            notes.push("the audit log was replaced or rotated; reading it from the start".to_string());
            0
        } else {
            n as usize
        }
    } else {
        0
    };
    let (count, last_id) = (entries.len(), entries.last().and_then(|e| e["id"].as_str()).map(String::from));
    let mut new = entries.split_off(start.min(count));
    let rolled_back: std::collections::HashSet<String> =
        new.iter().filter(|e| e["rolled_back"] == true).filter_map(|e| e["txn"].as_str().map(String::from)).collect();
    // files a sync pulled are no writes of seogo
    new.retain(|e| e["rolled_back"] != true && e["pulled"].is_null() && !e["txn"].as_str().is_some_and(|t| rolled_back.contains(t)));
    // nor is private memory anything for a commit: no file, no line in its message
    let private = crate::private::owners(cfg);
    new.retain(|e| !e["targets"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|t| crate::private::is_owner(&private, t)));
    let text_of = |v: &Value| v.as_str().map(String::from);
    let mut files = std::collections::BTreeMap::new();
    for (path, v) in state["pending"].as_object().into_iter().flatten() {
        let first = text_of(&state["skipped"][path]["first"]);
        let gap = v["gap"] == true;
        let starts = match v["starts"].as_array() {
            Some(a) => a.iter().map(text_of).collect(),
            // from an older version: `before` is from before the change of someone else
            None if gap => Vec::new(),
            None => vec![text_of(&v["before"])],
        };
        files.insert(path.clone(), Noted { starts, after: text_of(&v["after"]), gap, first });
    }
    for e in &new {
        for f in e["files"].as_array().into_iter().flatten() {
            let (before, after) = (text_of(&f["before"]), text_of(&f["after"]));
            let lf = f["before_lf"].as_str().map(|h| Some(format!("{}{h}", crate::git::LF)));
            match files.entry(value_str(&f["path"])) {
                std::collections::btree_map::Entry::Occupied(mut x) => {
                    let x: &mut Noted = x.get_mut();
                    // the next write must start from what the last one left
                    if x.after != before {
                        x.gap = true;
                        x.starts.clear();
                    }
                    for h in std::iter::once(before).chain(lf) {
                        if !x.starts.contains(&h) {
                            x.starts.push(h);
                        }
                    }
                    // the first (maybe in two forms) is what HEAD has when nobody else
                    // wrote the file; without one of the others a page can only be left out
                    while x.starts.len() > MAX_STARTS {
                        x.starts.remove(2);
                    }
                    x.after = after;
                }
                std::collections::btree_map::Entry::Vacant(x) => {
                    let starts = std::iter::once(before).chain(lf).collect();
                    x.insert(Noted { starts, after, gap: false, first: text_of(&e["time"]) });
                }
            }
        }
    }
    files.retain(|p, _| !crate::private::has(cfg, p));
    Ok(SinceCommit { state, first_sha, entries: count, last_id, new, files, registry, notes })
}

/// See [`uncommitted`].
pub(crate) struct Uncommitted {
    /// Path -> when seogo first wrote it since the last commit (RFC 3339;
    /// None = not known).
    pub files: std::collections::BTreeMap<String, Option<String>>,
    /// Changed as well, but they stay out of git: they wait for no commit.
    pub kept_out: Vec<String>,
    /// Why there may be more files than that.
    pub note: Option<String>,
}

/// Files changed by seogo that are not committed yet. Changes nothing and
/// takes no lock.
pub(crate) fn uncommitted(ws: &Workspace) -> Result<Uncommitted, String> {
    let cfg = ws.config()?;
    let since = since_commit(ws, &cfg)?;
    let log = &cfg.write.audit_log;
    let note = if !ws.root.join(log).is_file() {
        Some(format!("there is no audit log ({log}) on this computer, so changes seogo made before are not counted; `git status` shows every change"))
    } else if !since.notes.is_empty() {
        Some(format!(
            "the audit log ({log}) was replaced since the last `seogo commit`, so changes seogo made before may not be counted; `git status` shows every change"
        ))
    } else {
        None
    };
    let noted = since.files;
    let candidates: Vec<String> = noted.keys().filter(|p| commits(ws, &cfg, p)).cloned().collect();
    let mut changed = git_changed(&ws.root, &candidates)?;
    let kept_out = if changed.is_empty() { Default::default() } else { crate::ingit::kept_out(ws)? };
    let mut kept: Vec<String> = changed.iter().filter(|p| kept_out.contains(*p)).cloned().collect();
    if !kept.is_empty() {
        let paths: Vec<&str> = kept.iter().map(String::as_str).collect();
        let (index, head) = (index_blobs(&ws.root, &paths, &[])?, tree_blobs(&ws.root, "HEAD", &paths).unwrap_or_default());
        kept.retain(|p| !index.contains_key(p) && !head.contains_key(p));
        changed.retain(|p| !kept.contains(p));
    }
    let mut out: std::collections::BTreeMap<String, Option<String>> =
        noted.into_iter().filter(|(p, _)| changed.contains(p)).map(|(p, n)| (p, n.first)).collect();
    // entries of a sqlite store, by the time in the entry itself
    let memory = export_memory(ws, &cfg, true)?.files;
    if !memory.is_empty() {
        let all = ws.memory()?.map(|s| s.backend.all()).transpose()?.unwrap_or_default();
        let at: std::collections::HashMap<&str, &str> = all.iter().map(|m| (m.id.as_str(), m.updated.as_str())).collect();
        out.extend(memory.into_iter().map(|(p, _)| {
            let id = p.rsplit('/').next().and_then(|f| f.strip_suffix(".md")).unwrap_or_default();
            let when = at.get(id).filter(|t| !t.is_empty()).map(|t| t.to_string());
            (p, when)
        }));
    }
    Ok(Uncommitted { files: out, kept_out: kept, note })
}

/// Which files of the audit log a commit takes.
struct Chosen {
    /// With the content that was checked.
    include: Vec<(String, Option<Vec<u8>>)>,
    skipped: Vec<Value>,
    /// Skipped files that are looked at again by the next commit.
    pending: Map<String, Value>,
}

/// Of the files seogo wrote (`latest`), those that git has as changed, that
/// still say what seogo wrote, and that hold nothing of someone else.
fn choose(ws: &Workspace, cfg: &Config, in_git: bool, latest: &std::collections::BTreeMap<String, Noted>) -> Result<Chosen, String> {
    let root = &*ws.root;
    let candidates: Vec<String> = latest.keys().filter(|p| commits(ws, cfg, p)).cloned().collect();
    let changed = if in_git { git_changed(root, &candidates)? } else { Default::default() };
    let mut include = Vec::new();
    let mut skipped = Vec::new();
    let mut pending = Map::new();
    let staged_before = if in_git && !candidates.is_empty() {
        let paths: Vec<&str> = candidates.iter().map(String::as_str).collect();
        Some((index_blobs(root, &paths, &[])?, tree_blobs(root, "HEAD", &paths).unwrap_or_default()))
    } else {
        None
    };
    let look = in_git && !changed.is_empty();
    let kept_out = if look { crate::ingit::kept_out(ws)? } else { Default::default() };
    // (a workspace that cannot be loaded holds up no commit: only what may be one waits)
    let named: std::collections::HashSet<String> = changed.iter().filter(|p| crate::files::private(p)).cloned().collect();
    let secret = if look && !named.is_empty() { crate::ingit::secret(ws).unwrap_or(named) } else { Default::default() };
    for (path, Noted { starts, after, gap, .. }) in latest {
        if !candidates.contains(path) {
            skipped.push(json!({"path": path, "why": NOT_IN_PATHS}));
            continue;
        }
        if in_git && !changed.contains(path) {
            // already committed, reverted, or ignored by git: nothing to do
            continue;
        }
        let in_index = |(index, head): &(_, _)| -> bool {
            let has = |m: &std::collections::HashMap<String, Entry>| m.contains_key(path);
            has(index) || has(head)
        };
        let hold = json!({"starts": starts, "before": starts.first(), "after": after, "gap": gap});
        // (before it is read: they stay in the list as long as no rule excludes them)
        let kept = if kept_out.contains(path) { Some(KEPT_OUT) } else { secret.contains(path).then_some(crate::ingit::SECRET) };
        if let Some(why) = kept.filter(|_| !staged_before.as_ref().is_some_and(in_index)) {
            skipped.push(json!({"path": path, "why": why}));
            pending.insert(path.clone(), hold);
            continue;
        }
        let data = match std::fs::read(root.join(path)) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{path}: {e}")),
        };
        let now = data.as_ref().map(|d| txn::sha256(d));
        let grown = || match (&data, staged_before.as_ref().and_then(|(_, head)| head.get(path))) {
            (Some(d), Some((_, blob))) => starts_with_head(root, path, starts, d, blob),
            _ => Ok(false),
        };
        let between = Some("changed by someone else between two seogo writes");
        let why = if *gap && !in_git {
            between
        } else if &now != after {
            if *gap { between } else { Some("changed by someone else after seogo wrote it") }
        } else if in_git && !matches_head(root, path, starts) && !grown()? {
            if *gap { between } else { Some("had uncommitted changes before seogo wrote it") }
        } else if let Some((index, head)) = &staged_before
            && index.get(path) != head.get(path)
            && !staged_as_written(index.get(path), head.get(path), expected_blob(root, path, data.as_deref())?)
        {
            Some("other content is staged for it in the index")
        } else {
            None
        };
        match why {
            Some(w) => {
                skipped.push(json!({"path": path, "why": w}));
                // keep trying while the difference is still uncommitted
                pending.insert(path.clone(), hold);
            }
            None => include.push((path.clone(), data)),
        }
    }
    Ok(Chosen { include, skipped, pending })
}

/// Commit the files seogo changed since the last `seogo commit`.
///
/// Candidates come from the audit log after the last entry the previous run
/// saw (remembered by entry id). A file is committed only if git reports it
/// as changed, it still has the content seogo wrote and it matched HEAD before
/// one of seogo's writes, with nothing but seogo's writes since (so a person's
/// uncommitted edits are never swept in, and committed ones do not count).
/// Skipped files are remembered and retried on later runs until they are
/// committed or someone commits or reverts them. The commit is built in a
/// temporary index: the real index is never touched on failure. Every
/// git command has a time limit; errors carry git's exit code and
/// stderr, and the last one is kept for `seogo doctor` ([`last_failure`]).
pub fn commit(ws: &Workspace, dry_run: bool) -> Result<Value, String> {
    commit_as(ws, dry_run, None)
}

/// [`commit`] of exactly what was shown ([`content_of`]); when that is something else by
/// now, nothing is committed. Files that were only registered are not in it: nobody
/// saw them here, and the next [`commit`] takes them.
pub(crate) fn commit_shown(ws: &Workspace, shown: &str) -> Result<Value, String> {
    commit_as(ws, false, Some(shown))
}

/// What [`commit_shown`] would take now. Changes nothing and takes no lock.
pub(crate) fn would_commit(ws: &Workspace, cfg: &Config) -> Result<Value, String> {
    commit_now(ws, cfg, true, Vec::new())
}

/// One name for the files of a report of [`would_commit`] and what they hold.
pub(crate) fn content_of(report: &Value) -> String {
    value_str(&report["content"])
}

fn commit_as(ws: &Workspace, dry_run: bool, shown: Option<&str>) -> Result<Value, String> {
    let cfg = ws.config()?;
    let changed = std::cell::Cell::new(false);
    let run = || -> Result<Value, String> {
        // first everything accepted is saved, then it is exported and committed
        let waiting = if dry_run { Default::default() } else { ws.save_waiting_writes()? };
        // not `txn::write_lock`: the files that are saved are committed also when others wait
        let _lock = crate::writer::hold(&ws.root, txn::command_wait()).map_err(|e| format!("{e}; nothing was written"))?;
        if let Some(shown) = shown {
            changed.set(content_of(&would_commit(ws, &cfg)?) != shown);
            if changed.get() {
                return Err("something was written since it was shown; nothing was committed".into());
            }
        }
        let mut report = commit_now(ws, &cfg, dry_run, waiting.notes)?;
        if report["ok"] == true && shown.is_none() {
            commit_registered(ws, &cfg, dry_run, &mut report);
        }
        if let Some(left) = waiting.left {
            if report["ok"] != false {
                report["error"] = left["error"].clone();
            }
            report["ok"] = json!(false);
            report["waiting_left"] = left;
        }
        Ok(report)
    };
    let r = run();
    // that is no commit that failed
    if changed.get() { r } else { noted(&ws.root, dry_run, r) }
}

/// Where the last commit that failed is noted, until one works.
fn failure_path(root: &Path) -> std::path::PathBuf {
    txn::local_dir(root).join("commit-failed.json")
}

/// The failure of the last `seogo commit`, also one that is part of a sync:
/// {error, first, last, count}, of the failures since one worked. None = it worked.
pub(crate) fn last_failure(root: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(failure_path(root)).ok()?).ok()
}

/// Note whether a commit failed: nobody may be there to see a nightly one.
fn noted(root: &Path, dry_run: bool, r: Result<Value, String>) -> Result<Value, String> {
    let error = match &r {
        _ if dry_run => return r,
        Ok(v) if v["ok"] == true => None,
        Ok(v) => Some(value_str(&v["error"])),
        Err(e) => Some(e.clone()),
    };
    if let Some(error) = error {
        let (before, now) = (last_failure(root).unwrap_or_default(), util::now_rfc3339());
        let first = before["first"].as_str().unwrap_or(&now);
        let note = json!({"error": error, "first": first, "last": now, "count": before["count"].as_u64().unwrap_or(0) + 1});
        // the failure itself is what is returned
        let _ = txn::local_folder(root, &[], true).and_then(|_| util::replace_file(&failure_path(root), note.to_string().as_bytes()));
    } else {
        let _ = std::fs::remove_file(failure_path(root));
    }
    r
}

/// [`commit`] for a caller that has the writer lock. `waiting` are notes about
/// accepted writes that are not in the files; saving those takes other locks
/// that come before this one.
pub(crate) fn commit_held(ws: &Workspace, cfg: &Config, dry_run: bool, waiting: Vec<String>) -> Result<Value, String> {
    noted(&ws.root, dry_run, commit_now(ws, cfg, dry_run, waiting))
}

/// What a write changed, for the message: the history keeps it, and hundreds of
/// ids say no more than their number (the audit log has them all).
fn some(targets: &[Value]) -> String {
    const NAMED: usize = 5;
    let first = targets.iter().take(NAMED).map(value_str).collect::<Vec<_>>().join(",");
    if targets.len() > NAMED { format!("{first} and {} more", targets.len() - NAMED) } else { first }
}

fn commit_now(ws: &Workspace, cfg: &Config, dry_run: bool, waiting: Vec<String>) -> Result<Value, String> {
    // a write a crash left half done is rolled back before anything is
    // committed; one that could not be rolled back needs a person
    let recovered = if dry_run { Vec::new() } else { txn::recover_locked(&ws.root, &cfg.write.audit_log, &protected_paths(ws, cfg))? };
    // a finished write whose folder is still there blocks nothing (also in a
    // dry run, which does not clean it up)
    let mut left = txn::leftover_status(&ws.root, &protected_paths(ws, cfg));
    left.retain(|(_, s)| *s != txn::Leftover::CleanupPending);
    if !left.is_empty() {
        let person = left.iter().any(|(_, s)| matches!(s, txn::Leftover::NeedsPerson(_)));
        let dirs = left.into_iter().map(|(d, _)| d).collect::<Vec<_>>().join(", ");
        let todo = if person {
            "Compare the backups with the current files (`seogo check` lists them), then delete the folder"
        } else {
            "The next write or `seogo commit` undoes it, once no other program has its files open"
        };
        return Ok(json!({
            "ok": false,
            "error": format!("an interrupted write is not finished ({dirs}); not committing. {todo}"),
            "recovered": recovered,
        }));
    }
    let in_git = git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    // a commit whose seogo was stopped: first, because git's index may still lack it
    if in_git && !dry_run && git_busy(&ws.root)?.is_none() {
        held::settle(&ws.root, None)?;
        follow_now(&ws.root)?;
    }
    let state_path = commit_state_path(&ws.root);
    let since = since_commit(ws, cfg)?;
    let (state, new, latest) = (&since.state, &since.new, &since.files);
    let mut notes: Vec<String> = recovered.iter().map(|r| format!("recovered an interrupted write: {r}")).collect();
    notes.extend(waiting);
    notes.extend(since.notes.iter().cloned());
    if in_git && let Some(fence) = crate::private::Fence::of(&ws.root, cfg) {
        notes.extend(crate::private::open_places(&ws.root, cfg));
        if !dry_run && let Err(e) = fence.close_all() {
            notes.push(format!("the folder of private memory cannot be kept out of git: {e}"));
        }
    }
    let mut summary: Vec<String> = new
        .iter()
        .map(|e| {
            format!(
                "- {} {} {} {} {}",
                e["time"].as_str().unwrap_or(""),
                e["actor"].as_str().unwrap_or(""),
                e["room"].as_str().unwrap_or(""),
                e["tool"].as_str().unwrap_or(""),
                e["targets"].as_array().map(Vec::as_slice).map(some).unwrap_or_default()
            )
        })
        .collect();
    let memory = if in_git { export_memory(ws, cfg, dry_run) } else { Ok(MemoryFiles::default()) };
    let memory = match memory {
        Ok(m) => m,
        // never a commit that silently leaves memory behind
        Err(e) => {
            let error = format!("the memory store could not be exported ({e}); nothing committed");
            return Ok(json!({"ok": false, "dry_run": dry_run, "error": error, "memory_export": {"error": e}}));
        }
    };
    if in_git && let Some(why) = crate::ingit::unsure(ws, cfg, since.registry)? {
        return Ok(json!({"ok": false, "dry_run": dry_run, "error": why}));
    }
    let Chosen { mut include, mut skipped, pending } = choose(ws, cfg, in_git, latest)?;
    let own = include.iter().map(|(p, _)| p).find(|p| !takes(cfg, p) && *p != ".gitignore").map(|p| {
        let why = if crate::moves::is_file(p) {
            "the other computers learn there which folders have another name".into()
        } else {
            format!("{} changed who keeps this workspace", crate::keeper::TOOL)
        };
        format!("{p} is committed although [commit] paths does not list it: {why}")
    });
    // the exported entry files: compared with the store, not the audit log
    skipped.extend(memory.skipped);
    if !memory.files.is_empty() {
        summary.push(format!("- memory: {} exported entry file(s)", memory.files.len()));
        include.extend(memory.files);
    }
    let day = util::today(cfg.settings.utc_offset_hours);
    let mut msg = format!("seogo: {day} changes ({} audit entries, {} files)\n\n{}\n", new.len(), include.len(), summary.join("\n"));
    if !cfg.commit.trailer.is_empty() {
        msg.push('\n');
        msg.push_str(&cfg.commit.trailer.join("\n"));
        msg.push('\n');
    }
    let include_paths: Vec<&String> = include.iter().map(|(p, _)| p).collect();
    let mut report = json!({"ok": true, "dry_run": dry_run, "files": include_paths, "skipped": skipped, "message": msg, "pushed": false});
    // the same reason for all of them: a few names and how many more
    let mut kept = 0;
    let shown: Vec<&Value> = skipped
        .iter()
        .filter(|s| {
            kept += usize::from(s["why"] == KEPT_OUT);
            s["why"] != KEPT_OUT || kept <= KEPT_OUT_NAMED
        })
        .collect();
    report["skipped"] = json!(shown);
    if kept > KEPT_OUT_NAMED {
        report["more_kept_out"] = json!(kept - KEPT_OUT_NAMED);
    }
    if !notes.is_empty() {
        report["notes"] = json!(notes);
    }
    if let Some(note) = own {
        report["auto_included"] = json!(note);
    }
    if let Some(m) = memory.report {
        report["memory_export"] = m;
    }
    if dry_run {
        let held: Vec<(&String, Option<String>)> = include.iter().map(|(p, d)| (p, d.as_ref().map(|d| txn::sha256(d)))).collect();
        report["content"] = json!(txn::sha256(json!(held).to_string().as_bytes()));
        return Ok(report);
    }
    // files left out because someone changed them, with when that was first
    // and last seen (`seogo doctor` shows them); a file leaves the list once
    // it is committed or its change is committed or reverted
    let now = util::now_rfc3339();
    let mut held = Map::new();
    for s in &skipped {
        let path = value_str(&s["path"]);
        if !pending.contains_key(&path) {
            continue;
        }
        let first = state["skipped"][&path]["first"].as_str().map(String::from).unwrap_or_else(|| now.clone());
        held.insert(path, json!({"why": s["why"], "first": first, "last": now}));
    }
    let save_state = |head: Option<&str>| -> Result<(), String> {
        // entries without an id (older logs) fall back to a line count
        let mut st = match &since.last_id {
            Some(id) => json!({"last_id": id, "pending": pending, "commit": head}),
            None => json!({"last_line": since.entries, "first_line": since.first_sha, "pending": pending, "commit": head}),
        };
        if !held.is_empty() {
            st["skipped"] = json!(held);
        }
        txn::local_folder(&ws.root, &[], true)?;
        util::replace_file(&state_path, st.to_string().as_bytes())?;
        let _ = std::fs::remove_file(ws.root.join(".seogo/commit-state.json"));
        Ok(())
    };
    if include.is_empty() {
        save_state(None)?;
        return Ok(report);
    }
    if let Err(e) = not_busy(&ws.root) {
        return Ok(json!({"ok": false, "error": e}));
    }
    if git(&ws.root, &["rev-parse", "--abbrev-ref", "HEAD"])? == "HEAD" {
        return Ok(json!({"ok": false, "error": "detached HEAD; not committing"}));
    }
    let done = commit_paths(&ws.root, &include, &msg)?;
    save_state(Some(&done.head))?;
    report["commit"] = json!(done.head);
    if let Some(why) = done.index_from_head {
        report["index_from_head"] = json!(why);
    }
    if !done.index_kept.is_empty() {
        report["index_kept"] = json!(done.index_kept);
    }
    if let Some(why) = done.held {
        report["ok"] = json!(false);
        report["error"] = json!(why);
    }
    Ok(report)
}

/// Most files and bytes of one commit of registered files: they are read into
/// memory, and git has [`crate::git::GIT_TIMEOUT`] for each step.
const REGISTERED: (usize, u64) = (500, 256 << 20);

/// After this time no other commit of registered files is begun: writes wait
/// for the lock. The next `seogo commit` goes on with those that are left.
const REGISTERED_FOR: std::time::Duration = std::time::Duration::from_secs(300);

/// Commit the registered files that belong in git and are not there
/// ([`crate::ingit::absent`]), in commits of their own: whatever is wrong with
/// one of them, what seogo wrote is committed. Only what somebody registered is
/// taken: a file that is another one by now is left to a person. `registered`
/// in the report has their number and the first names, not each of them.
fn commit_registered(ws: &Workspace, cfg: &Config, dry_run: bool, report: &mut Value) {
    if git(&ws.root, &["rev-parse", "--git-dir"]).is_err() {
        return;
    }
    match registered(ws, cfg, dry_run) {
        Ok(None) => {}
        Ok(Some((says, head))) => {
            if let Some(e) = says["error"].as_str() {
                report["ok"] = json!(false);
                report["error"] = json!(format!("registered files: {e}"));
            }
            if let Some(head) = head {
                report["commit"] = json!(head);
            }
            report["registered"] = says;
        }
        Err(e) => {
            report["ok"] = json!(false);
            report["error"] = json!(format!("registered files: {e}"));
        }
    }
}

/// See [`commit_registered`]: what is said about them, and the last commit.
fn registered(ws: &Workspace, cfg: &Config, dry_run: bool) -> Result<Option<(Value, Option<String>)>, String> {
    use crate::ingit::Absent;
    const NAMED: usize = 5;
    let root = &*ws.root;
    let files = crate::ingit::absent(ws, cfg)?;
    if files.is_empty() {
        return Ok(None);
    }
    let protected = protected_paths(ws, cfg);
    // by the reason: how many, and the first
    let mut skipped: std::collections::BTreeMap<String, (usize, String)> = Default::default();
    let mut skip = |why: String, f: &Absent| skipped.entry(why).or_insert_with(|| (0, f.path.clone())).0 += 1;
    let usable = |f: &Absent| -> Result<std::path::PathBuf, String> {
        if !takes(cfg, &f.path) {
            return Err(NOT_IN_PATHS.into());
        }
        if f.taken_out {
            return Err(TAKEN_OUT.into());
        }
        if crate::files::private(&f.path) {
            return Err(crate::ingit::SECRET.into());
        }
        let p = txn::safe_path(root, &f.path)?;
        match txn::protected(&f.path, &protected).or_else(|| crate::write::protected_on_disk(ws, &p, &protected)) {
            Some(_) => Err("in a protected path".into()),
            None if std::fs::metadata(&p).is_ok_and(|m| m.len() != f.bytes) => Err(OTHER_FILE.into()),
            None => Ok(p),
        }
    };
    let mut wanted = Vec::new();
    for f in files {
        match usable(&f) {
            Ok(p) => wanted.push((f, p)),
            Err(why) => skip(why, &f),
        }
    }
    let begun = std::time::Instant::now();
    let (mut done, mut commits, mut error): (Vec<&Absent>, Vec<String>, Option<String>) = (Vec::new(), Vec::new(), None);
    let mut left = wanted.as_slice();
    if dry_run {
        done.extend(wanted.iter().map(|(f, _)| f));
        left = &[];
    } else if !left.is_empty() {
        not_busy(root)?;
        if git(root, &["rev-parse", "--abbrev-ref", "HEAD"])? == "HEAD" {
            return Err("detached HEAD; not committing".into());
        }
    }
    while !left.is_empty() && error.is_none() && (commits.is_empty() || begun.elapsed() < REGISTERED_FOR) {
        let (mut now, mut data, mut bytes) = (Vec::new(), Vec::new(), 0);
        while let Some(((f, p), rest)) = left.split_first()
            && (data.is_empty() || (data.len() < REGISTERED.0 && bytes + f.bytes <= REGISTERED.1))
        {
            left = rest;
            match std::fs::read(p) {
                Ok(b) if txn::sha256(&b) == f.sha256 => {
                    bytes += f.bytes;
                    data.push((f.path.clone(), Some(b)));
                    now.push(f);
                }
                Ok(_) => skip(OTHER_FILE.into(), f),
                Err(e) => skip(format!("cannot be read ({})", e.kind()), f),
            }
        }
        if now.is_empty() {
            break;
        }
        let day = util::today(cfg.settings.utc_offset_hours);
        let names: Vec<Value> = now.iter().map(|f| json!(f.path)).collect();
        let mut msg = format!("seogo: {day} changes (0 audit entries, {} files)\n\n- registered files ({}): {}\n", now.len(), kinds(&now), some(&names));
        if !cfg.commit.trailer.is_empty() {
            msg.push_str(&format!("\n{}\n", cfg.commit.trailer.join("\n")));
        }
        match commit_paths(root, &data, &msg) {
            Ok(c) => {
                done.extend(now);
                commits.push(c.head);
                error = c.held;
            }
            Err(e) => error = Some(e),
        }
    }
    let first: Vec<&str> = done.iter().take(NAMED).map(|f| f.path.as_str()).collect();
    let size = util::size_text(done.iter().map(|f| f.bytes).sum());
    let mut says = json!({"files": done.len(), "kinds": kinds(&done), "size": size, "first": first});
    if !dry_run {
        says["commits"] = json!(commits);
    }
    if !left.is_empty() {
        says["left"] = json!(left.len());
        says["next"] = json!("the next `seogo commit` goes on with those that are left");
    }
    if !skipped.is_empty() {
        says["skipped"] = skipped.iter().map(|(why, (n, first))| json!({"why": why, "count": n, "first": first})).collect();
    }
    if let Some(e) = error {
        says["error"] = json!(e);
    }
    Ok(Some((says, commits.pop())))
}

/// Why a registered file is left out: seogo knows what somebody chose, not what became of it.
const TAKEN_OUT: &str = "somebody took it out of git's index; to keep it out after that is committed, archive its registration or list it in .gitignore";
const OTHER_FILE: &str = "it is not the file that was registered any more; a person adds it with `git add`, or takes it out of the list and registers it again";

/// "3 photo, 1 sketch"
fn kinds(files: &[&crate::ingit::Absent]) -> String {
    let mut n: std::collections::BTreeMap<&str, usize> = Default::default();
    files.iter().for_each(|f| *n.entry(&f.kind).or_default() += 1);
    n.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_a_few_and_counts_the_rest() {
        let ids: Vec<Value> = (1..=600).map(|i| json!(format!("r-{i}"))).collect();
        assert_eq!(some(&ids[..5]), "r-1,r-2,r-3,r-4,r-5");
        assert_eq!(some(&ids), "r-1,r-2,r-3,r-4,r-5 and 595 more");
        assert_eq!(some(&[]), "");
    }
}
