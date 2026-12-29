//! The hooks for long conversations: when the client makes a conversation shorter, seogo says what the
//! summary should keep, and after it that the room is prepared again ([`crate::hook`]).
//!
//! They are on unless somebody says `--compact-hook off`. They stand in a settings file of the client
//! that belongs to the user: seogo changes only the characters of its own entries
//! ([`crate::jsontext`]), and writes nothing into a file it cannot read. Without the hooks the section
//! in the instructions says the same, only less reliably.
//!
//! That they are off is kept in a file of its own: earlier versions refuse a record with a key they
//! do not know.

use super::*;
use crate::jsontext::{Step, put, take};
use embedded::{EVENTS, Event, HOOK_CLIENT};

/// Where the hooks go, and which targets have them.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Hooks {
    /// The field of a target with the agent it runs, and the agent whose hooks these are.
    field: String,
    agent: String,
    /// Its settings; only for the chats of this target.
    file: String,
}

/// What is wanted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Wish {
    /// As before: on, unless they were turned off.
    Keep,
    On,
    Off,
    /// The connection ends.
    Away,
}

/// What is done.
#[derive(Debug, Clone)]
pub(crate) struct Change {
    c: Connection,
    /// Remember that they are off, or forget that.
    off: Option<bool>,
    file: Option<FileChange>,
}

#[derive(Debug, Clone)]
struct FileChange {
    home: PathBuf,
    path: PathBuf,
    /// As the plan saw it; None: it was not there.
    seen: Option<String>,
    new: String,
    backup: PathBuf,
}

/// How the commands of seogo are known in the settings.
fn mark() -> String {
    format!(" hook {HOOK_CLIENT} ")
}

/// The step that only remembers a choice.
pub(crate) const KEEP_OFF: &str = "remember that no hooks are wanted here";

/// Seconds a hook may take.
const LIMIT: u64 = 10;

pub(super) fn wish(ask: &Ask) -> Result<Wish, String> {
    match ask.compact_hook.as_deref() {
        None => Ok(Wish::Keep),
        Some("on") => Ok(Wish::On),
        Some("off") => Ok(Wish::Off),
        Some(x) => Err(format!("--compact-hook takes on or off, not {x:?}")),
    }
}

fn off_path(root: &Path) -> PathBuf {
    crate::local::workspace_file(root, "compact-hook-off.txt")
}

/// The connections whose hooks were turned off here, `<client>=<target>` on a line each.
fn off_list(root: &Path) -> Result<BTreeSet<String>, String> {
    let p = off_path(root);
    match std::fs::read_to_string(&p) {
        Ok(t) => Ok(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(format!("{}: {e}", util::display_path(&p))),
    }
}

fn key(c: &Connection) -> String {
    format!("{}={}", c.client, c.target)
}

/// The command of the hooks, for the shell the client uses (`sh`, and on Windows that of git).
///
/// It ends with 0 whatever happens. A seogo from before this command (`seogo update --back`) ends with
/// 2 for a word it does not know, and with 2 the client would not make the conversation shorter; a
/// seogo that is gone ends with 127, which the client would show to the user each time.
fn command(program: &Path, lang: &str, bundle: &str) -> Result<String, String> {
    let p = util::slash_path(program);
    if p.chars().any(|c| c.is_control() || "\"'`$\\!".contains(c)) {
        return Err(format!("the path of seogo ({p}) cannot stand in a command"));
    }
    // (without quotation marks another shell reads it as a program too)
    let p = if p.chars().all(|c| c.is_alphanumeric() || "/:._-~".contains(c)) { p } else { format!("\"{p}\"") };
    Ok(format!("{p}{}--lang {lang} --bundle {bundle} || exit 0", mark()))
}

fn entry(e: &Event, command: &str) -> Value {
    let hooks = json!([{"type": "command", "command": command, "timeout": LIMIT}]);
    match e.matcher {
        Some(m) => json!({"matcher": m, "hooks": hooks}),
        None => json!({"hooks": hooks}),
    }
}

fn is_ours(h: &Value) -> bool {
    h["command"].as_str().is_some_and(|c| c.contains(&mark()) && c.to_lowercase().contains("seogo"))
}

/// The entries of seogo: event, place of the group, place in the group, command.
fn ours(v: &Value) -> Vec<(String, usize, usize, String)> {
    let mut out = Vec::new();
    for (event, groups) in v["hooks"].as_object().into_iter().flatten() {
        for (g, group) in groups.as_array().into_iter().flatten().enumerate() {
            for (h, hook) in group["hooks"].as_array().into_iter().flatten().enumerate().filter(|(_, h)| is_ours(h)) {
                out.push((event.clone(), g, h, util::value_str(&hook["command"])));
            }
        }
    }
    out
}

fn parse(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("it is no JSON that seogo can read ({e})"))?;
    if v.is_object() { Ok(v) } else { Err("it is no JSON object".into()) }
}

/// The settings without the entries of seogo, and without what only they needed.
fn without(text: &str) -> Result<String, String> {
    let mut text = text.to_string();
    loop {
        let v = parse(&text)?;
        let Some((event, g, h, _)) = ours(&v).pop() else { return Ok(text) };
        let list = &v["hooks"][&event];
        let mut path = vec![Step::Key("hooks"), Step::Key(&event), Step::At(g), Step::Key("hooks"), Step::At(h)];
        // the outermost that holds nothing else
        if list[g]["hooks"].as_array().is_some_and(|a| a.len() == 1) {
            path.truncate(3);
            if list.as_array().is_some_and(|a| a.len() == 1) {
                path.truncate(2);
                if v["hooks"].as_object().is_some_and(|o| o.len() == 1) {
                    path.truncate(1);
                }
            }
        }
        text = take(&text, &path)?;
    }
}

/// The settings with the entries of seogo, once each.
fn with(text: &str, command: &str) -> Result<String, String> {
    let mut text = without(text)?;
    for e in EVENTS {
        let v = parse(&text)?;
        if v.get("hooks").is_none() {
            text = put(&text, &[], Some("hooks"), &json!({}))?;
        }
        if v["hooks"].get(e.name).is_none() {
            text = put(&text, &[Step::Key("hooks")], Some(e.name), &json!([]))?;
        }
        text = put(&text, &[Step::Key("hooks"), Step::Key(e.name)], None, &entry(e, command))?;
    }
    Ok(text)
}

/// What is not of seogo, to compare: nothing of it may be another one afterwards.
fn others(text: &str) -> Result<Value, String> {
    let mut v = parse(&without(text)?)?;
    // (a place for hooks with nothing in it says nothing)
    if let Some(h) = v.get_mut("hooks").and_then(Value::as_object_mut) {
        h.retain(|_, x| x.as_array().is_none_or(|a| !a.is_empty()));
        if h.is_empty() {
            v.as_object_mut().expect("an object").remove("hooks");
        }
    }
    Ok(v)
}

/// The settings with the hooks, when nothing else changes by it.
fn added(text: &str, command: &str) -> Result<String, String> {
    let new = with(text, command)?;
    if others(&new)? == others(text)? { Ok(new) } else { Err("the hooks cannot go in without changing something else".into()) }
}

/// What a person can put in by hand.
fn by_hand(command: &str) -> Value {
    json!({"hooks": EVENTS.iter().map(|e| (e.name.to_string(), json!([entry(e, command)]))).collect::<serde_json::Map<_, _>>()})
}

/// Whether the target runs the agent whose hooks these are. None: the client does not say.
fn runs_it(host: &Host, a: &Adapter, c: &Connection) -> Result<Option<bool>, String> {
    let all = all_targets(a, host)?;
    let t = all.iter().find(|t| t[&a.targets.name] == c.target.as_str());
    Ok(t.and_then(|t| t[&a.compact.field].as_str()).map(|x| x == a.compact.agent))
}

/// The step for a connection. The caller has checked the name of the target.
pub(super) fn plan(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, wish: Wish) {
    let step = format!("{} {} compaction", c.client, c.target);
    if let Err(e) = look(out, &step, ws, cfg, host, a, c, wish) {
        out.say(step, "failed", e);
    }
}

#[allow(clippy::too_many_arguments)]
fn look(out: &mut Plan, step: &str, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, wish: Wish) -> Result<(), String> {
    let path = in_home(host, &a.compact.file.replace("{target}", &c.target));
    let shown = util::display_path(&path);
    let is_off = off_list(&ws.root)?.contains(&key(c));
    let read = read_plain(&host.home, &path);
    let unread = read.is_err();
    let seen = read.as_ref().ok().cloned().flatten();
    let text = seen.as_deref().unwrap_or("{}\n");
    // whatever is wrong with the file is a reason to leave it alone, and none to stop
    let there = read.and_then(|_| parse(text)).and_then(|v| without(text).map(|_| ours(&v)));
    let has = there.as_ref().is_ok_and(|t| !t.is_empty());
    let backup = backup_path(&ws.root, c).with_extension("json");
    let change = |off: Option<bool>, new: Option<String>| {
        let file = new.map(|new| FileChange { home: host.home.clone(), path: path.clone(), seen: seen.clone(), new, backup: backup.clone() });
        Act::Compact(Change { c: c.clone(), off, file })
    };
    let show = |new: &str| {
        let diff = crate::txn::line_diff(Some(seen.as_deref().unwrap_or_default().as_bytes()), Some(new.as_bytes())).text;
        json!({"file": shown, "diff": shown_text(cfg, &diff)})
    };
    let on = wish == Wish::On || (wish == Wish::Keep && !is_off);
    if !on {
        let off = (wish == Wish::Off && !is_off).then_some(true);
        // (a file without a word of seogo has nothing to take out)
        let rest = there
            .as_ref()
            .err()
            .filter(|_| unread || text.contains(&mark()))
            .map(|why| format!("{shown}: {why}, so nothing was taken out; remove the entries with `seogo hook` by hand, if there are any"));
        if let Some((_, _, _, now)) = there.iter().flatten().next() {
            // the text before, when nothing but the hooks came since
            let before = std::fs::read_to_string(&backup).ok().filter(|b| with(b, now).as_deref() == Ok(text));
            let new = before.map_or_else(|| without(text), Ok)?;
            let detail = "take the two hooks of seogo out again. Nothing else in the file changes";
            out.would(step, detail, show(&new), change(off, Some(new)));
        } else if off.is_some() {
            let more = rest.map(|r| format!(". {r}")).unwrap_or_default();
            out.would(step, format!("{KEEP_OFF}{more}"), json!({}), change(off, None));
        } else if let Some(r) = rest {
            out.say(step, if wish == Wish::Away { "manual" } else { "ok" }, r);
        } else if wish != Wish::Away {
            out.say(step, "ok", "off, as chosen (`--compact-hook on` turns the hooks on)");
        }
        return Ok(());
    }
    // a folder without people has no rooms to prepare
    let Some(bundle) = c.home_room.as_ref().and_then(|_| persona::bundles(cfg).first().map(|b| b.name.clone())) else { return Ok(()) };
    if !has {
        match runs_it(host, a, c) {
            Ok(Some(true)) => {}
            Ok(_) if wish == Wish::Keep => return Ok(()),
            Ok(Some(false)) => return Err(format!("not turned on: this {} does not run {}, and other agents have no such hooks", a.target, a.compact.agent)),
            Ok(None) => return Err(format!("not turned on: {} does not say which agent this {} runs", a.title, a.target)),
            // that the client does not answer is said by the tools
            Err(_) if wish == Wish::Keep => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    let program = host.program.as_deref().ok_or("it is not known where this seogo is")?;
    if !plain_name(&bundle) {
        return Err(format!("the bundle {bundle:?} cannot be part of a command: its name may have letters, digits, - and _ only"));
    }
    let command = command(program, texts(a, c).lang, &bundle)?;
    let forget = is_off.then_some(false);
    let (there, new) = match there.and_then(|t| Ok((t, added(text, &command)?))) {
        Ok(x) => x,
        Err(why) => {
            let detail =
                format!("{shown}: {why}, so seogo writes nothing there. Correct it and run this again, put `add` in by hand, or say --compact-hook off");
            out.say(step, "manual", detail);
            out.steps.last_mut().expect("just added").shown["add"] = by_hand(&command);
            return Ok(());
        }
    };
    let right = there.len() == EVENTS.len() && EVENTS.iter().all(|e| there.iter().any(|(event, _, _, cmd)| event == e.name && *cmd == command));
    if right && forget.is_none() {
        out.say(step, "ok", "the hooks for long conversations are there");
        return Ok(());
    }
    let new = (!right).then_some(new);
    let detail = format!(
        "{} two hooks for long conversations: when {} makes a chat of this {} shorter, seogo says what the summary should keep, and then that the room is prepared again. They run only `seogo hook` and nothing else in the file changes. To turn them off: `seogo setup --apply --compact-hook off`",
        if has { "bring up to date" } else { "add" },
        a.compact.agent,
        a.target
    );
    let more = new.as_deref().map_or(json!({}), show);
    out.would(step, detail, more, change(forget, new));
    Ok(())
}

pub(super) fn carry_out(ws: &Workspace, s: &Change) -> Result<String, String> {
    let mut said = Vec::new();
    if let Some(f) = &s.file {
        let shown = util::display_path(&f.path);
        // looked at again right before it is replaced
        if read_plain(&f.home, &f.path)? != f.seen {
            return Err(format!("{shown} changed since the plan; run `seogo setup` again"));
        }
        // (a file that seogo made has no text before)
        let made = f.seen.is_some() && !f.backup.exists();
        if parse(&f.new)?.as_object().is_some_and(|o| o.is_empty()) && made {
            std::fs::remove_file(&f.path).map_err(|e| format!("{shown}: {e}"))?;
            said.push(format!("{shown} had only that and is gone"));
        } else {
            match &f.seen {
                // its first text stays, whatever seogo changes later
                Some(seen) if !has_ours(seen) => {
                    crate::perms::write_private(&f.backup, seen.as_bytes())?;
                    said.push(format!("written; the text before is in {}", util::display_path(&f.backup)));
                }
                Some(_) => said.push(format!("{shown} is written")),
                None => {
                    let _ = std::fs::remove_file(&f.backup);
                    let dir = f.path.parent().ok_or("a file without a folder")?;
                    // only the folder of the settings: that of the target is there
                    if !dir.is_dir() {
                        std::fs::create_dir(dir).map_err(|e| format!("{}: {e}", util::display_path(dir)))?;
                    }
                    said.push(format!("{shown} is new"));
                }
            }
            crate::perms::replace_as_it_was(&f.path, f.new.as_bytes())?;
        }
    }
    if let Some(off) = s.off {
        let mut all = off_list(&ws.root)?;
        if off {
            all.insert(key(&s.c))
        } else {
            all.remove(&key(&s.c))
        };
        let text: String = all.iter().map(|k| format!("{k}\n")).collect();
        crate::perms::write_private(&off_path(&ws.root), text.as_bytes())?;
        said.push(if off { "seogo does not turn them on again by itself" } else { "on from now on" }.into());
    }
    Ok(said.join("; "))
}

fn has_ours(text: &str) -> bool {
    parse(text).is_ok_and(|v| !ours(&v).is_empty())
}
