//! The looser memory search, for when nothing holds every word of the query
//! as it is written. Korean changes the ends of its words and leaves out
//! spaces, so the exact search misses much of it. An entry is similar when it
//! holds the words of the query in one of these ways:
//!
//! 1. without spaces and signs;
//! 2. without particles and verb endings;
//! 3. in a query of three words or more, more than half of the words are
//!    enough (rare ones count more), and question words do not count;
//! 4. a loan word also in the other script, by the sound of its consonants.
//!
//! What the module knows about the language is in `korean.toml`. Scores for
//! made-up questions: `tests/memory_search_ko.rs`.

use super::MemoryItem;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

/// A longer query is a pasted text, not a question; comparing each of its
/// words with every word of the store would take too long.
const MAX_WORDS: usize = 50;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Korean {
    particles: Vec<String>,
    endings: Vec<String>,
    asking: HashSet<String>,
    contracted: Vec<(String, char)>,
    past: String,
    letters: Letters,
    sounds: BTreeMap<char, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Letters {
    first: Vec<String>,
    vowel: Vec<String>,
    last: Vec<String>,
    silent: char,
    dropped: char,
    round: String,
}

/// The tables, and what is made of them once.
struct Tables {
    k: Korean,
    vowels: HashSet<char>,
    /// In letters.
    endings: Vec<Vec<char>>,
    /// (in letters, the end of the stem)
    contracted: Vec<(Vec<char>, char)>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let k: Korean = toml::from_str(include_str!("korean.toml")).expect("korean.toml");
    let vowels = k.letters.vowel.iter().flat_map(|v| v.chars()).collect();
    let endings = k.endings.iter().map(|e| k.letters.spell(e)).collect();
    let contracted = k.contracted.iter().flat_map(|(a, b)| [(k.letters.spell(a), *b), (k.letters.spell(&format!("{a}{}", k.past)), *b)]).collect();
    Tables { k, vowels, endings, contracted }
});

fn is_syllable(c: char) -> bool {
    ('\u{ac00}'..='\u{d7a3}').contains(&c)
}

fn korean(w: &str) -> bool {
    w.starts_with(is_syllable)
}

impl Letters {
    /// The first consonant, the vowel and the last consonant ("" for none) of a syllable.
    fn of(&self, syllable: char) -> (&str, &str, &str) {
        let n = syllable as usize - 0xac00;
        (&self.first[n / 588], &self.vowel[n / 28 % 21], &self.last[n % 28])
    }

    fn spell(&self, s: &str) -> Vec<char> {
        let mut out = Vec::new();
        for c in s.chars() {
            if is_syllable(c) {
                let (a, b, c) = self.of(c);
                out.extend(a.chars().chain(b.chars()).chain(c.chars()));
            } else {
                out.push(c);
            }
        }
        out
    }
}

/// Without spaces and signs.
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect()
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    None,
    Korean,
    Latin,
    Hyphen,
    /// Letters of other scripts: looked for as they are written.
    Other,
}

fn kind(c: char) -> Kind {
    match c {
        _ if is_syllable(c) => Kind::Korean,
        'a'..='z' | '0'..='9' => Kind::Latin,
        '-' => Kind::Hyphen,
        // single Korean letters are laughter and typing errors
        '\u{3131}'..='\u{318e}' => Kind::None,
        _ if c.is_alphanumeric() => Kind::Other,
        _ => Kind::None,
    }
}

/// Runs of one script in a text in lower case; a hyphen inside a Latin word belongs to it.
fn words(s: &str) -> Vec<&str> {
    let (mut out, mut from, mut was) = (Vec::new(), 0, Kind::None);
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let now = match kind(c) {
            Kind::Hyphen if was == Kind::Latin && it.peek().is_some_and(|&(_, n)| matches!(kind(n), Kind::Latin)) => Kind::Latin,
            Kind::Hyphen => Kind::None,
            k => k,
        };
        if now != was {
            if was != Kind::None {
                out.push(&s[from..i]);
            }
            (from, was) = (i, now);
        }
    }
    if was != Kind::None {
        out.push(&s[from..]);
    }
    out
}

fn long(w: &str) -> bool {
    w.chars().nth(1).is_some()
}

/// The word without its particle.
fn noun<'a>(t: &Tables, w: &'a str) -> &'a str {
    t.k.particles.iter().find_map(|p| w.strip_suffix(p.as_str()).filter(|r| long(r))).unwrap_or(w)
}

/// What may be the stem of a verb or adjective, in letters.
fn stems(t: &Tables, w: &str) -> HashSet<Vec<char>> {
    let (all, l) = (t.k.letters.spell(w), &t.k.letters);
    let mut out = HashSet::new();
    for e in &t.endings {
        let Some(s) = all.strip_suffix(e.as_slice()).filter(|s| s.len() >= 2) else { continue };
        // cut inside a syllable: its first letter alone is no end of a stem
        if s.len() > 2 && s.ends_with(&[l.silent]) && !t.vowels.contains(&s[s.len() - 2]) {
            continue;
        }
        out.insert(s.to_vec());
        if let Some(short) = s.strip_suffix(&[l.dropped]) {
            out.insert(short.to_vec());
        }
    }
    for (e, end) in &t.contracted {
        if let Some(s) = all.strip_suffix(e.as_slice()) {
            out.insert([s, &[*end]].concat());
        }
    }
    out.retain(|s| s.iter().any(|c| t.vowels.contains(c)));
    out
}

/// Each run of the same letter once.
fn once(s: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in s {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// The consonants one hears in a Korean word, in Latin letters.
fn sound_of_korean(t: &Tables, w: &str) -> String {
    let l = &t.k.letters;
    let heard = |c: char| t.k.sounds.iter().find(|(_, from)| from.contains(c)).map_or(c, |(to, _)| *to);
    let mut out = Vec::new();
    for c in w.chars() {
        let (first, vowel, last) = l.of(c);
        out.extend(first.chars().filter(|c| *c != l.silent).map(heard));
        if vowel.chars().nth(1).is_some() && vowel.starts_with(|c| l.round.contains(c)) {
            out.push('w');
        }
        out.extend(last.chars().map(|c| if c == l.silent { 'n' } else { heard(c) }));
    }
    once(out.into_iter())
}

/// The same for a Latin word, as Korean would write it. "" when it is too short to compare.
fn sound_of_latin(w: &str) -> String {
    let mut w: String = w.chars().filter(char::is_ascii_lowercase).collect();
    if w.len() < 3 {
        return String::new();
    }
    for (from, to) in [("ph", "f"), ("sh", "s"), ("ch", "j"), ("ck", "k"), ("th", "s"), ("x", "ks"), ("q", "k"), ("ng", "n")] {
        w = w.replace(from, to);
    }
    let next = |c: &[char], i: usize, of: &str| c.get(i + 1).is_some_and(|n| of.contains(*n));
    let mut c: Vec<char> = w.chars().collect();
    // r is not heard before a consonant or at the end
    c = (0..c.len()).filter(|&i| c[i] != 'r' || next(&c, i, "aeiouy")).map(|i| c[i]).collect();
    c = (0..c.len())
        .map(|i| match c[i] {
            'c' if next(&c, i, "eiy") => 's',
            'c' | 'g' => 'k',
            'b' | 'v' | 'f' => 'p',
            'd' => 't',
            'z' => 'j',
            'r' => 'l',
            other => other,
        })
        .collect();
    let silent = |i: usize| "aeiouy".contains(c[i]) || (c[i] == 'w' && i > 0 && !next(&c, i, "aeiou"));
    let out = once((0..c.len()).filter(|&i| !silent(i)).map(|i| c[i]));
    if out.len() < 2 { String::new() } else { out }
}

/// A word of the query and what it is looked for as.
struct Term<'a> {
    word: &'a str,
    noun: &'a str,
    stems: HashSet<Vec<char>>,
    sounds: Vec<String>,
}

impl<'a> Term<'a> {
    fn new(t: &Tables, word: &'a str) -> Self {
        let (noun, korean) = (noun(t, word), korean(word));
        let sounds = if korean { [word, noun].iter().filter(|w| long(w)).map(|w| sound_of_korean(t, w)).collect() } else { vec![sound_of_latin(word)] };
        let stems = if korean && long(word) { stems(t, word) } else { HashSet::new() };
        Term { word, noun, stems, sounds: sounds.into_iter().filter(|s| !s.is_empty()).collect() }
    }

    fn is_in(&self, text: &str, squeezed: &str) -> bool {
        // without the hyphen of a Latin word too
        let tight = |w: &str| {
            let w = squeeze(w);
            long(&w) && squeezed.contains(&w)
        };
        text.contains(self.word) || text.contains(self.noun) || tight(self.word) || tight(self.noun)
    }

    /// `other` is a form of the same verb, or the same loan word in the other script.
    fn is_like(&self, t: &Tables, other: &str) -> bool {
        match (korean(self.word), korean(other)) {
            (true, true) if self.stems.is_empty() => false,
            (true, true) => {
                let letters = t.k.letters.spell(other);
                self.stems.iter().any(|s| s.len() >= 5 && letters.starts_with(s)) || !stems(t, other).is_disjoint(&self.stems)
            }
            (true, false) => self.sounds.contains(&sound_of_latin(other)),
            (false, true) => !self.sounds.is_empty() && long(other) && [other, noun(t, other)].iter().any(|w| self.sounds.contains(&sound_of_korean(t, w))),
            (false, false) => false,
        }
    }
}

/// The entries similar to the query, in the order they came.
pub(super) fn similar(items: Vec<MemoryItem>, query: &str) -> Vec<MemoryItem> {
    let t = &*TABLES;
    let query = query.to_lowercase();
    let all = words(&query);
    let telling: Vec<&str> = all.iter().copied().filter(|w| !t.k.asking.contains(*w)).collect();
    let asked = if telling.is_empty() { all } else { telling };
    if asked.is_empty() || asked.len() > MAX_WORDS {
        return Vec::new();
    }
    let terms: Vec<Term> = asked.iter().map(|w| Term::new(t, w)).collect();
    let texts: Vec<String> = items.iter().map(MemoryItem::searched).collect();
    // a store uses the same words again and again: compare each once
    let mut seen: HashMap<&str, Vec<bool>> = HashMap::new();
    let mut hits: Vec<Vec<bool>> = Vec::with_capacity(texts.len());
    for text in &texts {
        let squeezed = squeeze(text);
        let mut hit: Vec<bool> = terms.iter().map(|x| x.is_in(text, &squeezed)).collect();
        if hit.contains(&false) {
            for w in words(text) {
                let like = seen.entry(w).or_insert_with(|| terms.iter().map(|x| x.is_like(t, w)).collect());
                hit.iter_mut().zip(like).for_each(|(h, l)| *h |= *l);
            }
        }
        hits.push(hit);
    }
    // a word that few entries hold says more about the one that is meant
    let weights: Vec<f64> = (0..terms.len()).map(|i| (1.0 + items.len() as f64 / (1.0 + hits.iter().filter(|h| h[i]).count() as f64)).ln()).collect();
    let total: f64 = weights.iter().sum();
    let scores: Vec<f64> = hits.iter().map(|h| h.iter().zip(&weights).filter(|(hit, _)| **hit).map(|(_, w)| w).sum::<f64>() / total).collect();
    let enough = if terms.len() > 2 { 0.5 } else { 1.0 };
    let best = scores.iter().copied().fold(0.0, f64::max);
    items.into_iter().zip(scores).filter(|(_, s)| *s >= enough - 1e-9 && *s >= 0.75 * best).map(|(m, _)| m).collect()
}
