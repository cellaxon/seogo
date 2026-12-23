//! Two changes of one text, made from the same text, put together line by line.

use crate::graph::frontmatter;
use crate::util::is_date;
use crate::wiki::{front_field, set_frontmatter};

/// `person` with what `seogo` changed in `base`. None: both changed the same
/// lines, or the result cannot be trusted. It keeps the line ends of `person`.
pub fn merge(base: &str, seogo: &str, person: &str) -> Option<String> {
    let mark = if person.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let crlf = person.matches("\r\n").count();
    // a text with both kinds of line ends has no kind to keep
    if crlf > 0 && crlf != person.matches('\n').count() {
        return None;
    }
    // an editor may change every line end of a file: that is no change of its lines
    let plain = |t: &str| t.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut texts = [plain(base), plain(seogo), plain(person)];
    // seogo sets this in every write, and it says only when: the later one counts
    let days = [1, 2].map(|i| front_field(&texts[i], "updated").filter(|d| is_date(d)));
    if let [Some(a), Some(b)] = &days {
        let later = a.max(b).clone();
        for t in texts.iter_mut().filter(|t| front_field(t, "updated").is_some()) {
            *t = set_frontmatter(t, &[("updated", later.clone())]);
        }
    }
    let [base, seogo, person] = &texts;
    let m = similar::TextMerge::from_lines(base, seogo, person);
    if m.is_conflicted() {
        return None;
    }
    let merged = m.to_string();
    // both had front matter that can be read: so must the result
    let sound = |t: &String| frontmatter(t).is_none_or(|f| yaml_rust2::YamlLoader::load_from_str(f).is_ok());
    let has = |t: &String| frontmatter(t).is_some();
    if (sound(seogo) && sound(person) && !sound(&merged)) || (has(seogo) && has(person) && !has(&merged)) {
        return None;
    }
    let merged = if crlf > 0 { merged.replace('\n', "\r\n") } else { merged };
    Some(format!("{mark}{merged}"))
}

#[cfg(test)]
mod tests {
    use super::merge;

    const BASE: &str = "---\ntitle: A\nupdated: 2026-01-01\n---\n\n# A\n\none\n\ntwo\n\nthree\n";

    fn with(from: &str, to: &str, day: &str) -> String {
        BASE.replace(from, to).replace("2026-01-01", day)
    }

    #[test]
    fn different_lines_come_together_and_the_later_day_counts() {
        let (s, p) = (with("one", "ONE", "2026-01-03"), with("three", "THREE", "2026-01-02"));
        let want = "---\ntitle: A\nupdated: 2026-01-03\n---\n\n# A\n\nONE\n\ntwo\n\nTHREE\n";
        assert_eq!(merge(BASE, &s, &p).as_deref(), Some(want));
        assert_eq!(merge(BASE, &p, &s).as_deref(), Some(want));
        // the same change twice is one change
        assert_eq!(merge(BASE, &s, &s).as_deref(), Some(s.as_str()));
    }

    #[test]
    fn the_same_line_is_a_conflict() {
        assert_eq!(merge(BASE, &with("two", "2", "2026-01-01"), &with("two", "zwei", "2026-01-01")), None);
        // also one that was taken away
        assert_eq!(merge(BASE, &with("two\n", "", "2026-01-01"), &with("two", "zwei", "2026-01-01")), None);
    }

    #[test]
    fn line_ends_are_no_change_and_stay_as_they_are() {
        let s = with("one", "ONE", "2026-01-01");
        let p = format!("\u{feff}{}", BASE.replace('\n', "\r\n"));
        assert_eq!(merge(BASE, &s, &p), Some(format!("\u{feff}{}", s.replace('\n', "\r\n"))));
        assert_eq!(merge(BASE, &s, &BASE.replacen('\n', "\r\n", 3)), None);
        // no line break at the end
        let p = with("three\n", "three", "2026-01-01");
        assert_eq!(merge(BASE, &s, &p), Some(s.trim_end().to_string()));
    }

    #[test]
    fn front_matter_that_breaks_is_a_conflict() {
        let (base, s, p) = ("---\na: 1\n---\n\nx\n", "---\na: 1\n---\n\nx\n\ny\n", "a: 1\n\nx\n");
        assert_eq!(merge(base, s, p).as_deref(), Some("a: 1\n\nx\n\ny\n"));
        let s = "---\na: 1\nk: [1,\n  2]\n---\n\nx\n";
        let p = "---\nk: 1\na: 1\n---\n\nx\n";
        // the same key twice
        assert_eq!(merge(base, s, p), None);
    }
}
