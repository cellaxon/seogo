#![allow(dead_code)]
//! Shared helpers: copy the fake fixture workspace into a temp folder.

use seogo::perms::Caller;
use seogo::store::Workspace;
use std::path::{Path, PathBuf};

/// The workspace first: Windows cannot delete the folder while a database in it is open.
pub struct Fx {
    pub ws: Workspace,
    pub dir: tempfile::TempDir,
}

impl Fx {
    pub fn root(&self) -> &Path {
        &self.ws.root
    }
    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel)).unwrap()
    }
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    pub fn token_dir(&self) -> PathBuf {
        self.dir.path().join("secrets")
    }
}

/// Copy a folder. Every file gets mode 0644, as a checkout has it: the copy keeps
/// the mode of the source, and in a folder of Windows that a container mounts
/// every file shows as 0777. git would record 100755 while seogo writes 0644
/// files, and `git update-index --chmod=+x` would change nothing.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            // (not fs::copy: on Windows that keeps the time, and a checkout may be old)
            std::fs::write(&t, std::fs::read(e.path()).unwrap()).unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&t, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
        }
    }
}

/// Point this test process's per-PC state (config folder, call log,
/// instance locks) at one temp folder, so no test reads or writes the
/// developer's real seogo state. Every fixture calls it; it is set once per
/// test binary, to a folder under cargo's test temp dir that is emptied
/// first (so call log lines of an earlier run do not count). A second run of the
/// same binary at the same time has the next folder: it would empty this one.
pub fn isolate_state() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let d = DIR.get_or_init(|| {
        let all = Path::new(env!("CARGO_TARGET_TMPDIR")).join("seogo-state");
        std::fs::create_dir_all(&all).unwrap();
        let mine = |n: &u32| {
            let name = if *n == 0 { env!("CARGO_CRATE_NAME").to_string() } else { format!("{}-{n}", env!("CARGO_CRATE_NAME")) };
            let lock = std::fs::File::create(all.join(format!("{name}.lock"))).unwrap();
            // (until this process ends)
            lock.try_lock().is_ok().then(|| std::mem::forget(lock))?;
            Some(all.join(name))
        };
        let d = (0..100).find_map(|n| mine(&n)).expect("a free folder");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    });
    // the same questions on every PC
    let _ = seogo::pc::LANGUAGE.set("en".into());
    let _ = seogo::convert::PROGRAM.set(env!("CARGO_BIN_EXE_seogo").into());
    seogo::local::isolate_state(d.clone())
}

/// The program, with the per-PC state of this test process and not that of the
/// developer: a folder that both use is on one PC.
pub fn seogo() -> std::process::Command {
    let d = isolate_state();
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
    c.env("SEOGO_CONFIG_DIR", &d).env("SEOGO_STATE_DIR", d.join("state")).env("SEOGO_LOG_DIR", d.join("logs"));
    c
}

/// A fresh copy of tests/fixtures/team with token files inside the temp dir.
pub fn fixture() -> Fx {
    isolate_state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/team"), &root);
    let secrets = dir.path().join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let s = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let cfg = std::fs::read_to_string(root.join("seogo.toml"))
        .unwrap()
        .replace("@ROOM_TOKENS@", &s(&secrets.join("rooms.toml")))
        .replace("@TOKEN@", &s(&secrets.join("token")));
    std::fs::write(root.join("seogo.toml"), cfg).unwrap();
    let ws = Workspace::open(&root, None).unwrap();
    Fx { ws, dir }
}

pub fn hr() -> Caller {
    Caller { role: "hr".into(), room: "HR".into(), actor: "tester".into() }
}

pub fn age_files(dir: &Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
        if e.file_type().unwrap().is_dir() {
            n += age_files(&e.path());
        } else {
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
            std::fs::File::options().write(true).open(e.path()).unwrap().set_modified(old).unwrap();
            n += 1;
        }
    }
    n
}

/// The indexes (without their locks) seogo has for its git commands right now.
#[allow(dead_code)]
pub fn own_indexes(root: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(root.join(".seogo/local")).unwrap().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_none() && p.file_name().unwrap().to_string_lossy().starts_with("commit-index")).collect()
}
