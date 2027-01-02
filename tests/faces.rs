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

/// Who goes along to a helper on another computer takes the small face of the chats, and may leave it here.
#[test]
fn the_face_goes_along_to_a_helper() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(&d.path().join("ws"), "en");
    let small = faces(&card(&ws, "01", "0001")).remove(0);
    let sent = |face: bool| {
        let who = seogo::helper::Who::Person { name: "0001", label: None, speaks: None, docs: &[], face, daily: None };
        let v = seogo::helper::message(&ws, Some("en"), "Main", &who).unwrap();
        (std::fs::read_to_string(v["message"].as_str().unwrap()).unwrap(), v["face"].as_str().map(PathBuf::from))
    };
    let (text, face) = sent(true);
    assert_eq!(std::fs::read(face.unwrap()).unwrap(), std::fs::read(&small).unwrap());
    let named = format!("`{}`", small.file_name().unwrap().to_str().unwrap());
    // the helper keeps the one it has when it is this one, and does not wait for it again
    let asked = text.split_once("\n---\n\n").unwrap();
    assert!(asked.0.matches(&named).count() == 3 && asked.1.matches(&named).count() == 1 && text.contains("bot item add"), "{text}");
    let (text, face) = sent(false);
    assert!(face.is_none() && !text.contains(".webp") && !text.contains("bot item add"), "{text}");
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

/// What cannot be kept is not tried each time: a text is made twice, and has the same faces both times.
#[test]
fn a_picture_that_cannot_be_kept_is_tried_once() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path(), "en");
    let first = faces(&card(&ws, "01", "0001"));
    // (a folder in its place: nobody can write there, root neither)
    std::fs::remove_file(&first[0]).unwrap();
    std::fs::create_dir(&first[0]).unwrap();
    std::fs::write(first[0].join("x"), "x").unwrap();
    assert!(!card(&ws, "01", "0001").contains("Faces"));
    std::fs::remove_dir_all(&first[0]).unwrap();
    assert!(!card(&ws, "01", "0001").contains("Faces"));
    let kept: Vec<_> = std::fs::read_dir(first[0].parent().unwrap()).unwrap().flatten().map(|f| f.file_name()).collect();
    assert!(kept.is_empty(), "{kept:?}");
}

/// Twelve faces are the most, and those without a picture do not count.
#[test]
fn the_ones_without_a_picture_take_no_place() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path(), "en");
    let mut log = std::fs::read_to_string(ws.root.join("people.jsonl")).unwrap();
    let mut ids = Vec::new();
    for n in 11..=22 {
        let id = format!("00{n}");
        log +=
            &format!("{}\n", json!({"date": "2026-01-01", "op": "join", "id": id, "folder": format!("{id}-x"), "name": format!("Name{n}"), "rooms": ["01"]}));
        std::fs::create_dir(ws.root.join(format!("people/{id}-x"))).unwrap();
        std::fs::write(ws.root.join(format!("people/{id}-x/PROFILE.md")), "# x\n").unwrap();
        ids.push(id);
    }
    std::fs::write(ws.root.join("people.jsonl"), log).unwrap();
    ids.push("0001".into());
    let ws = Workspace::open(d.path(), None).unwrap();
    let text = tools::bundle(&ws, "session", "01", &ids, &[]).unwrap();
    assert_eq!(faces(text.split("\n# Rules").next().unwrap()).len(), 1, "{text}");
}

/// The guide says what the card does.
#[test]
fn the_guide_and_the_card_agree() {
    let d = tempfile::tempdir().unwrap();
    let ws = new(d.path(), "en");
    let text = || guide::guide(&ws, Some("faces"), Some("en")).unwrap();
    assert!(text().contains("Every room: with faces") && text().contains("People with a portrait: 1"), "{}", text());
    // two rules that say something else: the one that says no counts, and is the one to change
    write_text(&ws, "rule", "personal", "RULE.md", |t| format!("{t}\n- Faces: none {OFF}\n"));
    assert!(faces(&card(&ws, "01", "0001")).is_empty());
    assert!(text().contains("Every room: without faces") && text().contains("The rule is `personal`"), "{}", text());
    assert!(text().contains(&format!("`- Faces: on in this room {ON}`")), "{}", text());
    // only the document that the card reads
    std::fs::write(ws.root.join("rooms/01-home/TODO.md"), format!("# To do\n{ON}\n")).unwrap();
    assert!(text().contains("Rooms that say something else: -"), "{}", text());
    write_text(&ws, "room", "01", "ROOM.md", |t| format!("{t}\n- Faces: on in this room {ON}\n"));
    assert!(faces(&card(&ws, "01", "0001")).len() == 1 && !text().contains("something else: -"), "{}", text());
    let ko = guide::guide(&ws, Some("faces"), Some("ko")).unwrap();
    let line = format!("`- \u{C5BC}\u{AD74}: \u{C774} \u{BC29}\u{C5D0}\u{C11C}\u{B294} \u{B123}\u{B294}\u{B2E4} {ON}`");
    assert!(ko.contains(&line), "{ko}");
    // a picture that the panel would take counts only when it is there
    std::fs::remove_file(ws.root.join("people/0001-guide/avatar.webp")).unwrap();
    assert!(text().contains("People with a portrait: 0"), "{}", text());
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
