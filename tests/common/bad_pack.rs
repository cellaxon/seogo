//! Packs that the tests make: a good one, and zips in every wrong form. They are made when a
//! test runs, for a file with a false token or a program in it does not belong in a repository.
#![allow(dead_code)]

use std::io::Write as _;
use std::path::Path;

pub const LIST: &str = r#"format = "seogo-pack/1"
id = "sora"
version = "1"
name = "Sora"
language = "en"
license = "CC-BY-4.0"

[author]
name = "Little Lighthouse"

[world]
kind = "a street"
facts = ["It rains on Mondays."]

[[people]]
key = "sora"
name = "Sora"
role = "Baker"
rooms = ["home"]

[[rooms]]
key = "home"
name = "Home"
purpose = "a rest"
"#;

#[derive(Clone)]
pub struct Pack(pub Vec<(String, Vec<u8>)>);

impl Pack {
    pub fn good() -> Pack {
        Pack(vec![
            ("pack.toml".into(), LIST.into()),
            ("people/sora/PROFILE.md".into(), "# Sora\n\n- Voice: chatty\n".into()),
            ("people/sora/NOTES.md".into(), "Likes rye.\n".into()),
            ("README.md".into(), "A pack.\n".into()),
        ])
    }

    /// With this file, instead of the one of this name.
    pub fn with(mut self, path: &str, data: impl Into<Vec<u8>>) -> Pack {
        self.0.retain(|(p, _)| p != path);
        self.0.push((path.into(), data.into()));
        self
    }

    pub fn without(mut self, path: &str) -> Pack {
        self.0.retain(|(p, _)| p != path);
        self
    }

    /// With this at the end of the list.
    pub fn list(self, more: &str) -> Pack {
        self.with("pack.toml", format!("{LIST}{more}"))
    }

    pub fn change(self, a: &str, b: &str) -> Pack {
        assert!(LIST.contains(a), "{a}");
        self.with("pack.toml", LIST.replacen(a, b, 1))
    }

    pub fn profile(self, text: &str) -> Pack {
        self.with("people/sora/PROFILE.md", text)
    }

    /// All of it in one folder.
    pub fn below(self, folder: &str) -> Pack {
        Pack(self.0.into_iter().map(|(p, d)| (format!("{folder}/{p}"), d)).collect())
    }

    pub fn write(&self, to: &Path) {
        for (p, d) in &self.0 {
            let p = to.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, d).unwrap();
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.0.iter().map(|(p, d)| Entry::new(p, d)).collect()
    }

    pub fn zip(&self) -> Vec<u8> {
        zip(&self.entries())
    }
}

pub fn deflate(d: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(d).unwrap();
    e.finish().unwrap()
}

pub fn crc(d: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(d);
    c.sum()
}

/// One file of a zip, as the list says it and as it stands before the file.
#[derive(Clone)]
pub struct Entry {
    pub name: Vec<u8>,
    pub before: Vec<u8>,
    pub packed: Vec<u8>,
    pub method: u16,
    pub flags: u16,
    pub crc: u32,
    pub bytes: u32,
    /// The size as it stands before the file, when it is another one.
    pub bytes_before: Option<u32>,
    pub made_by: u16,
    pub outside: u32,
    pub extra: Vec<u8>,
    /// Bytes behind it: its size, or what does not belong there.
    pub behind: Vec<u8>,
    /// Say another place in the list.
    pub at: Option<u32>,
}

impl Entry {
    pub fn new(name: &str, data: &[u8]) -> Entry {
        let (packed, method) = if data.len() > 40 { (deflate(data), 8) } else { (data.to_vec(), 0) };
        Entry {
            name: name.into(),
            before: name.into(),
            packed,
            method,
            flags: 1 << 11,
            crc: crc(data),
            bytes: data.len() as u32,
            bytes_before: None,
            made_by: 0x031E,
            outside: 0o100644 << 16,
            extra: vec![],
            behind: vec![],
            at: None,
        }
    }

    pub fn link(name: &str, to: &str) -> Entry {
        Entry { outside: 0o120777 << 16, ..Entry::new(name, to.as_bytes()) }
    }

    pub fn folder(name: &str) -> Entry {
        Entry { outside: 0o40755 << 16, ..Entry::new(name, b"") }
    }

    /// The size and the hash stand behind the file and not before it.
    pub fn told_behind(self, marked: bool) -> Entry {
        let mut behind = if marked { b"PK\x07\x08".to_vec() } else { vec![] };
        behind.extend([self.crc, self.packed.len() as u32, self.bytes].map(u32::to_le_bytes).concat());
        Entry { flags: self.flags | 1 << 3, behind, ..self }
    }
}

pub fn zip(all: &[Entry]) -> Vec<u8> {
    zip_with(all, b"", b"")
}

/// `before`: in front of the first file. `comment`: at the end.
pub fn zip_with(all: &[Entry], before: &[u8], comment: &[u8]) -> Vec<u8> {
    let mut out = before.to_vec();
    let mut list = Vec::new();
    for e in all {
        let at = e.at.unwrap_or(out.len() as u32);
        let told = e.flags & 8 == 0;
        let number = |n: u32| if told { n } else { 0 }.to_le_bytes();
        out.extend(b"PK\x03\x04\x14\0");
        out.extend([e.flags, e.method, 0, 0x21].map(u16::to_le_bytes).concat());
        out.extend(number(e.crc));
        out.extend(number(e.packed.len() as u32));
        out.extend(number(e.bytes_before.unwrap_or(e.bytes)));
        out.extend([e.before.len() as u16, 0].map(u16::to_le_bytes).concat());
        out.extend(&e.before);
        out.extend(&e.packed);
        out.extend(&e.behind);
        list.extend(b"PK\x01\x02");
        list.extend([e.made_by, 20, e.flags, e.method, 0, 0x21].map(u16::to_le_bytes).concat());
        list.extend([e.crc, e.packed.len() as u32, e.bytes].map(u32::to_le_bytes).concat());
        list.extend([e.name.len() as u16, e.extra.len() as u16, 0, 0, 0].map(u16::to_le_bytes).concat());
        list.extend(e.outside.to_le_bytes());
        list.extend(at.to_le_bytes());
        list.extend(&e.name);
        list.extend(&e.extra);
    }
    let (at, count) = (out.len() as u32, all.len() as u16);
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([count, count].map(u16::to_le_bytes).concat());
    out.extend([list.len() as u32, at].map(u32::to_le_bytes).concat());
    out.extend((comment.len() as u16).to_le_bytes());
    out.extend(comment);
    out
}
