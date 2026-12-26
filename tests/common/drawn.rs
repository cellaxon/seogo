//! Pictures that the tests draw: a plain JPEG (baseline, codes of one length), PNG,
//! and the parts that cameras put beside the picture.
#![allow(dead_code)]

/// Colours that change slowly, with another corner each.
pub fn colours(w: usize, h: usize) -> Vec<[u8; 3]> {
    let at = |v: usize, of: usize| (v * 220 / of.max(1)) as u8;
    (0..w * h).map(|i| (i % w, i / w)).map(|(x, y)| [20 + at(x, w), 20 + at(y, h), if x * 2 < w && y * 2 < h { 230 } else { 40 }]).collect()
}

/// Pixels without any order: hard to make small.
pub fn noise(w: usize, h: usize) -> Vec<[u8; 3]> {
    let mut n = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        n as u8
    };
    (0..w * h).map(|_| [next(), next(), next()]).collect()
}

fn part(marker: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, marker];
    out.extend(((data.len() + 2) as u16).to_be_bytes());
    out.extend(data);
    out
}

/// `parts`: marker and content of what comes before the picture. `four`: CMYK.
pub fn jpeg_with(px: &[[u8; 3]], w: usize, h: usize, parts: &[(u8, Vec<u8>)], four: bool) -> Vec<u8> {
    jpeg_steps(px, w, h, parts, four, 3.0)
}

/// The same. `step`: how coarse; the higher, the smaller the file.
pub fn jpeg_steps(px: &[[u8; 3]], w: usize, h: usize, parts: &[(u8, Vec<u8>)], four: bool, step: f32) -> Vec<u8> {
    let zigzag: Vec<usize> = {
        let mut v: Vec<usize> = (0..64).collect();
        v.sort_by_key(|i| (i / 8 + i % 8, if (i / 8 + i % 8) % 2 == 0 { i % 8 } else { i / 8 }));
        v
    };
    let mut out = vec![0xFF, 0xD8];
    parts.iter().for_each(|(m, d)| out.extend(part(*m, d)));
    out.extend(part(0xDB, &[&[0u8][..], &[step as u8; 64]].concat()));
    let n = if four { 4u8 } else { 3 };
    let mut head = vec![8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, n];
    (1..=n).for_each(|c| head.extend([c, 0x11, 0]));
    out.extend(part(0xC0, &head));
    // every code has the same length: 4 bits for the 12 of DC, 8 for those of AC
    let ac: Vec<u8> = (0..16u8).flat_map(|run| (1..=10u8).map(move |size| run << 4 | size)).chain([0x00, 0xF0]).collect();
    let table = |class: u8, len: usize, all: &[u8]| {
        let mut d = vec![class];
        d.extend((1..=16).map(|l| if l == len { all.len() as u8 } else { 0 }));
        d.extend(all);
        part(0xC4, &d)
    };
    out.extend(table(0x00, 4, &(0..12).collect::<Vec<u8>>()));
    out.extend(table(0x10, 8, &ac));
    let mut scan = vec![n];
    (1..=n).for_each(|c| scan.extend([c, 0]));
    scan.extend([0, 63, 0]);
    out.extend(part(0xDA, &scan));
    let (mut bits, mut have) = (0u32, 0);
    let mut put = |out: &mut Vec<u8>, value: u32, len: u32| {
        for i in (0..len).rev() {
            bits = bits << 1 | (value >> i & 1);
            have += 1;
            if have == 8 {
                out.push(bits as u8);
                if bits as u8 == 0xFF {
                    out.push(0);
                }
                (bits, have) = (0, 0);
            }
        }
    };
    let size = |v: i32| 32 - v.unsigned_abs().leading_zeros();
    let amount = |v: i32| if v < 0 { (v - 1) as u32 } else { v as u32 };
    let cos: Vec<f32> = (0..64).map(|i| ((2 * (i / 8) + 1) as f32 * (i % 8) as f32 * std::f32::consts::PI / 16.0).cos()).collect();
    let mut last = [0i32; 4];
    for by in 0..h.div_ceil(8) {
        for bx in 0..w.div_ceil(8) {
            for c in 0..usize::from(n) {
                let at = |i: usize| {
                    let [r, g, b] = px[(by * 8 + i / 8).min(h - 1) * w + (bx * 8 + i % 8).min(w - 1)].map(f32::from);
                    let v = match (four, c) {
                        (true, 3) => 200.0,
                        (true, _) => [r, g, b][c],
                        (_, 0) => 0.299 * r + 0.587 * g + 0.114 * b,
                        (_, 1) => 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b,
                        _ => 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b,
                    };
                    v - 128.0
                };
                let block: Vec<f32> = (0..64).map(at).collect();
                let of = |v: usize, u: usize| {
                    let s: f32 = (0..64).map(|i| block[i] * cos[i / 8 * 8 + v] * cos[i % 8 * 8 + u]).sum();
                    let k = |x: usize| if x == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                    (s * k(u) * k(v) / 4.0 / step).round() as i32
                };
                let q: Vec<i32> = zigzag.iter().map(|i| of(i / 8, i % 8)).collect();
                let diff = q[0] - std::mem::replace(&mut last[c], q[0]);
                put(&mut out, size(diff), 4);
                put(&mut out, amount(diff), size(diff));

                let mut todo: Vec<(u8, i32)> = Vec::new();
                let mut run = 0u8;
                for v in &q[1..] {
                    if *v == 0 {
                        run += 1;
                    } else {
                        todo.push((run, *v));
                        run = 0;
                    }
                }

                for (mut run, v) in todo {
                    while run > 15 {
                        put(&mut out, ac.iter().position(|a| *a == 0xF0).unwrap() as u32, 8);
                        run -= 16;
                    }
                    put(&mut out, ac.iter().position(|a| *a == run << 4 | size(v) as u8).unwrap() as u32, 8);
                    put(&mut out, amount(v), size(v));
                }
                if run > 0 {
                    put(&mut out, ac.iter().position(|a| *a == 0).unwrap() as u32, 8);
                }
            }
        }
    }
    put(&mut out, 0x7F, 7);
    out.extend([0xFF, 0xD9]);
    out
}

pub fn jpeg(w: usize, h: usize, parts: &[(u8, Vec<u8>)]) -> Vec<u8> {
    jpeg_with(&colours(w, h), w, h, parts, false)
}

/// EXIF of a camera: how it was held, its name, and where it was.
pub fn exif(turned: u16, place: bool) -> Vec<u8> {
    let entry = |tag: u16, ty: u16, n: u32, v: [u8; 4]| [&tag.to_le_bytes()[..], &ty.to_le_bytes(), &n.to_le_bytes(), &v].concat();
    let mut all = vec![entry(0x010F, 2, 4, *b"CAM\0"), entry(0x0112, 3, 1, [turned as u8, 0, 0, 0])];
    let end = 8 + 2 + 12 * if place { 3 } else { 2 } + 4;
    if place {
        all.push(entry(0x8825, 4, 1, (end as u32).to_le_bytes()));
    }
    let mut out = b"II\x2a\0\x08\0\0\0".to_vec();
    out.extend((all.len() as u16).to_le_bytes());
    out.extend(all.concat());
    out.extend([0; 4]);
    if place {
        // north
        out.extend(1u16.to_le_bytes());
        out.extend(entry(1, 2, 2, *b"N\0\0\0"));
        out.extend([0; 4]);
    }
    out
}

/// The same as a part of a JPEG.
pub fn app1(turned: u16, place: bool) -> (u8, Vec<u8>) {
    (0xE1, [&b"Exif\0\0"[..], &exif(turned, place)].concat())
}

/// XMP that says where it was.
pub fn xmp() -> (u8, Vec<u8>) {
    (0xE1, b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta exif:GPSLatitude=\"1,2N\"/>".to_vec())
}

/// Something with the head of a colour profile.
pub fn profile(space: &[u8; 4]) -> Vec<u8> {
    let mut p = vec![7u8; 301];
    p[..4].copy_from_slice(&301u32.to_be_bytes());
    p[12..16].copy_from_slice(b"mntr");
    p[16..20].copy_from_slice(space);
    p[36..40].copy_from_slice(b"acsp");
    p
}

/// The same as a part of a JPEG.
pub fn app2(profile: &[u8]) -> (u8, Vec<u8>) {
    (0xE2, [b"ICC_PROFILE\0\x01\x01", profile].concat())
}

/// `moves`: two pictures. `place`: EXIF with where it was taken.
pub fn png(px: &[[u8; 3]], w: usize, h: usize, moves: bool, place: bool, icc: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut info = png::Info::with_size(w as u32, h as u32);
    info.color_type = png::ColorType::Rgb;
    info.icc_profile = icc.map(Into::into);
    info.exif_metadata = place.then(|| exif(1, true).into());
    let mut e = png::Encoder::with_info(&mut out, info).unwrap();
    if moves {
        e.set_animated(2, 0).unwrap();
    }
    let mut e = e.write_header().unwrap();
    for _ in 0..if moves { 2 } else { 1 } {
        e.write_image_data(&px.concat()).unwrap();
    }
    e.finish().unwrap();
    out
}

/// The first bytes of a photo as phones make them; the rest is nothing.
pub fn heic() -> Vec<u8> {
    let mut b = vec![0, 0, 0, 24];
    b.extend(b"ftypheic\0\0\0\0mif1heic");
    b.extend([9; 500]);
    b
}

pub fn gif() -> Vec<u8> {
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;".to_vec()
}
