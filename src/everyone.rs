//! A question to everyone: whether a message asks one, and who answers it.
//!
//! It counts only in rooms whose document has the comment [`MARK`]. A room with
//! a rule of its own does not have it, and an older seogo reads past it.

use crate::config::{CaseDef, Config};
use crate::graph::Graph;
use crate::speaker::{self, Why};
use crate::summary::text;
use crate::util;
use regex::Regex;
use std::sync::LazyLock;

/// In a room's document: a question to everyone is answered by everyone.
pub const MARK: &str = "<!-- seogo:everyone -->";

/// Everyone answers in a room with this many people who work.
const EVERYONE_UP_TO: usize = 5;

/// This many answer in a larger one, at most two of them for the subject.
const SOME: usize = 3;
const FOR_THE_SUBJECT: usize = 2;

/// Whom a message asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    All,
    /// Those who have not answered yet.
    Others,
}

/// Whether questions to everyone count in a room: `document` is its text, `here` how many work in it.
pub fn counts(case: &CaseDef, document: &str, here: usize) -> bool {
    here > 1 && case.pick_random.is_none() && case.people.as_deref() != Some("full") && document.contains(MARK)
}

/// Whether only some of a room with this many people answer.
pub fn large(here: usize) -> bool {
    here > EVERYONE_UP_TO
}

/// The words of a language, from the table `[everyone]` of its file.
struct Words {
    /// Left out before the others are looked for.
    here: Regex,
    all: Regex,
    others: Regex,
    /// Both of you, three of you, ...: from two on.
    numbers: Vec<Regex>,
    opinion: Regex,
    not: Regex,
    alone: Regex,
    no_subject: Regex,
}

static WORDS: LazyLock<Vec<Words>> = LazyLock::new(|| {
    let of = |lang: &str| {
        let get = |k: &str| Regex::new(&text::sentence_of(Some(lang), &format!("everyone.{k}"))?).ok();
        Some(Words {
            here: get("here")?,
            all: get("all")?,
            others: get("others")?,
            numbers: ["two", "three", "four", "five"].into_iter().map(get).collect::<Option<_>>()?,
            opinion: get("opinion")?,
            not: get("not")?,
            alone: get("alone")?,
            no_subject: get("no_subject")?,
        })
    };
    text::languages().filter_map(of).collect()
});

/// The sentences of a message, without what is quoted in it.
fn sentences(message: &str) -> Vec<String> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in message.lines() {
        let start = line.trim_start();
        if start.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && !start.starts_with('>') {
            out.extend(line.split_inclusive(['.', '?', '!', '\u{2026}', '\u{3002}', '\u{FF1F}', '\u{FF01}']).map(|s| s.trim().to_string()));
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Whether a message asks everyone for an opinion, in any language there are words
/// for. `here`: how many people work in the room. Only a sentence that has both
/// everyone and an opinion counts: "delete all of them" is no question.
pub fn asks(message: &str, here: usize) -> Option<Asked> {
    let text: String = util::nfc(message).chars().take(speaker::MAX_TEXT).collect();
    let all = sentences(&text);
    let mut looked: Vec<String> = Vec::new();
    for (i, s) in all.iter().enumerate() {
        if WORDS.iter().any(|w| w.alone.is_match(s)) {
            // "Everyone!" belongs to the sentence beside it
            looked.extend(i.checked_sub(1).map(|p| format!("{} {s}", all[p])));
            looked.extend(all.get(i + 1).map(|n| format!("{s} {n}")));
        } else {
            looked.push(s.clone());
        }
    }
    looked.iter().find_map(|s| {
        WORDS.iter().find_map(|w| {
            let s = w.here.replace_all(s, "");
            if w.not.is_match(&s) || !w.opinion.is_match(&s) {
                None
            } else if w.others.is_match(&s) {
                Some(Asked::Others)
            } else {
                let number = here.checked_sub(2).and_then(|n| w.numbers.get(n));
                (w.all.is_match(&s) || number.is_some_and(|n| n.is_match(&s))).then_some(Asked::All)
            }
        })
    })
}

/// Whether a word only says that everyone is asked for an opinion, so that it is no subject.
fn no_subject(word: &str) -> bool {
    WORDS.iter().any(|w| w.no_subject.is_match(word))
}

/// Who answers a question to everyone: `people` work in the room, `had` have answered.
pub fn who(cfg: &Config, g: &Graph, case: &CaseDef, people: &[usize], had: &[usize], message: &str, asked: Asked) -> (Vec<usize>, Why) {
    let mut free: Vec<usize> = people.to_vec();
    if asked == Asked::Others {
        free.retain(|i| !had.contains(i));
        if free.is_empty() {
            free = people.to_vec();
        }
    }
    let why = |some: Why| if asked == Asked::Others { Why::Others } else { some };
    if !large(people.len()) || free.len() <= SOME {
        return (free, why(Why::Everyone));
    }
    let words = speaker::subject_words(message).into_iter().filter(|w| !no_subject(w)).collect();
    util::shuffle(&mut free);
    let mut chosen = speaker::experts(cfg, g, case, people, &free, words, FOR_THE_SUBJECT);
    free.retain(|i| !chosen.contains(i));
    // who has answered already comes last
    free.sort_by_key(|i| had.contains(i));
    free.truncate(SOME - chosen.len());
    chosen.append(&mut free);
    (chosen, why(Why::Some))
}
