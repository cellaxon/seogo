//! Names in texts: whether a word is the name of somebody, how Korean goes on
//! after it, and one name in place of another.
//!
//! A name is replaced only where it is certain that it is that person. Every
//! other place is returned with its line, for a person to choose. So a whole name of one
//! word, as most rooms have, is certain only in the folder of whoever has it, in a path
//! and where a field has it: elsewhere it may be that word.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub(crate) fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

/// The consonant a syllable ends in: 0 for none, 8 for "l".
fn final_of(c: char) -> u32 {
    if is_hangul(c) { (c as u32 - 0xAC00) % 28 } else { 0 }
}

/// The syllable ends in a consonant.
pub(crate) fn has_final(c: char) -> bool {
    final_of(c) > 0
}

/// How a call writes a name that ends in "i" behind a consonant: without it,
/// so that <name>i becomes <name>-a.
pub(crate) fn without_i(name: &str) -> Option<&str> {
    name.strip_suffix('\u{C774}').filter(|n| n.chars().last().is_some_and(has_final))
}

/// The common Korean surnames of one syllable: gim i bak choe jeong gang jo
/// yun jang im han o seo sin gwon hwang an song ryu yu jeon hong go mun yang
/// son bae baek heo nam sim no ha gwak seong cha ju u gu min jin na ji eom
/// chae won cheon bang gong hyeon ham.
const SURNAMES: &str = "\u{AE40}\u{C774}\u{BC15}\u{CD5C}\u{C815}\u{AC15}\u{C870}\u{C724}\u{C7A5}\u{C784}\u{D55C}\u{C624}\u{C11C}\u{C2E0}\u{AD8C}\u{D669}\u{C548}\u{C1A1}\u{B958}\u{C720}\u{C804}\u{D64D}\u{ACE0}\u{BB38}\u{C591}\u{C190}\u{BC30}\u{BC31}\u{D5C8}\u{B0A8}\u{C2EC}\u{B178}\u{D558}\u{ACFD}\u{C131}\u{CC28}\u{C8FC}\u{C6B0}\u{AD6C}\u{BBFC}\u{C9C4}\u{B098}\u{C9C0}\u{C5C4}\u{CC44}\u{C6D0}\u{CC9C}\u{BC29}\u{ACF5}\u{D604}\u{D568}";

/// Of two syllables: namgung hwangbo jegal seonu dokgo sagong.
const SURNAMES_2: [&str; 6] = ["\u{B0A8}\u{AD81}", "\u{D669}\u{BCF4}", "\u{C81C}\u{AC08}", "\u{C120}\u{C6B0}", "\u{B3C5}\u{ACE0}", "\u{C0AC}\u{ACF5}"];

/// Whether a whole name may be an ordinary word too: one word that is no Korean name with
/// its surname.
fn may_be_a_word(name: &str) -> bool {
    !name.trim().contains(' ') && given_name(name).is_none()
}

/// First words that are not a first name.
pub(crate) const NOT_FIRST: [&str; 8] = ["the", "a", "an", "mr", "mrs", "ms", "dr", "team"];

/// The given name of a Korean name with its surname.
pub(crate) fn given_name(name: &str) -> Option<String> {
    let c: Vec<char> = name.chars().collect();
    if !c.iter().all(|c| is_hangul(*c)) {
        return None;
    }
    let one = c.len() == 3 && SURNAMES.contains(c[0]);
    let two = c.len() == 4 && SURNAMES_2.iter().any(|s| name.starts_with(s));
    (one || two).then(|| c[c.len() - 2..].iter().collect())
}

/// What somebody with this name is called: the given name of a Korean one, the
/// first word of a name of two or three words.
pub(crate) fn called_by(name: &str) -> Option<String> {
    if let Some(g) = given_name(name) {
        return Some(g);
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    let plain = words.iter().all(|w| w.chars().all(|c| c.is_alphabetic() || matches!(c, '-' | '.' | '\'')));
    let first = words.first()?;
    ((2..=3).contains(&words.len()) && plain && !NOT_FIRST.contains(&first.to_lowercase().trim_end_matches('.'))).then(|| first.to_string())
}

/// Particles that may follow a name: eun neun i ga eul reul ui e ege ege-neun
/// ege-do kke kkeseo hante hante-do wa gwa rang irang do man ro euro rago
/// irago hago cheoreom boda buteo kkaji.
pub(crate) const PARTICLES: [&str; 30] = [
    "\u{C740}",
    "\u{B294}",
    "\u{C774}",
    "\u{AC00}",
    "\u{C744}",
    "\u{B97C}",
    "\u{C758}",
    "\u{C5D0}",
    "\u{C5D0}\u{AC8C}",
    "\u{C5D0}\u{AC8C}\u{B294}",
    "\u{C5D0}\u{AC8C}\u{B3C4}",
    "\u{AED8}",
    "\u{AED8}\u{C11C}",
    "\u{D55C}\u{D14C}",
    "\u{D55C}\u{D14C}\u{B3C4}",
    "\u{C640}",
    "\u{ACFC}",
    "\u{B791}",
    "\u{C774}\u{B791}",
    "\u{B3C4}",
    "\u{B9CC}",
    "\u{B85C}",
    "\u{C73C}\u{B85C}",
    "\u{B77C}\u{ACE0}",
    "\u{C774}\u{B77C}\u{ACE0}",
    "\u{D558}\u{ACE0}",
    "\u{CC98}\u{B7FC}",
    "\u{BCF4}\u{B2E4}",
    "\u{BD80}\u{D130}",
    "\u{AE4C}\u{C9C0}",
];

/// The titles that make a name a person: nim, ssi, ssaem.
pub(crate) const TITLES: [char; 3] = ['\u{B2D8}', '\u{C528}', '\u{C324}'];

pub(crate) fn particle(s: &str) -> bool {
    s.is_empty() || PARTICLES.contains(&s)
}

/// The Hangul syllables from `at` on.
pub(crate) fn hangul_run(text: &[char], at: usize) -> String {
    text[at.min(text.len())..].iter().take_while(|c| is_hangul(**c)).collect()
}

pub(crate) fn joins(text: &[char], at: usize) -> bool {
    // `Ada-style`, `ada_bot` and `@ada.example` are other words
    matches!(text.get(at), Some('-' | '_' | '.')) && text.get(at + 1).is_some_and(|c| c.is_alphanumeric())
}

// ------------------------------------------------------------ what is said

thread_local! {
    /// What there is to say about names that the call on this thread asked for.
    static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Note something for the answer of this call.
pub(crate) fn note(text: Option<String>) {
    let Some(text) = text else { return };
    NOTES.with(|n| {
        let mut n = n.borrow_mut();
        if !n.contains(&text) {
            n.push(text);
        }
    });
}

/// What was noted since the last time.
pub(crate) fn noted() -> Vec<String> {
    NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

// ------------------------------------------------------------ what follows

/// What is written one way behind a consonant and another way behind a vowel:
/// eun/neun i/ga eul/reul gwa/wa a/ya, irang ina imyeo irago iraneun ieyo ieotda
/// and the same without "i" (ieyo becomes yeyo, ieotda yeotda).
const PAIRS: [(&str, &str); 14] = [
    ("\u{C740}", "\u{B294}"),
    ("\u{C774}", "\u{AC00}"),
    ("\u{C744}", "\u{B97C}"),
    ("\u{ACFC}", "\u{C640}"),
    ("\u{C544}", "\u{C57C}"),
    ("\u{C774}\u{B791}", "\u{B791}"),
    ("\u{C774}\u{B098}", "\u{B098}"),
    ("\u{C774}\u{BA70}", "\u{BA70}"),
    ("\u{C774}\u{B77C}\u{ACE0}", "\u{B77C}\u{ACE0}"),
    ("\u{C774}\u{B77C}\u{B294}", "\u{B77C}\u{B294}"),
    ("\u{C774}\u{B77C}", "\u{B77C}"),
    ("\u{C774}\u{C5D0}\u{C694}", "\u{C608}\u{C694}"),
    ("\u{C774}\u{C5C8}\u{B2E4}", "\u{C600}\u{B2E4}"),
    ("\u{C774}\u{C5C8}\u{C5B4}\u{C694}", "\u{C600}\u{C5B4}\u{C694}"),
];

/// The same behind either: ui e ege ege-neun ege-do ege-seo ege-man kke kkeseo
/// kkeseo-neun hante hante-neun hante-do hante-seo do man man-eun man-i boda
/// cheoreom buteo kkaji hago kkaji-do majeo jocha mada bakke.
const SAME: [&str; 26] = [
    "\u{C758}",
    "\u{C5D0}",
    "\u{C5D0}\u{AC8C}",
    "\u{C5D0}\u{AC8C}\u{B294}",
    "\u{C5D0}\u{AC8C}\u{B3C4}",
    "\u{C5D0}\u{AC8C}\u{C11C}",
    "\u{C5D0}\u{AC8C}\u{B9CC}",
    "\u{AED8}",
    "\u{AED8}\u{C11C}",
    "\u{AED8}\u{C11C}\u{B294}",
    "\u{D55C}\u{D14C}",
    "\u{D55C}\u{D14C}\u{B294}",
    "\u{D55C}\u{D14C}\u{B3C4}",
    "\u{D55C}\u{D14C}\u{C11C}",
    "\u{B3C4}",
    "\u{B9CC}",
    "\u{B9CC}\u{C740}",
    "\u{B9CC}\u{C774}",
    "\u{BCF4}\u{B2E4}",
    "\u{CC98}\u{B7FC}",
    "\u{BD80}\u{D130}",
    "\u{AE4C}\u{C9C0}",
    "\u{D558}\u{ACE0}",
    "\u{B9C8}\u{C800}",
    "\u{C870}\u{CC28}",
    "\u{BC16}\u{C5D0}",
];

/// Also only behind a consonant with "i": ida iya.
const WITH_I: [&str; 2] = ["\u{B2E4}", "\u{C57C}"];

/// How the Hangul right behind a name goes on when another name takes its place.
/// None: it is no ending that is known. A new name in other letters keeps what is
/// there: how it sounds at the end cannot be told ([`is_open`]).
pub(crate) fn ending(run: &str, new_last: char) -> Option<String> {
    if run.is_empty() {
        return Some(String::new());
    }
    let titled = run.strip_prefix(TITLES).is_some_and(|r| particle(r) || SAME.contains(&r));
    if titled || SAME.contains(&run) {
        return Some(run.into());
    }
    let pair = PAIRS.iter().find(|(w, wo)| run == *w || run == *wo);
    let ro = matches!(run, "\u{B85C}" | "\u{C73C}\u{B85C}");
    // <name>i-neun: the "i" of a given name that ends in a consonant
    let rest = run.strip_prefix('\u{C774}').filter(|r| {
        let title = r.strip_prefix(TITLES).is_some_and(particle);
        title || SAME.contains(r) || WITH_I.contains(r) || *r == "\u{B85C}" || PAIRS.iter().any(|(_, wo)| r == wo)
    });
    if !(pair.is_some() || ro || rest.is_some()) {
        return None;
    }
    if !is_hangul(new_last) {
        return Some(run.into());
    }
    Some(match (pair, has_final(new_last)) {
        _ if ro => if matches!(final_of(new_last), 0 | 8) { "\u{B85C}" } else { "\u{C73C}\u{B85C}" }.into(),
        (Some((w, _)), true) => (*w).into(),
        (Some((_, wo)), false) => (*wo).into(),
        (None, true) => run.into(),
        (None, false) => rest.unwrap_or(run).into(),
    })
}

/// Whether an ending behind this name depends on how it sounds, which its letters
/// do not say.
fn is_open(run: &str, new_last: char) -> bool {
    !is_hangul(new_last) && !run.is_empty() && !SAME.contains(&run) && !run.starts_with(TITLES)
}

// ------------------------------------------------------------ replacing

/// What a word is to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    /// The whole name, also in other letters, and a label.
    Full,
    /// What they are called.
    Given,
    /// The name in the names of their folders.
    Slug,
    /// A part of that, alone.
    Part,
    /// Another name.
    Alias,
}

/// One old word and what takes its place.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Word {
    /// Whose it is: the place in the list of those who are renamed.
    pub who: usize,
    pub kind: Kind,
    pub old: String,
    pub new: String,
    /// Somebody else has this name too.
    #[serde(default)]
    pub shared: bool,
}

/// The words that are replaced, all of them at once: what took the place of a
/// word is not looked at again, so two people can take each other's names.
/// Its letters, and what it becomes (None: it is the name of somebody else).
type Known = (Vec<char>, Option<Word>);

pub(crate) struct Words {
    /// By the first character, the longest first.
    by_first: HashMap<char, Vec<Known>>,
}

/// Where a text is.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Place {
    /// In the folder or the memory of this one: there a short name is theirs.
    pub of: Option<usize>,
    /// A field, the name of a file, or a line that a check compares: every word of
    /// this one is replaced.
    pub sure: bool,
}

/// A place that a person has to look at.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spot {
    /// From 1.
    pub line: usize,
    pub who: usize,
    /// The old word that stands there.
    pub word: String,
    pub before: String,
    /// The line with this one word replaced.
    pub after: String,
    pub why: &'static str,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Rewritten {
    pub text: String,
    /// How many were replaced.
    pub count: usize,
    /// Those that were not: `chosen` said no.
    pub ask: Vec<Spot>,
    /// Lines (as they are now) where the ending may not fit the new name.
    pub read: Vec<String>,
    /// How often a word was seen where it is part of an address or another word.
    pub left: usize,
}

const SHORT: &str = "a short name may be somebody else or an ordinary word";
const WORD: &str = "the name is one word, which may be an ordinary word too";
const SHARED: &str = "somebody else has this name too";
const TAIL: &str = "the word goes on after the name";
const CODE: &str = "it is in code or in a quote";
const DIGIT: &str = "a number follows";

impl Words {
    /// `others`: the names of everybody else. Where one of them is written, none of
    /// the words is looked for inside.
    pub fn new(words: &[Word], others: impl IntoIterator<Item = String>) -> Words {
        let mut by_first: HashMap<char, Vec<Known>> = HashMap::new();
        let mut add = |old: &str, w: Option<Word>| {
            let old: Vec<char> = crate::util::nfc(old).chars().collect();
            if let Some(c) = old.first() {
                by_first.entry(*c).or_default().push((old, w));
            }
        };
        for w in words {
            add(&w.old, Some(w.clone()));
        }
        for o in others {
            add(&o, None);
        }
        for v in by_first.values_mut() {
            // of the same length the one that is replaced comes first
            v.sort_by_key(|(old, w)| (std::cmp::Reverse(old.len()), w.is_none(), w.as_ref().map(|w| w.kind)));
        }
        Words { by_first }
    }

    /// Whether any of the words may be in the text: most files have none.
    pub fn may_be_in(&self, text: &str) -> bool {
        // (between two words there may be several blanks)
        self.by_first.values().flatten().filter_map(|(_, w)| w.as_ref()).any(|w| w.old.split(' ').next().is_some_and(|o| text.contains(o)))
    }

    /// The longest word at `at` that can be a name there, and its end.
    fn at(&self, text: &[char], at: usize) -> Option<(usize, Option<&Word>)> {
        for (old, w) in self.by_first.get(&text[at]).into_iter().flatten() {
            let Some(end) = matches_at(text, at, old) else { continue };
            if starts(text, at, w.as_ref()) && stops(text, end, w.as_ref()) {
                return Some((end, w.as_ref()));
            }
        }
        None
    }

    /// `text` with the names replaced; `chosen` says it of each place that is not certain.
    pub fn rewrite(&self, text: &str, place: Place, chosen: impl FnMut(&Spot) -> bool) -> Rewritten {
        self.rewrite_lines(text, place, &HashSet::new(), chosen)
    }

    /// [`Words::rewrite`] of a text where every word in some lines (from 1) is one of
    /// this place.
    pub fn rewrite_lines(&self, text: &str, place: Place, sure: &HashSet<usize>, mut chosen: impl FnMut(&Spot) -> bool) -> Rewritten {
        let mut out = Rewritten::default();
        if !self.may_be_in(text) && !self.may_be_in(&crate::util::nfc(text)) {
            out.text = text.into();
            return out;
        }
        let mut fence = false;
        for (n, line) in text.split_inclusive('\n').enumerate() {
            let body = line.trim_end_matches(['\n', '\r']);
            let mark = body.trim_start().trim_start_matches('\u{feff}');
            let is_fence = mark.starts_with("```") || mark.starts_with("~~~");
            let code = !place.sure && (fence || is_fence || mark.starts_with('>') || body.starts_with("    ") && !mark.starts_with(['-', '*']));
            if is_fence {
                fence = !fence;
            }
            let place = Place { sure: place.sure || sure.contains(&(n + 1)), ..place };
            self.line(body, n + 1, place, code && !place.sure, &mut out, &mut chosen);
            out.text.push_str(&line[body.len()..]);
        }
        out
    }

    fn line(&self, line: &str, n: usize, place: Place, code: bool, out: &mut Rewritten, chosen: &mut impl FnMut(&Spot) -> bool) {
        if !self.may_be_in(line) && !self.may_be_in(&crate::util::nfc(line)) {
            out.text.push_str(line);
            return;
        }
        let text: Vec<char> = crate::util::nfc(line).chars().collect();
        let mut done = String::new();
        let mut at = 0;
        let mut open = false;
        // the end of the whole name of somebody, for a short one in brackets behind it
        let mut full: Option<(usize, usize)> = None;
        // (where the ending belongs that a bracket keeps from its name, the new name)
        let mut later: Option<(usize, char)> = None;
        while at < text.len() {
            if let Some((_, last)) = later.filter(|(i, _)| *i == at) {
                later = None;
                let run = hangul_run(&text, at);
                if let Some(new) = ending(&run, last) {
                    open |= is_open(&run, last);
                    done.push_str(&new);
                    at += run.chars().count();
                    continue;
                }
            }
            let Some((end, word)) = self.at(&text, at) else {
                done.push(text[at]);
                at += 1;
                continue;
            };
            let old: String = text[at..end].iter().collect();
            let Some(w) = word else {
                done.push_str(&old);
                at = end;
                continue;
            };
            // a folder name of one word may be any word: `workspace_guide` is no name
            let one_word = w.kind == Kind::Slug && !w.old.contains('-') && !place.sure;
            if in_address(&text, at, end) || one_word && in_identifier(&text, at, end) {
                out.left += 1;
                done.push_str(&old);
                at = end;
                continue;
            }
            // `**<name>**-eun`: the ending may stand behind a mark
            let marks = text[end..].iter().take_while(|c| matches!(c, '*' | '_' | '`' | '"' | '\'' | '\u{201D}' | '\u{2019}' | '~')).count();
            let marks = if text.get(end + marks).is_some_and(|c| is_hangul(*c)) { marks } else { 0 };
            let run = hangul_run(&text, end + marks);
            let hangul = matches!(w.kind, Kind::Slug | Kind::Part);
            let last = w.new.chars().last().unwrap_or(' ');
            let tail = if hangul { None } else { ending(&run, last) };
            let more = text.get(end + marks + run.chars().count()).is_some_and(|c| c.is_alphanumeric());
            let known = hangul || (tail.is_some() && !more);
            let bracket = |i: usize| text[i..].iter().position(|c| *c != ' ').map(|n| i + n).filter(|i| matches!(text[*i], '(' | '\u{FF08}'));
            let in_bracket =
                full.is_some_and(|(e, who)| who == w.who && bracket(e) == Some(at.saturating_sub(1))) && matches!(text.get(end), Some(')' | '\u{FF09}'));
            let own = place.of == Some(w.who);
            let digit = text.get(end).is_some_and(char::is_ascii_digit);
            let why = if digit {
                Some(DIGIT)
            } else if place.sure {
                (!known).then_some(TAIL)
            } else if w.kind == Kind::Slug {
                let theirs = !one_word || numbered(&text, at) || own && in_path(&text, at, end) || in_path_of(&text, at, |i| self.at(&text, i), w.who);
                (!theirs).then_some(SHORT)
            } else if w.kind == Kind::Part {
                // `people/haram/haram-1.webp`, in a path of theirs
                (!own && !in_path_of(&text, at, |i| self.at(&text, i), w.who)).then_some(SHORT)
            } else if code {
                Some(CODE)
            } else if !known {
                Some(TAIL)
            } else if w.shared && !in_bracket {
                Some(SHARED)
            } else if in_bracket || own || w.kind == Kind::Full && (!may_be_a_word(&w.old) || in_a_path(&text, at, end)) {
                None
            } else {
                Some(if w.kind == Kind::Full { WORD } else { SHORT })
            };
            let new_tail = tail.filter(|_| known).unwrap_or_else(|| run.clone());
            let marked: String = text[end..end + marks].iter().collect();
            let with = |head: &str, tail: &str| format!("{head}{}{marked}{tail}", w.new);
            let next = end + marks + if hangul { 0 } else { run.chars().count() };
            let put = with("", if hangul { "" } else { &new_tail });
            let go = match why {
                None => true,
                Some(why) => {
                    let before: String = text[..at].iter().collect();
                    let rest: String = text[next..].iter().collect();
                    let spot = Spot { line: n, who: w.who, word: w.old.clone(), before: text.iter().collect(), after: format!("{before}{put}{rest}"), why };
                    let go = chosen(&spot);
                    if !go {
                        out.ask.push(spot);
                    }
                    go
                }
            };
            if !go {
                done.push_str(&old);
                at = end;
                continue;
            }
            out.count += 1;
            done.push_str(&put);
            open |= !hangul && is_open(&run, last);
            if w.kind == Kind::Full {
                full = Some((next, w.who));
                // `<name>(<in other letters>)-eun`: the ending is that of the name
                if run.is_empty()
                    && let Some(from) = bracket(next).filter(|i| *i == next)
                    && let Some(len) = text[from..].iter().position(|c| matches!(c, ')' | '\u{FF09}'))
                {
                    later = Some((from + len + 1, last));
                }
            }
            at = next;
        }
        if open {
            out.read.push(done.clone());
        }
        out.text.push_str(&done);
    }
}

/// The end of `name` in the text at `at`; a space matches any run of blanks.
fn matches_at(text: &[char], at: usize, name: &[char]) -> Option<usize> {
    let mut i = at;
    for &c in name {
        if c == ' ' {
            let blanks = text[i..].iter().take_while(|c| matches!(c, ' ' | '\t' | '\u{A0}')).count();
            if blanks == 0 {
                return None;
            }
            i += blanks;
        } else if text.get(i) == Some(&c) {
            i += 1;
        } else {
            return None;
        }
    }
    Some(i)
}

/// Whether a name can start here: not in the middle of a word. The name of a
/// folder may have a number before it (`0002-`).
fn starts(text: &[char], at: usize, w: Option<&Word>) -> bool {
    let Some(before) = at.checked_sub(1).map(|i| text[i]) else { return true };
    let in_names = w.is_none_or(|w| matches!(w.kind, Kind::Slug | Kind::Part));
    if before.is_alphanumeric() {
        return false;
    }
    if !matches!(before, '-' | '_' | '.') || !text[at].is_ascii_alphanumeric() {
        return true;
    }
    // the word before the mark
    let word: Vec<char> = text[..at - 1].iter().rev().take_while(|c| c.is_alphanumeric()).copied().collect();
    word.is_empty() || in_names && (before != '-' || word.iter().all(char::is_ascii_digit) || w.is_some_and(|w| w.kind == Kind::Part))
}

fn stops(text: &[char], end: usize, w: Option<&Word>) -> bool {
    let Some(next) = text.get(end) else { return true };
    let last = text[end - 1];
    if is_hangul(last) {
        // what follows is looked at later: an ending, or another word
        return true;
    }
    if w.is_some_and(|w| matches!(w.kind, Kind::Slug | Kind::Part)) {
        return !next.is_alphabetic() || is_hangul(*next);
    }
    // `Ada-style`, `ada_bot`; an ending may follow a name in other letters
    (!next.is_alphanumeric() || is_hangul(*next)) && !(matches!(next, '-' | '_') && joins(text, end))
}

/// `workspace_guide`: the end of a longer name of something, not of a file.
fn in_identifier(text: &[char], at: usize, end: usize) -> bool {
    at >= 2
        && text[at - 1] == '_'
        && text[at - 2].is_alphanumeric()
        && !text.get(end).is_some_and(|c| matches!(c, '-' | '_'))
        && !(text.get(end) == Some(&'.') && text.get(end + 1).is_some_and(|c| c.is_ascii_alphanumeric()))
}

/// `0001-guide`: the name of a folder, with its number.
fn numbered(text: &[char], at: usize) -> bool {
    let digits = text[..at.saturating_sub(1)].iter().rev().take_while(|c| c.is_ascii_digit()).count();
    at >= 2 && text[at - 1] == '-' && digits > 0 && !text[..at - 1 - digits].last().is_some_and(|c| c.is_alphanumeric())
}

/// The word is a part of a path, or the beginning of the name of a file.
fn in_path(text: &[char], at: usize, end: usize) -> bool {
    let joined = |c: Option<&char>| c.is_some_and(|c| matches!(c, '/' | '\\' | '-' | '_'));
    let file = text.get(end) == Some(&'.') && text.get(end + 1).is_some_and(|c| c.is_ascii_alphanumeric());
    file || joined(text.get(end)) || at > 0 && joined(text.get(at - 1))
}

/// The word is a whole part of a path, or the name of a file in one: `rooms/<name>/<name>.md`.
/// Two words with `/` between them are not one.
fn in_a_path(text: &[char], at: usize, end: usize) -> bool {
    let part = |c: &char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '\\');
    let slash = |c: Option<&char>| matches!(c, Some('/' | '\\'));
    let start = at - text[..at].iter().rev().take_while(|c| part(c)).count();
    let stop = end + text[end..].iter().take_while(|c| part(c)).count();
    let path: String = text[start..stop].iter().map(|c| if *c == '\\' { '/' } else { *c }).collect();
    let file = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).is_some_and(|(_, ext)| (1..=5).contains(&ext.len()) && ext.is_ascii());
    let beside = slash(text.get(end)) || at > 0 && slash(text.get(at - 1));
    beside && (file || path.starts_with("./") || path.starts_with("../") || path.matches('/').count() > 1)
}

/// The word is in an address: of mail, or of a page.
fn in_address(text: &[char], at: usize, end: usize) -> bool {
    let part = |c: &char| !c.is_whitespace() && !matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | ',' | '[' | ']' | '`' | '|');
    let start = at - text[..at].iter().rev().take_while(|c| part(c)).count();
    let stop = end + text[end..].iter().take_while(|c| part(c)).count();
    let word: String = text[start..stop].iter().collect();
    let tag = text.get(at.wrapping_sub(1)) == Some(&'@') && !at.checked_sub(2).is_some_and(|i| text[i].is_alphanumeric());
    word.contains("://") || word.starts_with("www.") || (word.contains('@') && !tag)
}

/// Whether the path that has the word at `at` has the folder of the same person before it.
fn in_path_of<'a>(text: &[char], at: usize, word: impl Fn(usize) -> Option<(usize, Option<&'a Word>)>, who: usize) -> bool {
    let part = |c: &char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '\\');
    let start = at - text[..at].iter().rev().take_while(|c| part(c)).count();
    let path = &text[start..at];
    (0..path.len()).any(|i| word(start + i).is_some_and(|(end, w)| w.is_some_and(|w| w.who == who && w.kind == Kind::Slug) && text[end..at].contains(&'/')))
}

/// The name of a file or folder of `who` with the new words in it. The second
/// says that a number follows a short one: a person has to look at it.
pub(crate) fn file_name(words: &Words, name: &str, who: usize) -> (String, bool) {
    let mut asked = false;
    let r = words.rewrite(name, Place { of: Some(who), sure: true }, |_| {
        asked = true;
        false
    });
    (r.text, asked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(who: usize, kind: Kind, old: &str, new: &str) -> Word {
        Word { who, kind, old: old.into(), new: new.into(), shared: false }
    }

    /// yunharam becomes yungaon; oharam is somebody else.
    fn haram() -> Words {
        let w = [
            word(0, Kind::Full, "\u{C724}\u{D558}\u{B78C}", "\u{C724}\u{AC00}\u{C628}"),
            word(0, Kind::Given, "\u{D558}\u{B78C}", "\u{AC00}\u{C628}"),
            word(0, Kind::Full, "Yun Haram", "Yun Gaon"),
            word(0, Kind::Slug, "yun-haram", "yun-gaon"),
            word(0, Kind::Part, "haram", "gaon"),
        ];
        Words::new(&w, ["\u{C624}\u{D558}\u{B78C}", "\u{D558}\u{B78C}", "oh-haram", "Oh Haram"].map(String::from))
    }

    fn all(w: &Words, text: &str) -> String {
        w.rewrite(text, Place { of: Some(0), sure: false }, |_| true).text
    }

    fn sure(w: &Words, text: &str) -> (String, usize) {
        let r = w.rewrite(text, Place::default(), |_| false);
        (r.text, r.ask.len())
    }

    /// Every ending behind a consonant and behind a vowel, both ways.
    #[test]
    fn endings_fit_the_new_name() {
        let both = [
            ("\u{C740}", "\u{B294}"),
            ("\u{C774}", "\u{AC00}"),
            ("\u{C744}", "\u{B97C}"),
            ("\u{ACFC}", "\u{C640}"),
            ("\u{C544}", "\u{C57C}"),
            ("\u{C73C}\u{B85C}", "\u{B85C}"),
            ("\u{C774}\u{B791}", "\u{B791}"),
            ("\u{C774}\u{B098}", "\u{B098}"),
            ("\u{C774}\u{BA70}", "\u{BA70}"),
            ("\u{C774}\u{B77C}\u{ACE0}", "\u{B77C}\u{ACE0}"),
            ("\u{C774}\u{B77C}\u{B294}", "\u{B77C}\u{B294}"),
            ("\u{C774}\u{C5D0}\u{C694}", "\u{C608}\u{C694}"),
            ("\u{C774}\u{C5C8}\u{B2E4}", "\u{C600}\u{B2E4}"),
        ];
        for (with, without) in both {
            assert_eq!(ending(with, '\u{B2E4}').as_deref(), Some(without), "{with}");
            assert_eq!(ending(without, '\u{B78C}').as_deref(), Some(with), "{without}");
            assert_eq!(ending(with, '\u{C628}').as_deref(), Some(with));
            assert_eq!(ending(without, '\u{B2E4}').as_deref(), Some(without));
        }
        // behind an "l" it is ro
        assert_eq!(ending("\u{C73C}\u{B85C}", '\u{BCC4}').as_deref(), Some("\u{B85C}"));
        assert_eq!(ending("\u{B85C}", '\u{BCC4}').as_deref(), Some("\u{B85C}"));
        assert_eq!(ending("\u{B85C}", '\u{C628}').as_deref(), Some("\u{C73C}\u{B85C}"));
        // the "i" of a name that ends in a consonant
        for (i, plain) in [
            ("\u{C774}\u{B294}", "\u{B294}"),
            ("\u{C774}\u{AC00}", "\u{AC00}"),
            ("\u{C774}\u{C758}", "\u{C758}"),
            ("\u{C774}\u{B97C}", "\u{B97C}"),
            ("\u{C774}\u{B3C4}", "\u{B3C4}"),
            ("\u{C774}\u{C5D0}\u{AC8C}", "\u{C5D0}\u{AC8C}"),
            ("\u{C774}\u{B2E4}", "\u{B2E4}"),
        ] {
            assert_eq!(ending(i, '\u{B2E4}').as_deref(), Some(plain));
            assert_eq!(ending(i, '\u{C628}').as_deref(), Some(i));
        }
        for same in [
            "\u{C758}",
            "\u{C5D0}\u{AC8C}",
            "\u{D55C}\u{D14C}",
            "\u{B3C4}",
            "\u{B9CC}",
            "\u{AED8}",
            "\u{B2D8}",
            "\u{C528}",
            "\u{B2D8}\u{C740}",
            "\u{C528}\u{AC00}",
        ] {
            assert_eq!(ending(same, '\u{B2E4}').as_deref(), Some(same));
            assert_eq!(ending(same, '\u{C628}').as_deref(), Some(same));
        }
        assert_eq!(ending("\u{B3D9}", '\u{B2E4}'), None);
        assert_eq!(ending("\u{C740}", 'r').as_deref(), Some("\u{C740}"));
    }

    #[test]
    fn a_whole_name_is_replaced_and_a_short_one_is_asked() {
        let w = haram();
        assert_eq!(
            sure(&w, "\u{C724}\u{D558}\u{B78C}\u{C740} \u{C624}\u{D558}\u{B78C}\u{C758} \u{B3D9}\u{C0DD}\u{C774}\u{B2E4}."),
            ("\u{C724}\u{AC00}\u{C628}\u{C740} \u{C624}\u{D558}\u{B78C}\u{C758} \u{B3D9}\u{C0DD}\u{C774}\u{B2E4}.".into(), 0)
        );
        assert_eq!(
            sure(&w, "\u{D558}\u{B78C}\u{C774} \u{BA3C}\u{C800} \u{B9D0}\u{D55C}\u{B2E4}."),
            ("\u{D558}\u{B78C}\u{C774} \u{BA3C}\u{C800} \u{B9D0}\u{D55C}\u{B2E4}.".into(), 1)
        );
        assert_eq!(
            all(&w, "\u{D558}\u{B78C}\u{C774} \u{BA3C}\u{C800} \u{B9D0}\u{D55C}\u{B2E4}."),
            "\u{AC00}\u{C628}\u{C774} \u{BA3C}\u{C800} \u{B9D0}\u{D55C}\u{B2E4}."
        );
        assert_eq!(sure(&w, "# SOUL — \u{C724}\u{D558}\u{B78C} (\u{D558}\u{B78C})"), ("# SOUL — \u{C724}\u{AC00}\u{C628} (\u{AC00}\u{C628})".into(), 0));
        assert_eq!(
            sure(&w, "\u{C724}\u{D558}\u{B78C}\u{B3D9}\u{C5D0} \u{C0B0}\u{B2E4}"),
            ("\u{C724}\u{D558}\u{B78C}\u{B3D9}\u{C5D0} \u{C0B0}\u{B2E4}".into(), 1)
        );
        assert_eq!(sure(&w, "Yun  Haram's book, YunHaram"), ("Yun Gaon's book, YunHaram".into(), 0));
        // a whole name of one word is no short one
        let home = Words::new(&[word(0, Kind::Full, "Home", "Lounge")], []);
        assert_eq!(home.rewrite("Home is where I work.", Place::default(), |_| false).ask[0].why, WORD);
        assert_eq!(w.rewrite("\u{D558}\u{B78C}\u{C774} \u{BA3C}\u{C800}", Place::default(), |_| false).ask[0].why, SHORT);
        // what took the place is in no other line
        assert_eq!(sure(&w, "a\r\n\u{C724}\u{D558}\u{B78C}\r\n"), ("a\r\n\u{C724}\u{AC00}\u{C628}\r\n".into(), 0));
    }

    #[test]
    fn endings_behind_marks_and_brackets() {
        let bada = Words::new(&[word(0, Kind::Full, "\u{C724}\u{D558}\u{B78C}", "\u{B178}\u{BC14}\u{B2E4}"), word(0, Kind::Full, "Yun Haram", "No Bada")], []);
        for (a, b) in [
            (
                "**\u{C724}\u{D558}\u{B78C}**\u{C740} `\u{C724}\u{D558}\u{B78C}`\u{C744}",
                "**\u{B178}\u{BC14}\u{B2E4}**\u{B294} `\u{B178}\u{BC14}\u{B2E4}`\u{B97C}",
            ),
            ("\u{C724}\u{D558}\u{B78C}(Yun Haram)\u{C740} \u{C628}\u{B2E4}", "\u{B178}\u{BC14}\u{B2E4}(No Bada)\u{B294} \u{C628}\u{B2E4}"),
            (
                "\u{C724}\u{D558}\u{B78C}\u{C774}\u{B791} \u{C724}\u{D558}\u{B78C}\u{C774}\u{B294}",
                "\u{B178}\u{BC14}\u{B2E4}\u{B791} \u{B178}\u{BC14}\u{B2E4}\u{B294}",
            ),
            ("\u{C724}\u{D558}\u{B78C} \u{B2D8}\u{C740}", "\u{B178}\u{BC14}\u{B2E4} \u{B2D8}\u{C740}"),
        ] {
            assert_eq!(sure(&bada, a), (b.into(), 0));
        }
        let mina = Words::new(&[word(0, Kind::Full, "\u{C724}\u{D558}\u{B78C}", "Mina Weber")], []);
        let r = mina.rewrite("\u{C724}\u{D558}\u{B78C}\u{C740} \u{C628}\u{B2E4}\n\u{C724}\u{D558}\u{B78C}\u{C758} \u{CC45}", Place::default(), |_| false);
        assert_eq!(
            (r.text.as_str(), r.read),
            ("Mina Weber\u{C740} \u{C628}\u{B2E4}\nMina Weber\u{C758} \u{CC45}", vec!["Mina Weber\u{C740} \u{C628}\u{B2E4}".to_string()])
        );
    }

    #[test]
    fn folders_and_other_people() {
        let w = haram();
        assert_eq!(sure(&w, "people/0002-yun-haram/haram-profile.md"), ("people/0002-yun-gaon/gaon-profile.md".into(), 0));
        assert_eq!(sure(&w, "oh-haram, Oh Haram and haram").0, "oh-haram, Oh Haram and haram");
        assert_eq!(sure(&w, "yun-haram@example.com https://example.com/yun-haram"), ("yun-haram@example.com https://example.com/yun-haram".into(), 0));
        assert_eq!(file_name(&w, "yun-haram-representative.webp", 0), ("yun-gaon-representative.webp".into(), false));
        assert_eq!(file_name(&w, "haram-studio-1.webp", 0), ("gaon-studio-1.webp".into(), false));
        assert_eq!(file_name(&w, "\u{C724}\u{D558}\u{B78C} \u{C5EC}\u{B984}.png", 0), ("\u{C724}\u{AC00}\u{C628} \u{C5EC}\u{B984}.png".into(), false));
        assert_eq!(file_name(&w, "haram2.webp", 0), ("haram2.webp".into(), true));
        assert_eq!(file_name(&w, "sharam.webp", 0), ("sharam.webp".into(), false));
    }

    /// A folder name of one word is an ordinary word elsewhere.
    #[test]
    fn a_folder_name_of_one_word() {
        let w = Words::new(&[word(0, Kind::Full, "Ada", "Nara Kim"), word(0, Kind::Slug, "guide", "nara-kim")], []);
        assert_eq!(sure(&w, "see people/0001-guide/guide-1.webp and 0001-guide"), ("see people/0001-nara-kim/nara-kim-1.webp and 0001-nara-kim".into(), 0));
        for same in ["call `workspace_guide(topic=1)`", "workspace_guide."] {
            assert_eq!(all(&w, same), same);
            assert_eq!(sure(&w, same).0, same);
        }
        assert_eq!(sure(&w, "read the guide, guide-lines"), ("read the guide, guide-lines".into(), 2));
        assert_eq!(file_name(&w, "guide-smile.webp", 0), ("nara-kim-smile.webp".into(), false));
        let own = w.rewrite("the guide: guide-1.webp", Place { of: Some(0), sure: false }, |_| false);
        assert_eq!((own.text.as_str(), own.ask.len()), ("the guide: nara-kim-1.webp", 1));
    }

    #[test]
    fn code_and_quotes_are_asked() {
        let w = haram();
        assert_eq!(
            sure(&w, "> \u{C724}\u{D558}\u{B78C}\u{C740} \u{AC14}\u{B2E4}\n```\n\u{C724}\u{D558}\u{B78C}\npeople/0002-yun-haram\n```\n"),
            ("> \u{C724}\u{D558}\u{B78C}\u{C740} \u{AC14}\u{B2E4}\n```\n\u{C724}\u{D558}\u{B78C}\npeople/0002-yun-gaon\n```\n".into(), 2)
        );
    }

    /// Two people take each other's names in one go.
    #[test]
    fn names_are_swapped_once() {
        let w = Words::new(
            &[
                word(0, Kind::Full, "\u{C724}\u{D558}\u{B78C}", "\u{B178}\u{BC14}\u{B2E4}"),
                word(1, Kind::Full, "\u{B178}\u{BC14}\u{B2E4}", "\u{C724}\u{D558}\u{B78C}"),
            ],
            [],
        );
        assert_eq!(
            sure(&w, "\u{C724}\u{D558}\u{B78C}\u{C740} \u{B178}\u{BC14}\u{B2E4}\u{B97C} \u{B9CC}\u{B0AC}\u{B2E4}"),
            ("\u{B178}\u{BC14}\u{B2E4}\u{B294} \u{C724}\u{D558}\u{B78C}\u{C744} \u{B9CC}\u{B0AC}\u{B2E4}".into(), 0)
        );
    }
}
