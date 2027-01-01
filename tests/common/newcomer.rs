//! Somebody new, made by commands that are processes of their own. Everybody is made up.
#![allow(dead_code)]
use super::common::{self, Fx};
use super::running;
use seogo::store::Workspace;
use seogo::{guide, tools};
use serde_json::{Value, json};
use std::path::PathBuf;

/// A new folder as `seogo init` makes it. `cfg`: what becomes of its seogo.toml.
pub fn folder_with(cfg: impl Fn(String) -> String) -> Fx {
    common::isolate_state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    std::fs::create_dir(&root).unwrap();
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("one"),
        lang: some("en"),
        access: some("full"),
        personal: some("ask"),
        ..Default::default()
    };
    seogo::server::init_options(&root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
    let file = root.join("seogo.toml");
    // (the processes of a test have another config folder than the test)
    let token = format!("[server]\ntoken_file = \"{}\"\n", dir.path().join("token").to_string_lossy().replace('\\', "/"));
    let text = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n").replace("[server]\n", &token);
    assert!(text.contains(&token));
    std::fs::write(&file, cfg(text)).unwrap();
    Fx { ws: Workspace::open(&root, None).unwrap(), dir }
}

pub fn folder() -> Fx {
    folder_with(|c| c)
}

/// The exit code, the answer, and the error.
pub fn run(fx: &Fx, args: &[&str]) -> (i32, Value, String) {
    running::run(fx, &[&["newface"], args].concat(), "")
}

pub fn ok(fx: &Fx, args: &[&str]) -> Value {
    let (code, v, e) = run(fx, args);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{args:?}: {v} {e}");
    v
}

pub fn refused(fx: &Fx, args: &[&str]) -> String {
    let (code, v, e) = run(fx, args);
    assert!(code == 1 && v == "", "{args:?}: {code} {v} {e}");
    e
}

pub fn at(fx: &Fx, n: u32, file: &str) -> PathBuf {
    fx.root().join(format!(".seogo/local/newface/{n}/{file}"))
}

/// A face in this colour.
pub fn svg(colour: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000"><rect width="1000" height="1000" fill="{colour}"/><g id="eyes"><circle cx="420" cy="330" r="30"/><circle cx="580" cy="330" r="30"/></g></svg>"##
    )
}

pub fn draw(fx: &Fx, n: u32, name: &str, colour: &str) {
    std::fs::write(at(fx, n, name), svg(colour)).unwrap();
}

pub fn start(fx: &Fx) -> u32 {
    ok(fx, &["start", "--looks", "a baker with red hair"])["number"].as_u64().unwrap() as u32
}

pub fn person(fx: &Fx, n: u32, name: &str) {
    let slug = name.to_lowercase();
    let p = json!({"fields": {"name": name, "emoji": "\u{1F35E}", "role": "baker", "slug": slug}, "docs": {"PROFILE.md": format!("# {name}\n\nWarm.\n")}});
    std::fs::write(at(fx, n, "person.json"), p.to_string()).unwrap();
}

pub const ACTOR: [&str; 2] = ["--actor", "Seorangi"];

pub fn register(fx: &Fx, n: &str) -> (i32, Value, String) {
    run(fx, &[&["register", n], &ACTOR[..]].concat())
}

/// Everything up to the last yes: three candidates, of which the second is chosen.
pub fn ready(fx: &Fx, name: &str) -> u32 {
    let n = start(fx);
    let s = n.to_string();
    for (f, c) in
        [("a", "#e0c0c0"), ("b", "#c0e0c0"), ("c", "#c0c0e0"), ("body", "#a0b0c0"), ("e1", "#d0e0c0"), ("e2", "#c0e0d0"), ("e3", "#d0e0d0"), ("s", "#102030")]
    {
        draw(fx, n, &format!("{f}.svg"), c);
    }
    let v = ok(fx, &["add", &s, "face=a.svg", "face=b.svg", "face=c.svg", "--face", "250,90,500", "--text", "a", "--text", "b", "--text", "c"]);
    assert_eq!(v["step"], "choose");
    assert_eq!(ok(fx, &["choose", &s, "2"])["step"], "body");
    assert_eq!(ok(fx, &["add", &s, "body=body.svg"])["step"], "person");
    person(fx, n, name);
    assert_eq!(ok(fx, &["set", &s, "--person", "person.json"])["step"], "rest");
    assert_eq!(ok(fx, &["add", &s, "smile=e1.svg", "thinking=e2.svg", "surprise=e3.svg"])["step"], "rest");
    assert_eq!(ok(fx, &["add", &s, "scene=s.svg", "--text", "in the bakery"])["step"], "confirm");
    n
}

pub fn all(fx: &Fx, ty: &str) -> Vec<Value> {
    let fields = ["kind", "owner", "status", "path", "description", "expression", "name"].map(String::from);
    let ws = Workspace::open(fx.root(), None).unwrap();
    let v = tools::query(&ws, ty, None, &fields, 200).unwrap();
    v["nodes"].as_array().or(v["results"].as_array()).unwrap_or_else(|| panic!("{v}")).clone()
}

pub fn get(v: &Value, k: &str) -> String {
    let v = if v[k].is_null() { &v["fields"][k] } else { &v[k] };
    v.as_str().unwrap_or_default().into()
}

/// Kinds and expressions of the files that are in use, of the one with this name; and that there is one of them.
pub fn has(fx: &Fx, name: &str) -> Vec<String> {
    let people: Vec<Value> = all(fx, "person").into_iter().filter(|p| get(p, "name") == name).collect();
    assert_eq!(people.len(), 1, "{people:?}");
    let id = get(&people[0], "id");
    let files = all(fx, "resource").into_iter().filter(|f| get(f, "owner") == id && get(f, "status") == "active");
    let mut out: Vec<String> = files.map(|f| format!("{} {}", get(&f, "kind"), get(&f, "expression")).trim().to_string()).collect();
    out.sort();
    out
}

pub const EVERYTHING: [&str; 7] = ["expression smile", "expression surprise", "expression thinking", "photo", "portrait", "reference", "reference"];

pub fn check(fx: &Fx) {
    let v = tools::check(&Workspace::open(fx.root(), None).unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

pub fn topic(fx: &Fx, l: &str) -> String {
    guide::guide(&Workspace::open(fx.root(), None).unwrap(), Some("newface"), Some(l)).unwrap()
}
