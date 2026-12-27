//! Bori and Dduktak: with the first person in a new folder, and later in one that is in use.

mod common;

use seogo::pack::{self, Choice, import};
use seogo::server::{InitOptions, init_options};
use seogo::speaker::Ask;
use seogo::store::Workspace;
use seogo::{bundle, guide, starter, tools};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

fn some(s: &str) -> Option<String> {
    Some(s.into())
}

/// What `init` says, and the folder.
fn init(dir: &Path, lang: &str, who: Option<&str>, input: &str) -> (String, Result<Workspace, String>) {
    common::isolate_state();
    let given = !input.is_empty();
    let o = InitOptions {
        preset: some("personas"),
        lang: some(lang),
        starter: who.map(String::from),
        access: some("full"),
        personal: if given { None } else { some("ask") },
        port: some("47999"),
        ..Default::default()
    };
    let mut out = Vec::new();
    let made = init_options(dir, &o, &mut std::io::Cursor::new(input.as_bytes().to_vec()), &mut out);
    (String::from_utf8(out).unwrap(), made.and_then(|_| Workspace::open(dir, None)))
}

fn people(ws: &Workspace) -> Vec<String> {
    let s = ws.snapshot().unwrap();
    s.graph.of_type("person").map(|(_, n)| format!("{} {}", n.id, n.get_str("name"))).collect()
}

/// Who answers a message in the first room.
fn who(ws: &Workspace, message: &str) -> Vec<String> {
    let req = bundle::Request { name: "session", target: "01", ..Default::default() };
    tools::bundle_chosen(ws, &req, &Ask { message: Some(message), pick: None }).unwrap().ids.unwrap()
}

#[test]
fn a_new_folder_has_three() {
    for (lang, names, all, call, words) in [
        ("en", ["Seorangi", "Bori", "Dduktak"], "What does everyone think?", "Bori, what do you say?", &["Hello", "Can you fix this?"][..]),
        // (the last ones have the names as other words: barley tea, and to make something in no time)
        (
            "ko",
            ["\u{C11C}\u{B791}\u{C774}", "\u{BCF4}\u{B9AC}", "\u{B69D}\u{B531}"],
            "\u{B2E4}\u{B4E4} \u{C5B4}\u{B5BB}\u{AC8C} \u{C0DD}\u{AC01}\u{D574}?",
            "\u{BCF4}\u{B9AC}\u{C57C}, \u{B124} \u{C0DD}\u{AC01}\u{C740}?",
            &["\u{C548}\u{B155}?", "\u{BCF4}\u{B9AC}\u{CC28} \u{B9C8}\u{C2E4}\u{AE4C}?", "\u{B69D}\u{B531} \u{B9CC}\u{B4E4}\u{C5B4} \u{C918}"][..],
        ),
    ] {
        // the proposed answer, and the one that scripts give
        for answer in [None, Some("all"), Some("yes")] {
            let d = tempfile::tempdir().unwrap();
            let (_, ws) = init(d.path(), lang, answer, "");
            let ws = ws.unwrap();
            let want: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{:04} {n}", i + 1)).collect();
            assert_eq!(people(&ws), want, "{lang} {answer:?}");
            if answer.is_some() {
                continue;
            }
            assert_eq!(who(&ws, all), ["0001", "0002", "0003"]);
            assert!(!guide::guide(&ws, Some("person"), Some(lang)).unwrap().contains("bori.rooms"), "they are here");
            assert_eq!(who(&ws, call), ["0002"]);
            for w in words {
                assert_eq!(who(&ws, w), ["0001"], "{w}: nobody is called");
            }
            assert_eq!(ws.config().unwrap().persona.keeper.as_deref(), Some("0001"));
            let v = tools::check(&ws).unwrap();
            assert!(v["ok"] == true && v["warnings"] == json!([]), "{v}");
            // each has a face, and only what every answer needs in the card
            let s = ws.snapshot().unwrap();
            for (_, n) in s.graph.of_type("person") {
                assert!(n.doc("PROFILE.md").unwrap().text().len() < 1_000 && n.doc("NOTES.md").is_some(), "{lang} {}", n.id);
                assert!(!n.get_str("voice").is_empty() && !n.get_str("language").is_empty(), "{lang} {}", n.id);
            }
            let text =
                tools::bundle_chosen(&ws, &bundle::Request { name: "session", target: "01", ..Default::default() }, &Ask { message: Some(all), pick: None });
            assert_eq!(text.unwrap().text.matches("![").count(), 3 + 1, "three faces, and the rule about pictures");
        }
    }
}

#[test]
fn one_question_asks_who_comes() {
    for (answer, n) in [("", 3), ("all", 3), ("one", 1), ("yes", 3), ("no", 0), ("who?\none", 1)] {
        let d = tempfile::tempdir().unwrap();
        let (said, ws) = init(d.path(), "en", None, &format!("{answer}\nlater\n"));
        assert_eq!(people_or_none(&ws.unwrap()), n, "{answer:?}: {said}");
        assert_eq!(said.matches("all | one | no [all]:").count(), 1 + answer.matches('\n').count(), "{said}");
    }
}

/// (Without a first person the folder has a type for people of its own.)
fn people_or_none(ws: &Workspace) -> usize {
    ws.snapshot().unwrap().graph.of_type("person").count()
}

/// Nobody of the worlds has their names, nor each other's.
#[test]
fn their_names_are_their_own() {
    for lang in starter::languages() {
        let mut s = starter::Starter::new(lang).unwrap();
        s.friends = true;
        let mut ours: BTreeSet<String> = s.people().into_iter().collect();
        assert_eq!(ours.len(), 3);
        let files = s.files("2026-01-01");
        let log = String::from_utf8(files.iter().find(|(p, _)| p == "people.jsonl").unwrap().1.clone()).unwrap();
        // their pictures are told with the words of the pack, as when they are taken in later
        let pictures = String::from_utf8(files.iter().find(|(p, _)| p == "resources.jsonl").unwrap().1.clone()).unwrap();
        let pack = std::fs::read_to_string(format!("{}/locales/init/{lang}/friends/pack.toml", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let pack: toml::Table = toml::from_str(&pack).unwrap();
        for p in pack["pictures"].as_array().unwrap() {
            assert!(pictures.contains(p["description"].as_str().unwrap()), "{lang}: {pictures}");
        }
        for l in log.lines() {
            let l: serde_json::Value = serde_json::from_str(l).unwrap();
            ours.extend(l["aliases"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()));
        }
        for w in starter::worlds(lang).unwrap() {
            for p in &w.people {
                for name in p.aliases.iter().chain([&p.name]) {
                    let apart = |o: &String| !name.split_whitespace().any(|part| part == o) && !o.contains(name.as_str());
                    assert!(ours.iter().all(apart), "{lang} {}: {name}", w.id);
                }
            }
        }
    }
}

#[test]
fn a_folder_in_use_gets_them_when_asked() {
    for lang in ["en", "ko"] {
        let d = tempfile::tempdir().unwrap();
        let ws = init(d.path(), lang, Some("one"), "").1.unwrap();
        assert_eq!(people(&ws).len(), 1);
        let from = format!("{}{lang}", starter::FRIENDS_PACK);
        let text = guide::guide(&ws, Some("person"), Some(lang)).unwrap();
        assert!(text.contains(&format!("seogo pack import {from} --set bori.rooms=")), "{text}");
        let choice = Choice { set: vec!["bori.rooms=01".into(), "dduktak.rooms=01".into()], ..Default::default() };
        let mut r = import::Req { from: (&from).into(), choice, confirm: None };
        let v = import::import(&ws, &r).unwrap();
        assert!(v["look_at"].is_null() && v["refused"].is_null() && v["notes"].is_null() && v["note"].as_str().unwrap().contains("part of seogo"), "{v}");
        r.confirm = Some(v["confirm"].as_str().unwrap().into());
        let v = import::import(&ws, &r).unwrap();
        assert!(v["ok"] == true && v["pictures"] == 2, "{v}");
        assert_eq!(
            who(&ws, if lang == "en" { "What does everyone think?" } else { "\u{B2E4}\u{B4E4} \u{C5B4}\u{B5BB}\u{AC8C} \u{C0DD}\u{AC01}\u{D574}?" }).len(),
            3
        );
        // once is enough
        r.confirm = None;
        let v = import::import(&ws, &r).unwrap();
        assert!(v["confirm"].is_null() && v["stays_out"].as_array().unwrap().len() == 2, "{v}");
        assert_eq!(tools::check(&ws).unwrap()["ok"], true);
        // and with names that `init` gave them, nobody comes twice
        let d = tempfile::tempdir().unwrap();
        let ws = init(d.path(), lang, None, "").1.unwrap();
        let v = import::import(&ws, &r).unwrap();
        assert!(v["confirm"].is_null() && v["needs"].as_array().unwrap().len() == 2, "{v}");
    }
    let e = pack::open(Path::new("seogo:friends-xx"), pack::check::Use::Import, &Default::default()).err().expect("no such language");
    assert!(e.contains("seogo:friends-xx"), "{e}");
}
