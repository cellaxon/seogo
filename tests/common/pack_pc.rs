//! A made-up PC that a pack comes to.
#![allow(dead_code)]
use super::bad_pack::Pack;
use seogo::store::Workspace;
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A made-up PC with a pack `p` and a place `w` for folders.
pub struct Pc(pub tempfile::TempDir);

impl Pc {
    pub fn new(p: &Pack) -> Pc {
        super::common::isolate_state();
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("w")).unwrap();
        p.write(&d.path().join("p"));
        Pc(d)
    }

    pub fn at(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_seogo"));
        c.current_dir(self.at("w")).args(args).stdin(Stdio::null()).env_remove("SEOGO_WORKSPACE").env_remove("SEOGO_ROOM_TOKEN");
        for v in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME", "SEOGO_CONFIG_DIR", "SEOGO_STATE_DIR", "SEOGO_LOG_DIR"] {
            c.env(v, self.at("pc"));
        }
        c
    }

    pub fn run(&self, args: &[&str]) -> Result<Value, String> {
        read(&self.command(args).output().unwrap())
    }

    pub fn import(&self, more: &[&str]) -> Result<Value, String> {
        self.run(&[&["pack", "import", "../p", "--into", "village"], more].concat())
    }

    /// Both calls.
    pub fn done(&self, more: &[&str]) -> Value {
        let code = self.import(more).unwrap()["confirm"].as_str().expect("a code").to_string();
        let v = self.import(&[more, &["--confirm", &code]].concat()).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        v
    }

    /// The names in the place for folders.
    pub fn there(&self) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(self.at("w")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        all.sort();
        all
    }

    /// A folder of `seogo init` with its first person and nobody else.
    pub fn init(&self, more: &[&str]) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
        let args = ["init", "village", "--preset", "personas", "--starter", "one", "--lang", "en", "--access", "full", "--port", &port];
        let more = if more.contains(&"--confirm") { more.to_vec() } else { [&["--confirm", "no"], more].concat() };
        let o = self.command(&[&args[..], &more].concat()).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    pub fn check(&self, folder: &str) {
        let v = seogo::tools::check(&Workspace::open(&self.at("w").join(folder), None).unwrap()).unwrap();
        assert_eq!(v["ok"], true, "{v}");
    }

    pub fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.at("w/village").join(rel)).unwrap()
    }
}

pub fn read(o: &std::process::Output) -> Result<Value, String> {
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| String::from_utf8_lossy(&o.stderr).to_string())?;
    // whoever looks only at the exit code hears that something is asked back, and that nothing was done
    let asks = v["needs"].as_array().is_some_and(|n| !n.is_empty());
    assert!(!asks || o.status.code() == Some(1), "{:?} {v}", o.status);
    Ok(v)
}

/// With what the first person's room and the fields of the folder need.
pub const FITS: [&str; 4] = ["--set", "sora.emoji=\u{1F35E}", "--set", "room:home.name=Attic"];

pub fn lines(text: &str) -> Vec<Value> {
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

pub fn memories(ws: &Workspace, owner: &str) -> Vec<String> {
    ws.memory()
        .unwrap()
        .unwrap()
        .list(Some(owner), &seogo::memory::ListFilter { status: Some("active".into()), ..Default::default() })
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect()
}
