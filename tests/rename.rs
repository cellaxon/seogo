//! Another name for somebody: who is found by the name of before, what is
//! changed with it, and that all of it is done or nothing.
mod common;
use common::Fx;
use seogo::store::Workspace;
use seogo::{bundle, speaker, tools};
use serde_json::{Value, json};
use std::path::Path;

/// The folder of `fixtures/rename`: 0001 "o ha-ram", 0002 "yun ha-ram", 0003 Hana
/// Weber and 0004 "no ba-da". `more`: other lines of the log of people.
fn fx(more: &[Value]) -> Fx {
    common::isolate_state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ws");
    common::copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rename"), &root);
    let log = std::fs::read_to_string(root.join("people.jsonl")).unwrap();
    let more: String = more.iter().map(|v| format!("{v}\n")).collect();
    std::fs::write(root.join("people.jsonl"), log + &more).unwrap();
    // only the log says the new names here, not the documents
    let cfg = std::fs::read_to_string(root.join("seogo.toml")).unwrap().replace("\r\n", "\n");
    let check = "[[types.checks]]\nkind = \"equal_fields\"\nfields = [\"tag\", \"doc_tag\"]\n";
    assert!(cfg.contains(check));
    std::fs::write(root.join("seogo.toml"), cfg.replace(check, "")).unwrap();
    let ws = Workspace::open(&root, None).unwrap();
    Fx { ws, dir }
}

fn change(id: &str, n: u32, fields: Value) -> Value {
    let mut v = json!({"date": "2026-02-01", "recorded": format!("2026-02-01T09:00:{n:02}Z"), "eid": format!("c{n}"), "op": "change", "id": id});
    v.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    v
}

/// Who `node_get` finds, or everybody it names when it is not sure.
fn found(fx: &Fx, name: &str) -> String {
    match tools::get(&fx.ws, name, Some("person"), &["name".into()], &[]) {
        Ok(v) => v["id"].as_str().unwrap().into(),
        Err(e) if e.candidates.is_empty() => "nobody".into(),
        Err(e) => e.candidates.iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<_>>().join(" or "),
    }
}

/// Whom a message in this room calls: for certain | perhaps.
fn called(fx: &Fx, members: &[&str], text: &str) -> String {
    let s = fx.ws.snapshot().unwrap();
    let all: Vec<usize> = members.iter().map(|m| s.graph.node("person", m).unwrap()).collect();
    let c = speaker::called(&s.cfg, &s.graph, &all, text);
    let ids = |l: &[usize]| {
        let mut v: Vec<&str> = l.iter().map(|i| s.graph.nodes[*i].id.as_str()).collect();
        v.sort();
        v.join(" ")
    };
    format!("{}|{}", ids(&c.sure), ids(&c.maybe))
}

const ALL: [&str; 4] = ["0001", "0002", "0003", "0004"];

#[test]
fn a_former_name_finds_who_had_it() {
    let words = ["\u{C724}\u{D558}\u{B78C}", "\u{D558}\u{B78C}", "Yun Haram", "yun-haram", "haram"];
    let new = json!({"name": "\u{C724}\u{AC00}\u{C628}", "tag": "🙂 [\u{AE30}\u{D68D}·\u{D300}\u{C7A5}] \u{C724}\u{AC00}\u{C628}", "full": "\u{C724}\u{AC00}\u{C628} (Yun Gaon) — \u{AE30}\u{D68D} \u{B2F4}\u{B2F9}", "_former": words});
    let fx = fx(&[change("0002", 1, new)]);
    assert_eq!(found(&fx, "\u{C724}\u{AC00}\u{C628}"), "0002");
    // (the folder still has the old name)
    for name in ["\u{C724}\u{D558}\u{B78C}", "Yun Haram", "yun haram", "haram"] {
        assert_eq!(found(&fx, name), "0002", "{name}");
    }
    // somebody else is called that now: never one of the two without a word
    assert_eq!(found(&fx, "\u{D558}\u{B78C}"), "0001 or 0002");
    assert_eq!(found(&fx, "\u{C624}\u{D558}\u{B78C}"), "0001");
    // the parts of a label that are no name stay nobody's former name
    let v = tools::get(&fx.ws, "0002", None, &[], &[]).unwrap();
    assert_eq!(v["former_names"], json!(["\u{C724}\u{D558}\u{B78C}", "\u{D558}\u{B78C}", "Yun Haram", "yun-haram", "haram"]));
    assert!(v["fields"].get("_former").is_none(), "{v}");
    // a write takes no name of before
    let s = fx.ws.snapshot().unwrap();
    let e = bundle::resolve_exact(&s.graph, "\u{C724}\u{D558}\u{B78C}", &["person".into()]).unwrap_err();
    assert!(e.contains("former name") && e.contains("0002"), "{e}");

    assert_eq!(called(&fx, &ALL, "\u{C724}\u{D558}\u{B78C} \u{C548}\u{B155}"), "0002|");
    assert_eq!(called(&fx, &ALL, "\u{C724}\u{AC00}\u{C628} \u{C548}\u{B155}"), "0002|");
    assert_eq!(called(&fx, &ALL, "\u{AC00}\u{C628}\u{C544} \u{BB50}\u{D574}?"), "0002|");
    assert_eq!(called(&fx, &ALL, "\u{D558}\u{B78C}\u{C544} \u{BB50}\u{D574}?"), "|0001 0002");
    assert_eq!(called(&fx, &["0001", "0002"], "\u{D558}\u{B78C}\u{C544} \u{BB50}\u{D574}?"), "|0001 0002");
    assert_eq!(called(&fx, &["0002", "0004"], "\u{D558}\u{B78C}\u{C544} \u{BB50}\u{D574}?"), "0002|");
}

/// Changed before there was a list of former names: the old name and what goes
/// with it, but not the old team and title.
#[test]
fn names_of_a_change_without_a_list() {
    let one = change("0002", 1, json!({"name": "\u{C724}\u{AC00}\u{C628}"}));
    let two = change(
        "0002",
        2,
        json!({"tag": "🙂 [\u{C5F0}\u{AD6C}·\u{C124}\u{BA85}] \u{C724}\u{AC00}\u{C628}", "full": "\u{C724}\u{AC00}\u{C628} (Yun Gaon) — \u{C5F0}\u{AD6C} \u{B2F4}\u{B2F9}"}),
    );
    let mina = change(
        "0003",
        3,
        json!({"name": "Mina Weber", "tag": "🎧 [\u{AE30}\u{D68D}·\u{C124}\u{BA85}] Mina Weber", "full": "Mina Weber — \u{AE30}\u{D68D} \u{B2F4}\u{B2F9}"}),
    );
    let fx = fx(&[one, two, mina]);
    assert_eq!((found(&fx, "\u{C724}\u{D558}\u{B78C}"), found(&fx, "\u{D558}\u{B78C}")), ("0002".into(), "0001 or 0002".into()));
    assert_eq!((found(&fx, "Yun Haram"), found(&fx, "\u{D300}\u{C7A5}")), ("nobody".into(), "0001".into()));
    assert_eq!((found(&fx, "Hana Weber"), found(&fx, "Hana"), found(&fx, "Weber")), ("0003".into(), "0003".into(), "0003".into()));
    assert_eq!(called(&fx, &ALL, "Hi Hana, look"), "0003|");
    // back to the first name: it is no former one any more
    let back = change("0002", 1, json!({"name": "\u{C724}\u{AC00}\u{C628}"}));
    let fx = self::fx(&[back, change("0002", 2, json!({"name": "\u{C724}\u{D558}\u{B78C}"}))]);
    let v = tools::get(&fx.ws, "0002", None, &[], &[]).unwrap();
    assert_eq!(v["former_names"], json!(["\u{C724}\u{AC00}\u{C628}", "\u{AC00}\u{C628}"]));
    assert_eq!(found(&fx, "\u{AC00}\u{C628}"), "0002");
}

/// Whoever has the name now is found; the note says who had it before.
#[test]
fn a_name_that_went_to_somebody_else() {
    let give = change(
        "0002",
        1,
        json!({"name": "\u{C724}\u{AC00}\u{C628}", "tag": "🙂 [\u{AE30}\u{D68D}·\u{D300}\u{C7A5}] \u{C724}\u{AC00}\u{C628}", "full": "\u{C724}\u{AC00}\u{C628}", "_former": ["\u{C724}\u{D558}\u{B78C}", "\u{D558}\u{B78C}"]}),
    );
    let take = change(
        "0004",
        2,
        json!({"name": "\u{C724}\u{D558}\u{B78C}", "tag": "🌊 [\u{C5F0}\u{AD6C}·\u{C124}\u{BA85}] \u{C724}\u{D558}\u{B78C}", "full": "\u{C724}\u{D558}\u{B78C}", "_former": ["\u{B178}\u{BC14}\u{B2E4}", "\u{BC14}\u{B2E4}"]}),
    );
    let fx = fx(&[give, take]);
    assert_eq!(
        (found(&fx, "\u{C724}\u{D558}\u{B78C}"), found(&fx, "\u{B178}\u{BC14}\u{B2E4}"), found(&fx, "\u{BC14}\u{B2E4}")),
        ("0004".into(), "0004".into(), "0004".into())
    );
    assert_eq!(called(&fx, &ALL, "\u{C724}\u{D558}\u{B78C} \u{C548}\u{B155}"), "0004|");
    let call = |id: &str| {
        let args = json!({"id": id, "type": "person"});
        let (error, text) = seogo::server::call_tool(Workspace::open(fx.root(), None).unwrap(), "node_get", args).unwrap();
        assert!(!error, "{text}");
        serde_json::from_str::<Value>(&text).unwrap()["name_note"].as_str().unwrap_or("").to_string()
    };
    let note = call("\u{C724}\u{D558}\u{B78C}");
    assert!(note.contains("somebody else before") && note.contains("0002"), "{note}");
    assert!(call("\u{B178}\u{BC14}\u{B2E4}").contains("now 🌊 [\u{C5F0}\u{AD6C}·\u{C124}\u{BA85}] \u{C724}\u{D558}\u{B78C} (person 0004)"));
    assert_eq!(call("0004"), "");
}

/// A document that still names a member by the old name.
#[test]
fn a_room_is_ready_with_a_former_name() {
    let new = json!({"name": "\u{C724}\u{AC00}\u{C628}", "tag": "🙂 [\u{AE30}\u{D68D}·\u{D300}\u{C7A5}] \u{C724}\u{AC00}\u{C628}", "full": "\u{C724}\u{AC00}\u{C628}", "_former": ["\u{C724}\u{D558}\u{B78C}", "\u{D558}\u{B78C}"]});
    let fx = fx(&[change("0002", 1, new)]);
    fx.write("people/0002-yun-haram/PROFILE.md", &fx.read("people/0002-yun-haram/PROFILE.md").replace("\u{C724}\u{D558}\u{B78C}", "\u{C724}\u{AC00}\u{C628}"));
    let args = json!({"name": "room", "id": "Home", "ids": ["\u{C724}\u{D558}\u{B78C}"]});
    let (error, text) = seogo::server::call_tool(Workspace::open(fx.root(), None).unwrap(), "context_bundle", args).unwrap();
    assert!(
        !error
            && text.contains("# SOUL — \u{C724}\u{AC00}\u{C628}")
            && text.contains("former name: now 🙂 [\u{AE30}\u{D68D}·\u{D300}\u{C7A5}] \u{C724}\u{AC00}\u{C628}"),
        "{text}"
    );
}
