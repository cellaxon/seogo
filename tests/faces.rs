//! The small picture above an answer: the line in the room card, and turning it off and on.

mod common;
#[path = "common/drawn.rs"]
mod drawn;

use seogo::store::Workspace;
use seogo::{guide, tools, write};
use serde_json::json;
use std::path::{Path, PathBuf};

const ON: &str = "<!-- seogo:faces -->";
const OFF: &str = "<!-- seogo:no-faces -->";

fn new(dir: &Path, lang: &str) -> Workspace {
    common::isolate_state();
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("one"),
        lang: some(lang),
        access: some("full"),
        personal: some("ask"),
        ..Default::default()
    };
    std::fs::create_dir_all(dir).unwrap();
    seogo::server::init_options(dir, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
    Workspace::open(dir, None).unwrap()
}

fn card(ws: &Workspace, room: &str, who: &str) -> String {
    let ids = [who.to_string()];
    let text = tools::bundle(ws, "session", room, &ids[..usize::from(!who.is_empty())], &[]).unwrap();
    text.split("\n# Rules").next().unwrap().to_string()
}

/// The files that the card names, as a chat reads their addresses.
fn faces(card: &str) -> Vec<PathBuf> {
    let one = |l: &str| {
        let b = l.split_once("![")?.1.split_once("](")?.1.strip_suffix(')')?.as_bytes();
        let (mut out, mut at) = (Vec::new(), 0);
        while at < b.len() {
            if b[at] == b'%' {
                out.push(u8::from_str_radix(std::str::from_utf8(&b[at + 1..at + 3]).unwrap(), 16).unwrap());
                at += 3;
            } else {
                out.push(b[at]);
                at += 1;
            }
        }
        Some(PathBuf::from(String::from_utf8(out).unwrap()))
    };
    card.lines().filter_map(one).collect()
}

fn write_text(ws: &Workspace, ty: &str, id: &str, doc: &str, change: impl Fn(&str) -> String) {
    let c = common::hr();
    let s = ws.snapshot().unwrap();
    let old = s.graph.nodes[s.graph.node(ty, id).unwrap()].doc(doc).unwrap().text().to_string();
    let docs = [(doc.to_string(), json!(change(&old)))].into_iter().collect();
    let o = write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
    write::node_update(ws, id, Some(ty), Default::default(), docs, &o).unwrap();
}

#[test]
fn a_new_folder_answers_with_faces_and_can_stop() {
    for lang in ["en", "ko"] {
        let d = tempfile::tempdir().unwrap();
        // (a space, brackets and letters that are not of the alphabet)
        let ws = new(&d.path().join("my team (1) \u{C11C}\u{ACE0} #2"), lang);
        let c = card(&ws, "01", "0001");
        let list = faces(&c);
        assert_eq!(list.len(), 1, "{c}");
        assert!(c.contains("![") && !c.split_once("](").unwrap().1.split(')').next().unwrap().contains([' ', '(', '#', '\\']), "{c}");
        let b = std::fs::read(&list[0]).unwrap();
        assert!(b.starts_with(b"RIFF") && b.len() < 30_000, "{}", b.len());
        assert!(list[0].components().any(|c| c.as_os_str() == "local"), "git does not get it: {list:?}");
        // the parts of a text have to fit: a second call says the same
        assert_eq!(card(&ws, "01", "0001"), c);
        let text = |topic| guide::guide(&ws, Some(topic), Some(lang)).unwrap();
        assert!(text("faces").contains(OFF) && text("faces").contains("`common`"), "{}", text("faces"));

        write_text(&ws, "room", "01", "ROOM.md", |t| format!("{t}\n- Faces: none in this room {OFF}\n"));
        assert!(faces(&card(&ws, "01", "0001")).is_empty());
        assert!(text("faces").contains("(01): "), "{}", text("faces"));
        // off for all, and this one has them
        write_text(&ws, "rule", "common", "RULE.md", |t| t.replace(ON, OFF));
        write_text(&ws, "room", "01", "ROOM.md", |t| t.replace(OFF, ON));
        assert_eq!(faces(&card(&ws, "01", "0001")), list);
        write_text(&ws, "room", "01", "ROOM.md", |t| t.replace(ON, ""));
        assert!(faces(&card(&ws, "01", "0001")).is_empty());
        // what was chosen is in the files that every PC gets
        assert!(faces(&card(&Workspace::open(&ws.root, None).unwrap(), "01", "0001")).is_empty());
        write_text(&ws, "rule", "common", "RULE.md", |t| t.replace(OFF, ON));
        assert_eq!(faces(&card(&ws, "01", "0001")), list);
        assert_eq!(tools::check(&ws).unwrap()["ok"], true);
    }
}

#[test]
fn a_portrait_that_changes_or_cannot_be_read() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path(), "en");
    let file = ws.root.join("people/0001-guide/avatar.webp");
    // names from before go when a new picture is made; what somebody else put there stays
    let kept = ws.root.join(".seogo/local/faces");
    std::fs::create_dir_all(&kept).unwrap();
    let old = kept.join(format!("{}.webp", "0123456789abcdef".repeat(2)));
    for p in [&old, &kept.join("mine.webp")] {
        std::fs::write(p, "x").unwrap();
    }
    let first = faces(&card(&ws, "01", "0001"));
    assert!(first[0].file_name().unwrap().to_string_lossy().starts_with("0001-guide-") && card(&ws, "01", "0001").contains("![Seorangi]("), "{first:?}");
    assert!(!old.exists() && kept.join("mine.webp").exists());
    let put = |b: &[u8]| {
        std::fs::write(&file, b).unwrap();
        faces(&card(&ws, "01", "0001"))
    };
    let new = put(&drawn::png(&drawn::noise(400, 300), 400, 300, false, false, None));
    assert!(new.len() == 1 && new != first, "{new:?}");
    // the room is prepared all the same, and nothing is said about it
    for b in [&b"RIFF\0\0\0\0WEBPbroken"[..], b"<svg/>", b""] {
        assert!(put(b).is_empty());
        assert!(!card(&ws, "01", "0001").contains("Faces"));
    }
    std::fs::File::options().write(true).open(&file).unwrap().set_len((64 << 20) + 1).unwrap();
    assert!(faces(&card(&ws, "01", "0001")).is_empty(), "too large to be decoded for an answer");
    std::fs::remove_file(&file).unwrap();
    assert!(faces(&card(&ws, "01", "0001")).is_empty());
}

/// A folder from before has no such line, so its cards stay as they were.
#[test]
fn a_folder_in_use_stays_as_it_is() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path(), "en");
    write_text(&ws, "rule", "common", "RULE.md", |t| t.lines().filter(|l| !l.contains(ON)).collect::<Vec<_>>().join("\n") + "\n");
    let c = card(&ws, "01", "0001");
    assert!(!c.contains("Faces") && !c.contains("!["), "{c}");
    assert!(!ws.root.join(".seogo/local/faces").exists(), "nothing is made that nobody asked for");
    let text = guide::guide(&ws, Some("faces"), Some("en")).unwrap();
    assert!(text.contains("Every room: without faces") && text.contains(ON), "{text}");
}
