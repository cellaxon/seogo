//! The message that tells the helper on another computer how it works, and as whom it speaks.
//!
//! The agent of the main bot sends it as it is: a text that an agent copies out gets shorter and other
//! words on the way. So seogo writes all of it into a file of this PC, with the card of this person, and
//! never a memory, a rule or anything about the user.

use crate::config::Config;
use crate::graph::Node;
use crate::store::Workspace;
use crate::{bundle, connect, convert, faces, guide, persona, util};
use std::time::Duration;

/// As whom the helper speaks with the user.
pub enum Who<'a> {
    /// As before: only the way it works is sent.
    AsItIs,
    /// As itself: whoever was there comes home.
    Nobody,
    Person {
        name: &'a str,
        /// The name label, when it is not the label of the node.
        label: Option<&'a str>,
        /// In which languages they answer, when a rule says it: rules do not go along.
        speaks: Option<&'a str>,
        /// Texts that go along with the card, by name.
        docs: &'a [String],
        face: bool,
        /// When an automation of the helper sends what waits to be told, once a day (`21:00`).
        daily: Option<&'a str>,
    },
}

/// The folder of the messages in the state of this PC, and how long one is kept.
const DIR: &str = "helper";
const KEPT: Duration = Duration::from_secs(86_400);

/// The first and the last line of what seogo wrote into the instructions of a helper: the next message
/// takes the place of all between them, whatever headings the text of somebody has.
const BEGIN: &str = "<!-- helper:begin -->";
const END: &str = "<!-- helper:end -->";

/// Write the message of the bot `from`, and say where it is.
pub fn message(ws: &Workspace, lang: Option<&str>, from: &str, who: &Who) -> Result<serde_json::Value, String> {
    let set = std::env::var("SEOGO_LANG").ok();
    let l = crate::summary::text::language(lang.or(set.as_deref()));
    let all = guide::reaching();
    let a = guide::connected(ws, &all).or(all.first()).ok_or("no program reaches other computers")?;
    let (texts, command) = a.computers(l);
    let say = |part: &str, values: &[(&str, &str)]| guide::fill(texts, part, &[values, &[("command", command)]].concat());
    let main = one_line("--from", from)?;
    // (it stands in a command that the helper runs)
    connect::plain_value("--from", &main, 80)?;
    if main.ends_with('\\') {
        return Err("--from must not end with a \\".into());
    }

    let mut text = format!("{}\n\n{}", say("role", &[]), say("role-main", &[("main", &main)]));
    let (mut more, mut out) = (Vec::new(), serde_json::json!({}));
    let yes = match who {
        Who::AsItIs => say("message-work", &[]),
        Who::Nobody => {
            more.extend([say("message-before", &[]), say("message-after-home", &[]), say("message-no-daily", &[])]);
            say("message-home", &[])
        }
        Who::Person { name, label, speaks, docs, face, daily } => {
            if let Some(t) = daily.filter(|t| !is_time(t)) {
                return Err(format!("--daily must be a time like 21:00, got {t:?}"));
            }
            let s = ws.snapshot()?;
            let (cfg, g) = (&s.cfg, &s.graph);
            let types = persona::people_types(cfg);
            // (without a type every node would do)
            if types.is_empty() {
                return Err("this workspace has no people".into());
            }
            let n = &g.nodes[bundle::resolve(g, name, &types)?];
            if !persona::working(cfg, n) {
                return Err(format!("{} ({}) does not work here now (status: {}), so they cannot go along", n.label, n.id, persona::status(cfg, n)));
            }
            let label = label.unwrap_or(&n.label).trim();
            // (it stands in `**<label>**:`)
            if label.is_empty() || label.ends_with(':') || label.contains(|c: char| c.is_control() || matches!(c, '*' | '`')) {
                return Err(format!("{label:?} cannot be the name label: give --label as one line of plain text, without * ` or a : at the end"));
            }
            let speaks = speaks.map_or_else(|| Ok(say("who-speaks", &[])), |t| one_line("--speaks", t))?;
            let (docs, left, about) = texts_of(cfg, n, docs)?;
            let pictures = faces::Pictures::new(&ws.root, cfg, g);
            let picture = pictures.of(n).filter(|_| *face);
            let face = picture.and_then(|rel| faces::small_in(&ws.root, &rel, pictures.square(&rel), convert::SMALL_PATIENT));
            let file = face.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().to_string());
            let shown = Some(n.get_str("name")).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| n.label.clone());
            let its_face = file.as_ref().map(|f| format!("\n{}", say("who-face", &[("file", f), ("name", &faces::plain_name(&shown))]))).unwrap_or_default();
            let values = [("label", label), ("main", &main), ("speaks", &speaks), ("face", &its_face), ("text", &about)];
            text += &format!("\n\n{}", say("who", &values));
            let keep = file.as_ref().map(|f| format!(" {}", say("message-keep", &[("file", f)]))).unwrap_or_default();
            more.extend([say("message-before", &[]), say("message-after", &[("keep", &keep)]), say("message-no-daily", &[])]);
            more.extend(daily.map(|t| say("message-daily", &[("time", t)])));
            more.extend(file.as_ref().map(|f| say("message-face", &[("file", f)])));
            out = serde_json::json!({
                "person": bundle::target_json(n),
                "label": label,
                "docs": docs,
                "left_here": left,
                "face": face.map(|p| util::slash_path(&p)),
            });
            say("message-person", &[("label", label)])
        }
    };
    let more = more.iter().map(|m| format!(" {m}")).collect::<String>();
    // (the helper may have them in another language)
    let heading = |part: &str| {
        let of = |l| guide::fill(a.computers(l).0, part, &[]).lines().next().map(|h| format!("`{}`", h.trim_start_matches(['#', ' '])));
        guide::languages().filter_map(of).collect::<Vec<_>>().join(" / ")
    };
    if [BEGIN, END].iter().any(|m| text.contains(m)) {
        return Err(format!("a text that should go along has the line {BEGIN} or {END}, which marks where it begins or ends there: take it out first"));
    }
    let text = format!("{BEGIN}\n{text}\n{END}");
    let (work, who) = (heading("role"), heading("who"));
    let values = [("main", main.as_str()), ("yes", &yes), ("begin", BEGIN), ("end", END), ("work", &work), ("who", &who), ("more", &more), ("text", &text)];
    let whole = say("message", &values) + "\n";

    let dir = crate::txn::local_folder(&ws.root, &[DIR], true)?;
    for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let late = || f.metadata().ok()?.modified().ok()?.elapsed().ok();
        // (agents put texts of their own beside them)
        let ours = f.file_name().to_str().and_then(|n| n.strip_suffix(".md")).is_some_and(|n| faces::is_hash(n, 16));
        if ours && late().is_some_and(|t| t > KEPT) {
            let _ = std::fs::remove_file(f.path());
        }
    }
    let file = dir.join(format!("{}.md", &crate::txn::sha256(whole.as_bytes())[..16]));
    // (its name is that of its text: what is there already is the same one, also when another chat asked for it)
    if !std::fs::read(&file).is_ok_and(|b| b == whole.as_bytes()) {
        let put = util::replace_file(&file, whole.as_bytes());
        put.or_else(|e| if std::fs::read(&file).is_ok_and(|b| b == whole.as_bytes()) { Ok(()) } else { Err(e) })?;
    }
    out["message"] = util::slash_path(&file).into();
    out["bytes"] = whole.len().into();
    Ok(out)
}

/// Two digits, a colon, two digits: it stands in a command that the helper runs.
fn is_time(t: &str) -> bool {
    let shape = t.len() == 5 && t.bytes().enumerate().all(|(i, b)| if i == 2 { b == b':' } else { b.is_ascii_digit() });
    shape && crate::schedule::parse_hhmm(t).is_ok()
}

fn one_line(what: &str, text: &str) -> Result<String, String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() { Err(format!("{what} is empty")) } else { Ok(text) }
}

/// What goes along of the texts of this person: the card, which is what `default_docs` names, and of those
/// that a room has beside it only what is asked for (`more`). The names of both, and the text. Nobody can tell
/// by a name what stands in the others, and it may be what somebody remembers.
fn texts_of(cfg: &Config, n: &Node, more: &[String]) -> Result<(Vec<String>, Vec<String>, String), String> {
    let memories = cfg.memory.as_ref().map(|m| (&m.path, &m.import));
    let is_memory = |d: &crate::graph::Doc| {
        memories.is_some_and(|(path, import)| {
            let all = import.docs.iter().chain(&import.split_docs).chain(import.doc_tags.keys());
            d.path.starts_with(&format!("{}/", path.trim_end_matches('/'))) || all.into_iter().any(|m| *m == d.name)
        })
    };
    let there = |name: &&String| n.doc(name).is_some_and(|d| !is_memory(d) && !util::is_blank(&d.text()));
    let card = cfg.types.iter().find(|t| t.name == n.ty).map(|t| t.default_docs.as_slice()).unwrap_or_default();
    let mut docs: Vec<String> = card.iter().filter(there).cloned().collect();
    let mut left: Vec<String> = Vec::new();
    for d in guide::room_cases(cfg).into_iter().flat_map(|c| &c.docs).filter(there) {
        if !docs.contains(d) && !left.contains(d) {
            left.push(d.clone());
        }
    }
    for d in more.iter().filter(|d| !docs.contains(*d)).collect::<Vec<_>>() {
        let Some(i) = left.iter().position(|l| l == d) else {
            return Err(format!(
                "--doc {d}: no text of {} ({}) with this name can go along{}",
                n.label,
                n.id,
                if left.is_empty() { String::new() } else { format!("; there are {}", left.join(", ")) }
            ));
        };
        docs.push(left.remove(i));
    }
    if docs.is_empty() {
        let hint = if left.is_empty() { String::new() } else { format!(" in `default_docs` of their type; name one with --doc: {}", left.join(", ")) };
        return Err(format!("{} ({}) has no text that says how they speak{hint}", n.label, n.id));
    }
    let text = docs.iter().filter_map(|d| n.doc(d)).map(|d| under(&d.text())).collect::<Vec<_>>().join("\n\n");
    Ok((docs, left, text))
}

/// A text whose headings stand below the one of the section that it comes into (`##`), so that it reads
/// as a part of it. Where it ends does not depend on that ([`END`]).
fn under(text: &str) -> String {
    let heading = |l: &str| {
        let n = l.bytes().take_while(|b| *b == b'#').count();
        ((1..=6).contains(&n) && l[n..].starts_with([' ', '\t'])).then_some(n)
    };
    let lines = || {
        let mut code = false;
        text.trim().lines().map(move |l| {
            let fence = l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~");
            code ^= fence;
            (l, if code || fence { None } else { heading(l) })
        })
    };
    let down = 3_usize.saturating_sub(lines().filter_map(|(_, n)| n).min().unwrap_or(3));
    let one = |(l, n): (&str, Option<usize>)| n.map_or_else(|| l.to_string(), |n| format!("{}{}", "#".repeat((n + down).min(6)), &l[n..]));
    lines().map(one).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_stays_inside_its_section() {
        assert_eq!(super::under("# Ben\n\n- x\n## Likes\n```\n# no heading\n```\n#tag\n"), "### Ben\n\n- x\n#### Likes\n```\n# no heading\n```\n#tag");
        assert_eq!(super::under("#### deep"), "#### deep");
    }
}
