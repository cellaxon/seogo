//! The fixture workspace as a git repository.
#![allow(dead_code)]
use super::common;
use std::path::Path;

pub fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The fixture workspace in a repository whose remote is a folder.
pub fn repository() -> common::Fx {
    let fx = common::fixture();
    let (a, remote) = (fx.root(), fx.dir.path().join("remote.git"));
    git(fx.dir.path(), &["init", "-q", "--bare", "-b", "main", remote.to_str().unwrap()]);
    git(a, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(a, &["config", k, v]);
    }
    fx.write(".gitignore", "/.seogo/local/\n");
    git(a, &["add", "-A"]);
    git(a, &["commit", "-q", "-m", "init"]);
    git(a, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(a, &["push", "-q", "-u", "origin", "main"]);
    fx
}
