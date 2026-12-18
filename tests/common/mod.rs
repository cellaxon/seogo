#![allow(dead_code)]
//! Shared helpers: copy the fake fixture workspace into a temp folder.

use seogo::perms::Caller;
use seogo::store::Workspace;
use std::path::{Path, PathBuf};

pub struct Fx {
    pub dir: tempfile::TempDir,
    pub ws: Workspace,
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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

/// A fresh copy of tests/fixtures/team with token files inside the temp dir.
pub fn fixture() -> Fx {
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
    Fx { dir, ws }
}

pub fn hr() -> Caller {
    Caller { role: "hr".into(), room: "HR".into(), actor: "tester".into() }
}
