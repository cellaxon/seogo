//! A copy of the repository in the per-PC state folder, to see how a commit
//! turns out before the workspace has it: `git worktree` without a branch. The
//! hooks of the person do not run there, as nobody asked for these steps.

use crate::store::Workspace;
use crate::{git, util};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Room that stays free on the disk of the copy.
const SPARE: u64 = 500 << 20;

pub(crate) struct Copy {
    /// Of the workspace.
    root: PathBuf,
    /// The top of the copied repository.
    pub top: PathBuf,
    prefix: String,
    settings: Vec<String>,
}

/// How a rebase in the copy ended.
pub(crate) enum Rebased {
    To(String),
    /// These files are in conflict (none: git did not say), and what git said.
    No(Vec<String>, String),
}

fn base(root: &Path) -> PathBuf {
    crate::server::state_dir().join("copies").join(crate::server::instance_key(root))
}

impl Copy {
    /// A copy at `commit`.
    pub fn make(root: &Path, commit: &str) -> Result<Copy, String> {
        clear_old(root);
        let base = base(root);
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&base).map_err(|e| format!("{}: {e}", util::display_path(&base)))?;
        room_for(root, commit, &base)?;
        // (git takes no \\?\ path; a name of its own, as git may still be at work in an old one)
        let plain = PathBuf::from(util::display_path(&base));
        let settings = [
            format!("core.hooksPath={}", plain.join("no-hooks").to_string_lossy().replace('\\', "/")),
            // the paths of the copy are longer than those of the workspace (Windows: 260 characters)
            "core.longpaths=true".into(),
            "core.fsmonitor=false".into(),
            // new commits are on the disk before the branch has them
            "core.fsync=all".into(),
            "rebase.updateRefs=false".into(),
            // a new file in a folder that got another name goes along
            "merge.directoryRenames=true".into(),
            "submodule.recurse=false".into(),
            "advice.detachedHead=false".into(),
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
        ];
        let settings = settings.into_iter().flat_map(|s| ["-c".to_string(), s]).collect();
        let copy = Copy { root: root.into(), top: plain.join(&util::random_hex()[..8]), prefix: git::git(root, &["rev-parse", "--show-prefix"])?, settings };
        let at = copy.top.to_string_lossy().into_owned();
        copy.git_at(root, &["worktree", "add", "-q", "--detach", &at, commit])?;
        Ok(copy)
    }

    fn git_at(&self, dir: &Path, args: &[&str]) -> Result<String, String> {
        let set: Vec<&str> = self.settings.iter().map(String::as_str).collect();
        Ok(git::git(dir, &[&set[..], args].concat())?)
    }

    /// The workspace in it.
    pub fn workspace(&self) -> PathBuf {
        self.top.join(&self.prefix)
    }

    pub fn go_to(&self, commit: &str) -> Result<(), String> {
        self.git_at(&self.top, &["checkout", "-q", "--force", "--detach", commit]).map(|_| ())
    }

    /// Put the commits of the copy on top of `up`.
    pub fn rebase(&self, up: &str) -> Result<Rebased, String> {
        match self.git_at(&self.top, &["rebase", "-q", "--no-autostash", up]) {
            Ok(_) => Ok(Rebased::To(git::git(&self.top, &["rev-parse", "HEAD"])?)),
            Err(e) => {
                let names = ["-c", "diff.relative=false", "diff", "--name-only", "--diff-filter=U", "-z"];
                Ok(Rebased::No(git::git_names(&self.top, &names).unwrap_or_default(), e))
            }
        }
    }

    fn open(&self, ws: &Workspace) -> Result<Workspace, String> {
        let root = self.workspace();
        let config = match ws.config_path.strip_prefix(&ws.root) {
            Ok(rel) => root.join(rel),
            Err(_) => ws.config_path.clone(),
        };
        Workspace::open(&root, Some(&config))
    }

    /// The registered files that stay out of git, by the workspace or by the copy.
    pub fn kept_out(&self, ws: &Workspace) -> Result<HashSet<String>, String> {
        let mut all = crate::ingit::kept_out(ws)?;
        // (what cannot be read there is for the check)
        if let Ok(there) = self.open(ws) {
            all.extend(crate::ingit::kept_out(&there).unwrap_or_default());
            there.close_memory();
        }
        Ok(all)
    }

    /// The errors `check` finds in the copy as it is now.
    pub fn errors(&self, ws: &Workspace) -> Result<Vec<String>, String> {
        // settings that cannot be read are an error like any other
        let there = match self.open(ws) {
            Ok(w) => w,
            Err(e) => return Ok(vec![e]),
        };
        let v = crate::tools::check(&there);
        there.close_memory();
        let v = match v {
            Ok(v) => v,
            Err(e) => return Ok(vec![e]),
        };
        let errors: Vec<String> = v["errors"].as_array().into_iter().flatten().map(util::value_str).collect();
        Ok(if v["ok"] != true && errors.is_empty() { vec!["check failed".into()] } else { errors })
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        remove(&self.root, &self.top);
    }
}

/// Remove copies that a seogo left which was stopped. The caller is the only one that
/// makes some now ([`crate::receive::turn`]).
pub(crate) fn clear_old(root: &Path) {
    let base = base(root);
    for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
        remove(root, &PathBuf::from(util::display_path(&e.path())));
    }
    let _ = std::fs::remove_dir(&base);
}

/// The folder, and what git notes about it. Not `git worktree prune`: it would forget
/// those of a person on a drive that is not connected now.
fn remove(root: &Path, top: &Path) {
    // one that git still writes into is for the next run
    if std::fs::remove_dir_all(top).is_err() && top.exists() {
        return;
    }
    let Ok(common) = git::git(root, &["rev-parse", "--git-common-dir"]) else { return };
    let is = |p: &Path| util::slash_path(p).to_lowercase();
    let mine = is(&top.join(".git"));
    for e in std::fs::read_dir(root.join(common).join("worktrees")).into_iter().flatten().flatten() {
        if std::fs::read_to_string(e.path().join("gitdir")).is_ok_and(|t| is(Path::new(t.trim())) == mine) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// An error when the files of `commit` would fill the disk.
fn room_for(root: &Path, commit: &str, dir: &Path) -> Result<(), String> {
    let sizes = git::git(root, &["ls-tree", "-r", "-l", "--full-tree", commit])?;
    // "<mode> blob <id> <size>\t<path>"
    let size = |l: &str| l.split('\t').next()?.split_whitespace().nth(3)?.parse::<u64>().ok();
    let needs: u64 = sizes.lines().filter_map(size).sum::<u64>() + SPARE;
    match free(dir) {
        Some(free) if free < needs => {
            Err(format!("a copy of the workspace needs {} in {}, and {} are free", util::size_text(needs), util::display_path(dir), util::size_text(free)))
        }
        _ => Ok(()),
    }
}

/// Free bytes on the disk of `dir`; None: not known.
pub(crate) fn free(dir: &Path) -> Option<u64> {
    if let Some(n) = crate::txn::fault::number("SEOGO_TEST_FREE") {
        return Some(n);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: a path that ends with 0 and one place for the answer, both alive during the call
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let mut c = std::process::Command::new("df");
        c.arg("-Pk").arg(dir);
        let out = util::run_command(c, std::time::Duration::from_secs(10)).ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok().map(|k| k * 1024)
    }
}
