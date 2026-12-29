//! `seogo doctor` in plain words, and `seogo doctor --fix`.
//!
//! A fix is something seogo has a command for already, that can be done twice
//! without harm, deletes nothing and rewrites no history of git. Everything else is
//! for a person: it is said, not done. The commands of `.seogo/setup.toml` are
//! not run here either; `seogo setup --apply` shows them first.
//!
//! What is found has a `code`, which stays the same whatever the detail says.
//! The sentences for the codes are in `locales/*.toml`.

use crate::config::Config;
use crate::setup::{self, Setup, result_of};
use crate::store::Workspace;
use crate::summary::text::{cited, sentence, sentence_of};
use crate::util::{self, value_str};
use serde_json::{Value, json};
use std::path::Path;

/// A change of seogo waits for the commit of the next night; after this long
/// that commit did not come (seconds).
const OLD: i64 = 86_400;
/// Most things of one kind that are named.
const NAMED: usize = 5;

/// The code of a doctor item that has none of its own: its name.
pub(crate) fn code_of(check: &str) -> String {
    check.to_lowercase().replace([' ', '-'], "_")
}

// ------------------------------------------------------------------ the plan

/// What `--fix` can do now, in the order in which it is done. The commit comes
/// first: it is to hold what was shown, and nothing that another fix writes.
/// `code` is that of the doctor item it is about.
fn fixes(ws: &Workspace) -> Result<Vec<Value>, String> {
    let cfg = ws.config()?;
    let setup = setup::load(&ws.root)?;
    if setup.as_ref().is_some_and(|s| s.needs_newer().is_some()) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    out.extend(commit(ws, &cfg)?);
    if setup.is_some() {
        out.extend(git_files(ws)?);
    }
    out.extend(quick(ws, &cfg, setup.as_ref()));
    Ok(out)
}

/// The fixes that are found without reading the workspace or asking git, in the order of [`fixes`].
pub(crate) fn quick(ws: &Workspace, cfg: &Config, setup: Option<&Setup>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(s) = setup.filter(|s| s.needs_newer().is_none()) {
        out.extend(tokens(cfg, s));
    }
    let waiting = if cfg.memory.is_some() { crate::pending::files(&ws.root) } else { Vec::new() };
    if !waiting.is_empty() {
        let names: Vec<String> = waiting.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
        out.push(json!({"code": "pending_memory", "count": names.len(), "result": result_of(&names.join("\n"))}));
    }
    if let Some(s) = setup {
        // what is in the way, if anything, is said by its own doctor item
        let steps = setup::autostart_steps(ws, cfg, s, false).unwrap_or_default();
        let would = |step: &str| steps.iter().any(|a| a["step"] == step && a["status"] == "would");
        // (the first of them starts the server too)
        if let Some(code) = [("autostart", "autostart"), ("server", "server_off")].iter().find(|(step, _)| would(step)).map(|(_, code)| code) {
            out.push(json!({"code": code, "count": 1, "steps": steps}));
        }
    }
    out
}

/// How many of [`fixes`] are not among those of [`quick`], for the summary. `late`:
/// something waits for a commit since a day. `asked`: the git files that need
/// seogo's lines, when a server said so already; else they are looked at here,
/// unless that is to list every file of the folder.
pub(crate) fn by_git(ws: &Workspace, cfg: &Config, setup: Option<&Setup>, late: bool, asked: Option<&Vec<Value>>) -> usize {
    let commit = late && commit(ws, cfg).is_ok_and(|c| c.is_some());
    let files = match (setup, asked) {
        (None, _) => false,
        (_, Some(files)) => !files.is_empty(),
        (Some(s), None) => !setup::lists_files(s) && git_files(ws).is_ok_and(|f| f.is_some()),
    };
    usize::from(commit) + usize::from(files)
}

/// The tokens that this PC should have and does not. Never their values.
fn tokens(cfg: &Config, setup: &Setup) -> Vec<Value> {
    let mut out = Vec::new();
    let file = crate::perms::expand(&cfg.server.token_file);
    if !Path::new(&file).is_file() {
        out.push(json!({"code": "server_token", "count": 1, "file": file.replace('\\', "/")}));
    }
    if let (Ok(have), Some(file)) = (crate::perms::room_tokens(cfg), &cfg.permissions.room_tokens_file) {
        let known = |r: &&String| cfg.permissions.rooms.iter().any(|g| &g.room == *r);
        let rooms: Vec<&String> = setup.rooms.iter().filter(known).filter(|r| !have.values().any(|x| x == *r)).collect();
        if !rooms.is_empty() {
            out.push(json!({"code": "room_token", "count": rooms.len(), "names": rooms, "file": crate::perms::expand(file).replace('\\', "/")}));
        }
    }
    out
}

/// What seogo changed and no commit has, when the oldest of it is a day old.
fn commit(ws: &Workspace, cfg: &Config) -> Result<Option<Value>, String> {
    if crate::git::git(&ws.root, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        return Ok(None);
    }
    let old = |files: &[Value]| -> Result<bool, String> {
        let all = crate::commit::uncommitted(ws)?.files;
        let of = files.iter().filter_map(|f| all.get(f.as_str()?)?.as_deref()).filter_map(util::rfc3339_secs).min();
        Ok(of.is_some_and(|t| util::now_secs() - t >= OLD))
    };
    let r = crate::commit::would_commit(ws, cfg)?;
    let files = r["files"].as_array().cloned().unwrap_or_default();
    if r["ok"] != true || files.is_empty() || !old(&files)? {
        return Ok(None);
    }
    let names: Vec<&Value> = files.iter().take(NAMED).collect();
    Ok(Some(json!({"code": "uncommitted", "count": files.len(), "names": names, "result": crate::commit::content_of(&r)})))
}

/// The blocks of seogo in `.gitignore` and `.gitattributes`, where nobody else is changing the file.
fn git_files(ws: &Workspace) -> Result<Option<Value>, String> {
    let (files, _) = crate::sync::blocks_to_write(ws)?;
    let text = setup::blocks_text(ws, &files)?;
    Ok((!files.is_empty()).then(|| json!({"code": "git_files", "count": files.len(), "names": files, "result": result_of(&text)})))
}

/// What `seogo doctor --fix` would do: `{ok, applied, fixes, plan, next}`.
/// Changes nothing, and runs only commands that look at something.
pub fn plan(ws: &Workspace) -> Result<Value, String> {
    let fixes = fixes(ws)?;
    let mut out = json!({"ok": true, "applied": false, "fixes": fixes});
    for f in out["fixes"].as_array_mut().into_iter().flatten() {
        f["status"] = json!("would");
    }
    if !fixes.is_empty() {
        let code = result_of(&json!([util::display_path(&ws.root), fixes]).to_string());
        out["next"] = json!(format!(
            "nothing was changed yet; show the fixes to the person who owns this computer, and only after they agreed run `seogo doctor --fix --plan {code}`"
        ));
        out["plan"] = json!(code);
    }
    Ok(out)
}

/// Do the fixes that were shown with this code. When they are others by now,
/// nothing is done and the new ones come back. One that fails does not stop the others.
pub fn apply(ws: &Workspace, code: &str) -> Result<Value, String> {
    let mut plan = plan(ws)?;
    if plan["plan"] != code {
        // (nothing left to do is no error)
        if plan["plan"].is_string() {
            plan["ok"] = json!(false);
            plan["error"] = json!("changed");
        }
        return Ok(plan);
    }
    let cfg = ws.config()?;
    let setup = setup::load(&ws.root)?;
    let mut done = plan["fixes"].as_array().cloned().unwrap_or_default();
    for f in &mut done {
        let r = carry_out(ws, &cfg, setup.as_ref(), f);
        f["status"] = json!(if r.is_ok() { "done" } else { "failed" });
        if let Err(e) = r {
            f["error"] = json!(crate::calllog::scrub(&e, &setup::secrets(&cfg)));
        }
        if let Some(o) = f.as_object_mut() {
            o.remove("result");
        }
    }
    Ok(json!({"ok": done.iter().all(|f| f["status"] == "done"), "applied": true, "fixes": done}))
}

fn carry_out(ws: &Workspace, cfg: &Config, setup: Option<&Setup>, fix: &Value) -> Result<(), String> {
    let root = &ws.root;
    let first = |v: &Value| v.as_array().and_then(|a| a.first()).map(|f| value_str(&f["error"]));
    match fix["code"].as_str().unwrap_or_default() {
        "uncommitted" => {
            let shown = value_str(&fix["result"]);
            let r = crate::runs::noted(root, "commit", false, None, || crate::commit::commit_shown(ws, &shown))?;
            if r["ok"] == true { Ok(()) } else { Err(value_str(&r["error"])) }
        }
        "git_files" => {
            let files: Vec<String> = fix["names"].as_array().into_iter().flatten().map(value_str).collect();
            let _lock = ws.write_lock()?;
            let w = crate::sync::write_blocks(ws, &files)?;
            match (w.held, w.late.first()) {
                (Some(why), _) => Err(why),
                (None, Some(f)) => Err(format!("{f} was changed meanwhile")),
                (None, None) => Ok(()),
            }
        }
        "server_token" => crate::server::load_or_create_token(&cfg.server.token_file).map(drop),
        "room_token" => fix["names"].as_array().into_iter().flatten().try_for_each(|r| crate::perms::issue_room_token(cfg, &value_str(r)).map(drop)),
        "pending_memory" => {
            let r = crate::pending::apply(ws);
            match first(&r["failed"]) {
                Some(e) => Err(e),
                None if r["busy"] == true => Err(value_str(&r["note"])),
                None => Ok(()),
            }
        }
        "autostart" | "server_off" => {
            let done = setup::autostart_steps(ws, cfg, setup.ok_or("no setup")?, true)?;
            let failed = done.iter().find(|a| a["status"] == "failed");
            failed.map_or(Ok(()), |a| Err(format!("{}: {}", value_str(&a["step"]), value_str(&a["detail"]))))
        }
        other => Err(format!("no fix for {other:?}")),
    }
}

// ------------------------------------------------------------------ in words

/// One fix as a line.
fn line(f: &Value, lang: Option<&str>) -> String {
    let list = |v: &Value| v.as_array().map(|a| a.iter().map(|x| cited(&value_str(x))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let more = f["count"].as_u64().unwrap_or(0).saturating_sub(f["names"].as_array().map_or(0, |a| a.len() as u64));
    let mut names = list(&f["names"]);
    if more > 0 {
        names = sentence(lang, "more", &[("list", names), ("n", more.to_string())]);
    }
    let values = [("n", value_str(&f["count"])), ("names", names), ("file", cited(&value_str(&f["file"])))];
    let mut s = format!("- {}", sentence(lang, &format!("fix.{}", value_str(&f["code"])), &values));
    match f["status"].as_str() {
        Some("done") => s += &format!(" {}", sentence(lang, "doctor.done", &[])),
        Some("failed") => s += &format!(" {}", sentence(lang, "doctor.failed", &[("detail", cited(&value_str(&f["error"])))])),
        // a person agrees to what runs
        _ => {
            for a in f["steps"].as_array().into_iter().flatten().filter(|a| a["status"] == "would") {
                s += &format!("\n  - {}", cited(&value_str(&a["detail"])));
                s.extend(a["commands"].as_array().into_iter().flatten().map(|c| format!("\n  - `{}`", value_str(c).replace('\n', " "))));
            }
        }
    }
    s
}

/// A plan or what became of it ([`plan`], [`apply`]) as Markdown.
pub fn fix_text(v: &Value, lang: Option<&str>) -> String {
    let say = |name: &str, values: &[(&str, String)]| sentence(lang, &format!("doctor.{name}"), values);
    let fixes = v["fixes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out = Vec::new();
    if v["error"] == "changed" {
        out.push(format!("**{}**\n", say("changed", &[])));
    }
    if fixes.is_empty() {
        out.push(say("no_fix", &[]));
    } else if v["applied"] == true {
        out.push(format!("**{}**\n", say(if v["ok"] == true { "all_done" } else { "not_all" }, &[])));
    } else {
        out.push(format!("**{}**\n", say("can_fix", &[("n", fixes.len().to_string())])));
    }
    out.extend(fixes.iter().map(|f| line(f, lang)));
    if let Some(code) = v["plan"].as_str() {
        out.push(format!("\n{}", say("with_code", &[("code", code.into())])));
    }
    out.join("\n") + "\n"
}

/// The room, the program or the file a doctor item is about, where several items
/// have one code and so one sentence.
fn which(i: &Value) -> Option<&str> {
    let check = i["check"].as_str().filter(|c| i["code"] != code_of(c).as_str())?;
    Some(["room ", "client ", "connect "].iter().find_map(|kind| check.strip_prefix(kind)).unwrap_or(check))
}

/// What doctor found ([`setup::doctor`]) as Markdown, in three parts: what `--fix`
/// can do (`plan`), what a person looks at, and how much is good.
pub fn text(doctor: &Value, plan: &Value, lang: Option<&str>) -> String {
    let say = |name: &str, n: usize| sentence(lang, &format!("doctor.{name}"), &[("n", n.to_string())]);
    let fixes = plan["fixes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let items = doctor["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    let bad = |i: &&Value| !matches!(i["status"].as_str(), Some("ok" | "info"));
    let person: Vec<&Value> = items.iter().filter(bad).filter(|i| !fixes.iter().any(|f| f["code"] == i["code"])).collect();
    let mut out = Vec::new();
    if fixes.is_empty() && person.is_empty() {
        out.push(format!("**{}**\n", say("nothing", 0)));
    }
    if !fixes.is_empty() {
        out.push(format!("**{}**\n", say("can_fix", fixes.len())));
        // (the commands are shown by `--fix`, before the question)
        let short = |f: &Value| json!({"code": f["code"], "count": f["count"], "names": f["names"], "file": f["file"]});
        out.extend(fixes.iter().map(|f| line(&short(f), lang)));
        out.push(format!("\n{}\n", say("how_fix", 0)));
    }
    if !person.is_empty() {
        out.push(format!("**{}**\n", say("person", person.len())));
        let mut ask = false;
        for i in person {
            // the detail names the files; without a sentence it is all there is
            let detail = cited(&value_str(&i["detail"]));
            let code = value_str(&i["code"]);
            let next = sentence_of(lang, &format!("next.{code}"));
            ask |= next.is_none();
            out.push(match sentence_of(lang, &format!("check.{code}")) {
                Some(s) => {
                    let which = which(i).map(|w| format!(" ({})", cited(w))).unwrap_or_default();
                    let next = next.map(|n| format!("  {n}\n")).unwrap_or_default();
                    format!("- {s}{which}\n{next}  {detail}")
                }
                None => format!("- {}: {detail}", cited(&value_str(&i["check"]))),
            });
        }
        if ask {
            out.push(format!("\n{}", say("ask_agent", 0)));
        }
        out.push(String::new());
    }
    // not one of the fixes: each chat costs an answer, and somebody may have closed it on purpose
    if let Some(i) = items.iter().find(|i| i["code"] == "rooms_without_chat") {
        out.push(format!("{}\n", sentence(lang, "check.rooms_without_chat", &[("n", value_str(&i["count"]))])));
    }
    let count = |status: &str| items.iter().filter(|i| i["status"] == status).count();
    out.push(sentence(lang, "doctor.good", &[("n", count("ok").to_string()), ("info", count("info").to_string())]));
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word for the status that nobody knows is shown, not left out.
    #[test]
    fn an_item_with_another_status_is_shown() {
        let doctor =
            json!({"items": [{"check": "one", "code": "one", "status": "odd", "detail": "look here"}, {"check": "two", "code": "two", "status": "ok"}]});
        assert!(text(&doctor, &json!({}), None).contains("look here"));
    }

    /// An item without a sentence shows its English detail, which is no error, but nobody should forget one.
    #[test]
    fn every_item_of_doctor_has_a_sentence() {
        let names = util::regex(r#"(?s)\b(?:item|waits)\(\s*"([^"]+)",\s*"?(\w+)"#).unwrap();
        let own = util::regex(r#"(?:coded\(.*"|"code": ")(\w+)"[),]"#).unwrap();
        let arm = util::regex(r#"=> "(\w+)","#).unwrap();
        let (setup, connect, agents) = (include_str!("setup/doctor.rs"), include_str!("connect.rs"), include_str!("agents.rs"));
        let mut codes: Vec<String> = names.captures_iter(setup).filter(|c| !matches!(&c[2], "ok" | "info")).map(|c| code_of(&c[1])).collect();
        for t in [setup, connect, agents] {
            codes.extend(own.captures_iter(t).map(|c| c[1].to_string()));
        }
        let arms = connect.split_once("let code = match () {").unwrap().1.split_once("};").unwrap().0;
        codes.extend(arm.captures_iter(arms).map(|c| c[1].to_string()));
        assert!(codes.len() > 40, "{codes:?}");
        for c in codes {
            assert!(sentence_of(None, &format!("check.{c}")).is_some(), "no sentence for {c}");
        }
    }
}
