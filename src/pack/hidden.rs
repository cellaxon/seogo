//! Characters that a person does not see and an AI reads. In a pack they are refused, but for
//! those that make up an emoji or that some scripts cannot do without.

/// The first characters of a text in one line, with what cannot be seen written out.
pub fn shown(text: &str, most: usize) -> String {
    let mut out = String::new();
    for (n, c) in text.trim().chars().enumerate() {
        if n == most {
            return out + "...";
        }
        put(&mut out, c, false);
    }
    out
}

/// A whole text for a person to read, with what cannot be seen written out. Its lines stay.
pub fn readable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        put(&mut out, c, true);
    }
    out
}

fn put(out: &mut String, c: char, lines: bool) {
    match c {
        '\n' | '\t' if lines => out.push(c),
        '\t' => out.push(' '),
        // (what a private character looks like, only its font knows)
        c if c.is_control() || class(c) != Class::Seen || matches!(c, '\u{E000}'..='\u{F8FF}') => out.push_str(&format!("[U+{:04X}]", c as u32)),
        c => out.push(c),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Seen,
    /// Joins or parts the letters beside it.
    Joiner,
    /// Whether the character before it has colours.
    Colour,
    /// Nothing that a text needs.
    Never,
}

/// What has no shape of its own: all that Unicode calls default ignorable, and the ends of lines
/// and the marks for notes that most programs do not show.
fn class(c: char) -> Class {
    match c as u32 {
        0x200C | 0x200D => Class::Joiner,
        0xFE0E | 0xFE0F => Class::Colour,
        0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F => Class::Never,
        0x3164 | 0xFE00..=0xFE0D | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF => Class::Never,
        _ => Class::Seen,
    }
}

fn emoji(c: char) -> bool {
    matches!(c as u32, 0x23 | 0x2A | 0x30..=0x39 | 0xA9 | 0xAE | 0x203C | 0x2049 | 0x20E3 | 0x2100..=0x214F | 0x2190..=0x2BFF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF)
}

/// Emoji only as the picture of a key: 1, # and *.
fn plain(c: char) -> bool {
    matches!(c, '0'..='9' | '#' | '*')
}

/// Scripts whose letters change with their neighbours, so that a joiner is a part of the spelling.
fn joins(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x0DFF | 0x0F00..=0x109F | 0x1780..=0x18AF | 0xA840..=0xA87F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFC | 0x10A00..=0x11FFF | 0x1E900..=0x1E95F)
}

/// Every hidden character: its place, counted in bytes, and what it is.
pub fn find(text: &str) -> Vec<(usize, char)> {
    let all: Vec<char> = text.chars().collect();
    let is = |i: Option<usize>, what: fn(char) -> bool| i.and_then(|i| all.get(i)).is_some_and(|c| what(*c));
    let hides = |i: usize| {
        let before = i.checked_sub(1);
        match class(all[i]) {
            Class::Seen => false,
            Class::Never => true,
            Class::Colour => !is(before, emoji) || (is(before, plain) && !is(Some(i + 1), |c| c == '\u{20E3}')),
            Class::Joiner => {
                // (the emoji before it, over the sign for its colour)
                let coloured = is(before, |c| class(c) == Class::Colour) && is(i.checked_sub(2), emoji);
                let picture =
                    all[i] == '\u{200D}' && (coloured || is(before, emoji)) && is(Some(i + 1), emoji) && !is(before, plain) && !is(Some(i + 1), plain);
                !(picture || is(before, joins))
            }
        }
    };
    text.char_indices().enumerate().filter(|(i, _)| hides(*i)).map(|(_, found)| found).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(t: &str) -> Vec<u32> {
        find(t).into_iter().map(|(_, c)| c as u32).collect()
    }

    #[test]
    fn what_is_seen_and_what_a_script_needs_is_fine() {
        for t in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
            "\u{2764}\u{FE0F}\u{200D}\u{1F525} 1\u{FE0F}\u{20E3}",
            "\u{1F44B}\u{1F3FD}\u{200D}\u{2642}\u{FE0F}",
            "\u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}",
            "\u{915}\u{94D}\u{200D}\u{937}",
            "\u{D55C}\u{AE00} \u{4F60}\u{597D} \u{1112}\u{1161}",
            "\u{0DC1}\u{0DCA}\u{200D}\u{0DBB}",
            "a\u{A0}b\u{3000}c",
        ] {
            assert_eq!(found(t), [0u32; 0], "{t:?}");
        }
    }

    #[test]
    fn what_hides_is_found() {
        for (t, n) in [
            ("a\u{200B}b", 1),
            ("a\u{200D}b", 1),
            ("\u{E0068}\u{E0069}", 2),
            // the flag of Scotland is made as a hidden text is
            ("\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}", 6),
            ("\u{845B}\u{E0100}", 1),
            ("\u{5D0}\u{5D1} (C++)\u{200E}", 1),
            ("\u{202E}abc", 1),
            ("\u{2066}abc\u{2069}", 2),
            ("abc\u{200F}", 1),
            // bytes as the looks of one emoji
            ("\u{1F600}\u{FE0F}\u{FE0F}", 1),
            ("\u{1F600}\u{E0101}\u{E0102}", 2),
            ("a\u{FE01}", 1),
            ("mid\u{FEFF}dle", 1),
            ("\u{3164}\u{115F}", 2),
            ("one\u{2028}two", 1),
        ] {
            assert_eq!(found(t).len(), n, "{t:?}");
        }
    }

    #[test]
    fn what_is_shown_can_be_seen() {
        assert_eq!(shown("  a\u{200B}b\u{1B}[31m\tc\nd", 40), "a[U+200B]b[U+001B][31m c[U+000A]d");
        assert_eq!(shown("abcdef", 3), "abc...");
        assert_eq!(readable("a\r\nb\u{202E}\tc\r"), "a\nb[U+202E]\tc[U+000D]");
    }
}
