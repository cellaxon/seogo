//! Who speaks: whom a message calls, and the choice when it calls nobody.
//!
//! A name is taken as a call only when that is certain. A short name is often
//! an ordinary word too ("Will you"), so those are only suggested.

use crate::bundle::{self, Request};
use crate::config::{CaseDef, Config};
use crate::everyone;
use crate::graph::{Graph, Node};
use crate::names::{PARTICLES, TITLES, called_by, given_name, hangul_run, has_final, is_hangul, joins, particle, without_i};
use crate::util;
use std::collections::{BTreeSet, HashMap};

/// Most people one call picks at random.
pub const MAX_PICK: usize = 20;

/// Longest stretch of a message that is looked at (characters).
pub(crate) const MAX_TEXT: usize = 20_000;

/// A name that this many members share says nothing about one of them (a team, a title).
const SHARED: usize = 6;

/// Most people a card suggests.
const MAX_SUGGESTED: usize = 5;

/// Whom a message calls (indexes of the graph).
#[derive(Debug, Default, PartialEq)]
pub struct Called {
    pub sure: Vec<usize>,
    /// They are spoken to, not only spoken about.
    pub spoken: bool,
    /// The name is there, but it may be an ordinary word, or several have it.
    pub maybe: Vec<usize>,
    /// People of this workspace who are called with them and are no members.
    pub absent: Vec<usize>,
}

/// What the caller leaves to seogo.
#[derive(Debug, Default, Clone, Copy)]
pub struct Ask<'a> {
    /// The message to answer.
    pub message: Option<&'a str>,
    /// This many members at random.
    pub pick: Option<usize>,
}

/// Why these people speak.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The message calls them.
    Called,
    Random,
    /// The caller named some, the others came at random.
    AskedAndRandom,
    /// The message asks everyone: everyone in the room, or some of a large one.
    Everyone,
    Some,
    /// The message asks those who have not answered.
    Others,
    /// The message calls nobody, and these lead the room.
    Leads,
    /// Nobody was chosen.
    #[default]
    Nobody,
}

/// The speakers seogo chose.
#[derive(Debug, Default)]
pub struct Choice {
    pub ids: Vec<String>,
    pub why: Why,
    /// Perhaps the message means these.
    pub maybe: Vec<usize>,
    /// It calls these too, and they are not in the room.
    pub absent: Vec<usize>,
    /// The subject of the message is in the texts of these.
    pub subject: Vec<usize>,
}

/// Choose who speaks in the room of `req`. None: the caller named them, or
/// asked for nothing. The order: named people (`pick` adds others), people the
/// message calls, everyone when it asks them all, some at random, those who lead
/// the room, nobody.
pub fn choose(cfg: &Config, g: &Graph, req: &Request, ask: &Ask) -> Result<Option<Choice>, String> {
    if ask.pick.is_some_and(|n| !(1..=MAX_PICK).contains(&n)) {
        return Err(format!("pick: use 1 to {MAX_PICK}"));
    }
    if ask.pick.is_none() && (ask.message.is_none() || !req.people.is_empty()) {
        return Ok(None);
    }
    let room = bundle::room(cfg, g, req.name, req.target)?;
    // where everybody's texts come and no card says who is missing, a name in
    // the message must not take the others away
    let message = ask.message.filter(|_| room.card || room.case.pick);
    if message.is_none() && ask.pick.is_none() {
        return Ok(None);
    }
    let (case, all) = (room.case, &room.members);
    let named = bundle::named(cfg, g, req.name, room.target, all, req.people)?;
    let working = |i: &usize| crate::persona::working(cfg, &g.nodes[*i]);
    let ids = |list: &[usize]| list.iter().map(|i| g.nodes[*i].id.clone()).collect::<Vec<_>>();
    let random = |n: usize| {
        let mut free: Vec<usize> = all.iter().copied().filter(|i| !named.contains(i) && working(i)).collect();
        util::shuffle(&mut free);
        free.truncate(n);
        free
    };
    if !named.is_empty() {
        let list: Vec<usize> = named.iter().copied().chain(random(ask.pick.unwrap_or(0))).collect();
        return Ok(Some(Choice { ids: ids(&list), why: Why::AskedAndRandom, ..Choice::default() }));
    }
    let called = message.map(|t| called(cfg, g, all, t)).unwrap_or_default();
    let people: Vec<usize> = all.iter().copied().filter(working).collect();
    let document = g.nodes[room.target].doc(&case.target_doc).map(|d| d.text());
    let may = room.card && ask.pick.is_none() && everyone::counts(case, document.as_deref().unwrap_or(""), people.len());
    let asked = message.filter(|_| may).and_then(|t| Some((t, everyone::asks(t, people.len())?)));
    // "What Ada says is right. What does everyone think?" asks everyone
    if !called.sure.is_empty() && (called.spoken || asked.is_none()) {
        return Ok(Some(Choice { ids: ids(&called.sure), why: Why::Called, maybe: called.maybe, absent: called.absent, ..Choice::default() }));
    }
    if let Some((text, asked)) = asked {
        let had = bundle::had(g, all, req.have)?;
        let (list, why) = everyone::who(cfg, g, case, &people, &had, text, asked);
        return Ok(Some(Choice { ids: ids(&list), why, absent: called.absent, ..Choice::default() }));
    }
    if let Some(n) = ask.pick.or(case.pick_random) {
        let list = random(n);
        if list.is_empty() {
            return Err(format!("{}: no member to pick", g.nodes[room.target].label));
        }
        return Ok(Some(Choice { ids: ids(&list), why: Why::Random, maybe: called.maybe, absent: called.absent, ..Choice::default() }));
    }
    // where everybody's texts come anyway there is nobody to choose
    let leads: Vec<usize> = if room.everyone { vec![] } else { crate::persona::leads(cfg, g, case, room.target, all)?.into_iter().filter(working).collect() };
    let large = !room.everyone && people.len() > case.max_basics.unwrap_or(crate::persona::MAX_BASICS);
    let mut subject = if large { by_subject(cfg, g, case, all, message.unwrap_or("")) } else { vec![] };
    subject.retain(|i| !leads.contains(i) && !called.maybe.contains(i));
    let why = if leads.is_empty() { Why::Nobody } else { Why::Leads };
    Ok(Some(Choice { ids: ids(&leads), why, maybe: called.maybe, absent: called.absent, subject }))
}

// ------------------------------------------------------------------ names

/// How a name is known, over all the members who have it.
struct Known {
    members: Vec<usize>,
    /// Those who have it with an "i" behind it, which a call leaves out.
    without_i: Vec<usize>,
    /// As it is written.
    name: Vec<char>,
    /// With the surname, or of two words: hardly an ordinary word.
    full: bool,
    /// Somebody had it before.
    former: bool,
}

fn low(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// The names of a node, each with whether it is a full one: its label and
/// aliases, and the first or given name in them. A piece of a label
/// (`alias_split`) may be a team or a role, so it is never a full one. Nor is a
/// Korean word of three syllables that the label lacks: it may be a nickname
/// that is an ordinary word.
fn names(cfg: &Config, n: &Node) -> Vec<(String, bool)> {
    let mut raw = vec![n.id.clone(), n.label.clone()];
    let mut pieces = Vec::new();
    if let Some(t) = cfg.types.iter().find(|t| t.name == n.ty) {
        for a in &t.aliases {
            match n.get(a) {
                Some(serde_json::Value::Array(items)) => raw.extend(items.iter().map(util::value_str)),
                Some(v) => raw.push(util::value_str(&v)),
                None => {}
            }
        }
        if let Some(re) = t.alias_split.as_deref().and_then(|p| util::regex(p).ok()) {
            pieces = raw.iter().flat_map(|k| re.split(k).map(String::from).collect::<Vec<_>>()).collect();
        }
    }
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut push = |name: String, full: bool| {
        // a number is an id, one letter is hardly a name (one syllable is)
        let starts = name.chars().next().is_some_and(|c| is_hangul(c) || (c.is_alphabetic() && name.chars().count() > 1));
        if starts && !out.iter().any(|(o, _)| *o == name) {
            out.push((name, full));
        }
    };
    let label = util::nfc(&n.label);
    for (r, whole) in raw.iter().map(|r| (r, true)).chain(pieces.iter().map(|r| (r, false))) {
        let r = util::nfc(r);
        let r = r.trim_matches(|c: char| !c.is_alphanumeric());
        let words: Vec<&str> = r.split_whitespace().collect();
        push(words.join(" "), whole && (words.len() > 1 || (given_name(r).is_some() && label.contains(r))));
        if let Some(called) = called_by(r) {
            push(called, false);
        }
    }
    out
}

/// Greetings before a name: hi hey hello, and annyeong annyeonghaseyo.
const GREETINGS: [&str; 5] = ["hi", "hey", "hello", "\u{C548}\u{B155}", "\u{C548}\u{B155}\u{D558}\u{C138}\u{C694}"];

/// What comes after a name.
#[derive(Clone, Copy, PartialEq)]
enum After {
    /// Nothing of the same word, or a particle.
    Word,
    /// Korean: the ending of a call (a, ya).
    Call,
    /// Korean: a title.
    Title,
    /// Korean: another word with nim, as in <name> timjang-nim. Only at the
    /// start of a sentence it is sure to belong to the name.
    Job,
}

/// How the word goes on after a name that ends at `end`, and where the call
/// ends when nothing but a title follows. None: it is another word.
fn after(text: &[char], end: usize, last: char) -> Option<(After, Option<usize>)> {
    let title = |s: &str| s.chars().next().is_some_and(|c| TITLES.contains(&c)) && particle(&s[s.chars().next().map_or(0, char::len_utf8)..]);
    let bare = |s: &str, at: usize| (s.chars().count() == 1).then_some(at + 1);
    let run = hangul_run(text, end);
    let stop = end + run.chars().count();
    if text.get(stop).is_some_and(|c| c.is_alphanumeric()) || joins(text, stop) {
        return None;
    }
    if run.is_empty() {
        let next = if text.get(end) == Some(&' ') { hangul_run(text, end + 1) } else { String::new() };
        let len = next.chars().count();
        let word = text.get(end + 1 + len).is_none_or(|c| !c.is_alphanumeric());
        return Some(if title(&next) {
            (After::Title, bare(&next, end + 1))
        } else if len > 2 && next.ends_with(TITLES[0]) && word {
            (After::Job, Some(end + 1 + len))
        } else {
            (After::Word, Some(end))
        });
    }
    if title(&run) {
        return Some((After::Title, bare(&run, end)));
    }
    if is_hangul(last) && run == if has_final(last) { "\u{C544}" } else { "\u{C57C}" } {
        return Some((After::Call, None));
    }
    // a given name that ends in a consonant takes an extra "i": <name>i-neun
    let rest = if has_final(last) { run.strip_prefix('\u{C774}').unwrap_or(&run) } else { &run };
    (particle(&run) || particle(rest)).then_some((After::Word, None))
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
        } else if text.get(i).is_some_and(|t| low(*t) == low(c)) {
            i += 1;
        } else {
            return None;
        }
    }
    Some(i)
}

/// Whether a sentence starts at `at`; quotes and marks before it do not count.
fn starts_sentence(text: &[char], at: usize) -> bool {
    for c in text[..at].iter().rev() {
        match c {
            '\n' | '.' | '!' | '?' | '\u{2026}' | '\u{3002}' => return true,
            c if c.is_alphanumeric() || matches!(c, ',' | ';' | ':' | '/' | '(' | '\u{3001}' | '\u{FF0C}') => return false,
            _ => {}
        }
    }
    true
}

/// Whether the sentence is a greeting up to `at`.
fn greeted(text: &[char], at: usize) -> bool {
    let end = text[..at].iter().rposition(|c| !matches!(c, ' ' | ',')).map_or(0, |i| i + 1);
    let start = text[..end].iter().rposition(|c| !c.is_alphanumeric()).map_or(0, |i| i + 1);
    let word: String = text[start..end].iter().map(|c| low(*c)).collect();
    end < at && GREETINGS.contains(&word.as_str()) && starts_sentence(text, start)
}

/// Whether the person is asked for: "call <name>" and "<name> bulleojwo", also with
/// a title or a particle. "The song that <name> sang" has the same verb and asks for nobody.
fn summoned(text: &[char], at: usize, end: usize) -> bool {
    static FORMS: std::sync::OnceLock<[regex::Regex; 3]> = std::sync::OnceLock::new();
    let [korean, before, behind] = FORMS.get_or_init(|| {
        [
            // jom, jigeum, dasi, ppalli, eolleun, yeogi(ro), iri(ro), han beon; then bulleo with
            // jwo(yo), juseyo, jura, jusipsio, jullae(yo), dao, wa(yo), bwa(yo); not "bulleojworago",
            // nor where the words are only spoken of: "bulleojwo hago" (but "hago sip..." is a wish),
            // "bulleowa dalla...", "bulleojwo neun"
            r"^ ?(?:\u{B2D8}|\u{C528})?(?:\u{C774}?\u{B97C}|\u{C744}|\u{C774}?\u{B3C4})? +(?:(?:\u{C880}|\u{C9C0}\u{AE08}|\u{B2E4}\u{C2DC}|\u{BE68}\u{B9AC}|\u{C5BC}\u{B978}|\u{C5EC}\u{AE30}\u{B85C}?|\u{C774}\u{B9AC}\u{B85C}?|\u{D55C} ?\u{BC88}) +)*\u{BD88}\u{B7EC} ?(?:\u{C918}\u{C694}?|\u{C8FC}\u{C138}\u{C694}|\u{C8FC}\u{B77C}|\u{C8FC}\u{C2ED}\u{C2DC}\u{C624}|\u{C904}\u{B798}\u{C694}?|\u{B2E4}\u{C624}|\u{C640}\u{C694}?|\u{BD10}\u{C694}?)(?:$|[.!?~,\n)\u{2026}]| +(?:$|[^\u{B77C}\u{ACE0}\u{D558}\u{B2EC}\u{B294}]|\u{D558}(?:$|[^\u{ACE0}]|\u{ACE0} \u{C2F6})|\u{B2EC}(?:$|[^\u{B77C}])))",
            // "What would you call <name>?" asks for a name: "would you" only where the sentence starts
            r"(?:^|[.!?\n] *|(?:^|[^\p{L}])(?:please|hey|okay|ok),? +|(?:^|[.!?\n]) *(?:(?:please|hey|okay|ok),? +)*(?:can|could|will|would) you(?: please)?,? +)call +$",
            r"^(?:$|[.!?~\n)\u{2026}]|,? +(?:please|here|over|in) *(?:$|[.!?~\n]))",
        ]
        .map(|p| regex::Regex::new(p).expect("a valid pattern"))
    });
    let stretch = |from: usize, to: usize| text[from..to.min(text.len())].iter().map(|c| low(*c)).collect::<String>();
    let next = stretch(end, end + 60);
    // (where it is cut no sentence starts)
    let cut = if at > 60 { "x" } else { "" };
    korean.is_match(&next) || (behind.is_match(&next) && before.is_match(&format!("{cut}{}", stretch(at.saturating_sub(60), at))))
}

/// Whether the names of a sentence, the last of which ends at `end`, are called by the words behind
/// them: "<names> dul da wabwa", "<name>-irang yaegihallae", "Ada and Kit, both of you". What was done
/// with them ("yaegihaesseo") calls nobody, nor does a question whether somebody comes, nor what goes on
/// after "come here" or "let us talk": that may say where somebody is, or what was said.
/// `names`: how many. `join`: the last one has a particle, so "wabwa" is for somebody else: come with them.
fn invited(text: &[char], end: usize, names: usize, join: bool) -> bool {
    static FORMS: std::sync::OnceLock<[regex::Regex; 8]> = std::sync::OnceLock::new();
    let [come, here, talk, together, all, of_you, both, call] = FORMS.get_or_init(|| {
        // dul da, set da, modu, jeonbu
        let every = r"(?:(\u{B458}|\u{C14B}|\u{B137}|\u{B2E4}\u{C12F}) \u{B2E4}|\u{BAA8}\u{B450}|\u{C804}\u{BD80})";
        // those, gati, jom, jigeum, iriro ...
        let first = format!(r"(?: *,? *(?:{every}|\u{{B2E4}}\u{{B4E4}}|\u{{B2E4}}|\u{{AC19}}\u{{C774}}|\u{{D568}}\u{{AED8}}|\u{{C880}}|\u{{C7A0}}\u{{AE50}}|\u{{C7A0}}\u{{C2DC}}|\u{{C9C0}}\u{{AE08}}|\u{{C5BC}}\u{{B978}}|\u{{BE68}}\u{{B9AC}}|\u{{B2E4}}\u{{C2DC}}|\u{{D55C}} ?\u{{BC88}}|\u{{C774}}\u{{B9AC}}\u{{B85C}}?|\u{{C5EC}}\u{{AE30}}\u{{B85C}}?))*");
        // Ambiguous where more words follow: "yeogi wa isseo" is where somebody is, "... hajago" was said
        let stop = r"(?:$|[.!~,\n)\u{2026}]| +$)";
        // wabwa, wajwo, bulleojwo; not where the words are only spoken of ("wabwa rago", "wabwa geuraesseo")
        let word = r"(?:(?:\u{B098}|\u{B4E4}\u{C5B4})?\u{C640} ?(?:\u{BD10}|\u{C918}|\u{C8FC}\u{C138}\u{C694}|\u{BCF4}\u{C138}\u{C694}|\u{C8FC}\u{B77C})|\u{BD88}\u{B7EC} ?(?:\u{C918}|\u{C8FC}\u{C138}\u{C694}|\u{C8FC}\u{B77C}|\u{C904}\u{B798}))\u{C694}?";
        let go_on = r" +(?:[^\u{B77C}\u{ACE0}\u{D558}\u{D588}\u{D574}\u{B294}\u{C548}\u{ADF8}]|\u{ADF8}[^\u{B7AC}\u{B7EC}\u{B7F0}\u{B798}\u{B807}])";
        // oseyo, iri wa
        let come_here = r"(?:\u{C624}\u{C138}\u{C694}|(?:\u{C774}\u{B9AC}|\u{C5EC}\u{AE30})\u{B85C}? \u{C640}\u{C694}?)";
        // yaegihaja, iyagihallae, daehwahago sipeo; with "gati" where the talk may be about them
        let gati = r" *,? *(?:\u{B2E4} \u{AC19}\u{C774}|\u{AC19}\u{C774}|\u{D568}\u{AED8}|\u{B458}\u{C774}|\u{C14B}\u{C774})";
        let talk = r"(?:\u{C598}\u{AE30}|\u{C774}\u{C57C}\u{AE30}|\u{B300}\u{D654})(?:\u{B97C}|\u{B098}|\u{B3C4})? ?(?:\u{C880} )?(?:\u{D558}\u{C790}|\u{D560}\u{B798}|\u{D574} ?\u{BCF4}\u{C790}|\u{D558}\u{ACE0} \u{C2F6}\u{C5B4}|\u{D558}\u{ACE0} \u{C2F6}\u{C740}\u{B370}|\u{B098}\u{B204}\u{C790}|\u{B098}\u{B20C}\u{B798})\u{C694}?";
        // (`all` has no word that calls, so there nothing may follow at all: "dul da. joasseo")
        [
            format!("^{first},? +{word}(?:{stop}|{go_on})"),
            format!("^{first},? +{come_here}{stop}"),
            format!("^(?:{gati})? +{talk}{stop}"),
            format!("^{gati} +{talk}{stop}"),
            format!(r"^ *,? *(?:{every}|\u{{B2E4}} \u{{AC19}}\u{{C774}})[.!~\u{{2026}}]* *(?:$|\n)"),
            r"^ *,? *(?:both|all(?: (?:two|three|four|five))?|the (?:two|three|four|five)) of you(?:$|[^\p{L}])".into(),
            format!("^ *,? *{every}(?: |{stop})"),
            r"^ +\u{BD88}\u{B7EC}".into(),
        ]
        .map(|p| regex::Regex::new(&p).expect("a valid pattern"))
    });
    let next: String = text[end.min(text.len())..].iter().take(60).map(|c| low(*c)).collect();
    let (many, comes) = (names > 1, come.is_match(&next) || here.is_match(&next));
    if join {
        // (but "<names> dul da wabwa" of two is for them, and so is "bulleojwo")
        let theirs = both
            .captures(&next)
            .is_some_and(|c| c.get(1).is_none_or(|n| ["\u{B458}", "\u{C14B}", "\u{B137}", "\u{B2E4}\u{C12F}"].get(names.wrapping_sub(2)) == Some(&n.as_str())));
        return talk.is_match(&next) || (many && ((theirs && (comes || all.is_match(&next))) || (comes && call.is_match(&next))));
    }
    comes || (many && [together, all, of_you].iter().any(|f| f.is_match(&next)))
}

fn is_comma(c: Option<&char>) -> bool {
    matches!(c, Some(',' | '\u{FF0C}' | '\u{3001}'))
}

/// `<name>, <word>, ...` and `<name>, <word> and ...`: a list of things, not a
/// call. `at` is behind the comma; `names`: where the names are, for one of
/// several words counts as one.
fn is_list(text: &[char], at: usize, names: &[(usize, usize)]) -> bool {
    let blank = |i: &usize| text.get(*i).is_some_and(|c| *c == ' ');
    let skip = |mut i: usize| {
        while blank(&i) {
            i += 1;
        }
        i
    };
    let word = |i: usize| -> (String, usize) {
        let w: String = text[i.min(text.len())..].iter().take_while(|c| c.is_alphanumeric()).map(|c| low(*c)).collect();
        let n = w.chars().count();
        (w, i + n)
    };
    let and = |w: &str| matches!(w, "and" | "or" | "\u{BC0F}" | "\u{ADF8}\u{B9AC}\u{ACE0}");
    let (first, end) = word(skip(at));
    let end = names.iter().filter(|(s, _)| *s == skip(at)).map(|(_, e)| *e).max().unwrap_or(end);
    if first.is_empty() {
        return false;
    }
    and(&first) || is_comma(text.get(skip(end))) || and(&word(skip(end)).0)
}

// ------------------------------------------------------------------ lists

/// The words that join two names: wa gwa rang irang hago.
const JOINS: [&str; 5] = ["\u{C640}", "\u{ACFC}", "\u{B791}", "\u{C774}\u{B791}", "\u{D558}\u{ACE0}"];

/// `and` between names, also geurigo.
const ANDS: [&str; 3] = ["and", "&", "\u{ADF8}\u{B9AC}\u{ACE0}"];

/// How a name in a list ends.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Nothing or a title.
    Bare,
    /// The ending of a call.
    Call,
    /// A particle that joins it to the next one.
    Join,
}

/// A name in a list of them.
struct Item {
    start: usize,
    /// Behind the name, its ending and its title.
    end: usize,
    /// More than one: several have the name.
    who: Vec<usize>,
    ends: End,
    hangul: bool,
    /// Not in this room.
    absent: bool,
}

/// The known name at `at` with nothing behind it but an ending of a call, a title
/// or a joining particle: the longest one.
fn item(text: &[char], at: usize, by_first: &HashMap<char, Vec<Known>>, absent: bool) -> Option<Item> {
    let mut best: Option<(usize, Item)> = None;
    for k in by_first.get(&low(*text.get(at)?)).into_iter().flatten() {
        let Some(name_end) = matches_at(text, at, &k.name) else { continue };
        let last = k.name[k.name.len() - 1];
        let run = hangul_run(text, name_end);
        let mut end = name_end + run.chars().count();
        if text.get(end).is_some_and(|c| c.is_alphanumeric()) || joins(text, end) {
            continue;
        }
        let ends = if is_hangul(last) && run == if has_final(last) { "\u{C544}" } else { "\u{C57C}" } {
            End::Call
        } else {
            // <name>i-nim, <name>-gwa
            let rest = if has_final(last) && !run.starts_with(JOINS[3]) { run.strip_prefix('\u{C774}').unwrap_or(&run) } else { &run };
            let rest = rest.strip_prefix(TITLES).unwrap_or(rest);
            if run.is_empty() && text.get(end) == Some(&' ') {
                let title = hangul_run(text, end + 1);
                let n = title.chars().count();
                let word = text.get(end + 1 + n).is_none_or(|c| !c.is_alphanumeric());
                if word && ((n == 1 && title.starts_with(TITLES)) || (n > 2 && title.ends_with(TITLES[0]))) {
                    end += 1 + n;
                }
            }
            match rest {
                "" => End::Bare,
                r if JOINS.contains(&r) => End::Join,
                _ => continue,
            }
        };
        let more = k.without_i.iter().filter(|i| ends == End::Call && !k.members.contains(i));
        let who: Vec<usize> = k.members.iter().chain(more).copied().collect();
        if !who.is_empty() && best.as_ref().is_none_or(|(n, b)| (end, name_end) > (b.end, *n)) {
            best = Some((name_end, Item { start: at, end, who, ends, hangul: is_hangul(last), absent }));
        }
    }
    best.map(|(_, i)| i)
}

/// What stands between two names of a list.
#[derive(Clone, Copy, PartialEq)]
enum Between {
    Comma,
    /// An `and`, maybe after a comma.
    And,
    /// Only a blank.
    Blank,
}

/// Behind a comma, an `and` or a blank after a name: what it is, and where the next word is.
fn between(text: &[char], end: usize) -> Option<(Between, usize)> {
    let skip = |at: usize| at + text[at.min(text.len())..].iter().take_while(|c| **c == ' ').count();
    let and = |at: usize| {
        let word: String = text[at.min(text.len())..].iter().take_while(|c| c.is_alphabetic() || **c == '&').map(|c| low(*c)).collect();
        let end = at + word.chars().count();
        (ANDS.contains(&word.as_str()) && text.get(end) == Some(&' ')).then(|| skip(end))
    };
    let at = skip(end);
    if is_comma(text.get(at)) {
        let at = skip(at + 1);
        return Some(and(at).map_or((Between::Comma, at), |at| (Between::And, at)));
    }
    if at == end {
        return None;
    }
    Some(and(at).map_or((Between::Blank, at), |at| (Between::And, at)))
}

/// Sentences that begin with nothing but names, two or more, up to a mark: all of
/// them are called ("Ada, Bora and Kit. What do you think?"). After two with a comma
/// the last one needs no mark ("Ada, Bora, Kit what do you think?"), nor before words that
/// call them, also one alone ([`invited`]). `spans`: see [`is_list`].
fn listed(text: &[char], here: &HashMap<char, Vec<Known>>, others: &HashMap<char, Vec<Known>>, spans: &[(usize, usize)]) -> Vec<Item> {
    let find = |at: usize| item(text, at, here, false).or_else(|| item(text, at, others, true));
    let mut out = Vec::new();
    for at in 0..text.len() {
        if !text[at].is_alphanumeric() || (at > 0 && text[at - 1].is_alphanumeric()) {
            continue;
        }
        let first = starts_sentence(text, at) || greeted(text, at);
        let Some(one) = first.then(|| find(at)).flatten() else { continue };
        let (mut items, mut gaps) = (vec![one], Vec::new());
        while let Some((gap, next)) = between(text, items[items.len() - 1].end) {
            let Some(i) = find(next) else { break };
            items.push(i);
            gaps.push(gap);
        }
        let last = &items[items.len() - 1];
        let mark = last.end + text[last.end..].iter().take_while(|c| **c == ' ').count();
        let marked = text.get(mark).is_none_or(|c| {
            is_comma(Some(c)) || matches!(c, '.' | ':' | ';' | '?' | '!' | '~' | '\n' | '\u{2026}' | '\u{3002}' | '\u{FF1A}' | '\u{FF1F}' | '\u{FF01}')
        });
        let invited = invited(text, last.end, items.len(), last.ends == End::Join);
        let marked = marked || invited;
        // names side by side: two calls, or Korean names before a mark
        let beside = |n: usize| {
            let (a, b) = (&items[n], &items[n + 1]);
            (a.ends == End::Call && b.ends == End::Call) || (marked && a.hangul && b.hangul)
        };
        // (but "Ada, Bora, Will you look?")
        let word: String = text[mark.min(text.len())..].iter().take_while(|c| c.is_alphanumeric()).map(|c| low(*c)).collect();
        let third = items.len() > 2 && gaps.iter().all(|g| *g == Between::Comma) && last.ends == End::Bare && !matches!(word.as_str(), "" | "you" | "i" | "we");
        let good = (items.len() > 1 || invited)
            && !items.iter().all(|i| i.absent)
            && (marked || last.ends == End::Call || third)
            && !(is_comma(text.get(mark)) && is_list(text, mark + 1, spans))
            && gaps.iter().enumerate().all(|(n, gap)| *gap != Between::Blank || items[n].ends == End::Join || beside(n));
        if good {
            out.extend(items);
        }
    }
    out
}

struct Hit {
    start: usize,
    /// Behind the name and a title of its own.
    end: usize,
    members: Vec<usize>,
    /// It is spoken to: a tag, a greeting, the ending of a call.
    spoken: bool,
    /// It is surely the person, but perhaps only spoken about: a full name, a title.
    person: bool,
    /// Worth suggesting: written as the name is.
    like: bool,
    /// Behind it comes a comma.
    comma: bool,
}

/// The names this one had before, as [`names`] has those of now. One that is the
/// name of somebody else here now is theirs.
fn former(g: &Graph, members: &[usize], i: usize) -> Vec<(String, bool, bool)> {
    let old: Vec<String> = g.former_names(i).iter().map(|w| util::nfc(w).into_owned()).collect();
    let mine = |w: &&String| w.chars().next().is_some_and(char::is_alphabetic) && !g.is_name_of(w, members);
    let full = |w: &String| w.contains(' ') || called_by(w).is_some_and(|c| old.contains(&c));
    old.iter().filter(mine).map(|w| (w.clone(), full(w), true)).collect()
}

/// The names of these people, by their first character: a message is long, a room
/// has many names.
fn known(cfg: &Config, g: &Graph, members: &[usize]) -> HashMap<char, Vec<Known>> {
    let mut known: HashMap<String, Known> = HashMap::new();
    for &i in members {
        let old = former(g, members, i);
        for (name, full, former) in names(cfg, &g.nodes[i]).into_iter().map(|(n, f)| (n, f, false)).chain(old) {
            let new = |n: &str| Known { members: vec![], without_i: vec![], name: n.chars().collect(), full: false, former: false };
            if let Some(n) = without_i(&name) {
                let k = known.entry(n.to_lowercase()).or_insert_with(|| new(n));
                if !k.without_i.contains(&i) {
                    k.without_i.push(i);
                }
            }
            let k = known.entry(name.to_lowercase()).or_insert_with(|| new(&name));
            k.full |= full;
            k.former |= former;
            if !k.members.contains(&i) {
                k.members.push(i);
            }
        }
    }
    // what everybody here is called (the team) tells nobody apart
    let tells = |k: &Known| k.members.len() < SHARED && (members.len() == 1 || k.former || k.members.len() < members.len());
    let mut by_first: HashMap<char, Vec<Known>> = HashMap::new();
    for k in known.into_values().filter(tells) {
        by_first.entry(low(k.name[0])).or_default().push(k);
    }
    by_first
}

/// A message without the lines that quote somebody (`> ...`) and without code: whoever
/// is spoken to there is not spoken to here.
pub(crate) fn own_text(message: &str) -> String {
    let mut fenced = false;
    let mut out = String::with_capacity(message.len());
    for line in message.split_inclusive('\n') {
        let start = line.trim_start();
        let fence = start.starts_with("```");
        if fence {
            fenced = !fenced;
        }
        out.push_str(if fence || fenced || start.starts_with('>') { "\n" } else { line });
    }
    out
}

/// Languages in which the panel calls somebody.
const PANEL: [&str; 2] = ["ko", "en"];

/// Who is called by number at the start of a message in the words of the panel, and what
/// follows them. A number is often something else (a year, an issue), so nothing but those
/// words counts, with the whole number of somebody in the room and a name that is theirs.
fn numbered<'t>(cfg: &Config, g: &Graph, members: &[usize], message: &'t str) -> (Vec<usize>, &'t str) {
    let text = message.trim();
    // (most messages have no number, and a room may have many people)
    let there: Vec<(usize, Vec<String>)> = members
        .iter()
        .filter(|i| text.contains(&g.nodes[**i].id))
        .map(|i| (*i, std::iter::once(util::nfc(&g.nodes[*i].label).into_owned()).chain(names(cfg, &g.nodes[*i]).into_iter().map(|(n, _)| n)).collect()))
        .collect();
    if there.is_empty() {
        return (vec![], message);
    }
    for lang in PANEL {
        let [alone, named, end] = ["by-number", "with-number", "call"].map(|s| {
            let open = ["id", "name", "names"].map(|k| (k, format!("{{{k}}}")));
            crate::panel::say(lang, s, &open)
        });
        let (mut who, mut rest) = (Vec::new(), text);
        loop {
            let behind = |form: String| rest.strip_prefix(form.as_str()).filter(|r| r.starts_with(','));
            let mut found: Vec<(usize, &str)> = Vec::new();
            for (i, names) in &there {
                let id = &g.nodes[*i].id;
                let with = names.iter().find_map(|n| behind(named.replace("{id}", id).replace("{name}", n)));
                found.extend(with.or_else(|| behind(alone.replace("{id}", id))).map(|r| (*i, r)));
            }
            // of two with the same number none is certain
            let [(i, after)] = found[..] else { break };
            if !who.contains(&i) {
                who.push(i);
            }
            rest = after;
            match rest.strip_prefix(", ") {
                Some(next) => rest = next,
                None => break,
            }
        }
        // "number 12, the login page, is still open" and "Hope (7), page 12" are no calls: in English
        // only the whole sentence is
        let sentence = end.replace("{names}, ", "");
        if !who.is_empty() && (lang != "en" || rest == sentence) {
            return (who, rest);
        }
    }
    (vec![], message)
}

/// Whom among `members` a message calls. Who is spoken to comes before who is
/// spoken about; of several who are only spoken about none is certain.
pub fn called(cfg: &Config, g: &Graph, members: &[usize], message: &str) -> Called {
    let text = own_text(&util::nfc(message));
    let (mut sure, rest) = numbered(cfg, g, members, &text);
    let others = by_name(cfg, g, members, rest);
    if sure.is_empty() {
        return others;
    }
    // "0002, and Ada, ..."
    let more = others.sure.into_iter().filter(|_| others.spoken);
    more.for_each(|i| {
        if !sure.contains(&i) {
            sure.push(i)
        }
    });
    let maybe = others.maybe.into_iter().filter(|i| !sure.contains(i)).collect();
    Called { sure, spoken: true, maybe, absent: others.absent }
}

/// [`called`], by the names in it.
fn by_name(cfg: &Config, g: &Graph, members: &[usize], message: &str) -> Called {
    let text: Vec<char> = message.chars().take(MAX_TEXT).collect();
    let by_first = known(cfg, g, members);
    let mut hits: Vec<Hit> = Vec::new();
    for at in 0..text.len() {
        let before = at.checked_sub(1).map(|i| text[i]);
        // `-ada` and `_ada` go on from another word; a list mark has a blank behind it
        let inside = |c: char, i: usize| c.is_alphanumeric() || (matches!(c, '-' | '_' | '.') && i > 0 && text[i - 1].is_alphanumeric());
        if before.is_some_and(|c| inside(c, at - 1)) {
            continue;
        }
        let tagged = before == Some('@') && !at.checked_sub(2).is_some_and(|i| text[i].is_alphanumeric());
        for k in by_first.get(&low(text[at])).into_iter().flatten() {
            let Some(name_end) = matches_at(&text, at, &k.name) else { continue };
            let Some((after, stop)) = after(&text, name_end, k.name[k.name.len() - 1]) else { continue };
            let mut who = k.members.clone();
            if after == After::Call {
                who.extend(k.without_i.iter().filter(|i| !k.members.contains(i)));
            }
            if who.is_empty() {
                continue;
            }
            let greeted = greeted(&text, at);
            let first = greeted || starts_sentence(&text, at);
            let (after, stop) = if after == After::Job && !first { (After::Word, stop) } else { (after, stop) };
            let same = text[at] == k.name[0];
            let whole = text[at..name_end].iter().filter(|c| !c.is_whitespace()).eq(k.name.iter().filter(|c| !c.is_whitespace()));
            // a call ending is also "it is <word>": only where nothing else fits
            let call = after == After::Call && (first || matches!(text.get(name_end + 1), Some(',' | '!' | '~')));
            // "Hi Ada Byron" is somebody else than Ada Lovelace
            let surname = text.get(name_end) == Some(&' ')
                && text.get(name_end + 1).is_some_and(|c| c.is_uppercase())
                && text.get(name_end + 2).is_some_and(|c| c.is_alphabetic());
            let titled = matches!(after, After::Title | After::Job);
            let hello = greeted && (titled || (same && after == After::Word && !is_hangul(text[at]) && !surname));
            let spoken = tagged || call || hello || summoned(&text, at, name_end);
            let person = titled || (k.full && whole);
            let comma = stop.is_some_and(|s| is_comma(text.get(s)));
            let end = stop.unwrap_or(name_end);
            hits.push(Hit { start: at, end, members: who, spoken, person, like: same || spoken || person || k.full, comma });
        }
    }
    // "Ada" inside "Ada Lovelace" is the same call
    let spans: Vec<(usize, usize)> = hits.iter().map(|h| (h.start, h.end)).collect();
    hits.retain(|h| !spans.iter().any(|(s, e)| *s <= h.start && h.end <= *e && e - s > h.end - h.start));
    hits.sort_by_key(|h| h.start);
    // names with a comma at the start of a sentence, also several: "Ada, Bora, look"
    let mut chain: BTreeSet<usize> = BTreeSet::new();
    let next = |at: usize| text[at..].iter().position(|c| *c != ' ').map_or(text.len(), |n| at + n);
    for h in &hits {
        if h.comma && (chain.contains(&h.start) || starts_sentence(&text, h.start) || greeted(&text, h.start)) {
            chain.insert(h.start);
            let n = next(h.end + 1);
            if hits.iter().any(|o| o.start == n && o.comma) {
                chain.insert(n);
            }
        }
    }
    let mut lists: BTreeSet<usize> = BTreeSet::new();
    for h in hits.iter().rev().filter(|h| chain.contains(&h.start)) {
        let n = next(h.end + 1);
        let list = if chain.contains(&n) { lists.contains(&n) } else { is_list(&text, h.end + 1, &spans) };
        if list {
            lists.insert(h.start);
        }
    }
    let alone = |f: &dyn Fn(&Hit) -> bool| -> Vec<usize> {
        let mut out = Vec::new();
        for h in hits.iter().filter(|h| h.members.len() == 1 && f(h)) {
            if !out.contains(&h.members[0]) {
                out.push(h.members[0]);
            }
        }
        out
    };
    // a list with somebody who is not in this room is looked for among all the people
    let outside = || {
        let types = crate::persona::people_types(cfg);
        let there = |(i, n): &(usize, &Node)| !members.contains(i) && !crate::persona::ended(cfg, n);
        types.iter().flat_map(|t| g.of_type(t)).filter(there).map(|(i, _)| i).collect::<Vec<_>>()
    };
    let list = if hits.is_empty() { vec![] } else { listed(&text, &by_first, &known(cfg, g, &outside()), &spans) };
    let in_list = |h: &Hit| list.iter().any(|i| i.start == h.start && i.who.len() == 1);
    let mut sure = alone(&|h| h.spoken || in_list(h) || (chain.contains(&h.start) && !lists.contains(&h.start)));
    let spoken = !sure.is_empty();
    if !spoken {
        sure = alone(&|h| h.person);
        if sure.len() > 1 {
            sure.clear();
        }
    }
    let mut maybe: Vec<usize> = Vec::new();
    for h in hits.iter().filter(|h| h.like || chain.contains(&h.start)) {
        for i in &h.members {
            if !sure.contains(i) && !maybe.contains(i) {
                maybe.push(*i);
            }
        }
    }
    sure.truncate(MAX_PICK);
    maybe.truncate(MAX_SUGGESTED);
    let mut absent: Vec<usize> = Vec::new();
    for i in list.iter().filter(|i| i.absent && i.who.len() == 1).map(|i| i.who[0]) {
        if !absent.contains(&i) {
            absent.push(i);
        }
    }
    absent.truncate(MAX_SUGGESTED);
    Called { sure, spoken, maybe, absent }
}

// ------------------------------------------------------------------ subject

/// Most words of a message that are looked up.
const MAX_WORDS: usize = 40;

/// The words of a message that may be its subject, without Korean particles.
pub(crate) fn subject_words(message: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for w in util::nfc(message).split(|c: char| !c.is_alphanumeric()) {
        let mut w = w.to_lowercase();
        if w.chars().last().is_some_and(is_hangul)
            && let Some(p) = PARTICLES.iter().filter(|p| w.ends_with(**p)).max_by_key(|p| p.len())
            && w[..w.len() - p.len()].chars().count() > 1
        {
            w.truncate(w.len() - p.len());
        }
        let enough = if w.chars().any(is_hangul) { 2 } else { 4 };
        if w.chars().count() >= enough && !words.contains(&w) && words.len() < MAX_WORDS {
            words.push(w);
        }
    }
    words
}

/// The members whose texts have the most of the rarer words of a message.
fn by_subject(cfg: &Config, g: &Graph, case: &CaseDef, members: &[usize], message: &str) -> Vec<usize> {
    let people: Vec<usize> = members.iter().copied().filter(|i| crate::persona::working(cfg, &g.nodes[*i])).collect();
    let told = telling(cfg, g, case, &people, subject_words(message));
    let score = |i: &usize| told.iter().filter(|(_, with)| with.contains(i)).map(|(n, _)| n).sum::<f64>();
    let mut best: Vec<(usize, f64)> = people.iter().map(|i| (*i, score(i))).filter(|(_, s)| *s > 0.0).collect();
    best.sort_by(|a, b| b.1.total_cmp(&a.1));
    best.into_iter().take(MAX_SUGGESTED).map(|(i, _)| i).collect()
}

/// How much each of these words tells about who has it in their texts, and who that is.
fn telling(cfg: &Config, g: &Graph, case: &CaseDef, people: &[usize], words: Vec<String>) -> Vec<(f64, Vec<usize>)> {
    let docs: Vec<&String> = case.docs.iter().chain(case.docs_on_demand.iter().map(|d| &d.name)).collect();
    let has = |i: usize, w: &str| {
        let n = &g.nodes[i];
        cfg.persona.basics.iter().any(|f| n.get_str(f).to_lowercase().contains(w)) || docs.iter().filter_map(|d| n.doc(d)).any(|d| d.lower().contains(w))
    };
    let with = words.iter().map(|w| people.iter().copied().filter(|i| has(*i, w)).collect::<Vec<_>>());
    // what more than half of them have tells nobody apart
    with.filter(|p| !p.is_empty() && p.len() * 2 <= people.len()).map(|p| ((people.len() as f64 / p.len() as f64).ln(), p)).collect()
}

/// Up to `n` of `free` who know the subject, each for other words than the one
/// before: two who would say the same are not both taken. `people`: everyone in the room.
pub(crate) fn experts(cfg: &Config, g: &Graph, case: &CaseDef, people: &[usize], free: &[usize], words: Vec<String>, n: usize) -> Vec<usize> {
    let mut told = telling(cfg, g, case, people, words);
    let mut out: Vec<usize> = Vec::new();
    while out.len() < n {
        let score = |i: &usize| told.iter().filter(|(_, with)| with.contains(i)).map(|(n, _)| n).sum::<f64>();
        let best = free.iter().filter(|i| !out.contains(i)).map(|i| (*i, score(i))).filter(|(_, s)| *s > 0.0);
        let Some((i, _)) = best.max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        told.retain(|(_, with)| !with.contains(&i));
        out.push(i);
    }
    out
}
