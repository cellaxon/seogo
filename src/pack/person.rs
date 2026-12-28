//! A pack with a person at the terminal: what is open is asked one by one, everything is shown, and
//! one yes takes it in.

use super::place::Choice;
use crate::approval::printable;
use crate::setup_text::pack as words;
use serde_json::Value;

/// Asks a question; None when nobody answers any more.
pub type Ask<'a> = &'a mut dyn FnMut(&str) -> Option<String>;

/// Calls the command with these choices and this code.
pub type Call<'a> = &'a mut dyn FnMut(&Choice, Option<&str>) -> Result<Value, String>;

/// `call` is a call of the command with these choices and this code. None: nothing was done, and
/// that was said.
pub fn with(lang: &str, choice: &mut Choice, ask: Ask, say: &mut dyn FnMut(&str), call: Call) -> Result<Option<Value>, String> {
    loop {
        let mut v = call(choice, None)?;
        let needs = v["needs"].take();
        if let Some(needs) = needs.as_array().filter(|n| !n.is_empty()) {
            for n in needs {
                if !settle(lang, n, choice, ask) {
                    return Ok(None);
                }
            }
            continue;
        }
        let code = v["confirm"].as_str().map(str::to_string);
        if let Some(o) = v.as_object_mut() {
            for k in ["needs", "confirm", "confirmation_required", "dry_run"] {
                o.shift_remove(k);
            }
        }
        say(&printable(&serde_json::to_string_pretty(&v).unwrap_or_default()));
        let Some(code) = code else { return Ok(None) };
        say(&format!("\n{}", words(lang, "text", &[("file", printable(v["whole_text"].as_str().unwrap_or_default()))])));
        if !matches!(ask(&format!("{} [y/N] ", words(lang, "take", &[]))).as_deref().map(str::trim), Some("y" | "Y" | "yes")) {
            say(&words(lang, "nothing", &[]));
            return Ok(None);
        }
        return call(choice, Some(&code)).map(Some);
    }
}

/// Calls `seogo pack export` with these values and this code.
pub type Out<'a> = &'a mut dyn FnMut(&[String], Option<&str>) -> Result<Value, String>;

/// The same for a pack that is made here. None: nothing was made, and that was said.
pub fn out(lang: &str, ask: Ask, say: &mut dyn FnMut(&str), call: Out) -> Result<Option<Value>, String> {
    let mut set: Vec<String> = Vec::new();
    loop {
        let mut v = call(&set, None)?;
        let needs = v["needs"].take();
        if let Some(needs) = needs.as_array().filter(|n| !n.is_empty()) {
            for n in needs {
                let text = |k: &str| printable(n[k].as_str().unwrap_or_default());
                let question = text("ask").split(": --set ").next().unwrap_or_default().to_string();
                let values = n["values"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
                let question = if values.is_empty() { question } else { format!("{question} ({values})") };
                let made = text("set").ends_with(".made");
                let answer = loop {
                    match ask(&format!("{question}? ")) {
                        None => return Ok(None),
                        Some(a) if a.trim().is_empty() || made && !super::manifest::MADE.contains(&a.trim()) => {}
                        Some(a) => break a.trim().to_string(),
                    }
                };
                set.push(format!("{}={answer}", text("set")));
            }
            continue;
        }
        let code = v["confirm"].as_str().map(str::to_string);
        if let Some(o) = v.as_object_mut() {
            for k in ["needs", "confirm", "confirmation_required", "dry_run"] {
                o.shift_remove(k);
            }
        }
        say(&printable(&serde_json::to_string_pretty(&v).unwrap_or_default()));
        let Some(code) = code else { return Ok(None) };
        say(&format!("\n{}", words(lang, "text", &[("file", printable(v["whole_text"].as_str().unwrap_or_default()))])));
        if !matches!(ask(&format!("{} [y/N] ", words(lang, "give", &[]))).as_deref().map(str::trim), Some("y" | "Y" | "yes")) {
            say(&words(lang, "not_made", &[]));
            return Ok(None);
        }
        return call(&set, Some(&code)).map(Some);
    }
}

/// The same for a backup, whose questions each have a few answers: `call` gets the answers, by what they
/// are about, and the code. None: nothing was done, and that was said.
pub fn few(lang: &str, ask: Ask, say: &mut dyn FnMut(&str), last: &str, call: Few) -> Result<Option<Value>, String> {
    let mut answers = Answers::new();
    loop {
        let mut v = call(&answers, None)?;
        let need = v["needs"].take();
        let open: Vec<&Value> = need.as_array().into_iter().flatten().filter(|n| !answers.contains_key(n["about"].as_str().unwrap_or_default())).collect();
        for n in &open {
            let values: Vec<&str> = n["values"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let of = |from: &Value| printable(from.as_str().unwrap_or_default());
            let question = match n["about"].as_str() {
                Some("pictures") => words(lang, "pictures", &[("all", of(&v["pictures"]["all"])), ("portraits", of(&v["pictures"]["portraits"]))]),
                Some("hidden_memories") => {
                    let owners = n["owners"].as_array().map(Vec::as_slice).unwrap_or_default();
                    let more = if owners.len() > 10 { ", ..." } else { "" };
                    let names: Vec<String> = owners.iter().take(10).map(|o| of(&o["owner"])).collect();
                    let count: u64 = owners.iter().filter_map(|o| o["count"].as_u64()).sum();
                    words(lang, "hidden", &[("n", count.to_string()), ("owners", names.join(", ") + more)])
                }
                _ => words(lang, "back", &[("name", of(&n["name"]))]),
            };
            let answer = loop {
                match ask(&format!("{question} ({}) ", values.join(", "))) {
                    None => return Ok(None),
                    Some(a) if values.contains(&a.trim()) => break a.trim().to_string(),
                    Some(_) => {}
                }
            };
            answers.insert(n["about"].as_str().unwrap_or_default().into(), answer);
        }
        if !open.is_empty() {
            continue;
        }
        let code = v["confirm"].as_str().map(str::to_string);
        if v["ok"] == true {
            return Ok(Some(v));
        }
        if let Some(o) = v.as_object_mut() {
            for k in ["needs", "confirm", "confirmation_required", "dry_run"] {
                o.shift_remove(k);
            }
        }
        say(&printable(&serde_json::to_string_pretty(&v).unwrap_or_default()));
        let Some(code) = code else { return Ok(None) };
        if !matches!(ask(&format!("{} [y/N] ", words(lang, last, &[]))).as_deref().map(str::trim), Some("y" | "Y" | "yes")) {
            say(&words(lang, if last == "bring" { "nothing" } else { "not_made" }, &[]));
            return Ok(None);
        }
        return call(&answers, Some(&code)).map(Some);
    }
}

/// What a question is about, and the answer.
pub type Answers = std::collections::BTreeMap<String, String>;

/// Calls `seogo backup` or `seogo restore` with these answers and this code.
pub type Few<'a> = &'a mut dyn FnMut(&Answers, Option<&str>) -> Result<Value, String>;

/// Ask one thing until there is an answer.
fn settle(lang: &str, need: &Value, choice: &mut Choice, ask: Ask) -> bool {
    let text = |k: &str| printable(need[k].as_str().unwrap_or_default());
    let about = text("about");
    let world = about == "world" && need["name"].is_null() && need["field"].is_null();
    let question = match (world, need["field"].is_null()) {
        (true, _) => words(lang, "world", &[("n", need["new_facts"].to_string())]),
        (_, true) => words(lang, "taken", &[("who", about.clone()), ("name", text("name")), ("by", text("taken_by"))]),
        _ => words(lang, "field", &[("who", about.clone()), ("field", text("field")), ("value", text("value"))]),
    };
    loop {
        let Some(answer) = ask(&question) else { return false };
        match answer.trim() {
            "" => continue,
            a @ ("add" | "skip") if world => choice.world = Some(a.into()),
            _ if world => continue,
            "-" => choice.without.push(about),
            a => {
                let start = format!("{about}.{}=", need["field"].as_str().unwrap_or("name"));
                choice.set.retain(|s| !s.starts_with(&start));
                choice.set.push(start + a);
            }
        }
        return true;
    }
}
