//! An SVG becomes pixels here, for the webp that is registered and shown; the SVG itself is
//! only kept beside that as its source ([`crate::parts::SOURCE`]).
//!
//! An SVG is a program of somebody else. It is read by a list of what may be in it, and whatever
//! is not on the list is refused, with what it is and where it stands: no script, no style, no
//! text, no picture in it, nothing from outside and nothing that moves. The library would load
//! nothing either ([`nothing_from_outside`]). It runs in the process of [`crate::convert`].

use resvg::usvg::{self, roxmltree};
use roxmltree::{Document, Node};
use std::collections::HashSet;

/// Largest file.
pub(crate) const MOST_BYTES: usize = 64 << 10;

/// Most elements, and how deep they lie in each other, the outermost one included.
const MOST_ELEMENTS: usize = 500;
const DEEPEST: usize = 16;

/// The longer side of what is drawn, in pixels.
pub(crate) const SIDE: u32 = 1024;

/// How much longer one side may be than the other.
const LONGEST: f32 = 8.0;

/// Most parts of any kind that are read (elements, texts, comments).
const MOST_NODES: u32 = 4_000;

/// Longest text of the file in a refusal.
const MOST_SAID: usize = 60;

const ELEMENTS: &[&str] =
    &["svg", "g", "path", "circle", "ellipse", "rect", "line", "polyline", "polygon", "defs", "linearGradient", "radialGradient", "stop", "clipPath"];

const ATTRIBUTES: &[&str] = &[
    "id",
    // the whole picture
    "version",
    "viewBox",
    "width",
    "height",
    "preserveAspectRatio",
    // shapes
    "d",
    "points",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "transform",
    // how they look
    "color",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "display",
    "visibility",
    "paint-order",
    "clip-path",
    "clip-rule",
    // gradients and clips
    "clipPathUnits",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "fx",
    "fy",
    "fr",
    "offset",
    "stop-color",
    "stop-opacity",
];

/// Where `url(#...)` may stand, and what it may name there.
const LINKS: &[(&str, &[&str])] =
    &[("fill", &["linearGradient", "radialGradient"]), ("stroke", &["linearGradient", "radialGradient"]), ("clip-path", &["clipPath"])];

const SVG: &str = "http://www.w3.org/2000/svg";

/// Whether a file means to be an SVG, by what is in it and not by its name.
pub(crate) fn is(b: &[u8]) -> bool {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b).trim_ascii_start();
    b.starts_with(b"<") && b[..b.len().min(MOST_BYTES)].windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg"))
}

/// What was drawn: 4 bytes for each pixel, the colours not multiplied with the last one.
pub(crate) struct Drawn {
    pub data: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// A piece of the file as a refusal names it: short, and in one line.
fn said(s: &str) -> String {
    let all: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if all.chars().count() > MOST_SAID { format!("{}...", all.chars().take(MOST_SAID).collect::<String>()) } else { all }
}

fn at(doc: &Document, byte: usize) -> String {
    let p = doc.text_pos_at(byte);
    format!("line {}, column {}", p.row, p.col)
}

/// An `url(#name)` in a value: the name. `Err`: an address that is none of this file.
fn link(value: &str) -> Result<Option<&str>, ()> {
    let low = value.to_ascii_lowercase();
    if low.contains("://") || low.contains("data:") || low.contains("javascript:") || value.contains('\\') {
        return Err(());
    }
    // (`burlywood` is a colour)
    let is = |s: &str| s.match_indices("url").map(|(i, _)| i).find(|i| s[i + 3..].trim_start().starts_with('('));
    let Some(from) = is(&low) else { return Ok(None) };
    let rest = value[from + 3..].strip_prefix('(').ok_or(())?;
    let (name, behind) = rest.split_once(')').ok_or(())?;
    let name = name.trim().trim_matches(['"', '\'']).strip_prefix('#').ok_or(())?;
    // (one address, and behind it at most a colour)
    if from != 0 || name.is_empty() || is(&behind.to_ascii_lowercase()).is_some() { Err(()) } else { Ok(Some(name)) }
}

/// Look at everything in it. `Err`: what is not allowed, and where.
fn look(doc: &Document) -> Result<(), String> {
    let wrong = |n: Node, what: String| format!("{}: {what}", at(doc, n.range().start));
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err(wrong(root, format!("the outermost element is <{}> and not <svg>", said(root.tag_name().name()))));
    }
    if !root.has_attribute("viewBox") && !(root.has_attribute("width") && root.has_attribute("height")) {
        return Err(wrong(root, "<svg> needs a viewBox, e.g. viewBox=\"0 0 512 512\"".into()));
    }
    if let Some(b) = root.attribute("viewBox") {
        let all: Vec<f32> = b.split([' ', ',', '\t', '\n']).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(f32::NAN)).collect();
        if all.len() != 4 || all.iter().any(|v| !v.is_finite()) || all[2] <= 0.0 || all[3] <= 0.0 {
            return Err(wrong(root, format!("viewBox=\"{}\" has to be four numbers: left, top, width and height", said(b))));
        }
    }
    let ids: HashSet<(&str, &str)> = doc.descendants().filter_map(|n| Some((n.attribute("id")?, n.tag_name().name()))).collect();
    let mut seen = HashSet::new();
    let mut count = 0;
    // (the walk has no end of its own: it goes down one step at a time, and no deeper than allowed)
    let mut open = vec![(root, 1)];
    while let Some((n, depth)) = open.pop() {
        let name = n.tag_name().name();
        count += 1;
        if count > MOST_ELEMENTS {
            return Err(wrong(n, format!("more than {MOST_ELEMENTS} elements")));
        }
        if depth > DEEPEST {
            return Err(wrong(n, format!("elements lie more than {DEEPEST} deep in each other")));
        }
        if n.tag_name().namespace() != Some(SVG) {
            return Err(wrong(n, format!("<{}> is no element of SVG; the outermost one needs xmlns=\"{SVG}\"", said(name))));
        }
        if !ELEMENTS.contains(&name) {
            return Err(wrong(n, format!("<{}> is not allowed. What may be in it: {}", said(name), ELEMENTS.join(", "))));
        }
        if name == "svg" && depth > 1 {
            return Err(wrong(n, "<svg> is only allowed as the outermost element".into()));
        }
        for a in n.attributes() {
            let (key, value) = (a.name(), a.value());
            let here = |what: String| wrong(n, format!("{}=\"{}\" of <{name}> {what}", said(key), said(value)));
            if a.namespace().is_some() || !ATTRIBUTES.contains(&key) {
                let more = if key == "style" { ": write each of them as an attribute, e.g. fill=\"#c33\"" } else { "" };
                return Err(here(format!("is not allowed{more}")));
            }
            // (each one in another needs the memory of a whole picture, or is made again and again)
            if key == "clip-path" && n.ancestors().any(|a| a.tag_name().name() == "clipPath") {
                return Err(here("is not allowed: what is in a clipPath may not have one itself".into()));
            }
            if key == "id" && !seen.insert(value) {
                return Err(here("is there twice".into()));
            }
            match link(value) {
                Err(()) => return Err(here("is an address; only url(#name) of something in this file is allowed".into())),
                Ok(None) => {}
                Ok(Some(to)) => {
                    let Some((_, kinds)) = LINKS.iter().find(|(k, _)| *k == key) else { return Err(here("may not point to anything".into())) };
                    if !kinds.iter().any(|k| ids.contains(&(to, k))) {
                        return Err(here(format!("points to a {} that is not there", kinds.join(" or "))));
                    }
                }
            }
        }
        let children: Vec<Node> = n.children().collect();
        for c in &children {
            if c.is_pi() || (c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty())) {
                let what = if c.is_pi() { "a processing instruction".to_string() } else { format!("text ({:?})", said(c.text().unwrap_or_default().trim())) };
                return Err(wrong(*c, format!("{what} in <{name}> is not allowed")));
            }
        }
        // the first one is looked at next, so that what is named is the first wrong thing of the file
        open.extend(children.into_iter().rev().filter(Node::is_element).map(|c| (c, depth + 1)));
    }
    match doc.root().children().find(Node::is_pi) {
        Some(pi) => Err(wrong(pi, "a processing instruction is not allowed".into())),
        None => Ok(()),
    }
}

/// Should the list above ever miss something: no file and no address is opened, and no picture
/// inside the file is read. (Without their features the library has no fonts and no decoders either.)
fn nothing_from_outside() -> usvg::Resolvers<'static> {
    let image_href = usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _, _| None), resolve_string: Box::new(|_, _, _| None) };
    usvg::Resolvers { image_href }
}

/// Whether a file of this size may be one. `Err`: what a refusal says.
pub(crate) fn small_enough(bytes: u64) -> Result<(), String> {
    let most = MOST_BYTES as u64;
    if bytes > most { Err(format!("the SVG is not taken: it has {bytes} bytes, and at most {most} ({} KB) are allowed", most >> 10)) } else { Ok(()) }
}

/// Draw it, its longer side with [`SIDE`] pixels.
pub(crate) fn draw(b: &[u8]) -> Result<Drawn, String> {
    let no = |why: String| format!("the SVG is not taken: {why}");
    small_enough(b.len() as u64)?;
    let text =
        std::str::from_utf8(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).map_err(|e| no(format!("it is no UTF-8 text from byte {} on", e.valid_up_to())))?;
    let options = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: MOST_NODES, ..Default::default() };
    let doc = Document::parse_with_options(text, options).map_err(|e| {
        no(match e {
            roxmltree::Error::DtdDetected => "a DOCTYPE is not allowed; leave that line out".into(),
            roxmltree::Error::NodesLimitReached => format!("more than {MOST_ELEMENTS} elements"),
            e => format!("it is broken: {e}"),
        })
    })?;
    look(&doc).map_err(no)?;
    let options = usvg::Options { max_depth: DEEPEST as u32 * 4, ..Default::default() };
    let tree = usvg::Tree::from_xmltree(&doc, &options, &nothing_from_outside()).map_err(|e| no(format!("it cannot be drawn: {e}")))?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if w.max(h) > w.min(h) * LONGEST {
        return Err(no(format!("it is {w} wide and {h} high; the longer side may be {LONGEST} times the shorter one")));
    }
    let scale = SIDE as f32 / w.max(h);
    let side = |v: f32| ((v * scale).round() as u32).clamp(1, SIDE);
    let (width, height) = (side(w), side(h));
    let mut map = resvg::tiny_skia::Pixmap::new(width, height).ok_or_else(|| no("it has no size".into()))?;
    let to = resvg::tiny_skia::Transform::from_scale(width as f32 / w, height as f32 / h);
    resvg::render(&tree, to, &mut map.as_mut());
    let data: Vec<u8> = map.pixels().iter().map(|p| p.demultiply()).flat_map(|c| [c.red(), c.green(), c.blue(), c.alpha()]).collect();
    if data.as_chunks::<4>().0.iter().all(|c| c[3] == 0) {
        return Err(no("nothing can be seen in it".into()));
    }
    Ok(Drawn { data, width: width as usize, height: height as usize })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(inside: &str) -> String {
        format!("<svg xmlns=\"{SVG}\" viewBox=\"0 0 64 64\">\n<rect width=\"64\" height=\"64\" fill=\"#fff\"/>\n{inside}\n</svg>")
    }

    fn refused(text: &str) -> String {
        draw(text.as_bytes()).err().unwrap_or_else(|| panic!("taken: {text}"))
    }

    fn pixel(d: &Drawn, x: usize, y: usize) -> [u8; 4] {
        let i = (y * d.width + x) * 4;
        d.data[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn what_may_be_in_it_is_drawn() {
        let d = draw(
            svg("<defs><linearGradient id=\"a\" x1=\"0\" x2=\"1\"><stop offset=\"0\" stop-color=\"#f00\"/><stop offset=\"1\" stop-color=\"#00f\"/></linearGradient>\
                 <radialGradient id=\"b\" cx=\".5\" cy=\".5\" r=\".5\"><stop offset=\"0\" stop-color=\"#0f0\"/></radialGradient>\
                 <clipPath id=\"c\"><circle cx=\"32\" cy=\"32\" r=\"8\"/></clipPath></defs>\
                 <!-- a remark --><g id=\"eyes\" transform=\"translate(0 0)\"><path d=\"M0 0H64V16H0Z\" fill=\"url(#a)\"/></g>\
                 <rect width=\"64\" height=\"64\" clip-path=\"url('#c')\" fill=\"#123456\"/><ellipse cx=\"4\" cy=\"60\" rx=\"3\" ry=\"3\" fill=\"url(#b)\"/>\
                 <line x1=\"0\" y1=\"50\" x2=\"64\" y2=\"50\" stroke=\"currentColor\" color=\"#0a0\" stroke-width=\"4\"/>\
                 <polyline points=\"0,0 1,1\"/><polygon points=\"0,0 1,1 0,1\"/>")
            .as_bytes(),
        )
        .unwrap();
        assert_eq!((d.width, d.height), (1024, 1024));
        assert_eq!(pixel(&d, 512, 512), [0x12, 0x34, 0x56, 255]);
        assert_eq!(pixel(&d, 512, 800), [0, 0xaa, 0, 255]);
        assert_eq!(pixel(&d, 512, 700), [255, 255, 255, 255]);
        let (left, right) = (pixel(&d, 5, 100), pixel(&d, 1018, 100));
        assert!(left[0] > 240 && left[2] < 15 && right[2] > 240 && right[0] < 15, "{left:?} {right:?}");
    }

    /// `url` is an address only where it is one.
    #[test]
    fn a_word_with_url_in_it_is_a_word() {
        let d = draw(svg("<g id=\"curly-hair\"><rect id=\"curl\" width=\"64\" height=\"64\" fill=\"burlywood\"/></g>").as_bytes()).unwrap();
        assert_eq!(pixel(&d, 512, 512), [0xde, 0xb8, 0x87, 255]);
    }

    #[test]
    fn the_longer_side_has_all_pixels() {
        let of = |head: &str| draw(format!("<svg xmlns=\"{SVG}\" {head}><circle cx=\"1\" cy=\"1\" r=\"1\"/></svg>").as_bytes()).map(|d| (d.width, d.height));
        assert_eq!(of("viewBox=\"0 0 30 40\"").unwrap(), (768, 1024));
        assert_eq!(of("width=\"4000\" height=\"2000\"").unwrap(), (1024, 512));
        assert_eq!(of("width=\"100%\" height=\"100%\" viewBox=\"0 0 8 1\"").unwrap(), (1024, 128));
        assert!(of("viewBox=\"0 0 90 10\"").unwrap_err().contains("8 times"));
        assert!(of("").unwrap_err().contains("needs a viewBox"));
        assert!(of("viewBox=\"0 0 0 10\"").is_err() && of("viewBox=\"0 0 nan 10\"").is_err());
    }

    #[test]
    fn every_forbidden_thing_is_named_with_its_place() {
        for (inside, what) in [
            ("<script>alert(1)</script>", "<script> is not allowed"),
            ("<style>g{fill:red}</style>", "<style> is not allowed"),
            ("<image href=\"a.png\"/>", "<image> is not allowed"),
            ("<use href=\"#a\"/>", "<use> is not allowed"),
            ("<foreignObject/>", "<foreignObject> is not allowed"),
            ("<text>hi</text>", "<text> is not allowed"),
            ("<filter id=\"f\"/>", "<filter> is not allowed"),
            ("<mask id=\"f\"/>", "<mask> is not allowed"),
            ("<pattern id=\"f\"/>", "<pattern> is not allowed"),
            ("<animate attributeName=\"x\"/>", "<animate> is not allowed"),
            ("<set attributeName=\"x\"/>", "<set> is not allowed"),
            ("<a/>", "<a> is not allowed"),
            ("<title>hi</title>", "<title> is not allowed"),
            ("<g onclick=\"x()\"/>", "onclick=\"x()\" of <g> is not allowed"),
            ("<g style=\"fill:red\"/>", "write each of them as an attribute"),
            ("<g class=\"a\"/>", "class=\"a\" of <g> is not allowed"),
            ("<g filter=\"url(#a)\"/>", "filter=\"url(#a)\" of <g> is not allowed"),
            ("<linearGradient href=\"#b\"/>", "href=\"#b\" of <linearGradient> is not allowed"),
            ("<g xmlns:xlink=\"http://www.w3.org/1999/xlink\" xlink:href=\"a.svg\"/>", "href=\"a.svg\" of <g> is not allowed"),
            ("<g fill=\"url(http://example.com/a.svg#b)\"/>", "is an address"),
            ("<g fill=\"URL( 'file:///srv/a.svg' )\"/>", "is an address"),
            ("<g fill=\"url(a.svg#b)\"/>", "is an address"),
            ("<g fill=\"url(data:image/png;base64,AAAA)\"/>", "is an address"),
            ("<g fill=\"u\\72l(#a)\"/>", "is an address"),
            ("<g fill=\"red url(#a)\"/>", "is an address"),
            ("<g fill=\"curl url(#a)\"/>", "is an address"),
            ("<g fill=\"url (#a)\"/>", "is an address"),
            ("<g fill=\"url(#a) url(b.svg)\"/>", "is an address"),
            ("<g fill=\"url(#gone)\"/>", "points to a linearGradient or radialGradient that is not there"),
            ("<clipPath id=\"c\"/><g fill=\"url(#c)\"/>", "points to a linearGradient"),
            ("<clipPath id=\"c\"/><g opacity=\"url(#c)\"/>", "may not point to anything"),
            ("<clipPath id=\"a\"/><clipPath id=\"c\" clip-path=\"url(#a)\"/>", "what is in a clipPath may not have one itself"),
            ("<clipPath id=\"a\"/><clipPath id=\"c\"><g><path clip-path=\"url(#a)\"/></g></clipPath>", "what is in a clipPath may not have one itself"),
            ("<g id=\"a\"/><g id=\"a\"/>", "is there twice"),
            ("<svg viewBox=\"0 0 1 1\"/>", "only allowed as the outermost"),
            ("<g xmlns=\"http://www.w3.org/1999/xhtml\"/>", "is no element of SVG"),
            ("<g>words</g>", "text (\"words\") in <g> is not allowed"),
            ("<g><![CDATA[words]]></g>", "text (\"words\") in <g> is not allowed"),
            ("<?php x?>", "a processing instruction"),
        ] {
            let e = refused(&svg(inside));
            assert!(e.contains(what) && e.contains("line 3, column "), "{inside}: {e}");
        }
        // what stands before the picture
        let plain = svg("");
        assert!(refused(&format!("<!DOCTYPE svg>{plain}")).contains("DOCTYPE"));
        assert!(refused(&format!("<!DOCTYPE svg [<!ENTITY a \"b\">]>{plain}")).contains("DOCTYPE"));
        assert!(refused(&format!("<?xml-stylesheet href=\"a.css\"?>{plain}")).contains("line 1, column 1: a processing instruction"));
        assert!(draw(format!("\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- a -->\n{plain}").as_bytes()).is_ok());
        // what is named is short, and has no line of its own
        let e = refused(&svg(&format!("<g data-x=\"{}&#10;error: x\"/>", "y".repeat(300))));
        assert!(e.len() < 300 && !e.contains('\n'), "{e}");
    }

    #[test]
    fn a_broken_one_says_where() {
        for (text, what) in [
            (&svg("<g>")[..], "it is broken"),
            (&svg("")[..80], "it is broken"),
            ("<svg", "it is broken"),
            ("", "it is broken"),
            ("<html><svg/></html>", "the outermost element is <html>"),
            ("<svg viewBox=\"0 0 1 1\"/>", "needs xmlns"),
            (&svg("<g fill=\"&bomb;\"/>")[..], "it is broken"),
        ] {
            let e = refused(text);
            assert!(e.contains(what), "{text}: {e}");
        }
        assert!(draw(b"<svg \xff").err().unwrap().contains("no UTF-8 text from byte 5"));
        assert!(refused(&format!("<svg xmlns=\"{SVG}\" viewBox=\"0 0 1 1\"><g/></svg>")).contains("nothing can be seen"));
    }

    #[test]
    fn the_limits_are_the_last_that_is_taken() {
        // one <svg>, one <rect>
        assert!(draw(svg(&"<g/>".repeat(MOST_ELEMENTS - 2)).as_bytes()).is_ok());
        assert!(refused(&svg(&"<g/>".repeat(MOST_ELEMENTS - 1))).contains("more than 500 elements"));
        assert!(refused(&svg(&"<g/>".repeat(9_000))).contains("more than 500 elements"));
        let deep = |n: usize| svg(&format!("{}{}", "<g>".repeat(n), "</g>".repeat(n)));
        assert!(draw(deep(DEEPEST - 1).as_bytes()).is_ok());
        assert!(refused(&deep(DEEPEST)).contains("more than 16 deep"));
        assert!(refused(&deep(8_000)).contains("more than 500 elements"));
        let long = |n: usize| svg(&format!("<!--{}-->", "x".repeat(n - svg("<!---->").len())));
        assert!(long(MOST_BYTES).len() == MOST_BYTES && draw(long(MOST_BYTES).as_bytes()).is_ok());
        assert!(refused(&long(MOST_BYTES + 1)).contains("65537 bytes, and at most 65536"));
    }

    /// What points to itself has no end in a program that follows it.
    #[test]
    fn the_same_svg_gives_the_same_pixels() {
        let text = svg("<path d=\"M3 60C9 1 50 2 61 59Z\" fill=\"#a97c55\" stroke=\"#333\" stroke-width=\"1.3\" opacity=\".7\"/>");
        assert_eq!(draw(text.as_bytes()).unwrap().data, draw(text.as_bytes()).unwrap().data);
    }

    #[test]
    fn an_svg_is_known_by_what_is_in_it() {
        for yes in ["<svg/>", "\u{feff} \n<?xml version=\"1.0\"?><!-- x --><svg>", "<SVG>", "<!DOCTYPE svg><svg>"] {
            assert!(is(yes.as_bytes()), "{yes}");
        }
        for no in ["", "svg", "a text about <svg>", "<html></html>", "\u{89}PNG <svg"] {
            assert!(!is(no.as_bytes()), "{no}");
        }
    }
}
