//! Running git, and what it says about files: status, blobs, the index and
//! trees. Every git command of seogo runs here, with a time limit, and the
//! person's settings do not change what is read. Making a commit is
//! [`crate::commit`].

use crate::child;
use crate::fail::Fail;
use crate::txn;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Longest a single git command may run. On a busy hard disk the steps of a
/// commit take minutes. Many run with the writer lock held, and other writes
/// are refused meanwhile, so it is not longer.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// The same for the commands that write a whole folder of files ([`crate::copy`]).
const FILES_TIMEOUT: Duration = Duration::from_secs(1800);

thread_local! {
    static UNTIL: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// What git said about [`is_place`], by folder and question.
type Places = HashMap<(PathBuf, String), String>;

thread_local! {
    static PLACES: RefCell<Option<Places>> = const { RefCell::new(None) };
}

/// Do `work`, during which git is asked only once on this thread where the repository and git's own
/// folder are. Those do not move meanwhile; branches, HEAD and files do, and are asked for each time.
pub(crate) fn places_once<T>(work: impl FnOnce() -> T) -> T {
    /// (also after a panic)
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            PLACES.set(None);
        }
    }
    if PLACES.with_borrow(Option::is_some) {
        return work();
    }
    PLACES.set(Some(Places::new()));
    let _end = End;
    work()
}

/// A question about where something is, not about what is there. (Where the hooks are is a setting.)
fn is_place(args: &[&str]) -> bool {
    match args {
        ["rev-parse", what] => ["--git-dir", "--git-common-dir", "--show-prefix", "--show-toplevel"].contains(what),
        ["rev-parse", "--git-path", path] => !path.starts_with("hooks"),
        _ => false,
    }
}

/// Do `work`, whose git commands on this thread may take `limit` together. One
/// that would take longer is stopped (an error). Only for work that reads.
pub(crate) fn within<T>(limit: Duration, work: impl FnOnce() -> T) -> T {
    let before = UNTIL.replace(Some(Instant::now() + limit));
    let r = work();
    UNTIL.set(before);
    r
}

fn timeout(args: &[&str]) -> Duration {
    let left = UNTIL.get().map(|t| t.saturating_duration_since(Instant::now()));
    left.map_or(longest(args), |l| l.min(longest(args)))
}

fn longest(args: &[&str]) -> Duration {
    // the command comes after the settings
    let mut args = args;
    while let ["-c", _, rest @ ..] = args {
        args = rest;
    }
    // tests of a debug build may give one command less: "<command> <seconds>"
    #[cfg(debug_assertions)]
    if let Some((command, secs)) = std::env::var("SEOGO_TEST_GIT_SECS").ok().as_deref().and_then(|s| s.rsplit_once(' '))
        && args.starts_with(&command.split(' ').collect::<Vec<_>>())
        && let Ok(secs) = secs.parse()
    {
        return Duration::from_secs(secs);
    }
    match args {
        ["rebase" | "worktree" | "checkout", ..] => FILES_TIMEOUT,
        _ => GIT_TIMEOUT,
    }
}

/// Run git in the workspace with a time limit. Errors carry the exit code and stderr.
pub(crate) fn git_run(root: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<Vec<u8>, Fail> {
    git_input(root, args, env, None)
}

/// One git command: its exit code and output, whatever the code is. In a stdio
/// server stdin and stdout are the MCP channel, and a child that inherits them
/// can hang on the pipe (Windows) or write into the protocol: git gets neither.
pub(crate) fn git_output(root: &Path, args: &[&str], env: &[(&str, &Path)], input: Option<&[u8]>, timeout: Duration) -> std::io::Result<child::CmdOutput> {
    let mut cmd = std::process::Command::new("git");
    // the person's git settings must not change what seogo reads or writes
    let set: &[&str] = match args.first() {
        // no signature check between the lines; text is UTF-8
        Some(&"log") => &["-c", "log.showSignature=false", "-c", "i18n.logOutputEncoding=UTF-8"],
        Some(&"commit") => &["-c", "i18n.commitEncoding=UTF-8"],
        _ => &[],
    };
    cmd.args(set).args(args).current_dir(root);
    // `git status` would lock the person's index to save what it found out about
    // the files; ended in the middle, it leaves the lock, and nobody can commit
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    for (k, v) in env {
        cmd.env(k, v);
    }
    child::run(cmd, timeout, input.map(<[u8]>::to_vec))
}

/// [`git_run`] with `input` on git's standard input.
pub(crate) fn git_input(root: &Path, args: &[&str], env: &[(&str, &Path)], input: Option<&[u8]>) -> Result<Vec<u8>, Fail> {
    let out = git_output(root, args, env, input, timeout(args)).map_err(|e| Fail::of_program(&format!("git {}", args.join(" ")), &e))?;
    if out.code != Some(0) {
        let code = out.code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
        return Err(format!("git {} failed (exit {code}): {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()).into());
    }
    Ok(out.stdout)
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, Fail> {
    git_env(root, args, &[])
}

pub(crate) fn git_env(root: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, Fail> {
    let key = (env.is_empty() && is_place(args)).then(|| (root.to_path_buf(), args.join(" ")));
    if let Some(known) = key.as_ref().and_then(|k| PLACES.with_borrow(|p| p.as_ref()?.get(k).cloned())) {
        return Ok(known);
    }
    let said = git_run(root, args, env).map(|b| String::from_utf8_lossy(&b).trim().to_string())?;
    if let Some(k) = key {
        PLACES.with_borrow_mut(|p| p.as_mut().map(|p| p.insert(k, said.clone())));
    }
    Ok(said)
}

/// The names a git command with `-z` prints. Unlike [`git`] this trims nothing:
/// a name can start with a space.
pub(crate) fn git_names(root: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    Ok(String::from_utf8_lossy(&git_run(root, args, &[])?).split('\0').filter(|s| !s.is_empty()).map(String::from).collect())
}

/// Whether content with one of these hashes (None = no file) is what HEAD has
/// for `path`. Both forms count: the blob as stored and the file as `git
/// checkout` writes it. They differ under `core.autocrlf=true` (the Git for
/// Windows default) or other filters: a file seogo wrote with LF and
/// committed stays LF on disk while checkout would give CRLF, and both mean
/// "unchanged since HEAD" to git. One with both kinds of line end is neither:
/// its hash with LF alone ([`LF`]) counts where git stores it like that.
pub(crate) fn matches_head(root: &Path, path: &str, contents: &[Option<String>]) -> bool {
    // `./`: relative to the workspace, also in a subfolder of the repository
    let spec = format!("HEAD:./{path}");
    let Ok(raw) = git_run(root, &["cat-file", "blob", &spec], &[]) else {
        return contents.contains(&None);
    };
    if contents.iter().all(Option::is_none) {
        return false;
    }
    let blob = txn::sha256(&raw);
    if contents.contains(&Some(blob.clone())) {
        return true;
    }
    if contents.contains(&Some(format!("{LF}{blob}"))) && stores_lf(root, path) {
        return true;
    }
    git_run(root, &["cat-file", "--filters", &spec], &[]).is_ok_and(|f| contents.contains(&Some(txn::sha256(&f))))
}

/// Before the hash of a content whose CRLFs were taken as LF.
pub(crate) const LF: &str = "lf:";

/// Whether git turns the CRLFs of this file into LF, by its settings and attributes.
fn stores_lf(root: &Path, path: &str) -> bool {
    let blob = |text: &[u8]| expected_blob(root, path, Some(text)).ok().flatten();
    let lf = blob(b"a\nb\n");
    lf.is_some() && blob(b"a\r\nb\n") == lf
}

/// The same for a file that has only become longer since HEAD (a log), whatever
/// its line ends are: whether the part of `now` that HEAD (`blob`) has is one of
/// `contents`, and git stores that part as the same blob. A file that git wrote
/// with CRLF and that got lines with LF after it has neither form of
/// [`matches_head`].
pub(crate) fn starts_with_head(root: &Path, path: &str, contents: &[Option<String>], now: &[u8], blob: &str) -> Result<bool, String> {
    let lines = git_run(root, &["cat-file", "blob", blob], &[])?.iter().filter(|b| **b == b'\n').count();
    let part: Vec<u8> = now.split_inclusive(|b| *b == b'\n').take(lines).flatten().copied().collect();
    Ok(contents.contains(&Some(txn::sha256(&part))) && expected_blob(root, path, Some(&part))?.as_deref() == Some(blob))
}

/// Paths (workspace-relative) that `git status` reports as changed or untracked.
pub(crate) fn git_changed(root: &Path, paths: &[String]) -> Result<std::collections::HashSet<String>, String> {
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let mut out = std::collections::HashSet::new();
    for batch in batches(&paths.iter().map(String::as_str).collect::<Vec<_>>()) {
        let mut args = vec!["status", "--porcelain=v1", "-z", "--untracked-files=all", "--"];
        args.extend(batch);
        out.extend(status_paths(root, &args)?);
    }
    Ok(out)
}

/// Tracked files of the workspace that `git status` names: (changed, the same).
/// The same: only the line ends in the folder are others than `git checkout`
/// writes, so there is nothing to commit. git compares the size first and calls
/// such a file changed until its index was told ([`note_same`]).
pub(crate) fn changed_and_same(root: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let mut named: Vec<String> = status_paths(root, &["status", "--porcelain=v1", "-z", "--untracked-files=no", "--", "."])?.into_iter().collect();
    named.sort();
    if named.is_empty() {
        return Ok(Default::default());
    }
    // `git diff` compares the contents (with the setting that is the default)
    let diff = ["-c", "diff.autoRefreshIndex=true", "diff", "--name-only", "--no-renames", "--no-ext-diff", "--relative", "-z"];
    let mut other: std::collections::HashSet<String> = git_names(root, &[&diff[..], &["--", "."]].concat())?.into_iter().collect();
    other.extend(git_names(root, &[&diff[..], &["--cached", "--", "."]].concat())?);
    Ok(named.into_iter().partition(|p| other.contains(p)))
}

/// Tell git's index that these files ([`changed_and_same`]) are as it has them.
/// No content is staged.
pub(crate) fn note_same(root: &Path, same: &[String]) -> Result<(), Fail> {
    if same.is_empty() {
        return Ok(());
    }
    // (safecrlf=true refuses to look at a file with other line ends)
    git_input(root, &["-c", "core.safecrlf=false", "update-index", "-z", "--stdin"], &[], Some(same.join("\0").as_bytes())).map(|_| ())
}

/// Workspace-relative paths from `git status --porcelain=v1 -z` (the old
/// name of a rename or copy is skipped; a workspace in a subfolder of the
/// repository gets its own relative paths; paths outside it are dropped).
pub(crate) fn status_paths(root: &Path, args: &[&str]) -> Result<std::collections::HashSet<String>, String> {
    let mut out = std::collections::HashSet::new();
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let raw = git_run(root, args, &[])?;
    let text = String::from_utf8_lossy(&raw);
    let mut it = text.split('\0').filter(|s| !s.is_empty());
    while let Some(rec) = it.next() {
        if rec.len() < 4 {
            continue;
        }
        let (xy, p) = rec.split_at(3);
        if xy.starts_with('R') || xy.starts_with('C') {
            it.next(); // the old name
        }
        if let Some(rel) = p.strip_prefix(prefix.as_str()) {
            out.insert(rel.to_string());
        }
    }
    Ok(out)
}

/// The blob id git would store for `data` at `path` (with the clean
/// filters and line-ending rules of that path); None for a deletion. The
/// bytes go to git on standard input: no file is written.
pub(crate) fn expected_blob(root: &Path, path: &str, data: Option<&[u8]>) -> Result<Option<String>, String> {
    let Some(data) = data else { return Ok(None) };
    let out = git_input(root, &["hash-object", "--stdin", &format!("--path={path}")], &[], Some(data))?;
    Ok(Some(String::from_utf8_lossy(&out).trim().to_string()))
}

/// An index or tree entry: (mode, blob id). The mode counts too: a change of
/// only the mode (`git add --chmod=+x`) or a link in place of a file is a
/// different entry.
pub(crate) type Entry = (String, String);

/// Path lists that each fit on one command line (Windows allows 32767
/// characters); a first memory export can have thousands of files.
pub(crate) fn batches<'a>(paths: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut len = 0;
    for p in paths {
        // quoting can add a few characters
        let n = p.len() + 4;
        match out.last_mut() {
            Some(b) if len + n <= 20_000 => {
                b.push(p);
                len += n;
            }
            _ => {
                out.push(vec![p]);
                len = n;
            }
        }
    }
    out
}

/// [`expected_blob`] of many files. A long list goes to one git process,
/// which reads the files itself; each file is read again afterwards and must
/// still be the content that was checked.
pub(crate) fn expected_blobs(
    root: &Path,
    prefix: &str,
    files: &[(String, Option<Vec<u8>>)],
) -> Result<std::collections::HashMap<String, Option<String>>, String> {
    let plain = |p: &str| !p.contains(['"', '\n', '\\']);
    if files.len() <= 16 || files.iter().any(|(p, d)| d.is_none() || !plain(p)) || !plain(prefix) {
        return files.iter().map(|(p, d)| Ok((p.clone(), expected_blob(root, p, d.as_deref())?))).collect();
    }
    // paths on standard input are read from the top of the repository
    let list: String = files.iter().map(|(p, _)| format!("{prefix}{p}\n")).collect();
    let out = git_input(root, &["hash-object", "--stdin-paths"], &[], Some(list.as_bytes()))?;
    let ids: Vec<String> = String::from_utf8_lossy(&out).lines().map(|l| l.trim().to_string()).collect();
    if ids.len() != files.len() {
        return Err(format!("git hash-object answered {} of {} files; nothing committed", ids.len(), files.len()));
    }
    let mut map = std::collections::HashMap::new();
    for ((p, data), id) in files.iter().zip(ids) {
        if std::fs::read(root.join(p)).ok() != *data {
            return Err(format!("{p} changed while it was being committed; nothing committed"));
        }
        map.insert(p.clone(), Some(id));
    }
    Ok(map)
}

/// path -> (mode, blob id) of the stage-0 entries of an index (the real one,
/// or the one in `env`), for workspace-relative paths.
pub(crate) fn index_blobs(root: &Path, paths: &[&str], env: &[(&str, &Path)]) -> Result<std::collections::HashMap<String, Entry>, Fail> {
    let mut raw = Vec::new();
    for b in batches(paths) {
        raw.extend(git_run(root, &[&["ls-files", "-s", "-z", "--"], b.as_slice()].concat(), env)?);
    }
    let mut out = std::collections::HashMap::new();
    for rec in String::from_utf8_lossy(&raw).split('\0').filter(|s| !s.is_empty()) {
        // "<mode> <sha> <stage>\t<path>"
        if let Some((meta, p)) = rec.split_once('\t') {
            let f: Vec<&str> = meta.split(' ').collect();
            if f.len() == 3 && f[2] == "0" {
                out.insert(p.to_string(), (f[0].to_string(), f[1].to_string()));
            }
        }
    }
    Ok(out)
}

/// path -> (mode, blob id) in a commit, for workspace-relative paths.
pub(crate) fn tree_blobs(root: &Path, commit: &str, paths: &[&str]) -> Result<std::collections::HashMap<String, Entry>, Fail> {
    let mut raw = Vec::new();
    for b in batches(paths) {
        raw.extend(git_run(root, &[&["ls-tree", "-z", commit, "--"], b.as_slice()].concat(), &[])?);
    }
    let mut out = std::collections::HashMap::new();
    for rec in String::from_utf8_lossy(&raw).split('\0').filter(|s| !s.is_empty()) {
        // "<mode> <type> <sha>\t<path>"
        if let Some((meta, p)) = rec.split_once('\t') {
            let f: Vec<&str> = meta.split(' ').collect();
            if f.len() == 3 && f[1] == "blob" {
                out.insert(p.to_string(), (f[0].to_string(), f[2].to_string()));
            }
        }
    }
    Ok(out)
}

/// A file of the workspace as a commit has it; None when it does not have it.
pub(crate) fn file_in(root: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    let there = tree_blobs(root, commit, &[path])?.into_values().next();
    Ok(there.map(|(_, blob)| git_run(root, &["cat-file", "blob", &blob], &[])).transpose()?)
}

/// The commit two others have in common; None when there is none.
pub(crate) fn merge_base(root: &Path, a: &str, b: &str) -> Result<Option<String>, String> {
    let args = ["merge-base", a, b];
    let out = git_output(root, &args, &[], None, timeout(&args)).map_err(|e| format!("git merge-base: {e}"))?;
    match out.code {
        Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string())),
        Some(1) => Ok(None),
        _ => Err(format!("git merge-base failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// What a person has in progress in git, if anything.
pub(crate) fn git_busy(root: &Path) -> Result<Option<&'static str>, String> {
    let gd = root.join(git(root, &["rev-parse", "--git-dir"])?);
    let signs = [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        // between two commits of a cherry-pick or revert of several
        ("sequencer", "cherry-pick or revert"),
    ];
    Ok(signs.iter().find(|(f, _)| gd.join(f).exists()).map(|(_, what)| *what))
}

pub(crate) fn not_busy(root: &Path) -> Result<(), String> {
    git_busy(root)?.map_or(Ok(()), |what| Err(format!("a {what} is in progress; not committing")))
}

/// Whether a rebase is not finished.
pub(crate) fn rebasing(root: &Path) -> bool {
    let gd = git(root, &["rev-parse", "--git-dir"]).unwrap_or_default();
    let gd = root.join(gd);
    gd.join("rebase-merge").exists() || gd.join("rebase-apply").exists()
}
