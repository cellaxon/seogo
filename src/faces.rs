//! The small picture of a person, and the line that puts it above their answer.
//!
//! The panel shows the picture; in a chat a person answers with it when the rules or the room
//! ask for that ([`MARK`], [`OFF`]). It is made on this PC from the portrait, and made again
//! when the portrait changes; git never gets it.

use crate::config::Config;
use crate::graph::Graph;
use crate::{guide, persona, util};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// In a rule that every room gets, or in the document of a room: answers come with the face.
/// Comments, so an older seogo reads past them.
pub const MARK: &str = "<!-- seogo:faces -->";
/// The same place: they do not.
pub const OFF: &str = "<!-- seogo:no-faces -->";

/// The side of a small picture. A chat shows it as large as it is.
pub(crate) const SIDE: u32 = 160;

/// Largest file that is made smaller.
const MOST_FILE: u64 = 64 << 20;

/// Most small pictures kept on this PC.
const MOST_KEPT: usize = 2_000;

/// After this time a file that could not be made smaller is tried again: the PC may only have been busy.
const AGAIN: Duration = Duration::from_secs(3600);

/// Most people whose faces a text has.
const MOST: usize = 12;

/// How many are made at once.
const AT_ONCE: usize = 4;

/// Whether answers in a room come with a face. What the room's own document says counts before the rules.
pub(crate) fn wanted(rules: &str, room: &str) -> bool {
    let says = |text: &str| {
        if text.contains(OFF) { Some(false) } else { text.contains(MARK).then_some(true) }
    };
    says(room).or_else(|| says(rules)).unwrap_or(false)
}

/// The registered portrait of everybody who has one, by type and id of the person.
pub(crate) fn portraits(cfg: &Config, g: &Graph) -> BTreeMap<(String, String), String> {
    let mut out = BTreeMap::new();
    let Some(rc) = &cfg.resources else { return out };
    for t in persona::types(cfg) {
        let Some(kind) = guide::portrait(cfg, &t) else { continue };
        for (_, n) in g.of_type(&rc.node_type) {
            if n.get_str("status") == "active" && n.get_str("kind") == kind.name && n.get_str("owner_type") == t {
                out.insert((t.clone(), n.get_str("owner")), n.get_str("path"));
            }
        }
    }
    out
}

/// The file of a picture, when it is a file of the workspace.
pub(crate) fn file(root: &Path, rel: &str) -> Option<PathBuf> {
    crate::catalog::inside(root, rel).filter(|p| p.is_file())
}

/// The small picture of a file of the workspace: a square webp of at most [`SIDE`] pixels, kept in the
/// state folder of this PC. None: there is none (no picture, broken, too large).
pub(crate) fn small(root: &Path, rel: &str) -> Option<PathBuf> {
    let p = file(root, rel)?;
    let about = std::fs::metadata(&p).ok()?;
    if about.len() > MOST_FILE {
        return None;
    }
    let changed = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let dir = crate::txn::local_folder(root, &["faces"], true).ok()?;
    let kept = dir.join(format!("{}.webp", &crate::txn::sha256(format!("square {SIDE} {rel} {} {changed}", about.len()).as_bytes())[..32]));
    if let Ok(m) = std::fs::metadata(&kept) {
        if m.len() > 0 {
            return Some(kept);
        }
        // an empty one: this file cannot be made smaller, which need not be tried each time
        if m.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|t| t < AGAIN) {
            return None;
        }
    }
    tidy(&dir);
    let new = dir.join(format!("{}.new", util::ulid()));
    let made = crate::convert::small(&p, &new, SIDE, MOST_FILE).ok().and_then(|()| std::fs::read(&new).ok());
    let _ = std::fs::remove_file(&new);
    let b = made.unwrap_or_default();
    util::replace_file(&kept, &b).ok()?;
    (!b.is_empty()).then_some(kept)
}

/// Make room for another small picture: they can all be made again.
fn tidy(dir: &Path) {
    let files = || std::fs::read_dir(dir).into_iter().flatten().flatten();
    if files().count() < MOST_KEPT {
        return;
    }
    let mut all: Vec<_> = files().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    all.sort();
    for (_, p) in all.iter().take(MOST_KEPT / 4) {
        let _ = std::fs::remove_file(p);
    }
}

/// A picture as a line of markdown. In the address of a picture a space or a bracket would end it, and
/// `#`, `?` and `%` mean something else, so they are written as their numbers.
pub(crate) fn line(path: &Path) -> String {
    let path = util::display_path(path).replace(std::path::MAIN_SEPARATOR, "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut out = String::from("![](");
    for c in path.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/:-_.~".contains(c) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out + ")"
}

/// What the card says about the faces of the speakers. None: nobody of them has one.
/// A picture that cannot be made is left out; it never fails the text.
pub(crate) fn note(root: &Path, cfg: &Config, g: &Graph, speakers: &[usize]) -> Option<String> {
    // the picture that the panel of this PC shows, else the registered portrait
    let template = crate::panel::picture_of(root);
    let registered = if template.is_none() { portraits(cfg, g) } else { BTreeMap::new() };
    let of = |i: &usize| {
        let n = &g.nodes[*i];
        let rel = match &template {
            Some(t) => crate::panel::filled(t, n)?,
            None => registered.get(&(n.ty.clone(), n.id.clone()))?.clone(),
        };
        Some((*i, rel))
    };
    let files: Vec<(usize, String)> = speakers.iter().take(MOST).filter_map(of).collect();
    let mut lines = Vec::new();
    for some in files.chunks(AT_ONCE) {
        let made: Vec<Option<PathBuf>> = std::thread::scope(|s| {
            let all: Vec<_> = some.iter().map(|(_, rel)| s.spawn(move || small(root, rel))).collect();
            all.into_iter().map(|t| t.join().ok().flatten()).collect()
        });
        for ((i, _), p) in some.iter().zip(made) {
            if let Some(p) = p {
                lines.push(format!("  - {} ({}): {}", g.nodes[*i].label, g.nodes[*i].id, line(&p)));
            }
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "Faces, only when your own instructions say that this chat shows pictures (else leave them out): every answer begins with the picture of the one who speaks, copied exactly from here, alone on the line directly above the name label. The same for each one when several speak. When somebody has no picture here, do not mention that.\n{}",
            lines.join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_says_it_before_the_rules() {
        for (rules, room, want) in [("", "", false), (MARK, "", true), (OFF, "", false), (MARK, OFF, false), (OFF, MARK, true), ("", MARK, true)] {
            assert_eq!(wanted(&format!("- x {rules}\n"), &format!("# y\n{room}")), want, "{rules:?} {room:?}");
        }
    }

    #[test]
    fn any_path_is_one_address() {
        let sep = std::path::MAIN_SEPARATOR.to_string();
        let path = format!("{}:/my team (1)/100% #1?/\u{C11C}\u{ACE0}/a_b-c.webp", "C").replace('/', &sep);
        assert_eq!(line(Path::new(&path)).replacen("C:", "", 1), "![](/my%20team%20%281%29/100%25%20%231%3F/\u{C11C}\u{ACE0}/a_b-c.webp)");
        #[cfg(unix)]
        assert_eq!(line(Path::new("/a\\b/<c>.webp")), "![](/a%5Cb/%3Cc%3E.webp)");
    }
}
