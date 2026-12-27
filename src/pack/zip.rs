//! Reading a zip that somebody else made, and writing one ([`Writer`]). Only the plain form is read: files as they are or
//! deflated, one after the other, and behind them a list that says the same as they do. Anything
//! else is refused, because another program could see other files in it than this one does.
//!
//! No size that is written in the zip is believed: memory grows with what really comes out, and
//! reading ends at the size that was announced or at the limit of the caller.

use super::check::{Found, Rule};
use std::io::{Read, Seek, SeekFrom};

const END: [u8; 4] = *b"PK\x05\x06";
const LISTED: [u8; 4] = *b"PK\x01\x02";
const FILE: [u8; 4] = *b"PK\x03\x04";
const BEHIND: [u8; 4] = *b"PK\x07\x08";
/// The end of the list of a very large zip, and what says where that is.
const END_BIG: [u8; 4] = *b"PK\x06\x06";
const WHERE_BIG: [u8; 4] = *b"PK\x06\x07";
/// The length of each of these, without names.
const END_LEN: usize = 22;
const LISTED_LEN: usize = 46;
const FILE_LEN: usize = 30;
const END_BIG_LEN: usize = 56;
const WHERE_BIG_LEN: usize = 20;

/// A file or a folder of the list.
#[derive(Debug, Clone)]
pub struct Entry {
    /// As the zip has it, with `/`; a folder has one at its end.
    pub name: String,
    /// The name as bytes: what stands before the file has to be the same.
    raw: Vec<u8>,
    pub folder: bool,
    /// A link, a device or another special file.
    pub special: bool,
    flags: u16,
    method: u16,
    crc: u32,
    /// Packed, and what is announced for it unpacked.
    packed: u64,
    pub bytes: u64,
    at: u64,
}

pub struct Zip<R> {
    from: R,
    pub entries: Vec<Entry>,
}

fn broken(what: &str) -> Found {
    Found::new(Rule::ZipBroken, "", what)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | u64::from(u32_at(b, at + 4)) << 32
}

impl<R: Read + Seek> Zip<R> {
    /// Read the list, and see that the files lie as it says. `most`: entries, folders too.
    pub fn open(from: R, most: usize) -> Result<Zip<R>, Found> {
        Zip::with(from, most, false)
    }

    /// The same, and the form for very large files is fine too: that of a backup.
    pub fn open_large(from: R, most: usize) -> Result<Zip<R>, Found> {
        Zip::with(from, most, true)
    }

    fn with(mut from: R, most: usize, large: bool) -> Result<Zip<R>, Found> {
        let len = from.seek(SeekFrom::End(0)).map_err(|_| broken("the file cannot be read"))?;
        // the end of the list is at the end of the file, behind it only a comment
        let tail_at = len.saturating_sub((END_LEN + usize::from(u16::MAX)) as u64);
        let tail = part(&mut from, tail_at, len - tail_at)?;
        let fits = |at: &usize| tail[*at..].starts_with(&END) && tail.len() - at >= END_LEN && usize::from(u16_at(&tail, at + 20)) == tail.len() - at - END_LEN;
        let mut ends = (0..tail.len()).filter(fits);
        let end = match (ends.next(), ends.next()) {
            (Some(e), None) => e,
            (None, _) => return Err(broken("this is no zip, or a part of it is missing")),
            _ => return Err(Found::new(Rule::ZipMismatch, "", "the zip has two ends, so programs may see different files in it")),
        };
        let e = &tail[end..];
        let (here, all) = (u16_at(e, 8), u16_at(e, 10));
        if u16_at(e, 4) != 0 || u16_at(e, 6) != 0 || here != all {
            return Err(Found::new(Rule::ZipKind, "", "the zip is in several parts"));
        }
        let (mut all, mut size, mut at) = (u64::from(all), u64::from(u32_at(e, 12)), u64::from(u32_at(e, 16)));
        let mut list_end = tail_at + end as u64;
        if all == u64::from(u16::MAX) || size == BIG || at == BIG {
            if !large {
                return Err(Found::new(Rule::ZipKind, "", "the zip has the form for very large files (zip64), which no pack needs"));
            }
            (all, size, at, list_end) = end_of_large(&mut from, (all, size, at), list_end)?;
        }
        if all > most as u64 {
            return Err(Found::new(Rule::Limit, "", format!("the zip has {all} files and folders, and at most {most} may be there")));
        }
        if at.checked_add(size) != Some(list_end) {
            return Err(Found::new(Rule::ZipMismatch, "", "there is something before or behind the list of the zip that does not belong to it"));
        }
        let list = part(&mut from, at, size)?;
        let mut entries = Vec::new();
        let mut rest = &list[..];
        for _ in 0..all {
            let (entry, len) = Entry::of(rest, large)?;
            entries.push(entry);
            rest = &rest[len..];
        }
        if !rest.is_empty() {
            return Err(Found::new(Rule::ZipMismatch, "", "the list of the zip is longer than it says"));
        }
        let mut zip = Zip { from, entries };
        zip.lie_in_a_row(at)?;
        Ok(zip)
    }

    /// Each file has to say the same as the list, and they have to lie one after the other, from
    /// the beginning to the list: neither in each other nor with something between them.
    fn lie_in_a_row(&mut self, end: u64) -> Result<(), Found> {
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        order.sort_by_key(|i| self.entries[*i].at);
        let mut at = 0;
        for i in order {
            let e = &self.entries[i];
            if e.at != at {
                return Err(Found::new(
                    Rule::ZipMismatch,
                    &e.name,
                    "the files in the zip lie in each other, or there is something between them that the list does not have",
                ));
            }
            let start = at + e.start(&mut self.from)?;
            at = start.checked_add(e.packed).filter(|at| *at <= end).ok_or_else(|| broken("a file goes on behind the end").of(&e.name))?;
            at += e.behind(&mut self.from, at, end)?;
        }
        if at != end {
            return Err(Found::new(Rule::ZipMismatch, "", "there is something in the zip that its list does not have"));
        }
        Ok(())
    }

    /// The content of an entry. `most`: more is over a limit.
    pub fn read(&mut self, i: usize, most: u64) -> Result<Vec<u8>, Found> {
        let e = &self.entries[i];
        if e.bytes > most {
            return Err(Found::new(Rule::Limit, &e.name, "there is more in the zip than a pack may have"));
        }
        let mut out = Vec::new();
        self.pour(i, &mut out)?;
        Ok(out)
    }

    /// Write the content of an entry somewhere, however large it is. With an error, a part of it may
    /// be there. The answer is its SHA-256.
    pub fn pour(&mut self, i: usize, to: &mut dyn std::io::Write) -> Result<String, Found> {
        use sha2::Digest as _;
        let e = &self.entries[i];
        let start = e.at + e.start(&mut self.from)?;
        self.from.seek(SeekFrom::Start(start)).map_err(|_| broken("the file cannot be read"))?;
        let packed = std::io::BufReader::with_capacity(1 << 16, (&mut self.from).take(e.packed));
        let mut from = if e.method == 0 { Content::Plain(packed) } else { Content::Packed(flate2::bufread::DeflateDecoder::new(packed)) };
        let (mut crc, mut hash, mut len) = (flate2::Crc::new(), sha2::Sha256::new(), 0);
        let mut buf = vec![0u8; 1 << 16];
        let whole = loop {
            // (one more than announced is enough to see that it is wrong)
            match from.read(&mut buf) {
                Ok(0) => break true,
                Ok(n) => {
                    len += n as u64;
                    if len > e.bytes {
                        return Err(Found::new(Rule::ZipMismatch, &e.name, "more comes out of it than the zip says"));
                    }
                    crc.update(&buf[..n]);
                    hash.update(&buf[..n]);
                    to.write_all(&buf[..n]).map_err(|x| broken(&format!("it cannot be written here ({x})")).of(&e.name))?;
                }
                Err(x) if x.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break false,
            }
        };
        // (all that was packed belongs to it)
        let used = if let Content::Packed(d) = &from { d.total_in() == e.packed } else { true };
        if !whole || !used || len != e.bytes || crc.sum() != e.crc {
            return Err(broken("it is damaged").of(&e.name));
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

enum Content<R: std::io::BufRead> {
    Plain(R),
    Packed(flate2::bufread::DeflateDecoder<R>),
}

impl<R: std::io::BufRead> Read for Content<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Content::Plain(r) => r.read(buf),
            Content::Packed(d) => d.read(buf),
        }
    }
}

/// How many entries there are, how long the list is, where it begins and where it ends, from what a
/// very large zip has between its list and its end. `short`: the first three as the end says them.
fn end_of_large<R: Read + Seek>(from: &mut R, short: (u64, u64, u64), end: u64) -> Result<(u64, u64, u64, u64), Found> {
    let bad = || Found::new(Rule::ZipMismatch, "", "the end of the zip contradicts itself");
    let at = end.checked_sub((END_BIG_LEN + WHERE_BIG_LEN) as u64).ok_or_else(bad)?;
    let b = part(from, at, (END_BIG_LEN + WHERE_BIG_LEN) as u64)?;
    let (e, w) = b.split_at(END_BIG_LEN);
    let (all, size, first) = (u64_at(e, 32), u64_at(e, 40), u64_at(e, 48));
    let whole = u32_at(e, 16) == 0 && u32_at(e, 20) == 0 && u64_at(e, 24) == all && u32_at(w, 4) == 0 && u32_at(w, 16) == 1;
    // (what the short form can say, it says too)
    let same = [(short.0, all, u64::from(u16::MAX)), (short.1, size, BIG), (short.2, first, BIG)].iter().all(|(s, n, most)| s == n || s == most);
    if !e.starts_with(&END_BIG) || !w.starts_with(&WHERE_BIG) || u64_at(e, 4) != END_BIG_LEN as u64 - 12 || u64_at(w, 8) != at || !whole || !same {
        return Err(bad());
    }
    Ok((all, size, first, at))
}

/// The sizes and the place that are too large for the usual field, in this order.
fn large_of(mut extra: &[u8]) -> Vec<u64> {
    while extra.len() >= 4 {
        let len = usize::from(u16_at(extra, 2)).min(extra.len() - 4);
        if u16_at(extra, 0) == 1 {
            return (0..len / 8).map(|i| u64_at(extra, 4 + i * 8)).collect();
        }
        extra = &extra[4 + len..];
    }
    Vec::new()
}

impl Found {
    fn of(self, file: &str) -> Found {
        Found { file: file.into(), ..self }
    }
}

/// So many bytes from there on. All of them have to be there.
fn part<R: Read + Seek>(from: &mut R, at: u64, len: u64) -> Result<Vec<u8>, Found> {
    let mut out = Vec::new();
    let read = from.seek(SeekFrom::Start(at)).and_then(|_| from.take(len).read_to_end(&mut out));
    if read.is_err() || out.len() as u64 != len { Err(broken("a part of the zip is missing")) } else { Ok(out) }
}

impl Entry {
    /// The first entry of a list, and how long it is there.
    fn of(b: &[u8], large: bool) -> Result<(Entry, usize), Found> {
        if !b.starts_with(&LISTED) || b.len() < LISTED_LEN {
            return Err(broken("the list of the zip is damaged"));
        }
        let (name, extra, comment) = (usize::from(u16_at(b, 28)), usize::from(u16_at(b, 30)), usize::from(u16_at(b, 32)));
        let len = LISTED_LEN + name + extra + comment;
        if b.len() < len {
            return Err(broken("the list of the zip is damaged"));
        }
        let raw = b[LISTED_LEN..LISTED_LEN + name].to_vec();
        let flags = u16_at(b, 8);
        let extra = &b[LISTED_LEN + name..LISTED_LEN + name + extra];
        let name = name_of(&raw, flags, extra);
        let (method, mut packed, mut bytes, mut at) = (u16_at(b, 10), u64::from(u32_at(b, 20)), u64::from(u32_at(b, 24)), u64::from(u32_at(b, 42)));
        let kind = |what: &str| Err(Found::new(Rule::ZipKind, &name, what));
        // (bit 0: with a password; 6 and 13: other ways to hide it; 5: a change to another file)
        if flags & (1 | 1 << 6 | 1 << 13) != 0 {
            return kind("the zip has a password");
        }
        if flags & (1 << 5) != 0 || !matches!(method, 0 | 8) {
            return kind("it is stored in a way that seogo does not read; make the zip with the usual settings");
        }
        if u16_at(b, 34) != 0 {
            return kind("the zip is in several parts");
        }
        if [packed, bytes, at].contains(&BIG) {
            if !large {
                return kind("it has the form for very large files (zip64), which no pack needs");
            }
            let mut more = large_of(extra).into_iter();
            for n in [&mut bytes, &mut packed, &mut at].into_iter().filter(|n| **n == BIG) {
                *n = more.next().ok_or_else(|| Found::new(Rule::ZipMismatch, &name, "the list of the zip does not say how large it is"))?;
            }
        }
        let folder = name.ends_with('/');
        // what Unix says that it is, and the mark of Windows for links
        let (unix, dos) = (u32_at(b, 38) >> 28, u32_at(b, 38) & 0xFFFF);
        let special = !matches!(unix, 0 | 0o4 | 0o10) || dos & 0x400 != 0;
        if (method == 0 && packed != bytes) || (folder && (bytes != 0 || packed > 2)) || (!folder && unix == 0o4) {
            return Err(Found::new(Rule::ZipMismatch, &name, "the list of the zip contradicts itself"));
        }
        let entry = Entry { name, raw, folder, special, flags, method, crc: u32_at(b, 16), packed, bytes, at };
        Ok((entry, len))
    }

    /// Whether its size and its hash stand behind it.
    fn told_behind(&self) -> bool {
        self.flags & (1 << 3) != 0
    }

    /// Where its content begins, counted from its place. What stands there has to be what the
    /// list says.
    fn start<R: Read + Seek>(&self, from: &mut R) -> Result<u64, Found> {
        let b = part(from, self.at, FILE_LEN as u64)?;
        if !b.starts_with(&FILE) {
            return Err(broken("the zip has no file where its list says").of(&self.name));
        }
        let (name, extra) = (u64::from(u16_at(&b, 26)), u64::from(u16_at(&b, 28)));
        let raw = part(from, self.at + FILE_LEN as u64, name)?;
        let mut says: [u64; 3] = [u32_at(&b, 14).into(), u32_at(&b, 18).into(), u32_at(&b, 22).into()];
        if says[1..] == [BIG; 2]
            && let [bytes, packed] = large_of(&part(from, self.at + FILE_LEN as u64 + name, extra)?)[..]
        {
            (says[1], says[2]) = (packed, bytes);
        }
        let numbers = [u64::from(self.crc), self.packed, self.bytes];
        let same = says.iter().zip(numbers).all(|(a, b): (&u64, u64)| *a == b || (self.told_behind() && *a == 0));
        // (how it looks for the best way to pack may be written differently: bits 1 and 2)
        if raw != self.raw || u16_at(&b, 8) != self.method || (u16_at(&b, 6) ^ self.flags) & !0b110 != 0 || !same {
            return Err(Found::new(Rule::ZipMismatch, &self.name, "the zip says different things about it in its list and in front of the file"));
        }
        Ok(FILE_LEN as u64 + name + extra)
    }

    /// How long the part is that says its size and hash behind it.
    fn behind<R: Read + Seek>(&self, from: &mut R, at: u64, end: u64) -> Result<u64, Found> {
        if !self.told_behind() {
            return Ok(0);
        }
        let b = part(from, at, (end - at).min(24))?;
        let marked = if b.starts_with(&BEHIND) { 4 } else { 0 };
        let says = |b: &[u8]| u32_at(b, 0) == self.crc && u64::from(u32_at(b, 4)) == self.packed && u64::from(u32_at(b, 8)) == self.bytes;
        let wide = |b: &[u8]| u32_at(b, 0) == self.crc && u64_at(b, 4) == self.packed && u64_at(b, 12) == self.bytes;
        // (a program that does not know the size beforehand may write it with 8 bytes)
        let ends = |len: u64| {
            let next = at + len;
            next == end || part(from, next, 4).is_ok_and(|n| n == FILE)
        };
        let mut ends = ends;
        for (len, fits) in [(12, b.len() >= marked + 12 && says(&b[marked..])), (20, b.len() >= marked + 20 && wide(&b[marked..]))] {
            if fits && ends(marked as u64 + len) {
                return Ok(marked as u64 + len);
            }
        }
        Err(Found::new(Rule::ZipMismatch, &self.name, "the zip says different things about it in its list and behind the file"))
    }
}

/// The name of an entry. Without the mark for UTF-8 it may still be that (macOS), stand beside
/// it (Info-ZIP), or be in the letters of an old PC; those are only shown, for nothing that a
/// pack has is called so.
fn name_of(raw: &[u8], flags: u16, mut extra: &[u8]) -> String {
    while flags & (1 << 11) == 0 && extra.len() >= 4 {
        let len = usize::from(u16_at(extra, 2)).min(extra.len() - 4);
        let (field, rest) = extra[4..].split_at(len);
        if u16_at(extra, 0) == 0x7075 && field.len() > 5 && field[0] == 1 {
            let mut crc = flate2::Crc::new();
            crc.update(raw);
            if let (true, Ok(t)) = (crc.sum() == u32_at(field, 1), std::str::from_utf8(&field[5..])) {
                return t.into();
            }
        }
        extra = rest;
    }
    if let Ok(t) = std::str::from_utf8(raw) {
        return t.into();
    }
    // (each byte another letter, for two names of the same length are two names)
    raw.iter().map(|b| if b.is_ascii() { char::from(*b) } else { char::from_u32(0xE000 + u32::from(*b)).unwrap_or('\u{FFFD}') }).collect()
}

/// Writes a zip that this reader takes: one file after the other and the list behind them. No time,
/// no name of a computer and no rights are in it.
pub struct Writer {
    to: std::io::BufWriter<std::fs::File>,
    at: u64,
    list: Vec<u8>,
    count: u64,
}

/// A place in a zip that is being written.
pub struct Mark {
    at: u64,
    list: usize,
    count: u64,
}

/// 1980-01-01, the first day that a zip knows.
const NO_TIME: [u8; 4] = [0, 0, 0x21, 0];
const BIG: u64 = u32::MAX as u64;

/// What stands in front of a file and in the list.
struct Numbers {
    method: u16,
    crc: u32,
    packed: u64,
    bytes: u64,
}

impl Numbers {
    /// The part that both have, and what is too large for it.
    fn write(&self, name: &str, at: Option<u64>) -> (Vec<u8>, Vec<u8>) {
        let small = |n: u64| u32::try_from(n).ok().filter(|n| *n != u32::MAX).unwrap_or(u32::MAX);
        let mut big: Vec<u8> = Vec::new();
        // (in front of a file both sizes have to be there when one is)
        let both = at.is_none() && self.packed.max(self.bytes) >= BIG;
        for n in [self.bytes, self.packed] {
            if both || n >= BIG {
                big.extend(n.to_le_bytes());
            }
        }
        big.extend(at.filter(|n| *n >= BIG).into_iter().flat_map(u64::to_le_bytes));
        let mut extra = Vec::new();
        if !big.is_empty() {
            extra.extend(1u16.to_le_bytes());
            extra.extend((big.len() as u16).to_le_bytes());
            extra.extend(big);
        }
        let sizes = if both { [u32::MAX; 2] } else { [small(self.packed), small(self.bytes)] };
        let mut out = Vec::new();
        out.extend(if extra.is_empty() { 20u16 } else { 45 }.to_le_bytes());
        // (its name is UTF-8)
        out.extend((1u16 << 11).to_le_bytes());
        out.extend(self.method.to_le_bytes());
        out.extend(NO_TIME);
        out.extend(self.crc.to_le_bytes());
        sizes.iter().for_each(|n| out.extend(n.to_le_bytes()));
        out.extend((name.len() as u16).to_le_bytes());
        out.extend((extra.len() as u16).to_le_bytes());
        (out, extra)
    }
}

impl Writer {
    pub fn new(to: std::fs::File) -> Writer {
        Writer { to: std::io::BufWriter::with_capacity(1 << 20, to), at: 0, list: Vec::new(), count: 0 }
    }

    /// A file that is in memory. `pack`: make it smaller, when that helps.
    pub fn add(&mut self, name: &str, data: &[u8], pack: bool) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut n = Numbers { method: 0, crc: crc.sum(), packed: data.len() as u64, bytes: data.len() as u64 };
        let mut smaller = Vec::new();
        if pack {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data)?;
            smaller = e.finish()?;
        }
        let data = if pack && smaller.len() < data.len() { &smaller } else { data };
        if data.len() as u64 != n.bytes {
            (n.method, n.packed) = (8, data.len() as u64);
        }
        self.head(name, &n)?;
        self.to.write_all(data)?;
        self.listed(name, &n);
        Ok(())
    }

    /// A file of `bytes` that is read while it is written. The answer is its SHA-256; None: it is of
    /// another length by now, and was not put in.
    pub fn add_from(&mut self, name: &str, from: impl Read, bytes: u64) -> std::io::Result<Option<String>> {
        use sha2::Digest as _;
        use std::io::Write as _;
        let mut n = Numbers { method: 0, crc: 0, packed: bytes, bytes };
        self.head(name, &n)?;
        let (mut crc, mut hash) = (flate2::Crc::new(), sha2::Sha256::new());
        let (mut buf, mut from, mut all) = (vec![0u8; 1 << 18], from.take(bytes + 1), 0u64);
        loop {
            let len = from.read(&mut buf)?;
            if len == 0 {
                break;
            }
            all += len as u64;
            crc.update(&buf[..len]);
            hash.update(&buf[..len]);
            self.to.write_all(&buf[..len])?;
        }
        if all != bytes {
            self.back(self.mark())?;
            return Ok(None);
        }
        // (its hash stands in front of it)
        n.crc = crc.sum();
        self.to.seek(SeekFrom::Start(self.at + 14))?;
        self.to.write_all(&n.crc.to_le_bytes())?;
        self.to.seek(SeekFrom::End(0))?;
        self.listed(name, &n);
        Ok(Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// Where it is now, to come back here with [`Writer::back`].
    pub fn mark(&self) -> Mark {
        Mark { at: self.at, list: self.list.len(), count: self.count }
    }

    /// What was put in since goes.
    pub fn back(&mut self, m: Mark) -> std::io::Result<()> {
        use std::io::Write as _;
        self.to.flush()?;
        self.to.get_ref().set_len(m.at)?;
        self.to.seek(SeekFrom::Start(m.at))?;
        self.list.truncate(m.list);
        (self.at, self.count) = (m.at, m.count);
        Ok(())
    }

    fn head(&mut self, name: &str, n: &Numbers) -> std::io::Result<()> {
        use std::io::Write as _;
        let (fixed, extra) = n.write(name, None);
        [&FILE[..], &fixed, name.as_bytes(), &extra].into_iter().try_for_each(|b| self.to.write_all(b))
    }

    fn listed(&mut self, name: &str, n: &Numbers) {
        let (fixed, extra) = n.write(name, Some(self.at));
        self.list.extend(LISTED);
        // (made by: a system without rights)
        self.list.extend(45u16.to_le_bytes());
        self.list.extend(fixed);
        // comment, part, two kinds of rights
        self.list.extend([0u8; 10]);
        self.list.extend(u32::try_from(self.at).ok().filter(|a| *a != u32::MAX).unwrap_or(u32::MAX).to_le_bytes());
        self.list.extend(name.as_bytes());
        self.list.extend(extra);
        let front = n.write(name, None).1.len() + FILE_LEN + name.len();
        self.at += front as u64 + n.packed;
        self.count += 1;
    }

    /// The list and the end. Everything is on the disk then.
    pub fn finish(mut self) -> std::io::Result<()> {
        use std::io::Write as _;
        let (size, end) = (self.list.len() as u64, self.at + self.list.len() as u64);
        self.to.write_all(&self.list)?;
        if self.count >= u64::from(u16::MAX) || size >= BIG || self.at >= BIG {
            let mut b = END_BIG.to_vec();
            b.extend(44u64.to_le_bytes());
            b.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            [self.count, self.count, size, self.at].iter().for_each(|n| b.extend(n.to_le_bytes()));
            b.extend(WHERE_BIG);
            b.extend(0u32.to_le_bytes());
            b.extend(end.to_le_bytes());
            b.extend(1u32.to_le_bytes());
            self.to.write_all(&b)?;
        }
        let count = u16::try_from(self.count).unwrap_or(u16::MAX).to_le_bytes();
        let four = |n: u64| u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes();
        [&END[..], &[0; 4], &count, &count, &four(size), &four(self.at), &[0; 2]].into_iter().try_for_each(|b| self.to.write_all(b))?;
        self.to.flush()?;
        self.to.get_ref().sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> (tempfile::TempDir, std::path::PathBuf, Writer) {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("x.zip");
        let w = Writer::new(std::fs::File::options().read(true).write(true).create_new(true).open(&path).unwrap());
        (d, path, w)
    }

    fn file(path: &std::path::Path) -> std::fs::File {
        std::fs::File::open(path).unwrap()
    }

    /// More files than the usual end can count. A pack does not have so many, and does not take it.
    #[test]
    fn more_files_than_the_usual_end_counts() {
        for count in [usize::from(u16::MAX) - 1, usize::from(u16::MAX), 70_000] {
            let (_d, path, mut w) = new();
            (0..count).for_each(|i| w.add(&format!("{i}"), if i == count - 1 { b"last" } else { b"" }, false).unwrap());
            w.finish().unwrap();
            let mut z = Zip::open_large(file(&path), count).ok().unwrap();
            assert_eq!((z.entries.len(), z.read(count - 1, 10).ok().unwrap()), (count, b"last".to_vec()));
            assert_eq!(Zip::open(file(&path), count).is_ok(), count < usize::from(u16::MAX));
            assert!(Zip::open_large(file(&path), count - 1).is_err());
        }
    }

    /// What the list says of files that are larger, or lie further behind, than its fields have
    /// room for.
    #[test]
    fn large_numbers_in_the_list() {
        for (packed, bytes, at) in [(BIG, BIG, 7), (BIG + 5, BIG + 5, BIG + 9), (3, BIG + 5, 7), (3, 3, BIG), (BIG - 1, BIG - 1, BIG - 1)] {
            let (_d, _path, mut w) = new();
            w.at = at;
            w.listed("a", &Numbers { method: 8, crc: 1, packed, bytes });
            let (e, len) = Entry::of(&w.list, true).ok().unwrap();
            assert_eq!((e.packed, e.bytes, e.at, len), (packed, bytes, at, w.list.len()));
            assert_eq!(Entry::of(&w.list, false).is_ok(), [packed, bytes, at].iter().all(|n| *n < BIG));
        }
    }

    /// Needs 4.3 GB of the disk: `cargo test --lib -- --ignored larger_than`.
    #[test]
    #[ignore = "writes more than 4 GB"]
    fn a_file_larger_than_4_gb() {
        let (_d, path, mut w) = new();
        let hash = w.add_from("large", std::io::repeat(7), BIG + 10).unwrap();
        assert!(hash.is_none(), "it has no end");
        let hash = w.add_from("large", std::io::repeat(7).take(BIG + 10), BIG + 10).unwrap().unwrap();
        w.add("behind", b"it", true).unwrap();
        w.finish().unwrap();
        let mut z = Zip::open_large(file(&path), 5).ok().unwrap();
        assert_eq!(z.pour(0, &mut std::io::sink()).ok().unwrap(), hash);
        assert_eq!(z.read(1, 10).ok().unwrap(), b"it");
    }
}
