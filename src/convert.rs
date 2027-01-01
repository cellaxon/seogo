//! A smaller copy of a photo: JPEG and PNG become webp, an SVG is drawn and becomes one
//! too ([`crate::svg`]), everything else that is a picture stays as it is. It runs in a process of its own ([`run`] starts it,
//! [`work`] is it), so a picture made to break a decoder breaks nothing else, and
//! one that takes too long is ended.
//!
//! What comes out is only used when it can be decoded again and shows the same as
//! the original. A picture that is cut off or damaged is refused, never kept as
//! half a picture: the decoders are strict, and a JPEG has to have its end.
//!
//! `image-webp` only gets pixels that were decoded here, and webp files that were made
//! here. The webp of others is decoded in one place, for a small copy of it ([`small_work`]):
//! nothing is kept there but the few pixels that come out.

use crate::svg;
use image_webp::ColorType;
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

/// Longest side that webp has.
const MOST_SIDE: usize = 16_383;

/// Most pixels that are decoded.
/// (12000x9000, as phones take them: half a minute and 1 GB here.)
const MOST_PIXELS: usize = 108_000_000;

/// Quality of the webp: hardly to be told from the original, at a fraction of the size.
/// Its numbers are not those of libwebp: 97 is like 88 there. At 95 fine hair is gone.
const QUALITY: u8 = 97;

/// The side of the fields that a webp is made of.
const FIELD: usize = 16;

/// How long one picture may take, and a big one. On a busy PC 48 million pixels took 36
/// seconds and 108 million 118.
const LIMIT: Duration = Duration::from_secs(60);
const MOST_PER_MILLION: f64 = 2.5;
pub(crate) const LONGEST: Duration = Duration::from_secs(270);

/// The same for an SVG, which is small: one that needs longer was made for that.
const SVG_LIMIT: Duration = Duration::from_secs(5);

/// How much memory an SVG may take, in MB. One of the usual kind needs less than a tenth of it, and a few
/// letters in one (`stroke-dasharray`) can ask for all there is.
const SVG_MEMORY: u64 = 512;

/// The same for a small picture, which a person waits for with every answer.
pub(crate) const SMALL_LIMIT: Duration = Duration::from_secs(3);

/// The same where it is made once and has to be there: on a busy PC a program may take seconds to start.
pub(crate) const SMALL_PATIENT: Duration = Duration::from_secs(30);

/// The hidden command that does the work.
pub const COMMAND: &str = "convert-picture";

/// What a file is, by its first bytes and not by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Jpeg,
    Png,
    /// A PNG that moves.
    Apng,
    Webp,
    Gif,
    /// HEIC and AVIF.
    Heif,
    Svg,
}

impl Format {
    fn of(b: &[u8]) -> Option<Format> {
        if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(Format::Jpeg);
        }
        if b.starts_with(PNG) {
            let moves = png_chunks(b).take_while(|(name, _)| name != b"IDAT").any(|(name, _)| name == b"acTL");
            return Some(if moves { Format::Apng } else { Format::Png });
        }
        if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
            return Some(Format::Webp);
        }
        if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            return Some(Format::Gif);
        }
        if svg::is(b) {
            return Some(Format::Svg);
        }
        let brand = b.get(8..12).filter(|_| b.get(4..8) == Some(b"ftyp"))?;
        [b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis"].iter().any(|x| *x == brand).then_some(Format::Heif)
    }

    fn ext(self, b: &[u8]) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png | Format::Apng => "png",
            Format::Webp => "webp",
            Format::Gif => "gif",
            Format::Heif if b.get(8..11) == Some(b"avi") => "avif",
            Format::Heif => "heic",
            Format::Svg => "svg",
        }
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Name and content of the chunks of a PNG, as far as they are whole.
fn png_chunks(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = PNG.len();
    std::iter::from_fn(move || {
        let len = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
        let name = b.get(at + 4..at + 8)?;
        let data = b.get(at + 8..(at + 8).checked_add(len)?)?;
        at += len + 12;
        Some((name, data))
    })
}

/// The same of a webp.
fn webp_chunks(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 12;
    std::iter::from_fn(move || {
        let name = b.get(at..at + 4)?;
        let len = u32::from_le_bytes(b.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let data = b.get(at + 8..(at + 8).checked_add(len)?)?;
        at += 8 + len + len % 2;
        Some((name, data))
    })
}

/// Whether the parts of a PNG or a webp go on to the very end of the file. Where they do
/// not, one may be there that is not seen.
fn to_the_end(format: Format, b: &[u8]) -> bool {
    let webp = format == Format::Webp;
    let mut at = if webp { 12 } else { PNG.len() };
    let mut last: &[u8] = b"";
    while at < b.len() {
        let Some(head) = b.get(at..at + 8) else { return false };
        let four = |i: usize| [head[i], head[i + 1], head[i + 2], head[i + 3]];
        let len = if webp { u32::from_le_bytes(four(4)) } else { u32::from_be_bytes(four(0)) } as usize;
        last = if webp { &head[..4] } else { &head[4..] };
        at += if webp { 8 + len + len % 2 } else { 12 + len };
    }
    let says = b.get(4..8).map(|l| u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize + 8);
    at == b.len() && if webp { says == Some(b.len()) } else { last == b"IEND" }
}

/// Whether a file says where it was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    No,
    Yes,
    /// It has parts that are not read here.
    Unknown,
}

/// What seogo asks of the EXIF part of a picture.
#[derive(Debug, Default, PartialEq, Eq)]
struct Exif {
    /// 1 to 8, as in the standard.
    turned: Option<u16>,
    place: bool,
}

fn exif(b: &[u8]) -> Option<Exif> {
    let b = b.strip_prefix(b"Exif\0\0").unwrap_or(b);
    let little = match b.get(..4)? {
        [b'I', b'I', 42, 0] => true,
        [b'M', b'M', 0, 42] => false,
        _ => return None,
    };
    let two = |at: usize| b.get(at..at.checked_add(2)?).map(|x| x.try_into().unwrap()).map(if little { u16::from_le_bytes } else { u16::from_be_bytes });
    let four = |at: usize| b.get(at..at.checked_add(4)?).map(|x| x.try_into().unwrap()).map(if little { u32::from_le_bytes } else { u32::from_be_bytes });
    let first = four(4)? as usize;
    let mut out = Exif::default();
    for n in 0..usize::from(two(first)?) {
        let at = first + 2 + n * 12;
        match two(at)? {
            0x0112 => out.turned = two(at + 8).filter(|t| (1..=8).contains(t)),
            // the folder of the place
            0x8825 => out.place = true,
            _ => {}
        }
    }
    Some(out)
}

/// Whether a picture says where it was taken, as far as its beginning tells.
pub(crate) fn says_where(head: &[u8]) -> bool {
    let of_exif = |at: usize| exif(&head[at..]).is_some_and(|e| e.place);
    let marks = head.windows(6).enumerate().filter(|(_, w)| *w == b"Exif\0\0" || w.starts_with(b"EXIF"));
    let webp = |at: usize| head.len() > at + 8 && of_exif(at + 8);
    marks.map(|(at, _)| at).any(|at| of_exif(at) || webp(at)) || has(head, b"GPSLatitude")
}

fn has(b: &[u8], what: &[u8]) -> bool {
    b.windows(what.len()).any(|w| w == what)
}

/// Whether an XMP text names the place in words. An entry without a value does not.
fn names_a_place(xmp: &[u8]) -> bool {
    const WORDS: [&str; 7] = [
        "photoshop:City",
        "photoshop:State",
        "Iptc4xmpCore:Location",
        "Iptc4xmpExt:City",
        "Iptc4xmpExt:Sublocation",
        "Iptc4xmpExt:LocationName",
        "Iptc4xmpExt:ProvinceState",
    ];
    WORDS.iter().any(|w| {
        xmp.windows(w.len()).enumerate().filter(|(_, x)| *x == w.as_bytes()).any(|(at, _)| {
            let rest = &xmp[at + w.len()..];
            let closes = at > 0 && xmp[at - 1] == b'/';
            let longer = rest.first().is_some_and(u8::is_ascii_alphanumeric);
            let empty = [&b"=\"\""[..], b"=''", b"/>", b"></"].iter().any(|e| rest.starts_with(e));
            !closes && !longer && !empty
        })
    })
}

/// The same of the older form (IPTC), in the part of Photoshop: city, part of it, state.
fn iptc_names_a_place(b: &[u8]) -> bool {
    has(b, b"8BIM\x04\x04") && b.windows(5).any(|w| matches!(w, [0x1C, 2, 90 | 92 | 95, high, low] if (*high, *low) != (0, 0) && *high < 8))
}

/// What the parts of a file beside its picture say.
struct Beside {
    exif: Exif,
    place: Place,
}

fn beside(format: Format, b: &[u8]) -> Beside {
    // each part that may have it: whether it is EXIF, and its content
    let mut parts: Vec<(bool, Vec<u8>)> = Vec::new();
    let mut named = false;
    let mut unknown = matches!(format, Format::Png | Format::Apng | Format::Webp) && !to_the_end(format, b);
    match format {
        Format::Jpeg => {
            for (marker, data) in jpeg_segments(b).0 {
                match marker {
                    0xE1 if data.starts_with(b"Exif\0\0") => parts.push((true, data.to_vec())),
                    0xE1 => parts.push((false, data.to_vec())),
                    // of Photoshop, which may hold another copy of either
                    0xED => {
                        named |= iptc_names_a_place(data);
                        parts.push((false, data.to_vec()));
                    }
                    _ => {}
                }
            }
        }
        Format::Png | Format::Apng => {
            for (name, data) in png_chunks(b) {
                match name {
                    b"eXIf" => parts.push((true, data.to_vec())),
                    // compressed, or EXIF as numbers in a text
                    b"iTXt" | b"tEXt" | b"zTXt" => {
                        unknown |= name == b"zTXt" || has(data, b"Raw profile type") || (name == b"iTXt" && compressed(data));
                        parts.push((false, data.to_vec()));
                    }
                    _ => {}
                }
            }
        }
        Format::Webp => {
            for (name, data) in webp_chunks(b) {
                match name {
                    b"EXIF" => parts.push((true, data.to_vec())),
                    b"XMP " => parts.push((false, data.to_vec())),
                    _ => {}
                }
            }
        }
        // the text would be in blocks, and is short
        Format::Gif => parts.push((false, b.to_vec())),
        Format::Heif => unknown = true,
        // (never kept in place of a picture: it is drawn)
        Format::Svg => {}
    }
    let mut all = Exif::default();
    let mut place = named;
    for (is_exif, data) in &parts {
        if *is_exif {
            match exif(data) {
                Some(e) => {
                    all.turned = all.turned.or(e.turned);
                    place |= e.place;
                }
                None => unknown = true,
            }
        } else {
            place |= [&b"GPSLatitude"[..], b"GPSLongitude", b"GPSPosition"].iter().any(|w| has(data, w)) || names_a_place(data);
        }
    }
    let place = if place {
        Place::Yes
    } else if unknown {
        Place::Unknown
    } else {
        Place::No
    };
    Beside { exif: all, place }
}

/// Whether the text of an `iTXt` part is compressed: a flag behind its name.
fn compressed(data: &[u8]) -> bool {
    data.iter().position(|b| *b == 0).and_then(|end| data.get(end + 1)) == Some(&1)
}

/// Marker and content of the parts of a JPEG that have a length, and whether it has
/// its end. What comes behind the end (cameras put things there) is not looked at.
fn jpeg_segments(b: &[u8]) -> (Vec<(u8, &[u8])>, bool) {
    let mut out = Vec::new();
    let mut at = 2;
    loop {
        // the picture itself has FF only with 00 or a restart mark behind it
        while !matches!((b.get(at), b.get(at + 1)), (Some(0xFF), Some(m)) if !matches!(m, 0 | 0xFF | 0xD0..=0xD7)) {
            if at >= b.len() {
                return (out, false);
            }
            at += 1;
        }
        let marker = b[at + 1];
        if marker == 0xD9 {
            return (out, true);
        }
        let Some(len) = b.get(at + 2..at + 4).map(|l| usize::from(u16::from_be_bytes([l[0], l[1]]))).filter(|l| *l >= 2) else { return (out, false) };
        let Some(data) = b.get(at + 4..at + 2 + len) else { return (out, false) };
        out.push((marker, data));
        at += 2 + len;
    }
}

/// The same JPEG, bit for bit, with nothing in it but the picture, how it is to be turned
/// and the colour profile. None: it has no end.
fn bare(b: &[u8], turned: Option<u16>) -> Option<Vec<u8>> {
    let mut out = b.get(..2)?.to_vec();
    if let Some(turned @ 2..=8) = turned {
        out.extend(b"\xFF\xE1\0\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0");
        out.extend([turned as u8, 0, 0, 0, 0, 0, 0]);
    }
    let mut at = 2;
    loop {
        let from = at;
        while !matches!((b.get(at)?, b.get(at + 1)?), (0xFF, m) if !matches!(m, 0 | 0xFF | 0xD0..=0xD7)) {
            at += 1;
        }
        out.extend_from_slice(&b[from..at]);
        let marker = b[at + 1];
        if marker == 0xD9 {
            out.extend([0xFF, 0xD9]);
            return Some(out);
        }
        let len = usize::from(u16::from_be_bytes([*b.get(at + 2)?, *b.get(at + 3)?]));
        let whole = b.get(at..at + 2 + len.max(2))?;
        let stays = match marker {
            // without the small picture that may be in it, which shows what the big one showed once
            0xE0 if whole.len() >= 18 && whole[4..].starts_with(b"JFIF\0") => {
                out.extend(b"\xFF\xE0\0\x10");
                out.extend_from_slice(&whole[4..16]);
                out.extend([0, 0]);
                false
            }
            0xE0 => false,
            0xE2 => whole[4..].starts_with(b"ICC_PROFILE\0"),
            // how the colours are meant
            0xEE => whole[4..].starts_with(b"Adobe"),
            0xE1..=0xEF | 0xFE => false,
            _ => true,
        };
        if stays {
            out.extend_from_slice(whole);
        }
        at += whole.len();
    }
}

/// Decoded pixels, 3 or 4 bytes each.
struct Pixels {
    data: Vec<u8>,
    width: usize,
    height: usize,
    alpha: bool,
    /// The colour profile.
    icc: Option<Vec<u8>>,
}

impl Pixels {
    fn step(&self) -> usize {
        if self.alpha { 4 } else { 3 }
    }

    /// As EXIF says that it is to be looked at.
    fn upright(self, turned: Option<u16>) -> Pixels {
        let Some(turned @ 2..=8) = turned else { return self };
        let (w, h, step) = (self.width, self.height, self.step());
        let (width, height) = if turned >= 5 { (h, w) } else { (w, h) };
        let mut data = Vec::with_capacity(self.data.len());
        for y in 0..height {
            for x in 0..width {
                // where the pixel comes from
                let (sx, sy) = match turned {
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (y, h - 1 - x),
                    7 => (w - 1 - y, h - 1 - x),
                    _ => (w - 1 - y, x),
                };
                let at = (sy * w + sx) * step;
                data.extend_from_slice(&self.data[at..at + step]);
            }
        }
        Pixels { data, width, height, ..self }
    }

    /// The mean colour of the fields of a coarse grid: what is seen of it from far
    /// away. What is transparent counts as black.
    fn coarse(&self) -> Vec<f64> {
        let grid = |side: usize| (side / 8).clamp(1, 16);
        let (nx, ny) = (grid(self.width), grid(self.height));
        let mut sum = vec![0.0; nx * ny * 4];
        let mut count = vec![0.0; nx * ny];
        for (i, p) in self.data.chunks_exact(self.step()).enumerate() {
            let (x, y) = (i % self.width, i / self.width);
            let field = (y * ny / self.height) * nx + x * nx / self.width;
            let alpha = p.get(3).map_or(255.0, |a| f64::from(*a));
            for (n, c) in p[..3].iter().enumerate() {
                sum[field * 4 + n] += f64::from(*c) * alpha / 255.0;
            }
            sum[field * 4 + 3] += alpha;
            count[field] += 1.0;
        }
        sum.iter().enumerate().map(|(i, s)| s / count[i / 4]).collect()
    }

    /// The mean brightness of each line and each column, where there are enough pixels in it.
    /// (Colours of single lines are not: webp has one for four pixels.)
    fn lines(&self) -> Vec<f64> {
        let (mut rows, mut columns) = (vec![0.0; self.height], vec![0.0; self.width]);
        for (i, p) in self.data.chunks_exact(self.step()).enumerate() {
            let light = 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
            let light = light * p.get(3).map_or(1.0, |a| f64::from(*a) / 255.0);
            rows[i / self.width] += light / self.width as f64;
            columns[i % self.width] += light / self.height as f64;
        }
        let long = |side: usize| if side >= 8 { usize::MAX } else { 0 };
        rows.into_iter().take(long(self.width)).chain(columns.into_iter().take(long(self.height))).collect()
    }
}

/// How far the mean colour of a field, or the brightness of a line, may be off, of 255.
const OFF: f64 = 24.0;

const BROKEN: &str = "the picture is cut off or damaged, so it is not kept";

fn small_enough(width: usize, height: usize) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(BROKEN.into());
    }
    if width > MOST_SIDE || height > MOST_SIDE || width.saturating_mul(height) > MOST_PIXELS {
        return Err(format!("the picture is {width}x{height}; seogo keeps up to {MOST_SIDE} on a side and {} million pixels", MOST_PIXELS / 1_000_000));
    }
    Ok(())
}

/// The profile when it is one for these pixels: one of a grey or a CMYK picture is not.
fn rgb_profile(icc: Option<Vec<u8>>) -> Option<Vec<u8>> {
    icc.filter(|p| p.get(16..20) == Some(b"RGB ") && p.get(36..40) == Some(b"acsp"))
}

/// None: the picture is whole, but has colours that are not turned into others here.
fn jpeg(b: &[u8]) -> Result<Option<Pixels>, String> {
    use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let broken = |e: &dyn std::fmt::Display| format!("{BROKEN} ({e})");
    if !jpeg_segments(b).1 {
        return Err(broken(&"it has no end"));
    }
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX))
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(Cursor::new(b), options);
    d.decode_headers().map_err(|e| broken(&e))?;
    let (width, height) = d.dimensions().ok_or(BROKEN)?;
    small_enough(width, height)?;
    let four = matches!(d.input_colorspace(), Some(ColorSpace::CMYK | ColorSpace::YCCK));
    if four {
        d.set_options(options.jpeg_set_out_colorspace(ColorSpace::CMYK));
    }
    let data = d.decode().map_err(|e| broken(&e))?;
    if four {
        return Ok(None);
    }
    if data.len() != width * height * 3 {
        return Err(broken(&"parts are missing"));
    }
    Ok(Some(Pixels { data, width, height, alpha: false, icc: rgb_profile(d.icc_profile()) }))
}

fn png(b: &[u8]) -> Result<Pixels, String> {
    let broken = |e: png::DecodingError| format!("{BROKEN} ({e})");
    let mut options = png::DecodeOptions::default();
    options.set_ignore_checksums(false);
    options.set_skip_ancillary_crc_failures(false);
    let mut d = png::Decoder::new_with_options(Cursor::new(b), options);
    d.set_limits(png::Limits { bytes: 1 << 30 });
    d.set_transformations(png::Transformations::normalize_to_color8());
    let head = d.read_header_info().map_err(broken)?;
    let (width, height) = (head.width as usize, head.height as usize);
    small_enough(width, height)?;
    let mut r = d.read_info().map_err(broken)?;
    let mut data = vec![0; r.output_buffer_size().ok_or(BROKEN)?];
    let frame = r.next_frame(&mut data).map_err(broken)?;
    data.truncate(frame.buffer_size());
    r.finish().map_err(broken)?;
    let icc = r.info().icc_profile.as_ref().map(|p| p.to_vec());
    use png::ColorType::*;
    let (data, alpha) = match frame.color_type {
        Rgb => (data, false),
        Rgba => (data, true),
        Grayscale => (data.iter().flat_map(|g| [*g; 3]).collect(), false),
        GrayscaleAlpha => (data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(), true),
        Indexed => return Err(BROKEN.into()),
    };
    if data.len() != width * height * if alpha { 4 } else { 3 } {
        return Err(BROKEN.into());
    }
    Ok(Pixels { data, width, height, alpha, icc: rgb_profile(icc) })
}

/// One picture as `image-webp` makes it: lossless, or with this quality.
fn webp_of(data: &[u8], (width, height): (usize, usize), color: ColorType, quality: Option<u8>) -> Result<Vec<u8>, String> {
    let mut params = image_webp::EncoderParams::default();
    params.use_lossy = quality.is_some();
    params.lossy_quality = quality.unwrap_or_default();
    let mut out = Vec::new();
    let mut e = image_webp::WebPEncoder::new(&mut out);
    e.set_params(params);
    // (both are at most MOST_SIDE, or that made even below)
    e.encode(data, width as u32, height as u32, color).map_err(|e| format!("the picture could not be made into webp: {e}"))?;
    Ok(out)
}

/// The part with this name of a webp that was just made.
fn part(webp: &[u8], name: &[u8]) -> Result<Vec<u8>, String> {
    webp_chunks(webp).find(|(n, _)| *n == name).map(|(_, d)| d.to_vec()).ok_or_else(|| "the picture could not be made into webp".into())
}

/// Smaller, and hardly to be told from the original.
fn lossy(p: &Pixels) -> Result<Vec<u8>, String> {
    // webp has fields of 16 pixels. `image-webp` 0.2.5 leaves what is missing in the last
    // ones black, and the last line of an odd side too. So the last pixels are repeated,
    // and the real size is written into the head afterwards
    let (width, height) = (p.width.next_multiple_of(FIELD), p.height.next_multiple_of(FIELD));
    let mut data = Vec::with_capacity(width * height * 3);
    for line in p.data.chunks_exact(p.width * p.step()) {
        let start = data.len();
        data.extend(line.chunks_exact(p.step()).flat_map(|c| [c[0], c[1], c[2]]));
        let last: [u8; 3] = data[data.len() - 3..].try_into().map_err(|_| BROKEN)?;
        data.extend(std::iter::repeat_n(last, width - p.width).flatten());
        debug_assert_eq!(data.len() - start, width * 3);
    }
    let last = data[data.len() - width * 3..].to_vec();
    for _ in p.height..height {
        data.extend_from_slice(&last);
    }
    let mut frame = part(&webp_of(&data, (width, height), ColorType::Rgb8, Some(QUALITY))?, b"VP8 ")?;
    let size = [p.width as u16, p.height as u16].map(u16::to_le_bytes).concat();
    frame.get_mut(6..10).ok_or(BROKEN)?.copy_from_slice(&size);
    let mut parts = vec![(*b"VP8 ", frame)];
    if p.alpha {
        let alpha: Vec<u8> = p.data.iter().skip(3).step_by(4).copied().collect();
        // the lossless form without its head of 5 bytes, behind a byte that says so
        let mut a = part(&webp_of(&alpha, (p.width, p.height), ColorType::L8, None)?, b"VP8L")?;
        a.drain(..4);
        *a.first_mut().ok_or(BROKEN)? = 1;
        parts.insert(0, (*b"ALPH", a));
    }
    whole(parts, p)
}

/// Exactly the same pixels.
fn lossless(p: &Pixels) -> Result<Vec<u8>, String> {
    let made = webp_of(&p.data, (p.width, p.height), if p.alpha { ColorType::Rgba8 } else { ColorType::Rgb8 }, None)?;
    whole(vec![(*b"VP8L", part(&made, b"VP8L")?)], p)
}

/// The webp of these parts, with the colour profile and nothing else that is not the picture.
fn whole(mut parts: Vec<([u8; 4], Vec<u8>)>, p: &Pixels) -> Result<Vec<u8>, String> {
    let mut head = vec![0u8; 10];
    head[0] = if p.icc.is_some() { 0x20 } else { 0 } | if p.alpha { 0x10 } else { 0 };
    head[4..7].copy_from_slice(&(p.width as u32 - 1).to_le_bytes()[..3]);
    head[7..10].copy_from_slice(&(p.height as u32 - 1).to_le_bytes()[..3]);
    if let Some(icc) = &p.icc {
        parts.insert(0, (*b"ICCP", icc.clone()));
    }
    if parts.len() > 1 {
        parts.insert(0, (*b"VP8X", head));
    }
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    for (name, data) in parts {
        out.extend_from_slice(&name);
        out.extend_from_slice(&u32::try_from(data.len()).map_err(|e| e.to_string())?.to_le_bytes());
        out.extend_from_slice(&data);
        out.resize(out.len() + data.len() % 2, 0);
    }
    let len = u32::try_from(out.len() - 8).map_err(|e| e.to_string())?;
    out[4..8].copy_from_slice(&len.to_le_bytes());
    Ok(out)
}

/// The pixels of a webp that was just made. None: it is not whole.
fn back(webp: &[u8]) -> Option<Pixels> {
    let mut d = image_webp::WebPDecoder::new(Cursor::new(webp)).ok()?;
    let (width, height) = d.dimensions();
    let mut data = vec![0; d.output_buffer_size()?];
    d.read_image(&mut data).ok()?;
    Some(Pixels { data, width: width as usize, height: height as usize, alpha: d.has_alpha(), icc: None })
}

/// Whether it shows what these pixels do, up to the last line.
fn same(webp: &[u8], p: &Pixels) -> bool {
    let near = |a: Vec<f64>, b: Vec<f64>| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= OFF);
    back(webp).is_some_and(|b| (b.width, b.height) == (p.width, p.height) && near(b.coarse(), p.coarse()) && near(b.lines(), p.lines()))
}

/// What became of a picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// Of the original.
    pub from: String,
    /// Of the file to be kept.
    pub sha256: String,
    pub bytes: u64,
    /// The ending that its name gets.
    pub ext: String,
    /// It is a webp made from it, or the same JPEG without its metadata; else the same file.
    pub converted: bool,
    /// The place and the camera are still in it, as far as they were.
    pub kept_metadata: bool,
}

/// The webp of an SVG: never without one, for a chat shows no SVG.
fn drawn(b: &[u8]) -> Result<(Made, Option<Vec<u8>>), String> {
    let d = svg::draw(b)?;
    let clear = d.data.as_chunks::<4>().0.iter().any(|c| c[3] != 255);
    let data = if clear { d.data } else { d.data.as_chunks::<4>().0.iter().flat_map(|c| [c[0], c[1], c[2]]).collect() };
    let p = Pixels { data, width: d.width, height: d.height, alpha: clear, icc: None };
    let (small, exact) = (lossy(&p)?, lossless(&p)?);
    let webp = if exact.len() <= small.len() { exact } else { small };
    if !same(&webp, &p) {
        return Err("the webp does not look like the SVG, so nothing is kept".into());
    }
    let made = Made {
        from: crate::txn::sha256(b),
        sha256: crate::txn::sha256(&webp),
        bytes: webp.len() as u64,
        ext: "webp".into(),
        converted: true,
        kept_metadata: false,
    };
    Ok((made, Some(webp)))
}

/// `open`: the file gets into git, so it may not say where it was taken.
fn make(b: &[u8], open: bool) -> Result<(Made, Option<Vec<u8>>), String> {
    let format = Format::of(b).ok_or("this is no picture (JPEG, PNG, webp, GIF, HEIC, AVIF or SVG); only pictures are kept this way")?;
    if format == Format::Svg {
        return drawn(b);
    }
    let beside = beside(format, b);
    let pixels = match format {
        Format::Jpeg => jpeg(b)?,
        Format::Png => Some(png(b)?),
        _ => None,
    };
    // what is kept in its place, and its ending
    let mut copy: Option<(Vec<u8>, &str)> = None;
    if let Some(p) = pixels {
        let p = p.upright(beside.exif.turned);
        let mut made = lossy(&p)?;
        if format == Format::Png {
            // text and plain colours are often smaller without any loss
            made = Some(lossless(&p)?).filter(|l| l.len() <= made.len()).unwrap_or(made);
        }
        if !same(&made, &p) {
            return Err("the smaller copy does not look like the original, so nothing is kept".into());
        }
        // One that is no smaller is no gain: a JPEG stays the same picture then, but without
        // the place and the camera. Of a PNG the webp is taken all the same to be rid of a place
        if made.len() >= b.len() && format == Format::Jpeg {
            let shows = |j: &Vec<u8>| jpeg(j).is_ok_and(|q| q.is_some_and(|q| q.upright(beside.exif.turned).data == p.data));
            copy = bare(b, beside.exif.turned).filter(shows).map(|j| (j, "jpg"));
        }
        if copy.is_none() && (made.len() < b.len() || beside.place != Place::No) {
            copy = Some((made, "webp"));
        }
        copy = copy.filter(|(c, _)| c != b);
    }
    if copy.is_none() && open && beside.place != Place::No {
        let what = if beside.place == Place::Yes {
            "the picture says where it was taken"
        } else {
            "the picture may say where it was taken (seogo cannot read that in this format)"
        };
        return Err(format!(
            "{what}, and files of this kind get into git, where others see it. Save it as a JPEG or PNG and give that: its smaller copy has no place in it. Or use a kind with local_only = true"
        ));
    }
    let kept = copy.as_ref().map_or(b, |(c, _)| c);
    let made = Made {
        from: crate::txn::sha256(b),
        sha256: crate::txn::sha256(kept),
        bytes: kept.len() as u64,
        ext: copy.as_ref().map_or(format.ext(b), |(_, ext)| ext).into(),
        converted: copy.is_some(),
        kept_metadata: copy.is_none(),
    };
    Ok((made, copy.map(|(c, _)| c)))
}

/// A picture for others, with nothing in it but what can be seen and its colours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clean {
    /// The ending of its name: webp or jpg.
    pub ext: String,
    /// The original said where it was taken.
    pub place: bool,
}

/// What a pack may have, by its first bytes: the usual ending. None: another picture or none.
pub(crate) fn still(b: &[u8]) -> Option<&'static str> {
    match Format::of(b)? {
        Format::Jpeg => Some("jpg"),
        Format::Png => Some("png"),
        Format::Webp => Some("webp"),
        _ => None,
    }
}

/// Whether the beginning of a file is that of an SVG, whatever its name says.
pub(crate) fn is_svg(b: &[u8]) -> bool {
    Format::of(b) == Some(Format::Svg)
}

/// The same of a file.
pub(crate) fn is_svg_file(p: &Path) -> bool {
    use std::io::Read as _;
    let mut head = Vec::new();
    std::fs::File::open(p).and_then(|f| f.take(svg::MOST_BYTES as u64).read_to_end(&mut head)).is_ok() && is_svg(&head)
}

/// Width and height of a picture of which there can be a small one, as it is looked at.
pub(crate) fn shape(b: &[u8]) -> Option<(usize, usize)> {
    let format = Format::of(b)?;
    let (w, h) = match format {
        Format::Webp => webp_size(b)?,
        Format::Jpeg | Format::Png => size(b)?,
        _ => return None,
    };
    Some(if beside(format, b).exif.turned.is_some_and(|t| t >= 5) { (h, w) } else { (w, h) })
}

/// Whether it is a picture of any kind that is known here, or an SVG.
pub(crate) fn is_picture(b: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_lowercase();
    Format::of(b).is_some() || head.contains("<svg")
}

/// The copy for others. Unlike [`make`], it never keeps what stands beside the picture.
fn clean(b: &[u8]) -> Result<(Clean, Vec<u8>), String> {
    clean_as(b, false)
}

/// `webp`: a JPEG becomes one also when it gets larger by it.
fn clean_as(b: &[u8], webp: bool) -> Result<(Clean, Vec<u8>), String> {
    let format = Format::of(b).ok_or("this is no picture")?;
    let beside = beside(format, b);
    if matches!(format, Format::Png | Format::Webp) && !to_the_end(format, b) {
        return Err("there is something behind the end of the picture, or it is cut off".into());
    }
    let (ext, out) = match format {
        Format::Webp => ("webp", clean_webp(b)?),
        Format::Jpeg => {
            let p = jpeg(b)?.ok_or("its colours are for printing (CMYK), not for a screen; save it as RGB")?.upright(beside.exif.turned);
            let made = lossy(&p)?;
            if !same(&made, &p) {
                return Err("the copy does not look like the original".into());
            }
            let shows = |j: &Vec<u8>| !webp && j.len() < made.len() && jpeg(j).is_ok_and(|q| q.is_some_and(|q| q.upright(beside.exif.turned).data == p.data));
            match bare(b, beside.exif.turned).filter(shows) {
                Some(j) => ("jpg", j),
                None => ("webp", made),
            }
        }
        Format::Png => {
            let p = png(b)?.upright(beside.exif.turned);
            let (small, exact) = (lossy(&p)?, lossless(&p)?);
            let made = if exact.len() <= small.len() { exact } else { small };
            if !same(&made, &p) {
                return Err("the copy does not look like the original".into());
            }
            ("webp", made)
        }
        _ => return Err("only WebP, PNG and JPEG that do not move are taken".into()),
    };
    Ok((Clean { ext: ext.into(), place: beside.place == Place::Yes }, out))
}

/// The parts of a webp that are the picture. It is not decoded: only its form is looked at.
fn clean_webp(b: &[u8]) -> Result<Vec<u8>, String> {
    let (width, height) = webp_size(b).ok_or(BROKEN)?;
    small_enough(width, height)?;
    let mut parts: Vec<(&[u8], Vec<u8>)> = Vec::new();
    for (name, data) in webp_chunks(b) {
        match name {
            b"ANIM" | b"ANMF" => return Err("it moves; only still pictures are taken".into()),
            // (anything can stand where a colour profile belongs)
            b"ICCP" if rgb_profile(Some(data.to_vec())).is_none() => {}
            b"VP8X" | b"ICCP" | b"ALPH" | b"VP8 " | b"VP8L" => {
                if parts.iter().any(|(n, _)| *n == name) {
                    return Err(BROKEN.into());
                }
                parts.push((name, data.to_vec()));
            }
            _ => {}
        }
    }
    let there = |n: &[u8]| parts.iter().any(|(name, _)| *name == n);
    let (icc, alpha, simple) = (there(b"ICCP"), there(b"ALPH"), !there(b"VP8X"));
    if there(b"VP8 ") == there(b"VP8L") || (simple && parts.len() != 1) {
        return Err(BROKEN.into());
    }
    if let Some((_, head)) = parts.iter_mut().find(|(n, _)| *n == b"VP8X") {
        // it says what comes: a colour profile, transparent parts, and nothing beside them
        let lossless_alpha = head[0] & 0x10;
        head[0] = if icc { 0x20 } else { 0 } | if alpha { 0x10 } else { lossless_alpha };
        head[1..4].fill(0);
    }
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    for (name, data) in parts {
        out.extend_from_slice(name);
        out.extend_from_slice(&u32::try_from(data.len()).map_err(|e| e.to_string())?.to_le_bytes());
        out.extend_from_slice(&data);
        out.resize(out.len() + data.len() % 2, 0);
    }
    let len = u32::try_from(out.len() - 8).map_err(|e| e.to_string())?;
    out[4..8].copy_from_slice(&len.to_le_bytes());
    Ok(out)
}

/// Width and height of a webp, when all that say it say the same.
fn webp_size(b: &[u8]) -> Option<(usize, usize)> {
    let three = |d: &[u8], at: usize| Some(usize::from(*d.get(at)?) | usize::from(*d.get(at + 1)?) << 8 | usize::from(*d.get(at + 2)?) << 16);
    let mut sizes = Vec::new();
    for (name, d) in webp_chunks(b) {
        sizes.push(match name {
            b"VP8X" => (d.len() == 10).then_some((three(d, 4)? + 1, three(d, 7)? + 1))?,
            b"VP8 " if d.first()? & 1 == 0 && d.get(3..6)? == [0x9D, 0x01, 0x2A] => {
                let two = |at: usize| Some((usize::from(*d.get(at)?) | usize::from(*d.get(at + 1)?) << 8) & 0x3FFF);
                (two(6)?, two(8)?)
            }
            b"VP8L" if *d.first()? == 0x2F => {
                let n = u32::from_le_bytes(d.get(1..5)?.try_into().ok()?);
                ((n & 0x3FFF) as usize + 1, (n >> 14 & 0x3FFF) as usize + 1)
            }
            b"VP8 " | b"VP8L" => return None,
            _ => continue,
        });
    }
    let first = *sizes.first()?;
    sizes.iter().all(|s| *s == first).then_some(first)
}

/// How many pixels a picture says that it has. Nothing is decoded.
pub(crate) fn pixels(b: &[u8]) -> Option<usize> {
    let (w, h) = if Format::of(b)? == Format::Webp { webp_size(b)? } else { size(b)? };
    Some(w.saturating_mul(h))
}

/// The command for it.
pub fn clean_work(source: &Path, out: &Path, most: u64) -> Result<String, String> {
    if std::fs::metadata(source).map_err(|e| e.to_string())?.len() > most {
        return Err("the file is too large".into());
    }
    let (what, copy) = clean(&std::fs::read(source).map_err(|e| e.to_string())?)?;
    crate::util::write_new_file(out, &copy).map_err(|e| e.to_string())?;
    serde_json::to_string(&what).map_err(|e| e.to_string())
}

/// The command for a picture that is shown before it is registered: always a webp, of an SVG too,
/// with nothing in it but what can be seen.
pub fn shown_work(source: &Path, out: &Path, most: u64) -> Result<(), String> {
    if std::fs::metadata(source).map_err(|e| e.to_string())?.len() > most {
        return Err("the file is too large".into());
    }
    let b = std::fs::read(source).map_err(|e| e.to_string())?;
    let copy = if is_svg(&b) {
        crate::child::at_most(crate::txn::fault::number("SEOGO_TEST_CONVERT_MB").unwrap_or(SVG_MEMORY) << 20);
        drawn(&b)?.1.ok_or(BROKEN)?
    } else {
        let copy = clean_as(&b, true)?.1;
        // (the parts of a webp are kept as they are: whether they are a picture shows only here)
        webp(&copy)?;
        copy
    };
    crate::util::write_new_file(out, &copy).map_err(|e| e.to_string())
}

/// Do that in a process of its own.
pub(crate) fn shown(source: &Path, out: &Path, most: u64) -> Result<(), String> {
    in_its_own::<serde_json::Value>(source, out, most, Some("--shown")).map(|_| ())
}

/// Do that in a process of its own.
pub(crate) fn cleaned(source: &Path, out: &Path, most: u64) -> Result<Clean, String> {
    in_its_own(source, out, most, Some("--clean"))
}

/// The same picture with at most `side` on its shorter side: the mean of the pixels
/// that become one.
fn shrunk(p: Pixels, side: usize) -> Pixels {
    let shorter = p.width.min(p.height);
    if shorter <= side {
        return p;
    }
    let (width, height) = (p.width * side / shorter, p.height * side / shorter);
    let step = p.step();
    let mut data = Vec::with_capacity(width * height * step);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u64; 4];
            let mut weight = 0;
            let mut count = 0;
            for sy in y * p.height / height..((y + 1) * p.height / height).max(y * p.height / height + 1) {
                for sx in x * p.width / width..((x + 1) * p.width / width).max(x * p.width / width + 1) {
                    let at = (sy * p.width + sx) * step;
                    let c = &p.data[at..at + step];
                    // what is transparent has no colour
                    let a = c.get(3).map_or(255, |a| u64::from(*a));
                    for n in 0..3 {
                        sum[n] += u64::from(c[n]) * a;
                    }
                    sum[3] += a;
                    weight += a;
                    count += 1;
                }
            }
            for s in &sum[..3] {
                data.push(s.checked_div(weight).unwrap_or(0) as u8);
            }
            if p.alpha {
                data.push((sum[3] / count) as u8);
            }
        }
    }
    Pixels { data, width, height, ..p }
}

/// The square of a picture that shows the face: the middle of a wide one, and nearly the top of a
/// high one, where the face is when more than the face is there.
fn square(p: Pixels) -> Pixels {
    let side = p.width.min(p.height);
    let (left, top) = ((p.width - side) / 2, (p.height - side) / 8);
    let step = p.step();
    let lines = p.data.chunks_exact(p.width * step).skip(top).take(side);
    let data = lines.flat_map(|l| &l[left * step..(left + side) * step]).copied().collect();
    Pixels { data, width: side, height: side, ..p }
}

/// The square that somebody chose ([`crate::faces::Square`]). What would be outside of the
/// picture is moved into it: a file may be another one than the square was chosen for.
fn chosen(p: Pixels, [x, y, side]: crate::faces::Square) -> Pixels {
    let of = |part: u32, whole: usize| (part as usize * whole + 500) / 1000;
    let side = of(side, p.width).clamp(1, p.width.min(p.height));
    let (left, top) = (of(x, p.width).min(p.width - side), of(y, p.height).min(p.height - side));
    let step = p.step();
    let lines = p.data.chunks_exact(p.width * step).skip(top).take(side);
    let data = lines.flat_map(|l| &l[left * step..(left + side) * step]).copied().collect();
    Pixels { data, width: side, height: side, ..p }
}

/// The pixels of any webp that does not move.
fn webp(b: &[u8]) -> Result<Pixels, String> {
    let (width, height) = webp_size(b).ok_or(BROKEN)?;
    small_enough(width, height)?;
    if webp_chunks(b).any(|(n, _)| n == b"ANIM" || n == b"ANMF") {
        return Err("it moves".into());
    }
    let p = back(b).ok_or(BROKEN)?;
    let icc = webp_chunks(b).find(|(n, _)| *n == b"ICCP").map(|(_, d)| d.to_vec());
    ((p.width, p.height) == (width, height)).then_some(Pixels { icc: rgb_profile(icc), ..p }).ok_or_else(|| BROKEN.into())
}

/// The command for a small picture: a square webp of at most `side` pixels, never larger than
/// the picture is. `face`: the square that shows the face, when somebody chose one.
/// A kind that seogo does not decode is refused.
pub fn small_work(source: &Path, out: &Path, side: u32, face: Option<crate::faces::Square>, most: u64) -> Result<(), String> {
    let len = std::fs::metadata(source).map_err(|e| e.to_string())?.len();
    if len > most {
        return Err("the file is too large".into());
    }
    let b = std::fs::read(source).map_err(|e| e.to_string())?;
    let pixels = match Format::of(&b) {
        Some(Format::Jpeg) => jpeg(&b)?,
        Some(Format::Png | Format::Apng) => Some(png(&b)?),
        Some(Format::Webp) => Some(webp(&b)?),
        _ => None,
    };
    let p = pixels.ok_or("not a picture that can be made smaller")?;
    let turned = beside(Format::of(&b).ok_or(BROKEN)?, &b).exif.turned;
    let small = match face {
        Some(face) => shrunk(chosen(p.upright(turned), face), side as usize),
        None => square(shrunk(p, side as usize).upright(turned)),
    };
    let small = lossy(&small)?;
    crate::util::write_new_file(out, &small).map_err(|e| e.to_string())
}

/// Do that in a process of its own.
pub(crate) fn small(source: &Path, out: &Path, side: u32, face: Option<crate::faces::Square>, most: u64, limit: Duration) -> Result<(), String> {
    let mut c = std::process::Command::new(program()?);
    c.arg(COMMAND).arg(source).arg(out).arg("--most").arg(most.to_string()).arg("--side").arg(side.to_string());
    if let Some(f) = face {
        c.arg("--face").arg(f.map(|n| n.to_string()).join(","));
    }
    let r = crate::child::run(c, limit, None).map_err(|e| e.to_string())?;
    if r.code == Some(0) { Ok(()) } else { Err("the picture could not be made smaller".into()) }
}

/// The command: read `source`, write what is to be kept to the new file `out`, and
/// say what it is as JSON.
pub fn work(source: &Path, out: &Path, open: bool, most: u64) -> Result<String, String> {
    if let Some(ms) = crate::txn::fault::number("SEOGO_TEST_CONVERT_MS") {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let len = std::fs::metadata(source).map_err(|e| e.to_string())?.len();
    if len > most {
        return Err(format!("the file is {len} bytes, over [resources] max_bytes = {most}"));
    }
    let b = std::fs::read(source).map_err(|e| e.to_string())?;
    if is_svg(&b) {
        crate::child::at_most(crate::txn::fault::number("SEOGO_TEST_CONVERT_MB").unwrap_or(SVG_MEMORY) << 20);
    }
    let (made, copy) = make(&b, open)?;
    crate::util::write_new_file(out, copy.as_deref().unwrap_or(&b)).map_err(|e| e.to_string())?;
    serde_json::to_string(&made).map_err(|e| e.to_string())
}

/// Width and height, as the head of a JPEG or a PNG says.
fn size(b: &[u8]) -> Option<(usize, usize)> {
    match Format::of(b)? {
        Format::Jpeg => {
            let head = jpeg_segments(b).0.into_iter().find(|(m, _)| matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC))?.1;
            let two = |at: usize| Some(usize::from(u16::from_be_bytes(head.get(at..at + 2)?.try_into().ok()?)));
            Some((two(3)?, two(1)?))
        }
        Format::Png => {
            let four = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
            Some((four(16)?, four(20)?))
        }
        _ => None,
    }
}

/// How long this one may take: more for one that is bigger, and never without an end.
fn limit(source: &Path) -> Duration {
    use std::io::Read as _;
    let mut head = Vec::new();
    // (a JPEG whose size comes later than this has the time of a small one)
    let read = std::fs::File::open(source).and_then(|f| f.take(4 << 20).read_to_end(&mut head));
    if is_svg(&head) {
        return SVG_LIMIT;
    }
    let pixels = read.ok().and_then(|_| size(&head)).map_or(0, |(w, h)| w.saturating_mul(h));
    limit_of(pixels)
}

fn limit_of(pixels: usize) -> Duration {
    Duration::from_secs_f64(pixels as f64 / 1e6 * MOST_PER_MILLION).clamp(LIMIT, LONGEST)
}

/// Do that in a process of its own, one at a time: a big picture takes hundreds of
/// megabytes for a moment.
pub(crate) fn run(source: &Path, out: &Path, open: bool, most: u64) -> Result<Made, String> {
    in_its_own(source, out, most, open.then_some("--open"))
}

fn in_its_own<T: serde::de::DeserializeOwned>(source: &Path, out: &Path, most: u64, how: Option<&str>) -> Result<T, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut c = std::process::Command::new(program()?);
    c.arg(COMMAND).arg(source).arg(out).arg("--most").arg(most.to_string());
    c.args(how);
    let limit = crate::txn::fault::number("SEOGO_TEST_CONVERT_LIMIT_MS").map_or_else(|| limit(source), Duration::from_millis);
    let r = crate::child::run(c, limit, None);
    let failed = |e: String| {
        let _ = std::fs::remove_file(out);
        e
    };
    let r = r.map_err(|e| {
        failed(match e.kind() {
            std::io::ErrorKind::TimedOut => format!("the picture took longer than {} seconds, so it is not kept", limit.as_secs()),
            _ => format!("the picture could not be converted: {e}"),
        })
    })?;
    if r.code != Some(0) {
        let text = String::from_utf8_lossy(&r.stderr);
        // what it says itself; a program that broke says something else
        let said = text.lines().find_map(|l| l.strip_prefix("error: ")).filter(|_| r.code == Some(1));
        return Err(failed(said.map_or_else(|| "the picture broke the program that converts it, so it is not kept".into(), String::from)));
    }
    serde_json::from_slice(&r.stdout).map_err(|e| failed(format!("the picture could not be converted: {e}")))
}

/// For the tests of the library, which are another program than seogo.
#[cfg(feature = "fault-injection")]
pub static PROGRAM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

fn program() -> Result<std::path::PathBuf, String> {
    #[cfg(feature = "fault-injection")]
    if let Some(p) = PROGRAM.get() {
        return Ok(p.clone());
    }
    std::env::current_exe().map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "../tests/common/drawn.rs"]
mod drawn;

#[cfg(test)]
mod tests {
    use super::*;

    fn webp(b: &[u8]) -> Vec<u8> {
        let (m, w) = make(b, true).unwrap();
        let w = w.expect("a webp");
        assert!(m.converted && !m.kept_metadata && m.ext == "webp" && m.sha256 == crate::txn::sha256(&w) && m.bytes == w.len() as u64, "{m:?}");
        w
    }

    fn pixels(webp: &[u8]) -> Pixels {
        back(webp).expect("a whole webp")
    }

    fn names(webp: &[u8]) -> Vec<String> {
        webp_chunks(webp).map(|(n, _)| String::from_utf8_lossy(n).into_owned()).collect()
    }

    /// Colour of a point, given as parts of the sides.
    fn at(p: &Pixels, x: f64, y: f64) -> [u8; 3] {
        let i = ((y * p.height as f64) as usize * p.width + (x * p.width as f64) as usize) * p.step();
        p.data[i..i + 3].try_into().unwrap()
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 25)
    }

    #[test]
    fn a_photo_is_smaller_and_keeps_its_colours_and_nothing_of_the_camera() {
        for space in [b"RGB ", b"GRAY"] {
            let icc = drawn::profile(space);
            let b = drawn::jpeg(160, 120, &[drawn::app1(1, true), drawn::xmp(), drawn::app2(&icc)]);
            assert_eq!(beside(Format::Jpeg, &b).place, Place::Yes);
            let w = webp(&b);
            let has_icc = webp_chunks(&w).find(|(n, _)| *n == b"ICCP").map(|(_, d)| d.to_vec());
            assert_eq!(has_icc, (space == b"RGB ").then_some(icc));
            for gone in [&b"EXIF"[..], b"XMP ", b"Exif", b"GPS", b"CAM"] {
                assert!(!has(&w, gone), "{gone:?}");
            }
            assert!(names(&w).iter().all(|n| ["VP8X", "ICCP", "VP8 "].contains(&n.as_str())), "{:?}", names(&w));
            let p = pixels(&w);
            assert_eq!((p.width, p.height), (160, 120));
            for (x, y) in [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9)] {
                let want = drawn::colours(160, 120)[(y * 120.0) as usize * 160 + (x * 160.0) as usize];
                assert!(near(at(&p, x, y), want), "{:?} {want:?}", at(&p, x, y));
            }
        }
    }

    #[test]
    fn every_way_to_hold_the_camera() {
        // where the blue corner (at the top left of what the camera wrote) has to be
        let corners = [(0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8), (0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8)];
        // and red grows to the right there: which way it grows now
        let red = [(1, 0), (-1, 0), (-1, 0), (1, 0), (0, 1), (0, 1), (0, -1), (0, -1)];
        for (n, ((x, y), (dx, dy))) in corners.into_iter().zip(red).enumerate() {
            let p = pixels(&webp(&drawn::jpeg(160, 80, &[drawn::app1(n as u16 + 1, false)])));
            assert_eq!((p.width, p.height), if n >= 4 { (80, 160) } else { (160, 80) }, "{}", n + 1);
            for corner in [(0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8)] {
                assert_eq!(at(&p, corner.0, corner.1)[2] > 150, corner == (x, y), "{} {corner:?}", n + 1);
            }
            let (a, b) = (at(&p, 0.5 - 0.4 * f64::from(dx), 0.5 - 0.4 * f64::from(dy))[0], at(&p, 0.5 + 0.4 * f64::from(dx), 0.5 + 0.4 * f64::from(dy))[0]);
            assert!(i32::from(b) - i32::from(a) > 100, "{} {a} {b}", n + 1);
        }
    }

    #[test]
    fn a_picture_for_others_has_nothing_beside_it() {
        let small = drawn::jpeg(16, 16, &[drawn::app1(6, true), drawn::xmp()]);
        let photo = drawn::jpeg(160, 120, &[drawn::app1(6, true), drawn::xmp()]);
        let png = drawn::png(&drawn::noise(40, 30), 40, 30, false, false, None);
        // a webp as a phone writes it: with a head, and the camera and the place behind
        let plain = webp(&drawn::jpeg(160, 120, &[]));
        let part = |name: &[u8], d: &[u8]| [name, &(d.len() as u32).to_le_bytes(), d, &[0][..d.len() % 2]].concat();
        let camera = |plain: &[u8], more: &[u8]| {
            let head = [0x0C, 0, 0, 0, 159, 0, 0, 119, 0, 0];
            let mut b =
                [&plain[..12], &part(b"VP8X", &head), &plain[12..], &part(b"EXIF", &drawn::app1(1, true).1), &part(b"XMP ", b"GPSLatitude"), more].concat();
            let len = (b.len() - 8) as u32;
            b[4..8].copy_from_slice(&len.to_le_bytes());
            b
        };
        for (b, place) in [(small, true), (photo, true), (png, false), (plain.clone(), false), (camera(&plain, b""), true)] {
            let (c, out) = clean(&b).unwrap();
            assert_eq!((c.place, Format::of(&out).unwrap().ext(&out)), (place, c.ext.as_str()));
            for gone in [&b"EXIF"[..], b"XMP ", b"GPS", b"CAM"] {
                assert!(!has(&out, gone), "{gone:?}");
            }
            if c.ext == "webp" {
                assert!(back(&out).is_some());
            }
        }
        assert_eq!(pixels_of(&clean(&camera(&plain, b"")).unwrap().1), pixels_of(&plain), "the picture itself stays");
        for (b, why) in [
            ([&plain[..], b"PK\x03\x04"].concat(), "behind the end"),
            ([&drawn::png(&drawn::colours(8, 8), 8, 8, false, false, None)[..], b"PK\x03\x04"].concat(), "behind the end"),
            (camera(&plain, &part(b"ANMF", b"x")), "moves"),
            (drawn::gif(), "do not move"),
            (plain[..plain.len() / 2].to_vec(), "cut off"),
            (drawn::jpeg_with(&drawn::colours(16, 16), 16, 16, &[], true), "CMYK"),
        ] {
            assert!(clean(&b).as_ref().is_err_and(|e| e.contains(why)), "{why}: {:?}", clean(&b).map(|c| c.0));
        }
        // where a colour profile belongs, anything can stand
        let (reserved, hidden) = ([0x20, 1, 2, 3, 159, 0, 0, 119, 0, 0], b"MZ hidden here");
        let mut b = [&plain[..12], &part(b"VP8X", &reserved), &part(b"ICCP", hidden), &plain[12..]].concat();
        let len = (b.len() - 8) as u32;
        b[4..8].copy_from_slice(&len.to_le_bytes());
        let out = clean(&b).unwrap().1;
        assert!(!has(&out, b"hidden") && !has(&out, b"ICCP") && out[20..24] == [0; 4], "{:?}", &out[..32]);
        assert_eq!(pixels_of(&out), pixels_of(&plain));
        // two sizes: a program may take either
        let mut two = camera(&plain, b"");
        two[24] = 9;
        assert!(clean(&two).is_err() && super::pixels(&two).is_none() && super::pixels(&plain) == Some(160 * 120));
    }

    fn pixels_of(webp: &[u8]) -> Vec<u8> {
        back(webp).unwrap().data
    }

    #[test]
    fn half_a_picture_is_no_picture() {
        let whole = drawn::jpeg(320, 240, &[drawn::app1(1, false)]);
        assert!(make(&whole, true).is_ok());
        let cut = |b: &[u8], part: usize| b[..b.len() * part / 100].to_vec();
        let mut bad = vec![cut(&whole, 5), cut(&whole, 50), cut(&whole, 99)];
        // the end is there, and the middle is not
        let end = |mut b: Vec<u8>| {
            b.extend([0xFF, 0xD9]);
            b
        };
        bad.extend([5, 50, 90].map(|p| end(cut(&whole, p))));
        let mut hole = whole.clone();
        let len = hole.len();
        hole.drain(len / 2..len / 2 + 400);
        bad.push(hole);
        let mut damaged = whole.clone();
        damaged[len / 2..len / 2 + 200].fill(0xFF);
        bad.push(damaged);
        let png = drawn::png(&drawn::noise(100, 100), 100, 100, false, false, None);
        bad.extend([cut(&png, 5), cut(&png, 50), png[..png.len() - 4].to_vec()]);
        let mut flipped = png.clone();
        flipped[png.len() / 2] ^= 1;
        bad.push(flipped);
        for (n, b) in bad.iter().enumerate() {
            let e = make(b, false).err();
            assert!(e.as_ref().is_some_and(|e| e.contains("cut off or damaged")), "{n}: {e:?}");
        }
        // what phones put behind the end is no damage
        assert!(make(&[&whole[..], b"MotionPhoto_Data and more"].concat(), true).is_ok());
    }

    #[test]
    fn what_is_no_photo_stays_as_it_is_or_is_refused() {
        let still = drawn::png(&drawn::noise(64, 64), 64, 64, false, false, None);
        let own = webp(&drawn::jpeg(64, 64, &[]));
        for (b, ext) in [(drawn::png(&drawn::colours(64, 64), 64, 64, true, false, None), "png"), (own.clone(), "webp"), (drawn::gif(), "gif")] {
            let (m, w) = make(&b, true).unwrap();
            assert!(w.is_none() && !m.converted && m.kept_metadata && m.ext == ext && m.sha256 == m.from, "{m:?}");
        }
        assert!(webp(&still).len() < still.len());
        for b in [&b"no picture at all"[..], b"", b"%PDF-1.7", b"RIFF\0\0\0\0WAVE"] {
            assert!(make(b, false).unwrap_err().contains("no picture"));
        }
        // CMYK: whole, but its colours are not for a screen
        let four = drawn::jpeg_with(&drawn::colours(64, 64), 64, 64, &[], true);
        let (m, _) = make(&four, false).unwrap();
        assert!(!m.converted && m.ext == "jpg", "{m:?}");
        assert!(make(&four[..four.len() / 2], false).is_err());
        // it keeps what was written into it, so not in git when that is a place
        let xmp = |text: &str| (0xE1, format!("http://ns.adobe.com/xap/1.0/\0{text}").into_bytes());
        let iptc = |id: u8| (0xED, [&b"Photoshop 3.0\x008BIM\x04\x04\0\0\0\0\0\x10\x1C\x02"[..], &[id], b"\0\x0BSpringfield"].concat());
        for (part, is) in
            [(xmp("<photoshop:City>Springfield</photoshop:City>"), true), (iptc(90), true), (xmp("<dc:title>x</dc:title>"), false), (iptc(105), false)]
        {
            let four = drawn::jpeg_with(&drawn::colours(64, 64), 64, 64, &[part], true);
            assert_eq!(make(&four, true).is_err_and(|e| e.contains("says where")), is);
            assert!(make(&four, false).is_ok());
        }
    }

    #[test]
    fn a_copy_that_got_bigger_is_only_used_to_hide_the_place() {
        // two colours in a pattern: a few bytes as PNG
        let px: Vec<[u8; 3]> = (0..128 * 128).map(|i| if (i / 128 + i % 128) % 2 == 0 { [0; 3] } else { [255; 3] }).collect();
        let png = |place| drawn::png(&px, 128, 128, false, place, None);
        for (place, open, converted) in [(false, false, false), (false, true, false), (true, false, true), (true, true, true)] {
            let (m, w) = make(&png(place), open).unwrap();
            assert_eq!((m.converted, m.kept_metadata), (converted, !converted), "{place} {open}");
            assert!(w.is_none_or(|w| w.len() > png(place).len() && !has(&w, b"EXIF")));
        }
    }

    #[test]
    fn a_small_picture_has_the_mean_colours() {
        let of = |data: Vec<u8>, width, height, alpha| Pixels { data, width, height, alpha, icc: None };
        // four pixels become one, and what is transparent gives no colour
        let p = shrunk(of(vec![0, 10, 0, 100, 30, 0, 0, 10, 0, 100, 30, 0], 2, 2, false), 1);
        assert_eq!((p.width, p.height, p.data), (1, 1, vec![50, 20, 0]));
        let p = shrunk(of([200, 0, 0, 255, 0, 200, 0, 0].repeat(2), 2, 2, true), 1);
        assert_eq!(p.data, [200, 0, 0, 127]);
        // every pixel is in one, the shape stays, and nothing gets larger
        for (w, h, to) in [(1000, 10, (1000, 10)), (400, 200, (192, 96)), (200, 400, (96, 192)), (97, 99, (96, 97)), (96, 96, (96, 96)), (5, 3, (5, 3))] {
            let p = shrunk(of([7, 8, 9].repeat(w * h), w, h, false), 96);
            assert_eq!((p.width, p.height), to, "{w}x{h}");
            assert!(p.data == [7, 8, 9].repeat(to.0 * to.1), "{w}x{h}");
        }
    }

    /// The square of a wide picture is its middle, and of a high one nearly the top.
    #[test]
    fn a_small_picture_is_the_square_with_the_face() {
        let of = |w: usize, h: usize| {
            let data = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w) as u8, 0]).collect();
            square(Pixels { data, width: w, height: h, alpha: false, icc: None })
        };
        for (w, h, side, first) in [(20, 10, 10, [5, 0, 0]), (10, 26, 10, [0, 2, 0]), (7, 7, 7, [0, 0, 0])] {
            let p = of(w, h);
            assert_eq!((p.width, p.height, p.data.len()), (side, side, side * side * 3), "{w}x{h}");
            assert_eq!(p.data[..3], first, "{w}x{h}");
        }
    }

    /// Those of others too, but none that moves, is cut off or says another size than it has.
    #[test]
    fn a_small_picture_is_made_of_any_still_webp() {
        let d = tempfile::tempdir().unwrap();
        let clear: Vec<u8> = (0..300 * 200).flat_map(|i| [200, 100, 50, if i % 300 < 150 { 0 } else { 255 }]).collect();
        let clear = Pixels { data: clear, width: 300, height: 200, alpha: true, icc: None };
        let whole = lossy(&clear).unwrap();
        let small = |b: &[u8]| {
            let (from, to) = (d.path().join("from"), d.path().join("to"));
            let _ = std::fs::remove_file(&to);
            std::fs::write(&from, b).unwrap();
            small_work(&from, &to, 160, None, 1 << 20).map(|()| pixels(&std::fs::read(&to).unwrap()))
        };
        let p = small(&whole).unwrap();
        assert_eq!((p.width, p.height, p.alpha), (160, 160, true));
        assert!(p.data[3] == 0 && p.data[159 * 4 + 3] == 255, "what is transparent stays so");
        assert_eq!(small(&lossless(&clear).unwrap()).unwrap().width, 160);
        let little = lossy(&Pixels { data: vec![9; 40 * 30 * 3], width: 40, height: 30, alpha: false, icc: None }).unwrap();
        assert_eq!(small(&little).unwrap().width, 30, "never larger than it is");
        let mut moves = whole.clone();
        moves.extend(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
        let len = (moves.len() - 8) as u32;
        moves[4..8].copy_from_slice(&len.to_le_bytes());
        assert!(small(&moves).is_err() && small(&whole[..whole.len() / 2]).is_err() && small(b"GIF89a").is_err());
    }

    /// The webp of a JPEG that is small for what it shows would be bigger: the JPEG stays,
    /// but not what the camera wrote into it.
    #[test]
    fn a_jpeg_that_stays_loses_the_place_too() {
        let icc = drawn::profile(b"RGB ");
        let mut kept = 0;
        for turned in 1..=8 {
            let b = drawn::jpeg_steps(
                &drawn::noise(96, 64),
                96,
                64,
                &[drawn::app1(turned, true), drawn::xmp(), drawn::app2(&icc), (0xFE, b"a word".to_vec())],
                false,
                60.0,
            );
            let b = [&b[..], b"and more behind it"].concat();
            let j = bare(&b, Some(turned)).unwrap();
            let (old, new) = (jpeg(&b).unwrap().unwrap(), jpeg(&j).unwrap().unwrap());
            assert!(old.data == new.data && new.icc.as_deref() == Some(&icc[..]));
            let beside = beside(Format::Jpeg, &j);
            assert_eq!((beside.place, beside.exif.turned.unwrap_or(1)), (Place::No, turned));
            for gone in [&b"GPS"[..], b"CAM", b"http", b"a word", b"behind"] {
                assert!(!has(&j, gone), "{gone:?}");
            }
            let (m, c) = make(&b, true).unwrap();
            assert!(m.converted && !m.kept_metadata && m.ext == if c.as_ref() == Some(&j) { "jpg" } else { "webp" }, "{m:?}");
            kept += usize::from(m.ext == "jpg");
            // and once more it is the same file
            assert!(m.ext == "webp" || make(&j, true).unwrap().0.sha256 == m.sha256);
        }
        assert_eq!(kept, 8, "the webp got smaller");
    }

    /// The head of a JPEG may have a small picture, and that one may show what was cut away.
    #[test]
    fn a_jpeg_that_stays_loses_the_small_picture_in_its_head() {
        let head = [&b"JFIF\0\x01\x02\x01\0\x48\0\x48"[..], &[4, 5], &b"tiny".repeat(15)].concat();
        let made = |head: &[u8]| drawn::jpeg_steps(&drawn::noise(96, 64), 96, 64, &[(0xE0, head.to_vec())], false, 60.0);
        let (b, plain) = (made(&head), made(&[&head[..12], &[0, 0]].concat()));
        let j = bare(&b, None).unwrap();
        assert!(!has(&j, b"tiny") && j == plain, "the head says that there is no small picture");
        assert_eq!(jpeg(&j).unwrap().unwrap().data, jpeg(&b).unwrap().unwrap().data);
        // one that is cut off says nothing
        let short = bare(&made(b"JFIF\0\x01\x02"), None).unwrap();
        assert!(!has(&short, b"JFIF") && jpeg(&short).unwrap().is_some());
        let (m, c) = make(&b, true).unwrap();
        assert!(m.converted && !has(&c.unwrap(), b"tiny"), "{m:?}");
    }

    #[test]
    fn what_says_where_it_was_does_not_get_into_git() {
        assert!(make(&drawn::heic(), false).is_ok_and(|(m, _)| m.ext == "heic" && m.kept_metadata));
        assert!(make(&drawn::heic(), true).unwrap_err().contains("may say where"));
        let own = webp(&drawn::jpeg(64, 64, &[]));
        let with = |name: &[u8], data: &[u8]| {
            let mut w = own.clone();
            w.extend(name);
            w.extend((data.len() as u32).to_le_bytes());
            w.extend(data);
            w.resize(w.len().next_multiple_of(2), 0);
            let len = w.len() as u32 - 8;
            w[4..8].copy_from_slice(&len.to_le_bytes());
            w
        };
        // one whose parts do not go on to the end may hide it
        let placed = with(b"EXIF", &drawn::exif(1, true));
        let uneven = [&own[..], b"JUNK\x03\0\0\0abc", &placed[own.len()..]].concat();
        let moves = drawn::png(&drawn::colours(8, 8), 8, 8, true, false, None);
        for broken in [&placed[..placed.len() - 1], &uneven, &[&own[..], b"x"].concat(), &[&moves[..], b"more"].concat()] {
            assert!(make(broken, true).unwrap_err().contains("where it was taken"));
            assert!(make(broken, false).is_ok());
        }
        for (b, says) in [
            (with(b"EXIF", &drawn::exif(1, true)), Some("says where")),
            (with(b"XMP ", b"<exif:GPSLatitude>"), Some("says where")),
            // in words
            (with(b"XMP ", b"<photoshop:City>Springfield</photoshop:City>"), Some("says where")),
            (with(b"XMP ", b"<x Iptc4xmpCore:Location=\"By the river\"/>"), Some("says where")),
            (with(b"XMP ", b"<photoshop:City></photoshop:City><x photoshop:State=\"\" photoshop:CityOf=\"x\"/><Iptc4xmpCore:Location/>"), None),
            (with(b"EXIF", b"something else"), Some("may say where")),
            (with(b"EXIF", &drawn::exif(1, false)), None),
        ] {
            let e = make(&b, true).err();
            assert_eq!(e.is_some(), says.is_some(), "{e:?}");
            assert!(says.is_none_or(|s| e.unwrap().contains(s)));
            assert!(make(&b, false).is_ok());
        }
    }

    #[test]
    fn a_big_picture_gets_more_time() {
        assert_eq!([0, 12_000_000, 48_000_000, MOST_PIXELS].map(|n| limit_of(n).as_secs()), [60, 60, 120, 270]);
        assert_eq!(limit_of(usize::MAX), LONGEST);
        let dir = tempfile::tempdir().unwrap();
        let of = |b: &[u8]| {
            let p = dir.path().join("a");
            std::fs::write(&p, b).unwrap();
            (size(b), limit(&p).as_secs())
        };
        let mut b = drawn::jpeg(16, 24, &[drawn::app1(1, true)]);
        assert_eq!(of(&b), (Some((16, 24)), 60));
        // only the head says it
        let at = b.windows(2).position(|m| m == [0xFF, 0xC0]).unwrap();
        b[at + 5..at + 9].copy_from_slice(&[6000u16.to_be_bytes(), 8000u16.to_be_bytes()].concat());
        assert_eq!(of(&b), (Some((8000, 6000)), 120));
        assert_eq!(of(&drawn::png(&drawn::noise(20, 10), 20, 10, false, false, None)), (Some((20, 10)), 60));
        assert_eq!(of(b"no picture"), (None, 60));
    }

    #[test]
    fn a_picture_that_is_too_big_is_not_decoded() {
        // only the head is changed: it would take long to find out later
        for (w, h) in [(20_000u16, 10u16), (12_000, 12_000)] {
            let mut b = drawn::jpeg(16, 16, &[]);
            let at = b.windows(2).position(|m| m == [0xFF, 0xC0]).unwrap();
            b[at + 5..at + 7].copy_from_slice(&h.to_be_bytes());
            b[at + 7..at + 9].copy_from_slice(&w.to_be_bytes());
            assert!(make(&b, false).unwrap_err().contains("million pixels"), "{w}x{h}");
        }
        let mut b = drawn::png(&drawn::colours(8, 8), 8, 8, false, false, None);
        b[16..20].copy_from_slice(&50_000u32.to_be_bytes());
        assert!(make(&b, false).is_err());
    }

    #[test]
    fn small_and_odd_sizes() {
        for (w, h) in [(1, 1), (2, 3), (17, 5), (5, 401)] {
            let p = drawn::png(&drawn::colours(w, h), w, h, false, false, None);
            let (m, _) = make(&p, true).unwrap_or_else(|e| panic!("{w}x{h}: {e}"));
            assert!(m.bytes > 0);
        }
    }

    #[test]
    fn one_wrong_line_is_seen() {
        let p = |w: usize, h: usize| Pixels { data: [200, 220, 240].repeat(w * h), width: w, height: h, alpha: false, icc: None };
        for line in ["top", "bottom", "left", "right"] {
            let (w, h) = (320, 200);
            let mut bad = p(w, h);
            for i in 0..w * h {
                let (x, y) = (i % w, i / w);
                let hit = match line {
                    "top" => y == 0,
                    "bottom" => y == h - 1,
                    "left" => x == 0,
                    _ => x == w - 1,
                };
                if hit {
                    bad.data[i * 3..i * 3 + 3].fill(0);
                }
            }
            assert!(!same(&lossless(&bad).unwrap(), &p(w, h)), "{line}");
        }
        assert!(same(&lossless(&p(33, 7)).unwrap(), &p(33, 7)));
        // lines of one pixel are fine
        let data = (0..64 * 64).flat_map(|i| [[250u8, 250, 250], [10, 10, 10]][i / 64 % 2]).collect();
        let lines = Pixels { data, width: 64, height: 64, alpha: false, icc: None };
        assert!(same(&lossy(&lines).unwrap(), &lines));
    }

    /// `image-webp` alone leaves the last line of an odd side black.
    #[test]
    fn the_edges_are_those_of_the_picture() {
        for (w, h) in [(33, 47), (15, 16), (16, 15), (1, 1), (161, 31)] {
            let data = [200, 220, 240].repeat(w * h);
            for alpha in [false, true] {
                let data = if alpha { data.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 77]).collect() } else { data.clone() };
                let p = Pixels { data, width: w, height: h, alpha, icc: None };
                let made = back(&lossy(&p).unwrap()).unwrap();
                assert_eq!((made.width, made.height, made.alpha), (w, h, alpha));
                for (i, c) in made.data.chunks(made.step()).enumerate() {
                    assert!(near([c[0], c[1], c[2]], [200, 220, 240]) && c.get(3).is_none_or(|a| *a == 77), "{w}x{h} at {},{}: {c:?}", i % w, i / w);
                }
                assert_eq!(back(&lossless(&p).unwrap()).unwrap().data, p.data);
            }
        }
        // the longest side there is
        let p = Pixels { data: vec![128; MOST_SIDE * 3 * 3], width: MOST_SIDE, height: 3, alpha: false, icc: None };
        assert!(same(&lossy(&p).unwrap(), &p) && same(&lossless(&p).unwrap(), &p));
    }

    #[test]
    fn plain_colours_lose_nothing_and_a_photo_is_not_kept_whole() {
        let px: Vec<[u8; 3]> = drawn::noise(200, 150).iter().map(|c| if c[0] < 128 { [20, 30, 40] } else { [250; 3] }).collect();
        // (with a place, so that it is made even where it is no smaller)
        let w = webp(&drawn::png(&px, 200, 150, false, true, None));
        assert_eq!(names(&w), ["VP8L"]);
        assert_eq!(back(&w).unwrap().data, px.concat());
        assert_eq!(names(&webp(&drawn::jpeg(160, 120, &[]))), ["VP8 "]);
        assert_eq!(names(&webp(&drawn::png(&drawn::noise(100, 100), 100, 100, false, false, None))), ["VP8 "]);
    }

    #[test]
    fn what_is_transparent_stays_so() {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, 64, 64);
        e.set_color(png::ColorType::Rgba);
        let px: Vec<u8> = drawn::noise(64, 64).iter().enumerate().flat_map(|(i, c)| [c[0], c[1], c[2], if i % 64 < 32 { 0 } else { 255 }]).collect();
        let mut e = e.write_header().unwrap();
        e.write_image_data(&px).unwrap();
        e.finish().unwrap();
        let w = webp(&out);
        assert!(names(&w).contains(&"ALPH".to_string()), "{:?}", names(&w));
        let p = pixels(&w);
        assert!(p.data[3] == 0 && p.data[63 * 4 + 3] == 255);
    }
}
