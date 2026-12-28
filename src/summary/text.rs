//! The summary as Markdown, in the language that was asked for. The sentences
//! are in `locales/<language>.toml`: a new language is a new file there and a line
//! in [`LANGUAGES`].

use crate::util::{self, value_str};
use serde_json::Value;
use std::collections::BTreeMap;

/// (code, sentences). The first one is used when nothing is asked for.
const LANGUAGES: &[(&str, &str)] = &[("en", include_str!("../../locales/en.toml")), ("ko", include_str!("../../locales/ko.toml"))];

/// Most files named in one line, and rooms and left out files with a line each.
const MAX_NAMES: usize = 5;
const MAX_LINES: usize = 30;
/// Longest name or error shown (characters).
const MAX_CHARS: usize = 300;

/// The codes `--lang` takes.
pub fn languages() -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|(code, _)| *code)
}

/// The language for what a person set (`--lang`, `SEOGO_LANG`): `ko`, or a locale
/// such as `ko_KR.UTF-8`. English for one there is no file for.
pub fn language(asked: Option<&str>) -> &'static str {
    let code = asked.unwrap_or_default().split(['_', '-', '.']).next().unwrap_or_default().to_lowercase();
    languages().find(|l| *l == code).unwrap_or(LANGUAGES[0].0)
}

struct Text {
    sentences: BTreeMap<String, String>,
    utc_offset_hours: i64,
}

fn sentences(language: &str) -> BTreeMap<String, String> {
    let file = LANGUAGES.iter().find(|(code, _)| *code == language).unwrap_or(&LANGUAGES[0]).1;
    let table: Value = toml::from_str(file).unwrap_or_default();
    let mut out = BTreeMap::new();
    for (name, v) in table.as_object().into_iter().flatten() {
        match v {
            Value::Object(o) => out.extend(o.iter().map(|(k, v)| (format!("{name}.{k}"), value_str(v)))),
            v => drop(out.insert(name.clone(), value_str(v))),
        }
    }
    out
}

/// One sentence of the files, for another part of seogo.
pub(crate) fn sentence(asked: Option<&str>, name: &str, values: &[(&str, String)]) -> String {
    Text { sentences: sentences(language(asked)), utc_offset_hours: 0 }.say(name, values)
}

/// The same, when there is such a sentence. It has no places to fill.
pub(crate) fn sentence_of(asked: Option<&str>, name: &str) -> Option<String> {
    sentences(language(asked)).remove(name)
}

/// A name, a path or an error as code, in one line.
pub(crate) fn cited(s: &str) -> String {
    code(s)
}

/// A name or an error in one line, without what would change the Markdown around it.
fn plain(s: &str) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).collect();
    match one.char_indices().nth(MAX_CHARS) {
        Some((i, _)) => format!("{}...", &one[..i]),
        None => one,
    }
}

fn code(s: &str) -> String {
    format!("`{}`", plain(s).replace('`', "'"))
}

fn cell(s: &str) -> String {
    plain(s).replace('\\', "\\\\").replace('|', "\\|").replace('`', "'")
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

impl Text {
    fn say(&self, name: &str, values: &[(&str, String)]) -> String {
        let Some(s) = self.sentences.get(name) else { return name.into() };
        util::render_template(s, |k| values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()))
    }

    fn n(&self, name: &str, n: u64) -> String {
        self.say(name, &[("n", n.to_string())])
    }

    /// The word for a code; the code itself when there is none.
    fn word(&self, table: &str, code: &str) -> String {
        self.sentences.get(&format!("{table}.{code}")).cloned().unwrap_or_else(|| cell(code))
    }

    /// `YYYY-MM-DD HH:MM` by the clock of the workspace.
    fn day_time(&self, t: &Value) -> String {
        let Some(secs) = t.as_str().and_then(util::rfc3339_secs) else { return "?".into() };
        util::rfc3339((secs + self.utc_offset_hours * 3600) * 1000)[..16].replace('T', " ")
    }

    /// The same without the year.
    fn time(&self, t: &Value) -> String {
        self.day_time(t).get(5..).unwrap_or("?").to_string()
    }

    fn names(&self, names: Vec<String>) -> String {
        let more = names.len().saturating_sub(MAX_NAMES);
        let shown = names.into_iter().take(MAX_NAMES).collect::<Vec<_>>().join(", ");
        if more > 0 { self.say("more", &[("list", shown), ("n", more.to_string())]) } else { shown }
    }

    /// A name or an error as code, or that it is left out.
    fn cite(&self, v: &Value) -> String {
        match value_str(v) {
            s if s == crate::private::LEFT_OUT => self.say("private_detail", &[]),
            s => code(&s),
        }
    }

    /// Which parts are not known, each once.
    fn not_known(&self, unknown: &[Value]) -> String {
        let mut parts: Vec<String> = Vec::new();
        for u in unknown {
            let part = self.word("source", &value_str(&u["what"]));
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        parts.join(", ")
    }

    /// Why one part is not known: seogo's own reasons in this language, an error as it is.
    fn why_unknown(&self, u: &Value) -> String {
        let name = format!("unknown.{}", value_str(&u["why"]));
        if self.sentences.contains_key(&name) {
            self.say(&name, &[("time", self.time(&u["time"])), ("n", number(&u["count"]).to_string())])
        } else {
            self.cite(&u["detail"])
        }
    }

    fn look_at(&self, a: &Value) -> String {
        let what = value_str(&a["code"]);
        let time = || ("time", self.time(&a["time"]));
        match what.as_str() {
            "skipped_suspect" => {
                let paths = list(&a["paths"]).iter().map(|p| self.cite(p)).collect();
                self.say(&format!("suspect_{}", value_str(&a["suspect"])), &[("paths", self.names(paths))])
            }
            "commit_failed" | "sync_failed" | "commit_unfinished" | "sync_unfinished" | "commit_running" | "sync_running" => {
                let mut s = self.say(&what, &[time(), ("detail", self.cite(&a["detail"]))]);
                if number(&a["count"]) > 1 {
                    s += " ";
                    s += &self.say("times", &[("n", number(&a["count"]).to_string()), ("last", self.time(&a["last"]))]);
                }
                let since = match &a["worked_later"] {
                    // it may still work
                    Value::Null if what.ends_with("_running") => return s,
                    Value::Null if a["push"] == true => self.say("no_push_since", &[]),
                    Value::Null => self.say("not_since", &[]),
                    t => self.say("worked_later", &[("time", self.time(t))]),
                };
                s + " " + &since
            }
            "check_errors" | "check_warnings" => {
                let (first, private) = (list(&a["first"]), number(&a["private"]));
                let mut names = first.iter().map(|p| self.cite(p)).collect::<Vec<_>>().join(", ");
                let more = number(&a["count"]).saturating_sub(first.len() as u64 + private);
                if more > 0 {
                    names = self.say("more", &[("list", names), ("n", more.to_string())]);
                }
                let what = if first.is_empty() { format!("{what}_count") } else { what };
                let s = self.say(&what, &[("n", number(&a["count"]).to_string()), ("list", names)]);
                if private > 0 { format!("{s} {}", self.n("check_private", private)) } else { s }
            }
            "mirror_failed" | "receive_refused" => self.say(&what, &[time(), ("detail", self.cite(&a["detail"]))]),
            "memory_tidy" => self.say(&what, &["expired", "duplicates"].map(|k| (k, number(&a[k]).to_string()))),
            "chats_old_name" => self.say(&what, &[("n", number(&a["count"]).to_string()), ("commands", value_str(&a["detail"]))]),
            _ => self.say(&what, &[time(), ("n", number(&a["count"]).to_string())]),
        }
    }

    fn rooms(&self, rooms: &[Value], out: &mut Vec<String>) {
        out.push(format!("\n| {} | {} | {} |\n|---|---:|---|", self.say("room", &[]), self.say("count", &[]), self.say("what", &[])));
        for r in rooms.iter().take(MAX_LINES) {
            let mut tools: Vec<(&String, u64)> = r["tools"].as_object().into_iter().flatten().map(|(t, n)| (t, number(n))).collect();
            tools.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            let what = tools.into_iter().map(|(t, n)| format!("{} {n}", self.word("tool", t))).collect::<Vec<_>>().join(", ");
            let room = match value_str(&r["room"]) {
                n if n.trim().is_empty() => self.say("no_room", &[]),
                n => cell(&n),
            };
            out.push(format!("| {room} | {} | {what} |", number(&r["count"])));
        }
        if let Some(rest) = rooms.get(MAX_LINES..).filter(|r| !r.is_empty()) {
            let n: u64 = rest.iter().map(|r| number(&r["count"])).sum();
            out.push(format!("| {} | {n} | |", self.n("more_rooms", rest.len() as u64)));
        }
        out.push(String::new());
    }

    fn pages(&self, pages: &Value, out: &mut Vec<String>) {
        let all = |key: &str, f: &dyn Fn(&Value) -> String| list(&pages[key]).iter().map(f).collect::<Vec<String>>();
        let path = |v: &Value| code(&value_str(v));
        let lines = [
            ("new", all("created", &path)),
            ("changed", all("changed", &|p| format!("{} ({})", path(&p["path"]), number(&p["writes"])))),
            ("moved", all("moved", &|p| format!("{} \u{2192} {}", path(&p["from"]), path(&p["to"])))),
            ("archived", all("archived", &path)),
        ];
        if lines.iter().all(|(_, l)| l.is_empty()) {
            return;
        }
        let head = self.say("pages", &[("new", lines[0].1.len().to_string()), ("changed", lines[1].1.len().to_string())]);
        out.push(format!("- **{head}**"));
        for (name, l) in lines.into_iter().filter(|(_, l)| !l.is_empty()) {
            out.push(format!("  - {}", self.say(name, &[("list", self.names(l))])));
        }
    }

    /// What came from other PCs.
    fn received(&self, r: &Value, out: &mut Vec<String>) {
        if r.is_null() {
            return;
        }
        let n = |k: &str| number(&r[k]).to_string();
        out.push(format!("- {}", self.say("received", &[("commits", n("commits")), ("n", n("files"))])));
        let first = list(&r["first"]);
        if !first.is_empty() {
            let mut names = first.iter().take(MAX_NAMES).map(|p| self.cite(p)).collect::<Vec<_>>().join(", ");
            let more = number(&r["files"]).saturating_sub(first.len().min(MAX_NAMES) as u64);
            if more > 0 {
                names = self.say("more", &[("list", names), ("n", more.to_string())]);
            }
            out.push(format!("  - {names}. {}", self.say("received_open", &[])));
        }
        let left = list(&r["left"]);
        if !left.is_empty() {
            out.push(format!("  - {}", self.say("received_left", &[("list", self.names(left.iter().map(|p| self.cite(p)).collect()))])));
        }
        if r["restart"] == true {
            out.push(format!("  - {}", self.say("received_restart", &[])));
        }
    }

    fn git(&self, v: &Value, out: &mut Vec<String>) {
        if v["repository"] == false {
            out.push(format!("- {}", self.say("no_repository", &[])));
            return;
        }
        let waits = number(&v["waiting"]["writes"]);
        if waits > 0 && v["waiting"]["late"] == false {
            out.push(format!("- {}", self.n("waits", waits)));
        }
        let commits = list(&v["commits"]);
        if !commits.is_empty() {
            let times = commits.iter().rev().take(MAX_NAMES).rev().map(|c| self.time(&c["time"])).collect::<Vec<_>>().join(", ");
            let dots = if commits.len() > MAX_NAMES { "..., " } else { "" };
            out.push(format!("- {} ({dots}{times})", self.n("commits", commits.len() as u64)));
        }
        let u = &v["uncommitted"];
        if u.is_object() {
            let n = |k: &'static str| (k, number(&u[k]).to_string());
            out.push(format!("- {}", self.say(if number(&u["files"]) == 0 { "all_committed" } else { "uncommitted" }, &[n("files"), n("writes")])));
        }
        let p = &v["push"];
        if p["why"] == "no_remote" {
            out.push(format!("- {}", self.say("no_remote", &[])));
        } else if p["upstream"].is_string() {
            let last = if p["last"].is_null() { self.say("no_push", &[]) } else { self.say("last_push", &[("time", self.time(&p["last"]))]) };
            out.push(format!("- {}, {last}", self.n("unpushed", number(&p["outgoing"]))));
        }
        let left = list(&v["skipped"]);
        if !left.is_empty() {
            out.push(format!("- **{}: {}**", self.say("left_out", &[]), left.len()));
        }
        for f in left.iter().take(MAX_LINES) {
            let why = match value_str(&f["why"]) {
                w if w == "other" => plain(&value_str(&f["text"])),
                w => self.word("why", &w),
            };
            let since = if f["now"] == true { String::new() } else { format!(" ({})", self.say("again", &[])) };
            out.push(format!("  - {} {}: {why}{since}", self.time(&f["first"]), self.cite(&f["path"])));
        }
        if left.len() > MAX_LINES {
            out.push(format!("  - {}", self.n("more_files", (left.len() - MAX_LINES) as u64)));
        }
    }

    /// Whether the folder was checked; an older report says nothing of it.
    fn check(&self, v: &Value, out: &mut Vec<String>) {
        let c = &v["check"];
        let name = match (c["state"].as_str(), c["why"].as_str()) {
            (Some("now"), _) => "checked_now",
            (Some("last"), _) => "checked_last",
            (Some(_), Some("no_server")) => "not_checked_no_server",
            (Some(_), Some("refused")) => "not_checked_refused",
            (Some(_), _) => "not_checked_no_answer",
            (None, _) => return,
        };
        let values = [("errors", number(&c["errors"]).to_string()), ("warnings", number(&c["warnings"]).to_string()), ("time", self.day_time(&c["time"]))];
        out.push(format!("- {}", self.say(name, &values)));
    }

    fn calls(&self, v: &Value, out: &mut Vec<String>) {
        match v["calls"]["why"].as_str() {
            Some("off") => out.push(format!("- {}", self.say("calls_off", &[]))),
            Some("not_logged") => out.push(format!("- {}", self.say("calls_not_logged", &[]))),
            _ => {}
        }
        if let Some(failed) = v["failures"].as_array() {
            // by the kind of error; the tools are in the JSON
            let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
            for f in failed {
                *kinds.entry(value_str(&f["code"])).or_default() += number(&f["count"]);
            }
            let list = kinds.iter().map(|(code, n)| format!("{} {n}", self.word("code", code))).collect::<Vec<_>>().join(", ");
            let n: u64 = kinds.values().sum();
            out.push(format!("- {}", self.say(if n == 0 { "no_failed_writes" } else { "failed_writes" }, &[("n", n.to_string()), ("list", list)])));
        }
        let slow = &v["slow"];
        if number(&slow["writes"]) > 0 {
            let seconds = (number(&slow["max_ms"]) + 500) / 1000;
            let values = [("n", number(&slow["writes"])), ("of", number(&slow["of"])), ("seconds", seconds)].map(|(k, n)| (k, n.to_string()));
            out.push(format!("- {}", self.say("slow", &values)));
        }
    }
}

/// A summary ([`super::collect`]) as Markdown.
pub fn markdown(v: &Value, language: &str) -> String {
    let t = Text { sentences: sentences(language), utc_offset_hours: v["utc_offset_hours"].as_i64().unwrap_or(0) };
    let (from, to) = (t.day_time(&v["from"]), t.day_time(&v["to"]));
    let secs = |k: &str| v[k].as_str().and_then(util::rfc3339_secs).unwrap_or(0);
    let one_day = from.ends_with("00:00") && secs("to") - secs("from") == 86_400;
    let title = if one_day { t.say("title_day", &[("day", from[..10].into())]) } else { t.say("title", &[("from", from), ("to", to)]) };
    let offset = format!("{:+}", t.utc_offset_hours);
    let mut out = vec![format!("**{title}**\n"), format!("{}\n", t.say("zone", &[("offset", offset)]))];

    // many read only this: "nothing" is said only when everything is known
    let (attention, unknown) = (list(&v["attention"]), list(&v["unknown"]));
    let not_known = [("list", t.not_known(unknown))];
    if attention.is_empty() {
        out.push(format!("**{}**\n", if unknown.is_empty() { t.say("nothing", &[]) } else { t.say("nothing_known", &not_known) }));
    } else {
        out.push(format!("**{}**\n", t.n("attention", attention.len() as u64)));
        if !unknown.is_empty() {
            out.push(format!("{}\n", t.say("maybe_more", &not_known)));
        }
        out.extend(attention.iter().map(|a| format!("- {}", t.look_at(a))));
        out.push(String::new());
    }

    if v["writes"].is_object() {
        out.push(format!("**{}**", t.n("writes", number(&v["writes"]["total"]))));
    }
    let rooms = list(&v["writes"]["rooms"]);
    if rooms.is_empty() {
        out.push(String::new())
    } else {
        t.rooms(rooms, &mut out)
    }
    t.pages(&v["pages"], &mut out);
    let m = &v["memory"];
    if number(&m["owners"]) > 0 {
        let values = ["owners", "added", "updated", "archived"].map(|k| (k, number(&m[k]).to_string()));
        let apart = if m["in_rooms"] == false { format!(" {}", t.say("memory_apart", &[])) } else { String::new() };
        out.push(format!("- {}{apart}", t.say("memory", &values)));
    }
    t.received(&v["received"], &mut out);
    t.git(v, &mut out);
    t.calls(v, &mut out);
    t.check(v, &mut out);
    if !unknown.is_empty() {
        out.push(format!("- **{}**", t.say("not_known", &[])));
        out.extend(unknown.iter().map(|u| format!("  - {}: {}", t.word("source", &value_str(&u["what"])), t.why_unknown(u))));
    }
    if number(&v["fixable"]) > 0 {
        out.push(format!("\n{}", t.n("fixable", number(&v["fixable"]))));
    }
    out.join("\n") + "\n"
}

/// What somebody should look at ([`super::to_look_at`]) as Markdown.
pub fn to_look_at(v: &Value, language: &str) -> String {
    let t = Text { sentences: sentences(language), utc_offset_hours: v["utc_offset_hours"].as_i64().unwrap_or(0) };
    let (attention, unknown) = (list(&v["attention"]), list(&v["unknown"]));
    if v["needs_look"] == false {
        return t.say("look.nothing", &[]) + "\n";
    }
    let secs = |k: &str| v[k].as_str().and_then(util::rfc3339_secs).unwrap_or(0);
    // (the end is a moment after now)
    let week = (secs("to") - secs("from") + 3600) / 86_400 == 7;
    let mut out = Vec::new();
    match number(&v["count"]) {
        0 => out.push(t.say("nothing_known", &[("list", t.not_known(unknown))])),
        n => out.push(t.n(if week { "look.week" } else { "look.some" }, n)),
    }
    out.extend(attention.iter().map(|a| {
        let ask = t.sentences.get(&format!("look.ask_{}", value_str(&a["code"])));
        format!("- {}{}", t.look_at(a), ask.map(|s| format!(" {s}")).unwrap_or_default())
    }));
    out.extend(unknown.iter().map(|u| format!("- {} ({}): {}", t.say("not_known", &[]), t.word("source", &value_str(&u["what"])), t.why_unknown(u))));
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_language_has_the_same_sentences_with_the_same_places() {
        let places = |s: &str| {
            let found = std::cell::RefCell::new(BTreeSet::new());
            util::render_template(s, |k| {
                found.borrow_mut().insert(k.to_string());
                None
            });
            found.into_inner()
        };
        let of = |l: &str| sentences(l).into_iter().map(|(k, s)| (k, places(&s))).collect::<BTreeMap<_, _>>();
        let first = of(LANGUAGES[0].0);
        assert!(first.len() > 50, "{}", first.len());
        for l in languages() {
            assert_eq!(of(l), first, "{l}");
        }
    }

    #[test]
    fn a_locale_names_a_language() {
        for (asked, want) in [(None, "en"), (Some("ko"), "ko"), (Some("ko_KR.UTF-8"), "ko"), (Some("KO-kr"), "ko"), (Some("fr"), "en"), (Some(""), "en")] {
            assert_eq!(language(asked), want, "{asked:?}");
        }
    }

    #[test]
    fn a_name_cannot_break_the_text_around_it() {
        assert_eq!(cell("a|b\n| c `d`"), "a\\|b \\| c 'd'");
        assert_eq!(code("x`\ny"), "`x' y`");
        assert!(plain(&"\u{e9}".repeat(MAX_CHARS + 1)).ends_with("\u{e9}..."));
    }
}
