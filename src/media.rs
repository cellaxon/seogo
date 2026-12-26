//! What the head of a video says: how long it is, and how wide and high. Only the
//! head is read, never the pictures in it, and what cannot be told is left out: a
//! video is registered all the same.

use serde_json::{Map, Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Most parts of a file that are looked at.
const MOST_PARTS: usize = 10_000;

/// Most bytes that are read of one file.
const MOST_READ: u64 = 1 << 20;

/// Longest video that is believed, in seconds.
const MOST_SECONDS: f64 = 366.0 * 86_400.0;

/// The file a note of the registry is about has this, with `of`: the hash of the
/// file whose head it was.
pub(crate) const MEDIA: &str = "_media";

/// What `where` takes of it.
pub(crate) const SHOWN: [&str; 3] = ["seconds", "width", "height"];

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Media {
    pub seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Media {
    /// The note for the registry. None: the head says nothing.
    pub(crate) fn note(&self, of: &str) -> Option<Value> {
        let mut m = Map::new();
        if let Some(s) = self.seconds {
            m.insert("seconds".into(), json!((s * 100.0).round() / 100.0));
        }
        if let (Some(w), Some(h)) = (self.width, self.height) {
            m.insert("width".into(), json!(w));
            m.insert("height".into(), json!(h));
        }
        if m.is_empty() {
            return None;
        }
        m.insert("of".into(), json!(of));
        Some(Value::Object(m))
    }
}

/// The kinds of files that hold a video, by their first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// mp4, mov and their relatives: boxes.
    Boxes,
    /// webm and mkv.
    Ebml,
    Avi,
}

fn form(head: &[u8]) -> Option<Form> {
    match (head.get(4..8), head.get(8..12)) {
        // sound, or a picture (`crx ` is a raw one of a camera)
        (
            Some(b"ftyp"),
            Some(b"M4A " | b"M4B " | b"crx " | b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"avif" | b"avis"),
        ) => None,
        (Some(b"ftyp"), Some(_)) => Some(Form::Boxes),
        // a mov of before there was `ftyp`
        (Some(b"moov" | b"mdat" | b"wide" | b"free" | b"skip"), _) => Some(Form::Boxes),
        (_, Some(b"AVI ")) if head.starts_with(b"RIFF") => Some(Form::Avi),
        _ if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) => Some(Form::Ebml),
        _ => None,
    }
}

/// Such a mov begins with four letters that a text may have there too: only one that has
/// its head as well is one.
fn has_head<R: Read + Seek>(s: &mut Source<R>, head: &[u8]) -> bool {
    let len = s.len;
    head.get(4..8) == Some(b"ftyp") || find(s, b"moov", 0, len).is_some()
}

/// The file, of which only so much is read.
struct Source<R> {
    r: R,
    len: u64,
    left: u64,
    parts: usize,
}

impl<R: Read + Seek> Source<R> {
    fn new(mut r: R) -> Option<Self> {
        let len = r.seek(SeekFrom::End(0)).ok()?;
        Some(Source { r, len, left: MOST_READ, parts: MOST_PARTS })
    }

    fn at(&mut self, at: u64, n: usize) -> Option<Vec<u8>> {
        self.left = self.left.checked_sub(n as u64)?;
        (at.checked_add(n as u64)? <= self.len).then_some(())?;
        self.r.seek(SeekFrom::Start(at)).ok()?;
        let mut b = vec![0; n];
        self.r.read_exact(&mut b).ok()?;
        Some(b)
    }

    fn part(&mut self) -> Option<()> {
        self.parts = self.parts.checked_sub(1)?;
        Some(())
    }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, b| n << 8 | u64::from(*b))
}

/// Name, begin and end of the content of the box at `at`, which lies inside `end`.
fn a_box<R: Read + Seek>(s: &mut Source<R>, at: u64, end: u64) -> Option<([u8; 4], u64, u64)> {
    s.part()?;
    (at.checked_add(8)? <= end).then_some(())?;
    let head = s.at(at, 8)?;
    let name = head[4..8].try_into().ok()?;
    let (size, begin) = match be(&head[..4]) {
        // it goes on to the end
        0 => (end - at, at + 8),
        1 => (be(&s.at(at + 8, 8)?), at + 16),
        n => (n, at + 8),
    };
    let to = at.checked_add(size)?;
    // a size that cannot be: whatever comes behind it is not read
    (to >= begin && to <= end).then_some((name, begin, to))
}

/// The content of the first box of this name between `at` and `end`.
fn find<R: Read + Seek>(s: &mut Source<R>, name: &[u8; 4], mut at: u64, end: u64) -> Option<(u64, u64)> {
    loop {
        let (is, begin, to) = a_box(s, at, end)?;
        if is == *name {
            return Some((begin, to));
        }
        at = to;
    }
}

fn boxes<R: Read + Seek>(s: &mut Source<R>) -> Option<Media> {
    let len = s.len;
    let (mut at, end) = find(s, b"moov", 0, len)?;
    let mut m = Media::default();
    while let Some((name, begin, to)) = a_box(s, at, end) {
        match &name {
            b"mvhd" => m.seconds = m.seconds.or_else(|| duration(s, begin)),
            b"trak" if m.width.is_none() => (m.width, m.height) = side(s, begin, to).unzip(),
            _ => {}
        }
        at = to;
    }
    Some(m)
}

fn duration<R: Read + Seek>(s: &mut Source<R>, at: u64) -> Option<f64> {
    let long = s.at(at, 1)?[0] == 1;
    let b = s.at(at + if long { 20 } else { 12 }, if long { 12 } else { 8 })?;
    let (scale, n) = (be(&b[..4]), be(&b[4..]));
    // all ones: nobody knew it when the head was written
    let unknown = n == if long { u64::MAX } else { u64::from(u32::MAX) };
    seconds(n as f64 / scale as f64).filter(|_| !unknown)
}

fn seconds(s: f64) -> Option<f64> {
    (s.is_finite() && s > 0.0 && s <= MOST_SECONDS).then_some(s)
}

/// Width and height of a track with pictures, as it is to be looked at.
fn side<R: Read + Seek>(s: &mut Source<R>, begin: u64, end: u64) -> Option<(u32, u32)> {
    let (head, _) = find(s, b"tkhd", begin, end)?;
    let long = s.at(head, 1)?[0] == 1;
    // the matrix (nine numbers), the width, the height
    let b = s.at(head + if long { 52 } else { 40 }, 44)?;
    let n = |i: usize| be(&b[i * 4..i * 4 + 4]) as u32;
    // a quarter turned: a phone that was held upright
    let turned = n(0) == 0 && n(4) == 0 && n(1) != 0 && n(3) != 0;
    let (w, h) = (n(9) >> 16, n(10) >> 16);
    sides(if turned { (h, w) } else { (w, h) })
}

fn sides((w, h): (u32, u32)) -> Option<(u32, u32)> {
    ((1..=1 << 16).contains(&w) && (1..=1 << 16).contains(&h)).then_some((w, h))
}

/// Number and content of the element at `at`. The end is None when the file does not
/// say how long it is, as in one that was written while it was recorded.
fn element<R: Read + Seek>(s: &mut Source<R>, at: u64) -> Option<(u64, u64, Option<u64>)> {
    s.part()?;
    let b = s.at(at, 12.min(s.len.checked_sub(at)?) as usize)?;
    let id = b.first()?.leading_zeros() as usize + 1;
    let n = b.get(id)?.leading_zeros() as usize + 1;
    if id > 4 || n > 8 {
        return None;
    }
    let size = b.get(id..id + n)?;
    let value = be(size) & !(1 << (7 * n));
    let begin = at + (id + n) as u64;
    let end = if value == (1 << (7 * n)) - 1 { None } else { Some(begin.checked_add(value)?) };
    Some((be(&b[..id]), begin, end))
}

fn number(b: &[u8]) -> Option<f64> {
    match b.len() {
        4 => Some(f64::from(f32::from_be_bytes(b.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(b.try_into().ok()?)),
        _ => None,
    }
}

fn ebml<R: Read + Seek>(s: &mut Source<R>) -> Option<Media> {
    let mut m = Media::default();
    let (mut scale, mut length) = (1_000_000, None);
    let mut size = (0, 0);
    // what is still to be read, the innermost last: where, and its end
    let (_, _, end) = element(s, 0)?;
    let mut open = vec![(end?, s.len)];
    while let Some((at, end)) = open.pop() {
        if at >= end || at >= s.len.min(MOST_READ) {
            continue;
        }
        let Some((id, begin, to)) = element(s, at) else { break };
        let to = to.unwrap_or(s.len);
        let short = |s: &mut Source<R>| (to - begin <= 8).then(|| s.at(begin, (to - begin) as usize)).flatten();
        // the pictures begin: whoever knew it has said it before
        if id == 0x1F43_B675 {
            break;
        }
        open.push((to, end));
        match id {
            // Segment, Info, Tracks, TrackEntry, Video
            0x1853_8067 | 0x1549_A966 | 0x1654_AE6B | 0xAE | 0xE0 if open.len() < 8 => open.push((begin, to)),
            0x2A_D7B1 => scale = be(&short(s)?),
            0x4489 => length = number(&short(s)?),
            0xB0 if size.0 == 0 => size.0 = be(&short(s)?),
            0xBA if size.1 == 0 => size.1 = be(&short(s)?),
            _ => {}
        }
    }
    m.seconds = length.and_then(|l| seconds(l * scale as f64 / 1e9));
    (m.width, m.height) = u32::try_from(size.0).ok().zip(u32::try_from(size.1).ok()).and_then(sides).unzip();
    Some(m)
}

fn of<R: Read + Seek>(r: R) -> Option<(Form, Media)> {
    let mut s = Source::new(r)?;
    let head = s.at(0, 12)?;
    let sound = head.get(4..8) == Some(b"ftyp") && matches!(head.get(8..12), Some(b"M4A " | b"M4B "));
    let form = form(&head).or(sound.then_some(Form::Boxes)).filter(|f| *f != Form::Boxes || has_head(&mut s, &head))?;
    let m = match form {
        Form::Boxes => boxes(&mut s),
        Form::Ebml => ebml(&mut s),
        Form::Avi => None,
    };
    Some((form, m.unwrap_or_default()))
}

/// What the head of this file says. None: it is no video or sound that is known here.
pub fn probe(path: &Path) -> Option<Media> {
    of(std::fs::File::open(path).ok()?).map(|(_, m)| m)
}

/// The note about a file that was just read, for those that have a length.
pub(crate) fn note(path: &Path, hash: &str) -> Option<Value> {
    let rel = path.file_name()?.to_str()?;
    matches!(crate::files::media(rel), Some("video" | "audio")).then(|| probe(path)?.note(hash)).flatten()
}

/// Whether this is a video, by its first bytes: the ending that its name gets.
pub(crate) fn video(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(64).read_to_end(&mut head).ok()?;
    let has = path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).unwrap_or_default();
    let whole = || Source::new(std::fs::File::open(path).ok()?).map(|mut s| has_head(&mut s, &head));
    let ext = match form(&head).filter(|f| *f != Form::Boxes || whole() == Some(true))? {
        Form::Boxes if ["mp4", "m4v", "mov"].contains(&has.as_str()) => return Some(has),
        Form::Boxes if head.get(4..12) == Some(b"ftypM4V ") => "m4v",
        Form::Boxes if head.get(4..8) != Some(b"ftyp") || head.get(8..12) == Some(b"qt  ") => "mov",
        Form::Boxes => "mp4",
        Form::Ebml if head.windows(4).any(|w| w == b"webm") => "webm",
        Form::Ebml => "mkv",
        Form::Avi => "avi",
    };
    Some(ext.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn b(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32 + 8).to_be_bytes()[..], name, data].concat()
    }

    fn mvhd(long: bool, scale: u32, n: u64) -> Vec<u8> {
        let mut d = vec![u8::from(long), 0, 0, 0];
        d.extend(vec![0; if long { 16 } else { 8 }]);
        d.extend(scale.to_be_bytes());
        if long {
            d.extend(n.to_be_bytes())
        } else {
            d.extend((n as u32).to_be_bytes())
        }
        d.extend([0; 80]);
        b(b"mvhd", &d)
    }

    fn trak(long: bool, w: u32, h: u32, turned: bool) -> Vec<u8> {
        let mut d = vec![u8::from(long), 0, 0, 7];
        d.extend(vec![0; if long { 48 } else { 36 }]);
        let one = 0x10000u32;
        let matrix = if turned { [0, one, 0, one.wrapping_neg(), 0, 0, h << 16, 0, 1 << 30] } else { [one, 0, 0, 0, one, 0, 0, 0, 1 << 30] };
        matrix.iter().chain(&[w << 16, h << 16]).for_each(|n| d.extend(n.to_be_bytes()));
        b(b"trak", &b(b"tkhd", &d))
    }

    fn mp4(parts: &[Vec<u8>]) -> Vec<u8> {
        [b(b"ftyp", b"isom\0\0\0\0")].iter().chain(parts).flatten().copied().collect()
    }

    type Says = (Option<f64>, Option<(u32, u32)>);

    fn says(data: &[u8]) -> Option<Says> {
        of(Cursor::new(data)).map(|(_, m)| (m.seconds, m.width.zip(m.height)))
    }

    fn el(id: &[u8], data: &[u8]) -> Vec<u8> {
        [id, &(1u64 << 56 | data.len() as u64).to_be_bytes(), data].concat()
    }

    /// `known`: the length of the whole is in it.
    fn webm(info: &[u8], known: bool) -> Vec<u8> {
        let video = el(&[0xE0], &[el(&[0xB0], &[0x01, 0x40]), el(&[0xBA], &[180])].concat());
        let sound = el(&[0xAE], &el(&[0xD7], &[1]));
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &[sound, el(&[0xAE], &video)].concat());
        let cluster = el(&[0x1F, 0x43, 0xB6, 0x75], &[9; 50]);
        let all = [el(&[0x15, 0x49, 0xA9, 0x66], info), tracks, cluster].concat();
        let segment = if known { el(&[0x18, 0x53, 0x80, 0x67], &all) } else { [&[0x18, 0x53, 0x80, 0x67, 0x01][..], &[0xFF; 7], &all].concat() };
        [el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"webm")), segment].concat()
    }

    #[test]
    fn the_head_of_an_mp4() {
        let moov = b(b"moov", &[mvhd(false, 1000, 12_500), trak(false, 0, 0, false), trak(false, 1920, 1080, false)].concat());
        let mdat = b(b"mdat", &[7; 5000]);
        let want = Some((Some(12.5), Some((1920, 1080))));
        // the head in front, behind, and behind a part whose size has 64 bits
        assert_eq!(says(&mp4(&[moov.clone(), mdat.clone()])), want);
        assert_eq!(says(&mp4(&[mdat, moov.clone()])), want);
        let big = [&[0, 0, 0, 1][..], b"mdat", &516u64.to_be_bytes(), &[7; 500]].concat();
        assert_eq!(says(&mp4(&[big, moov.clone()])), want);
        // as cameras of before write it, and the longer form
        assert_eq!(says(&[b(b"wide", &[]), moov].concat()), want);
        let long = b(b"moov", &[mvhd(true, 600, 1500), trak(true, 640, 360, false)].concat());
        assert_eq!(says(&mp4(&[long])), Some((Some(2.5), Some((640, 360)))));
        // held upright
        let up = b(b"moov", &[mvhd(false, 1000, 1000), trak(false, 1920, 1080, true)].concat());
        assert_eq!(says(&mp4(&[up])), Some((Some(1.0), Some((1080, 1920)))));
    }

    #[test]
    fn what_is_not_there_is_left_out() {
        // in pieces: the length is not in the head
        for n in [0, u64::from(u32::MAX)] {
            let moov = b(b"moov", &[mvhd(false, 1000, n), trak(false, 320, 180, false)].concat());
            assert_eq!(says(&mp4(&[moov])), Some((None, Some((320, 180)))));
        }
        assert_eq!(says(&mp4(&[b(b"moov", &mvhd(false, 0, 100))])), Some((None, None)));
        // cut off anywhere, or with sizes that are not true: nothing is made up
        let whole = mp4(&[b(b"moov", &[mvhd(false, 1000, 12_500), trak(false, 1920, 1080, false)].concat())]);
        for n in 0..whole.len() {
            let said = says(&whole[..n]);
            assert!(said.is_none_or(|s| s == (None, None)), "{n}: {said:?}");
        }
        let endless = [&3u32.to_be_bytes()[..], b"free"].concat();
        assert_eq!(says(&mp4(&[endless.repeat(3)])), Some((None, None)));
        assert_eq!(says(&mp4(&vec![b(b"free", &[]); MOST_PARTS + 1])), Some((None, None)));
        let huge = [&[0, 0, 0, 1][..], b"free", &u64::MAX.to_be_bytes()].concat();
        assert_eq!(says(&mp4(&[huge])), Some((None, None)));
        for other in [&b"only a text, no video"[..], b"", &b(b"ftyp", b"heic\0\0\0\0")] {
            assert_eq!(says(other), None);
        }
    }

    #[test]
    fn the_head_of_a_webm() {
        let info = [el(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]), el(&[0x44, 0x89], &2500f32.to_be_bytes())].concat();
        for known in [true, false] {
            assert_eq!(says(&webm(&info, known)), Some((Some(2.5), Some((320, 180)))));
            // as a browser records it
            assert_eq!(says(&webm(&[], known)), Some((None, Some((320, 180)))));
        }
        let whole = webm(&info, true);
        for n in 0..whole.len() {
            if let Some((s, side)) = says(&whole[..n]) {
                assert!([None, Some(2.5)].contains(&s) && [None, Some((320, 180))].contains(&side), "{n}");
            }
        }
    }

    #[test]
    fn whatever_the_bytes_are_it_ends() {
        let info = el(&[0x44, 0x89], &2500f32.to_be_bytes());
        let moov = b(b"moov", &[mvhd(false, 1000, 12_500), trak(false, 1920, 1080, false)].concat());
        for whole in [webm(&info, true), mp4(&[moov])] {
            for i in 0..whole.len() {
                for x in [0, 1, 0x7F, 0x80, 0xFF] {
                    let mut data = whole.clone();
                    data[i] = x;
                    says(&data);
                }
            }
        }
    }

    #[test]
    fn a_video_is_told_by_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str, data: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, data).unwrap();
            video(&p)
        };
        let is = |brand: &[u8]| b(b"ftyp", brand);
        assert_eq!(of("a", &is(b"isom")).as_deref(), Some("mp4"));
        assert_eq!(of("a.jpg", &is(b"qt  ")).as_deref(), Some("mov"));
        assert_eq!(of("a.MOV", &is(b"isom")).as_deref(), Some("mov"));
        assert_eq!(of("old", &[b(b"wide", &[]), b(b"mdat", &[1; 40]), b(b"moov", &mvhd(false, 600, 600))].concat()).as_deref(), Some("mov"));
        assert_eq!(of("b", &webm(&[], true)).as_deref(), Some("webm"));
        assert_eq!(of("b.mp4", b"RIFF\0\0\0\0AVI LIST").as_deref(), Some("avi"));
        for (name, data) in [
            ("c.mp4", &b"a text with the wrong name"[..]),
            ("d.mp4", b""),
            ("t.mov", b"The free lunch is over, and so on."),
            ("r.cr3", &is(b"crx ")),
            ("e.m4a", &is(b"M4A ")),
            ("f.heic", &is(b"heic")),
        ] {
            assert_eq!(of(name, data), None, "{name}");
        }
    }
}
