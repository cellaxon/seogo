//! What looks like a secret: a text with one is not written, and a line with one is not shown.

/// Built-in secret patterns: (name, regex). Prefixes that services always
/// write in one letter case are matched case-sensitively, and every pattern
/// starts at a word boundary, so "risk-management-..." is not an `sk-` key.
const SECRET_PATTERNS: &[(&str, &str)] = &[
    ("GitHub token", r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})"),
    ("GitLab token", r"\bgl(?:pat|dt|rt)-[A-Za-z0-9_-]{20,}"),
    ("API key (sk-)", r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}"),
    ("Slack token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
    ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}"),
    ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    ("private key", r"-----BEGIN [A-Z ]*PRIVATE KEY"),
    ("JWT", r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+"),
    ("bearer token", r"(?i)\bbearer\s+[a-z0-9._~+/=-]{20,}"),
    ("password", r"(?i)\b(?:password|passwd|pwd)\s*[:=]\s*\S{6,}"),
];

/// Secrets are never stored. `settings.secret_builtin = false` turns the
/// built-in patterns off; `settings.secret_patterns` are always used. The
/// error names the pattern and where it matched, so the caller can fix the
/// text.
pub fn refuse_secrets(text: &str, settings: &crate::config::Settings) -> Result<(), String> {
    let refuse = |name: &str, at: usize| {
        Err(format!(
            "refused: the text looks like a secret ({name}, at character {}); remove it or, if it is ordinary text, see settings.secret_builtin",
            text[..at].chars().count()
        ))
    };
    match secrets(text, settings, false).first() {
        Some((name, at)) => refuse(name, at.start),
        None => Ok(()),
    }
}

/// The first one: the name of the pattern, and where.
pub(crate) fn look(text: &str, settings: &crate::config::Settings) -> Option<(String, usize)> {
    secrets(text, settings, false).into_iter().next().map(|(name, at)| (name, at.start))
}

/// What looks like a secret in a text: the name of the pattern and where. Only
/// the first one unless `all`.
fn secrets(text: &str, settings: &crate::config::Settings, all: bool) -> Vec<(String, std::ops::Range<usize>)> {
    static BUILTIN: std::sync::LazyLock<Vec<(&str, regex::Regex)>> =
        std::sync::LazyLock::new(|| SECRET_PATTERNS.iter().map(|(n, p)| (*n, regex::Regex::new(p).unwrap())).collect());
    static CARD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\b\d{4}(?:[- ]?\d{4}){3}\b").unwrap());
    let mut out: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    let mut look = |name: &str, re: &regex::Regex, really: fn(&str) -> bool| {
        if all || out.is_empty() {
            let hits = re.find_iter(text).filter(|m| !(all && m.is_empty()) && really(m.as_str()));
            out.extend(hits.take(if all { usize::MAX } else { 1 }).map(|m| (name.to_string(), m.range())));
        }
    };
    if settings.secret_builtin {
        for (name, re) in BUILTIN.iter() {
            look(name, re, |_| true);
        }
        // a card number passes the Luhn check; an order number usually does not
        look("card number", &CARD, luhn);
    }
    for (i, p) in settings.secret_patterns.iter().enumerate() {
        if let Ok(re) = crate::util::regex(p) {
            look(&format!("settings.secret_patterns[{i}]"), &re, |_| true);
        }
    }
    out
}

/// What a line with a secret says instead.
pub const HIDDEN: &str = "[seogo: this line looks like a secret and is not shown]";

/// The text with [`HIDDEN`] for every line that holds (a part of) a secret,
/// and how many there are. The other lines keep their numbers.
pub(crate) fn hide_secrets(text: String, settings: &crate::config::Settings) -> (String, usize) {
    let mut found: Vec<std::ops::Range<usize>> = secrets(&text, settings, true)
        .into_iter()
        .map(|(name, at)| {
            // the key itself is in the lines after its first one
            let end = if name == "private key" { text[at.end..].find("-----END").map_or(text.len(), |i| at.end + i + 1) } else { at.end };
            at.start..end
        })
        .collect();
    if found.is_empty() {
        return (text, 0);
    }
    found.sort_by_key(|r| r.start);
    let (mut out, mut hidden, mut at, mut k, mut until) = (String::with_capacity(text.len()), 0, 0, 0, 0);
    for line in text.split_inclusive('\n') {
        let (start, end) = (at, at + line.len());
        at = end;
        while found.get(k).is_some_and(|r| r.start < end) {
            until = until.max(found[k].end);
            k += 1;
        }
        if until > start {
            hidden += 1;
            out.push_str(HIDDEN);
            out.push_str(&line[line.trim_end_matches('\n').len()..]);
        } else {
            out.push_str(line);
        }
    }
    (out, hidden)
}

fn luhn(s: &str) -> bool {
    let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = d.iter().rev().enumerate().map(|(i, &x)| if i % 2 == 1 { if x * 2 > 9 { x * 2 - 9 } else { x * 2 } } else { x }).sum();
    sum.is_multiple_of(10)
}
