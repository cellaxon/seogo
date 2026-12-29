//! Changes in a JSON file that belongs to somebody else: only the characters of what is put in or
//! taken out change. Everything else stays as it was written, also its order, its spaces and its
//! line ends, which a program that reads the file and writes it again would not keep.
//!
//! The text is parsed by `serde_json` first; what follows here only finds places in valid JSON.

use serde_json::Value;
use std::ops::Range;

/// A place of a value, and the name it has when it is in an object.
#[derive(Debug, Clone)]
struct Item {
    /// The name as it is in the text, in its quotation marks.
    name: Option<String>,
    /// With the name.
    all: Range<usize>,
    value: Range<usize>,
}

/// One step into a value.
#[derive(Debug, Clone, Copy)]
pub enum Step<'a> {
    Key(&'a str),
    At(usize),
}

fn space(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// The end of the string that begins at `i`.
fn string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    (i + 1).min(b.len())
}

/// The end of the value that begins at `i`.
fn value(b: &[u8], mut i: usize) -> usize {
    match b.get(i) {
        Some(b'"') => string(b, i),
        Some(b'{' | b'[') => {
            let mut depth = 0;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = string(b, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            i
        }
        _ => {
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b',' | b'}' | b']') {
                i += 1;
            }
            i
        }
    }
}

/// What is in the object or the list that begins at `at`, and the place of its closing bracket.
fn items(text: &str, at: usize) -> (Vec<Item>, usize) {
    let b = text.as_bytes();
    let named = b[at] == b'{';
    let mut out = Vec::new();
    let mut i = space(b, at + 1);
    while i < b.len() && !matches!(b[i], b'}' | b']') {
        let start = i;
        let mut name = None;
        if named {
            i = string(b, i);
            name = Some(text[start..i].to_string());
            // over the colon
            i = space(b, space(b, i) + 1);
        }
        let end = value(b, i);
        out.push(Item { name, all: start..end, value: i..end });
        i = space(b, end);
        if b.get(i) == Some(&b',') {
            i = space(b, i + 1);
        }
    }
    (out, i)
}

fn is(name: &Option<String>, key: &str) -> bool {
    name.as_deref().and_then(|n| serde_json::from_str::<String>(n).ok()).as_deref() == Some(key)
}

/// The place of a value. None: it is not there. An error: a name is there twice, and programs do not
/// agree which one counts.
fn find(text: &str, path: &[Step]) -> Result<Option<Item>, String> {
    let start = space(text.as_bytes(), 0);
    let mut here = Item { name: None, all: start..text.trim_end().len(), value: start..text.trim_end().len() };
    for step in path {
        let open = text.as_bytes()[here.value.start];
        let all = if matches!(open, b'{' | b'[') { items(text, here.value.start).0 } else { Vec::new() };
        let mut of: Vec<Item> = match step {
            Step::Key(k) if open == b'{' => all.into_iter().filter(|x| is(&x.name, k)).collect(),
            Step::At(n) if open == b'[' => all.into_iter().skip(*n).take(1).collect(),
            _ => Vec::new(),
        };
        if of.len() > 1 {
            return Err(format!("{:?} is there twice", step));
        }
        match of.pop() {
            Some(x) => here = x,
            None => return Ok(None),
        }
    }
    Ok(Some(here))
}

/// How the file breaks a line and how far it moves in, by its first member.
fn style(text: &str) -> (&'static str, String) {
    let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let at = space(text.as_bytes(), 0);
    let first = items(text, at).0.into_iter().next();
    let before = first.map(|x| &text[at + 1..x.all.start]).and_then(|s| s.rsplit_once('\n')).map(|(_, s)| s.to_string());
    (line, before.filter(|s| !s.is_empty()).unwrap_or_else(|| "  ".into()))
}

/// Put `new` at the end of the object or list at `path` (which has to be there), under `name` in an object.
pub fn put(text: &str, path: &[Step], name: Option<&str>, new: &Value) -> Result<String, String> {
    let at = find(text, path)?.ok_or("there is no such place")?;
    let open = at.value.start;
    if text.as_bytes()[open] != if name.is_some() { b'{' } else { b'[' } {
        return Err("it is not a list or an object as expected".into());
    }
    let (line, step) = style(text);
    let deep = |n: usize| step.repeat(n);
    let within = path.len() + 1;
    let mut body = Vec::new();
    let form = serde_json::ser::PrettyFormatter::with_indent(step.as_bytes());
    serde::Serialize::serialize(new, &mut serde_json::Serializer::with_formatter(&mut body, form)).map_err(|e| e.to_string())?;
    let body = String::from_utf8(body).map_err(|e| e.to_string())?.replace('\n', &format!("{line}{}", deep(within)));
    let body = name.map(|n| format!("{}: ", Value::from(n))).unwrap_or_default() + &body;
    let mut out = text.to_string();
    match items(text, open).0.last() {
        Some(last) => out.insert_str(last.all.end, &format!(",{line}{}{body}", deep(within))),
        None => out.insert_str(open + 1, &format!("{line}{}{body}{line}{}", deep(within), deep(within - 1))),
    }
    Ok(out)
}

/// Take the value at `path` out of the object or list it is in.
pub fn take(text: &str, path: &[Step]) -> Result<String, String> {
    let (last, outer) = path.split_last().ok_or("no place")?;
    let around = find(text, outer)?.ok_or("there is no such place")?;
    let it = find(text, path)?.ok_or("there is no such place")?;
    let (all, close) = items(text, around.value.start);
    let k = match last {
        Step::At(n) => *n,
        Step::Key(k) => all.iter().position(|x| is(&x.name, k)).ok_or("there is no such place")?,
    };
    let gone = match (k.checked_sub(1).map(|p| &all[p]), all.get(k + 1)) {
        (Some(before), _) => before.all.end..it.all.end,
        (None, Some(after)) => it.all.start..after.all.start,
        (None, None) => around.value.start + 1..close,
    };
    let mut out = text.to_string();
    out.replace_range(gone, "");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::Step::{At, Key};
    use super::*;
    use serde_json::json;

    #[test]
    fn what_was_put_in_can_be_taken_out_again_to_the_letter() {
        let new = json!({"hooks": [{"type": "command", "command": "a \"b\" {[,"}]});
        for text in [
            "{}",
            "{}\n",
            "{\"a\":1}",
            "{\n  \"a\": \"}]\\\"\",\n  \"b\": [1, 2 ,3],\n  \"c\": {\"hooks\": 1}\n}\n",
            "{\r\n\t\"z\": null,\r\n\t\"a\": { \"b\":[ ] }\r\n}\r\n",
            "  { \"\\u0061\" : -1.5e3 , \"b\":true}  ",
        ] {
            let one = put(text, &[], Some("own"), &json!({})).unwrap();
            let two = put(&one, &[Key("own")], Some("list"), &json!([])).unwrap();
            let three = put(&two, &[Key("own"), Key("list")], None, &new).unwrap();
            let four = put(&three, &[Key("own"), Key("list")], None, &json!(7)).unwrap();
            let v: Value = serde_json::from_str(&four).unwrap_or_else(|e| panic!("{e}: {four}"));
            assert_eq!(v["own"], json!({"list": [new, 7]}), "{four}");
            assert!(!four.replace("\r\n", "").contains('\n') || !text.contains("\r\n"), "{four:?}");
            let three_again = take(&four, &[Key("own"), Key("list"), At(1)]).unwrap();
            assert_eq!(three_again, three);
            let first = take(&four, &[Key("own"), Key("list"), At(0)]).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&first).unwrap()["own"]["list"], json!([7]));
            assert_eq!(take(&three, &[Key("own")]).unwrap(), text);
        }
        let first = take("{ \"a\": 1,\n  \"b\": 2 }", &[Key("a")]).unwrap();
        assert_eq!(first, "{ \"b\": 2 }");
    }

    #[test]
    fn a_place_that_is_not_certain_is_an_error() {
        assert!(put("{\"a\":{},\"\\u0061\":{}}", &[Key("a")], Some("x"), &json!(1)).unwrap_err().contains("twice"));
        for text in ["{\"a\": 1}", "{\"a\": []}", "{}"] {
            assert!(put(text, &[Key("a")], Some("x"), &json!(1)).is_err(), "{text}");
        }
    }
}
