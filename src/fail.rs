//! An error with its kind.
//!
//! Most errors of seogo are a text for whoever asked. Where the program itself does one
//! thing after this error and another after that one, it goes by the [`Kind`] and never by
//! the words. With `?` a text becomes a `Fail` of no kind, and a `Fail` its text again.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Nobody asks what it is.
    Other,
    /// Somebody else had the lock all the time.
    Locked,
    /// It is not any more what it was when it was read, and nothing was written.
    Conflict,
    /// Something with this id or name is there already.
    Exists,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub kind: Kind,
    pub text: String,
}

impl Kind {
    pub fn with(self, text: impl Into<String>) -> Fail {
        Fail { kind: self, text: text.into() }
    }
}

impl Fail {
    pub fn is(&self, kind: Kind) -> bool {
        self.kind == kind
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<String> for Fail {
    fn from(text: String) -> Fail {
        Kind::Other.with(text)
    }
}

impl From<&str> for Fail {
    fn from(text: &str) -> Fail {
        Kind::Other.with(text)
    }
}

impl From<Fail> for String {
    fn from(e: Fail) -> String {
        e.text
    }
}
