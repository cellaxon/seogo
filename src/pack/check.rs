//! What a pack is checked for, as one table: exporting, importing and a backup look with the same
//! functions and differ only in what follows from a finding. The functions do not know who asks.

use serde_json::{Value, json};

/// Who asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Export,
    Import,
    Backup,
}

/// What follows from a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Everything stops.
    Refuse,
    /// Only this stays out, and it is named.
    LeaveOut,
    /// A person decides.
    Ask,
    /// It is shown.
    Tell,
    /// It does not matter here.
    Pass,
}

/// One kind of finding, in the order of [`TABLE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    // the zip and its files
    ZipBroken,
    ZipKind,
    ZipMismatch,
    Limit,
    Path,
    Link,
    Name,
    NameTwice,
    Executable,
    OtherContent,
    UnknownFile,
    Nobody,
    PictureKind,
    PictureBroken,
    PictureMissing,
    PicturePlace,
    Changed,
    // what it is
    Backup,
    Format,
    Needs,
    // its list and texts
    NotText,
    Value,
    UnknownKey,
    KeyTwice,
    KeyMissing,
    NotForOthers,
    Rights,
    // what must not get out
    Secret,
    SecretFile,
    Contact,
    PcPath,
    AboutUser,
    ShortMemory,
    OfPerson,
    OtherName,
    // what is hidden, and what asks for a look
    Hidden,
    Html,
    LinkAddress,
    TextPicture,
    Look,
}

pub struct Row {
    pub rule: Rule,
    /// Its name in an answer.
    pub code: &'static str,
    pub export: Verdict,
    pub import: Verdict,
    pub backup: Verdict,
}

const fn row(rule: Rule, code: &'static str, export: Verdict, import: Verdict, backup: Verdict) -> Row {
    Row { rule, code, export, import, backup }
}

pub const TABLE: &[Row] = {
    use Verdict::*;
    &[
        row(Rule::ZipBroken, "zip_broken", Refuse, Refuse, Refuse),
        // a password, several parts, another way to store files
        row(Rule::ZipKind, "zip_kind", Refuse, Refuse, Refuse),
        // its list and its files say different things, or files lie in each other
        row(Rule::ZipMismatch, "zip_mismatch", Refuse, Refuse, Refuse),
        row(Rule::Limit, "limit", Refuse, Refuse, Refuse),
        row(Rule::Path, "path", Refuse, Refuse, Refuse),
        row(Rule::Link, "link", Refuse, Refuse, Refuse),
        row(Rule::Name, "name", Refuse, Refuse, Refuse),
        row(Rule::NameTwice, "name_twice", Refuse, Refuse, Refuse),
        row(Rule::Executable, "executable", Refuse, Refuse, LeaveOut),
        row(Rule::OtherContent, "other_content", Refuse, Refuse, Pass),
        row(Rule::UnknownFile, "unknown_file", LeaveOut, LeaveOut, LeaveOut),
        // a folder below people/ whose key is not in the list: perhaps a typo, and then somebody is missing
        row(Rule::Nobody, "nobody", LeaveOut, LeaveOut, Pass),
        row(Rule::PictureKind, "picture_kind", LeaveOut, LeaveOut, Pass),
        row(Rule::PictureBroken, "picture_broken", LeaveOut, LeaveOut, Pass),
        // an entry of the list whose file is left out or not there
        row(Rule::PictureMissing, "picture_missing", LeaveOut, LeaveOut, Pass),
        // the place goes out of the copy; a backup keeps the photo as it is
        row(Rule::PicturePlace, "picture_place", Tell, Tell, Tell),
        // after seogo wrote checksums.json. Perhaps on purpose, and whoever means harm takes that file out
        row(Rule::Changed, "changed", Refuse, Ask, Refuse),
        row(Rule::Backup, "backup", Refuse, Refuse, Pass),
        row(Rule::Format, "format", Refuse, Refuse, Refuse),
        row(Rule::Needs, "needs", Refuse, Refuse, Refuse),
        row(Rule::NotText, "not_text", Refuse, Refuse, Pass),
        row(Rule::Value, "value", Refuse, Refuse, Pass),
        row(Rule::UnknownKey, "unknown_key", LeaveOut, LeaveOut, Pass),
        row(Rule::KeyTwice, "key_twice", Refuse, Refuse, Pass),
        row(Rule::KeyMissing, "key_missing", Refuse, Refuse, Pass),
        row(Rule::NotForOthers, "not_for_others", Refuse, Refuse, Pass),
        row(Rule::Rights, "rights", Refuse, Tell, Pass),
        row(Rule::Secret, "secret", Refuse, Refuse, Tell),
        row(Rule::SecretFile, "secret_file", Refuse, Refuse, LeaveOut),
        row(Rule::Contact, "contact", Ask, Tell, Pass),
        row(Rule::PcPath, "pc_path", Ask, Tell, Pass),
        // only the folder that gives something away can know these: its memories, and who else is in it
        row(Rule::AboutUser, "about_user", Refuse, Pass, Pass),
        // a few words that a person may say too, without having them from there
        row(Rule::ShortMemory, "short_memory", Ask, Pass, Pass),
        row(Rule::OfPerson, "memory_of_person", Ask, Pass, Pass),
        row(Rule::OtherName, "name_of_somebody_else", Ask, Pass, Pass),
        row(Rule::Hidden, "hidden", Refuse, Refuse, Pass),
        row(Rule::Html, "html", LeaveOut, Refuse, Pass),
        row(Rule::LinkAddress, "link_address", Refuse, Refuse, Pass),
        row(Rule::TextPicture, "text_picture", Refuse, Refuse, Pass),
        row(Rule::Look, "look", Tell, Tell, Pass),
    ]
};

impl Rule {
    pub fn row(self) -> &'static Row {
        &TABLE[self as usize]
    }

    pub fn code(self) -> &'static str {
        self.row().code
    }

    pub fn verdict(self, who: Use) -> Verdict {
        let r = self.row();
        match who {
            Use::Export => r.export,
            Use::Import => r.import,
            Use::Backup => r.backup,
        }
    }
}

/// Something that was found, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub rule: Rule,
    /// The path in the pack; empty for the pack as a whole.
    pub file: String,
    pub line: Option<usize>,
    /// The key of `pack.toml`, such as `people[2].role`.
    pub key: Option<String>,
    /// Why, in words of seogo.
    pub what: String,
    /// The line itself, short, with what cannot be seen written out. Never for a secret.
    pub text: Option<String>,
}

impl Found {
    pub fn new(rule: Rule, file: &str, what: impl Into<String>) -> Found {
        Found { rule, file: file.into(), line: None, key: None, what: what.into(), text: None }
    }

    pub fn line(self, line: usize) -> Found {
        Found { line: Some(line), ..self }
    }

    pub fn key(self, key: &str) -> Found {
        Found { key: Some(key.into()), ..self }
    }

    pub fn text(self, text: &str) -> Found {
        Found { text: Some(super::hidden::shown(text, MOST_SHOWN)), ..self }
    }

    pub fn json(&self) -> Value {
        let mut v = json!({"code": self.rule.code()});
        if !self.file.is_empty() {
            v["file"] = json!(super::hidden::shown(&self.file, MOST_SHOWN));
        }
        if let Some(l) = self.line {
            v["line"] = json!(l);
        }
        if let Some(k) = &self.key {
            v["key"] = json!(super::hidden::shown(k, MOST_KEY));
        }
        v["what"] = json!(super::hidden::shown(&self.what, 4 * MOST_SHOWN));
        if let Some(t) = &self.text {
            v["text"] = json!(t);
        }
        v
    }
}

/// Most characters of a line of a pack in an answer.
pub(super) const MOST_SHOWN: usize = 160;
/// And of a key, which can be any text when nobody knows it.
const MOST_KEY: usize = 60;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_the_number_of_its_row() {
        for (i, r) in TABLE.iter().enumerate() {
            assert_eq!(r.rule as usize, i, "{}", r.code);
            assert_eq!(TABLE.iter().filter(|o| o.code == r.code).count(), 1, "{}", r.code);
        }
        assert_eq!(Rule::Look as usize + 1, TABLE.len(), "a rule without a row");
    }

    /// Giving something away is never easier than taking it in.
    #[test]
    fn what_is_refused_on_the_way_in_does_not_go_out() {
        for r in TABLE.iter().filter(|r| r.import == Verdict::Refuse) {
            assert!(matches!(r.export, Verdict::Refuse | Verdict::LeaveOut), "{}", r.code);
        }
    }
}
