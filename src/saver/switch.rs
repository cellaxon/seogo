//! `seogo setup --answer-first on|off`: `[accept] mode` in the local config of this computer,
//! without an editor. All else in that file stays as it is, comments too.

use super::{accept_place, flush_command};
use crate::store::Workspace;
use crate::{local, util};
use serde::Deserialize;
use std::path::Path;
use toml::Spanned;

#[derive(Deserialize)]
struct Where {
    accept: Option<Spanned<Table>>,
}

#[derive(Deserialize)]
struct Table {
    mode: Option<Spanned<String>>,
}

fn wanted(value: &str) -> Result<bool, String> {
    match value.trim() {
        "on" => Ok(true),
        "off" => Ok(false),
        v => Err(format!("--answer-first {v:?}: on or off")),
    }
}

fn is_on(root: &Path) -> Result<bool, String> {
    Ok(local::load(root)?.accept.is_some_and(|a| a.mode.as_deref() == Some("async")))
}

/// Whether there is something to do, and what it means.
pub(crate) fn step(ws: &Workspace, value: &str) -> Result<(bool, String), String> {
    let on = wanted(value)?;
    let file = util::display_path(&local::path(&ws.root));
    let now = is_on(&ws.root)?;
    if on {
        let text = "the HTTP server of this folder answers a write when it is safely in a log on this computer, and puts it into the files later: after 10 minutes without a call, at the latest after 30, and before a commit or a sync. Until then programs that open the files themselves do not see it";
        let again = "It begins when the server is started again; a server that runs now goes on as before until then";
        return Ok((!now, format!("{text}. {again}. The setting is `[accept]` in {file}, only on this computer")));
    }
    let waits = accept_place::mark(&ws.root)?.is_some();
    let text =
        "what was answered and is not in the files yet is saved now, and from then on every write is answered when it is in the files. No restart is needed";
    Ok((now || waits, format!("{text}. The setting is `[accept]` in {file}")))
}

pub(crate) fn set(ws: &Workspace, value: &str) -> Result<String, String> {
    let on = wanted(value)?;
    let file = local::path(&ws.root);
    if is_on(&ws.root)? != on {
        let old = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", util::display_path(&file))),
        };
        let mode = if on { "async" } else { "sync" };
        let new = with_mode(&old, mode)
            .ok_or_else(|| format!("{}: seogo cannot change this file by itself; write `mode = \"{mode}\"` into its [accept]", util::display_path(&file)))?;
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", util::display_path(d)))?;
        }
        util::replace_file(&file, new.as_bytes())?;
    }
    if on {
        return Ok("on, from the next start of the server".into());
    }
    // (the setting first: a server that starts meanwhile does not begin again)
    let r = flush_command(ws, true, false)?;
    if r["ok"] != true {
        return Err(format!("the setting is off, but not all that was answered is in the files yet. `seogo flush --stop` says why and tries again: {r}"));
    }
    let aside = r["conflicts"].as_u64().unwrap_or(0);
    let aside = if aside > 0 {
        format!("; {aside} write(s) were kept aside, because somebody else changed the same lines (`seogo check` names them)")
    } else {
        String::new()
    };
    Ok(format!("off; nothing waits any more{aside}"))
}

/// The text with another `mode`; None: it is written in a way this does not know.
fn with_mode(old: &str, mode: &str) -> Option<String> {
    let at: Where = toml::from_str(old).ok()?;
    let line = format!("mode = \"{mode}\"");
    let end = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let new = match &at.accept {
        Some(a) => match &a.get_ref().mode {
            Some(m) => format!("{}\"{mode}\"{}", &old[..m.span().start], &old[m.span().end..]),
            None => {
                let mut from = 0;
                let head = old.split_inclusive('\n').find_map(|l| {
                    from += l.len();
                    (l.split('#').next()?.trim() == "[accept]").then_some(from)
                })?;
                let gap = if old[..head].ends_with('\n') { "" } else { end };
                format!("{}{gap}{line}{end}{}", &old[..head], &old[head..])
            }
        },
        None => {
            let gap = if old.is_empty() {
                String::new()
            } else if old.ends_with('\n') {
                end.into()
            } else {
                end.repeat(2)
            };
            format!("{old}{gap}[accept]{end}{line}{end}")
        }
    };
    // nothing else became another value
    let mut want: toml::Table = toml::from_str(old).ok()?;
    let accept = want.entry("accept").or_insert_with(|| toml::Value::Table(Default::default()));
    accept.as_table_mut()?.insert("mode".into(), mode.into());
    (toml::from_str::<toml::Table>(&new).ok()? == want).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::with_mode;

    #[test]
    fn all_else_in_the_local_config_stays() {
        let on = |t: &str| with_mode(t, "async");
        assert_eq!(on("").unwrap(), "[accept]\nmode = \"async\"\n");
        assert_eq!(on("# mine\n[idle]\nwatch = false").unwrap(), "# mine\n[idle]\nwatch = false\n\n[accept]\nmode = \"async\"\n");
        assert_eq!(
            on("[accept] # fast disk\r\ndir = \"x\"\r\n\r\n[idle]\r\n").unwrap(),
            "[accept] # fast disk\r\nmode = \"async\"\r\ndir = \"x\"\r\n\r\n[idle]\r\n"
        );
        assert_eq!(on("[accept]").unwrap(), "[accept]\nmode = \"async\"\n");
        assert_eq!(on("[accept]\nmode = 'sync' # as before\nquiet_minutes = 3\n").unwrap(), "[accept]\nmode = \"async\" # as before\nquiet_minutes = 3\n");
        assert_eq!(on("accept = { mode = \"sync\", dir = \"x\" }\n").unwrap(), "accept = { mode = \"async\", dir = \"x\" }\n");
        // not in a way it knows: nothing is guessed
        assert_eq!(on("accept = { dir = \"x\" }\n"), None);
        assert_eq!(on("text = '''\n[accept]\n'''\n[accept] \ndir = \"x\"\n"), None);
        assert_eq!(on("not toml"), None);
    }
}
