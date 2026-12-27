//! The hashes of the files of a pack, and the fingerprint of all of them. They tell whether a pack
//! is the same as another one, and never who made it.

use super::files::File;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const FILE: &str = "checksums.json";
const FORMAT: &str = "seogo-checksums/1";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Checksums {
    pub format: String,
    pub fingerprint: String,
    pub files: Vec<One>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct One {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// As it is counted: a text with LF, for git may change the ends of its lines.
fn counted(b: &[u8]) -> Cow<'_, [u8]> {
    if b.contains(&0) || std::str::from_utf8(b).is_err() || !b.windows(2).any(|w| w == b"\r\n") {
        return b.into();
    }
    let mut out = Vec::with_capacity(b.len());
    for (i, c) in b.iter().enumerate() {
        if *c != b'\r' || b.get(i + 1) != Some(&b'\n') {
            out.push(*c);
        }
    }
    out.into()
}

pub fn of(files: &[File]) -> Checksums {
    let mut all: Vec<One> = files
        .iter()
        .filter(|f| f.path != FILE)
        .map(|f| {
            let data = counted(&f.data);
            One { path: crate::util::nfc(&f.path).into_owned(), bytes: data.len() as u64, sha256: crate::txn::sha256(&data) }
        })
        .collect();
    all.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let lines: String = all.iter().map(|f| format!("{}  {}\n", f.sha256, f.path)).collect();
    Checksums { format: FORMAT.into(), fingerprint: format!("sha256:{}", crate::txn::sha256(lines.as_bytes())), files: all }
}

/// The files that are not what this `checksums.json` says. None: it cannot be read.
pub fn changed(says: &[u8], now: &Checksums) -> Option<Vec<String>> {
    let says: Checksums = serde_json::from_slice(says.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(says)).ok()?;
    if says.format != FORMAT {
        return None;
    }
    let mut out: Vec<String> = says.files.iter().filter(|f| !now.files.contains(f)).map(|f| f.path.clone()).collect();
    out.extend(now.files.iter().filter(|f| !says.files.iter().any(|s| s.path == f.path)).map(|f| f.path.clone()));
    if out.is_empty() && says.fingerprint != now.fingerprint {
        out.push(FILE.into());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(all: &[(&str, &[u8])]) -> Vec<File> {
        all.iter().map(|(p, d)| File { path: p.to_string(), data: d.to_vec() }).collect()
    }

    /// The numbers are those of `sha256sum`, as the document says.
    #[test]
    fn the_fingerprint_is_what_the_document_says() {
        let a = of(&files(&[("pack.toml", b"a\nb\n"), ("README.md", b"hello\n"), (FILE, b"{}")]));
        assert_eq!(a.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["README.md", "pack.toml"]);
        assert_eq!(a.files[0].sha256, "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03");
        let lines = format!("{}  README.md\n{}  pack.toml\n", a.files[0].sha256, a.files[1].sha256);
        assert_eq!(a.fingerprint, format!("sha256:{}", crate::txn::sha256(lines.as_bytes())));
        // git changed the ends of the lines; the order is another one
        assert_eq!(of(&files(&[("README.md", b"hello\r\n"), ("pack.toml", b"a\r\nb\r\n")])), a);
        // a picture is no text
        assert_ne!(of(&files(&[("a.png", b"\0\r\n")])).fingerprint, of(&files(&[("a.png", b"\0\n")])).fingerprint);
    }

    #[test]
    fn what_was_changed_is_named() {
        let a = of(&files(&[("a", b"1"), ("b", b"2")]));
        let says = serde_json::to_vec(&a).unwrap();
        assert_eq!(changed(&says, &a), Some(vec![]));
        assert_eq!(changed(&says, &of(&files(&[("a", b"9"), ("c", b"3")]))), Some(vec!["a".into(), "b".into(), "c".into()]));
        assert_eq!(changed(b"no", &a), None);
        let other = String::from_utf8(says).unwrap().replace("sha256:", "sha256:0");
        assert_eq!(changed(other.as_bytes(), &a), Some(vec![FILE.into()]));
    }
}
