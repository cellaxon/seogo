//! What `seogo setup` would do or did ([`crate::setup::setup_connected`]) in words, for a person at
//! a terminal. The JSON has everything; here the usual steps are one sentence each.

use crate::summary::text::{sentence, sentence_of};
use crate::util::value_str;
use serde_json::Value;

/// Most characters that are shown of the command that has the server start at login.
const MOST_OWN: usize = 220;

fn say(lang: Option<&str>, name: &str, values: &[(&str, String)]) -> String {
    sentence(lang, &format!("setup.{name}"), values).trim().to_string()
}

/// One step that changes something. A step without a sentence that surely fits says what the JSON says.
fn step(a: &Value, lang: Option<&str>) -> String {
    let (step, detail) = (value_str(&a["step"]), value_str(&a["detail"]));
    let does = |start: &str| detail.starts_with(start);
    // (`<client> <target> tools`)
    let whose = |end: &str| step.strip_suffix(end).and_then(|s| s.split_once(' ')).map(|(_, name)| name.to_string());
    let known = match step.as_str() {
        "git files" if does("update the seogo block in ") => {
            Some(("git_files", vec![("files", detail.trim_start_matches("update the seogo block in ").to_string())]))
        }
        "server token" if does("create ") => Some(("server_token", vec![])),
        "autostart" if a["commands"].is_array() => Some(("autostart", vec![])),
        "server" => Some(("server", vec![])),
        "connections" if does("remember ") => Some(("connections", vec![])),
        "panel" if does("no panel") => Some(("no_panel", vec![])),
        "PC name" => Some(match detail.split('"').nth(1) {
            Some(name) => ("pc_named", vec![("name", name.to_string())]),
            None => ("pc_not_named", vec![]),
        }),
        _ if step.ends_with(" weekly") => whose(" weekly").and_then(|name| weekly(a, &detail, name, lang)),
        _ if step.ends_with(" compaction") => {
            let name = whose(" compaction");
            if detail == crate::connect::KEEP_OFF {
                return say(lang, "compact_keep_off", &[("name", name.unwrap_or_default())]);
            }
            let known = [("add two hooks", "compact"), ("bring up to date two hooks", "compact_change"), ("take the two hooks", "compact_off")];
            name.zip(known.iter().find(|(start, _)| does(start)).map(|(_, k)| *k)).map(|(name, k)| (k, vec![("name", name)]))
        }
        _ if step.ends_with(" nightly") => whose(" nightly").and_then(|name| nightly(a, &detail, name)),
        _ if a["sections"].is_array() => Some((if does("create ") { "agents_new" } else { "agents" }, vec![("step", step.clone())])),
        _ if does("create a room token") => step.strip_prefix("room ").map(|name| ("room", vec![("name", name.to_string())])),
        _ if does("register the tools") => whose(" tools").map(|name| ("tools", vec![("name", name)])),
        _ if does("add the section") => a["file"].as_str().and_then(|file| {
            let end = format!(" {}", file.rsplit(['/', '\\']).next().unwrap_or_default());
            whose(&end).map(|name| ("section", vec![("name", name), ("file", file.to_string())]))
        }),
        _ if does("remember the panel ") => step.strip_prefix("panel ").map(|name| ("panel", vec![("name", format!("\"{name}\""))])),
        _ if does("tell ") && a["command"].is_array() => step.rsplit_once(" in ").map(|(_, client)| ("panel_load", vec![("name", client.to_string())])),
        _ => None,
    };
    let text = match known {
        Some((name, values)) => say(lang, name, &values),
        None => format!("{step}: {detail}"),
    };
    match a["file"].as_str() {
        Some(file) if !text.contains(file) => format!("{text} ({file})"),
        _ => text,
    }
}

type Words = (&'static str, Vec<(&'static str, String)>);

/// The weekly look: when and where comes first, then how to stop it and how to choose another time.
fn weekly(a: &Value, detail: &str, name: String, lang: Option<&str>) -> Option<Words> {
    if detail.starts_with("remove the job ") {
        return Some(("weekly_off", vec![("name", name)]));
    }
    let Some((day, time)) = a["at"].as_str().and_then(|at| at.split_once(' ')) else {
        return detail.starts_with("change the job ").then(|| ("weekly_change", vec![("name", name)]));
    };
    Some(("weekly", vec![("name", name), ("day", say(lang, &format!("day_{day}"), &[])), ("time", time.to_string())]))
}

fn nightly(a: &Value, detail: &str, name: String) -> Option<Words> {
    if detail.starts_with("remove the job ") {
        return Some(("nightly_stop", vec![("name", name)]));
    }
    let at = a["at"].as_str()?.to_string();
    Some((if a["push"] == true { "nightly_with_push" } else { "nightly_no_push" }, vec![("name", name), ("at", at)]))
}

/// What only a person can decide. The JSON tells an agent to ask; here it is the person who reads.
fn choice(a: &Value, lang: Option<&str>) -> Option<String> {
    let names = |k: &str, of: &dyn Fn(&Value) -> String| a[k].as_array().map(|l| l.iter().map(of).collect::<Vec<_>>().join(", "));
    let client = a["step"].as_str()?.strip_prefix("connect ")?;
    if let Some(names) = names("rooms", &|r| value_str(&r["label"])) {
        let name = a["detail"].as_str()?.strip_prefix("which room is the main chat of ")?.split_once("? ")?.0;
        return Some(say(lang, "choose_room", &[("name", name.to_string()), ("rooms", names)]));
    }
    let all = crate::connect::adapters();
    let of = all.iter().find(|x| x.client == client)?;
    let target = of_client(lang, &format!("target_{}", of.target), &of.target);
    Some(say(lang, "choose_target", &[("client", of.title.clone()), ("target", target), ("names", names("targets", &value_str)?), ("id", client.to_string())]))
}

/// The commands of a step, one string each.
fn commands(a: &Value, lang: Option<&str>) -> Vec<String> {
    let words = |v: &Value| v.as_array().map(|w| w.iter().map(value_str).collect::<Vec<_>>().join(" "));
    let named = |c: String| {
        let by = [("check: ", "check"), ("if the check fails: ", "check_fails")];
        let known = by.iter().find_map(|(start, name)| Some(format!("{}: {}", say(lang, name, &[]), c.strip_prefix(start)?)));
        // (the text of a job, which stands in `does`)
        known.unwrap_or_else(|| format!("{}: {}", say(lang, "runs", &[]), c.replace("<does>", &say(lang, "job_text", &[]))))
    };
    let list = a["commands"].as_array().into_iter().flatten().map(|c| words(c).unwrap_or_else(|| value_str(c)));
    // the task that seogo itself makes is a long script, and its first line says what it does. A command that
    // comes from the folder is always shown whole: somebody agrees to it
    let short = |c: String| match c.char_indices().nth(MOST_OWN) {
        Some((i, _)) if a["step"] == "autostart" => format!("{}...", &c[..i]),
        _ => c,
    };
    list.chain(words(&a["command"])).map(short).map(named).collect()
}

/// The answer of `seogo setup` as text. `plan`: what was shown before it was done, whose words
/// say it again.
pub fn text(v: &Value, plan: Option<&Value>, lang: Option<&str>) -> String {
    let all = v["actions"].as_array().map(Vec::as_slice).unwrap_or_default();
    let of = |status: &[&str]| all.iter().filter(|a| status.contains(&a["status"].as_str().unwrap_or_default())).collect::<Vec<_>>();
    let applied = v["applied"] == true;
    let does = of(&[if applied { "done" } else { "would" }]);
    let mut out = Vec::new();
    if let Some(e) = v["error"].as_str() {
        out.push(format!("{e}\n"));
    }
    if does.is_empty() {
        out.push(say(lang, "nothing", &[]));
    } else {
        out.push(say(lang, if applied { "did" } else { "would" }, &[]));
        for (n, a) in does.iter().enumerate() {
            let shown = plan.and_then(|p| p["actions"].as_array()?.iter().find(|x| x["step"] == a["step"] && x["status"] == "would"));
            out.push(format!("  {}. {}", n + 1, step(shown.unwrap_or(a), lang)));
            if !applied {
                out.extend(commands(a, lang).iter().map(|c| format!("       {c}")));
            }
        }
    }
    // these say in the words of the JSON what is the matter: a sentence for all of them would leave it out
    for (title, status) in [("failed", &["failed"][..]), ("person", &["manual", "choose"])] {
        let list = of(status);
        if !list.is_empty() {
            out.push(format!("\n{}", say(lang, title, &[])));
            let words = |a: &Value| choice(a, lang).filter(|_| a["status"] == "choose");
            out.extend(list.iter().map(|a| match words(a) {
                Some(s) => format!("  - {s}"),
                None => format!("  - {}: {}", value_str(&a["step"]), value_str(&a["detail"])),
            }));
        }
    }
    let rest = all.len() - does.len() - of(&["failed", "manual", "choose"]).len();
    // what goes beside it, e.g. a picture for the bot
    for a in all.iter().filter(|a| a["picture"].is_string()) {
        out.push(format!("\n{}", value_str(&a["detail"])));
    }
    let rest = (rest > 0).then(|| say(lang, "rest", &[("n", rest.to_string())]));
    out.push(format!("\n{}", rest.into_iter().chain([say(lang, "all", &[])]).collect::<Vec<_>>().join(" ")));
    out.join("\n") + "\n"
}

/// The word for what a client calls its agents, and how to make one, in this language.
pub(crate) fn of_client(lang: Option<&str>, name: &str, else_: &str) -> String {
    sentence_of(lang, &format!("setup.{name}")).unwrap_or_else(|| else_.to_string())
}

/// How to have the plan carried out. None: there is nothing to do, or it was done.
pub fn how(v: &Value, lang: Option<&str>) -> Option<String> {
    v["plan"].as_str()?;
    let command = v["next"].as_str()?.rsplit('`').nth(1)?;
    Some(say(lang, "how", &[("command", command.to_string())]))
}

/// What is said between the yes and the end: the server may read the folder for a while first.
pub fn begins(plan: &Value, lang: Option<&str>) -> String {
    let server = plan["actions"].as_array().is_some_and(|a| a.iter().any(|x| x["step"] == "server" && x["status"] == "would"));
    say(lang, if server { "begins_server" } else { "begins" }, &[])
}

/// The question before all of it is done.
pub fn question(lang: Option<&str>) -> String {
    say(lang, "question", &[])
}

/// What `seogo pack`, `seogo backup` and `seogo restore` ask a person at the terminal.
pub fn pack(lang: &str, name: &str, values: &[(&str, String)]) -> String {
    sentence(Some(lang), &format!("pack.{name}"), values)
}

/// A sentence of `seogo init`.
pub fn init(lang: Option<&str>, name: &str, values: &[(&str, String)]) -> String {
    sentence(lang, &format!("init.{name}"), values).trim().to_string()
}
