//! A pack with a person at the terminal: what is open is asked one by one, everything is shown, and
//! one yes takes it in.

use super::place::Choice;
use crate::approval::printable;
use serde_json::Value;

/// Asks a question; None when nobody answers any more.
pub type Ask<'a> = &'a mut dyn FnMut(&str) -> Option<String>;

/// Calls the command with these choices and this code.
pub type Call<'a> = &'a mut dyn FnMut(&Choice, Option<&str>) -> Result<Value, String>;

/// `call` is a call of the command with these choices and this code. None: nothing was done, and
/// that was said.
pub fn with(choice: &mut Choice, ask: Ask, say: &mut dyn FnMut(&str), call: Call) -> Result<Option<Value>, String> {
    loop {
        let mut v = call(choice, None)?;
        let needs = v["needs"].take();
        if let Some(needs) = needs.as_array().filter(|n| !n.is_empty()) {
            for n in needs {
                if !settle(n, choice, ask) {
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
        say(&format!("\nThe whole text of the pack is in {}. Read it before you say yes.", printable(v["whole_text"].as_str().unwrap_or_default())));
        if !matches!(ask("Take all of this in? [y/N] ").as_deref().map(str::trim), Some("y" | "Y" | "yes")) {
            say("Nothing was changed.");
            return Ok(None);
        }
        return call(choice, Some(&code)).map(Some);
    }
}

/// Ask one thing until there is an answer.
fn settle(need: &Value, choice: &mut Choice, ask: Ask) -> bool {
    let text = |k: &str| printable(need[k].as_str().unwrap_or_default());
    let about = text("about");
    let world = about == "world" && need["name"].is_null() && need["field"].is_null();
    let question = match (world, need["field"].is_null()) {
        (true, _) => format!("{}\nadd or skip: ", text("ask")),
        (_, true) => format!("{about}: the name {:?} is taken by {}. Another name (- leaves this one out): ", text("name"), text("taken_by")),
        _ => format!(
            "{about}: everybody in this folder has the field {:?}, and the pack does not say it ({}; - leaves this one out): ",
            text("field"),
            text("value")
        ),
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
