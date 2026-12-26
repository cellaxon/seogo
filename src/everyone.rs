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

/// The words of a language, from the table `[everyone]` of its file (the one of
/// `en.toml` says what each is).
struct Words {
    here: Regex,
    all: Regex,
    others: Regex,
    /// Both of you, three of you, ...: from two on.
    numbers: Vec<Regex>,
    opinion: Regex,
    not: Regex,
    quoted: Regex,
    alone: Regex,
    no_subject: Regex,
}

impl Words {
    fn of(lang: &str) -> Result<Words, String> {
        let get = |k: &str| text::sentence_of(Some(lang), &format!("everyone.{k}")).ok_or_else(|| format!("{lang}: everyone.{k} is missing"));
        let make = |k: &str, text: String| {
            // a line is one of several
            let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
            Regex::new(&format!("(?i){}", lines.join("|"))).map_err(|e| format!("{lang}: everyone.{k}: {e}"))
        };
        let (noun, asks) = (get("noun")?, get("asks")?);
        let opinion = get("opinion")?.replace("{noun}", &noun);
        let any = opinion.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("|");
        let asks = asks.replace("{noun}", &noun).replace("{opinion}", &any);
        let who = |names: &str| Ok::<_, String>(get("who")?.replace("{names}", &get(names)?));
        // a line without {who} has words of its own for everyone
        let of_some = |names: &str| {
            let lines: Vec<&str> = asks.lines().filter(|l| l.contains("{who}")).collect();
            make(names, lines.join("\n").replace("{who}", &who(names)?))
        };
        Ok(Words {
            here: make("here", get("here")?)?,
            all: make("asks", asks.replace("{who}", &who("people")?))?,
            others: of_some("others")?,
            numbers: ["two", "three", "four", "five"].into_iter().map(of_some).collect::<Result<_, _>>()?,
            opinion: make("opinion", opinion)?,
            not: make("not", get("not")?)?,
            quoted: make("quoted", get("quoted")?)?,
            alone: make("alone", get("alone")?)?,
            no_subject: make("no_subject", get("no_subject")?)?,
        })
    }
}

/// (That all of them can be read is tested below.)
static WORDS: LazyLock<Vec<Words>> = LazyLock::new(|| text::languages().filter_map(|l| Words::of(l).ok()).collect());

/// A line without what is quoted in it: that is said by, or to, somebody else.
fn unquoted(line: &str) -> String {
    const MARKS: [(char, char); 6] =
        [('"', '"'), ('\u{201C}', '\u{201D}'), ('\u{2018}', '\u{2019}'), ('\u{300C}', '\u{300D}'), ('\u{300E}', '\u{300F}'), ('\'', '\'')];
    let c: Vec<char> = line.chars().collect();
    let letter = |i: Option<usize>| i.and_then(|i| c.get(i)).is_some_and(|c| c.is_alphanumeric());
    let (mut out, mut at) = (String::new(), 0);
    while at < c.len() {
        out.push(c[at]);
        if let Some((open, close)) = MARKS.into_iter().find(|(open, _)| *open == c[at]) {
            // it's, the others'
            let (single, begun) = (open == '\'', !letter(at.checked_sub(1)));
            let end = (at + 1..c.len()).find(|i| c[*i] == close && !(single && letter(Some(i + 1))));
            if let Some(end) = end.filter(|_| !single || begun) {
                out.push(close);
                at = end;
            }
        }
        at += 1;
    }
    out
}

/// The sentences of a message, without what is quoted in it.
fn sentences(message: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in speaker::own_text(message).lines() {
        let from = out.len();
        for s in unquoted(line).split_inclusive(['.', '?', '!', '\u{2026}', '\u{3002}', '\u{FF1F}', '\u{FF01}']) {
            // a client may pass the message on without its quotation marks: What does everyone think? in Korean
            if out.len() > from && WORDS.iter().any(|w| w.quoted.is_match(s)) {
                out.pop();
            }
            out.push(s.trim().to_string());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Whether a message asks everyone for an opinion, in any language there are words
/// for. `here`: how many people work in the room. A task ("delete all of them",
/// "translate all of it") is no question: better one answer than one from each.
pub fn asks(message: &str, here: usize) -> Option<Asked> {
    let text: String = util::nfc(message).chars().take(speaker::MAX_TEXT).collect();
    let all = sentences(&text);
    let opinion = |s: &str| WORDS.iter().any(|w| w.opinion.is_match(s) && !w.not.is_match(s));
    all.iter().enumerate().find_map(|(i, s)| {
        // "Everyone!" belongs to the sentence beside it
        let beside = || i.checked_sub(1).into_iter().chain([i + 1]).filter_map(|n| all.get(n)).any(|s| opinion(s));
        if WORDS.iter().any(|w| w.alone.is_match(s)) && beside() {
            return Some(Asked::All);
        }
        WORDS.iter().find_map(|w| {
            let s = w.here.replace_all(s, "");
            if w.not.is_match(&s) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A table that cannot be read would turn a language off without a word.
    #[test]
    fn the_words_of_every_language_are_read() {
        let broken: Vec<String> = text::languages().filter_map(|l| Words::of(l).err()).collect();
        assert_eq!((broken, WORDS.len()), (vec![], text::languages().count()));
    }

    #[test]
    fn quotes_are_left_out_and_apostrophes_are_not() {
        for (line, want) in [
            ("Say \"hello all\" now", "Say \"\" now"),
            ("Is 'this one' it?", "Is '' it?"),
            ("everyone's and the others' views, isn't it", "everyone's and the others' views, isn't it"),
            ("5\" wide", "5\" wide"),
            ("\u{201C}a\u{201D} b \u{300C}c\u{300D}", "\u{201C}\u{201D} b \u{300C}\u{300D}"),
        ] {
            assert_eq!(unquoted(line), want);
        }
    }
}
