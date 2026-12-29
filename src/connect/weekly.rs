//! The weekly look (`seogo setup --weekly on`): one job of the client that says what a person
//! should look at, and starts no agent in a week without anything (`seogo summary --needs-look` is
//! its check beforehand).
//!
//! It is noted in no file: 0.6.1 does not read a record with a key it does not know. It is found by
//! the beginning of its name. Nor may 0.6.1 take it for the daily job of the folder: that one ends
//! with the number of the folder, or has the word `commit` or `sync` in a text about the folder.

use super::*;

/// The default of `--weekly-at`.
const AT: &str = "mon 09:00";
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// What makes, changes or removes the job.
#[derive(Debug, Clone)]
pub(crate) struct Weekly {
    c: Connection,
    cmd: Vec<String>,
    /// The job there is already.
    id: Option<String>,
    /// What it does afterwards; None: it is gone.
    want: Option<String>,
}

/// The day (Sunday is 0) and the time.
fn when(at: &str) -> Result<(usize, &str), String> {
    let parts = at.split_once(' ').and_then(|(d, t)| Some((DAYS.iter().position(|x| *x == d.to_lowercase())?, t.trim())));
    parts
        .filter(|(_, t)| crate::setup::is_hhmm(t))
        .ok_or_else(|| format!("--weekly-at {at:?} is not a day and a time such as \"{AT}\" (days: {})", DAYS.join(", ")))
}

/// How the names of these jobs begin.
const NAMES: &str = "seogo weekly ";

/// How the name of the job of this folder begins.
fn prefix(root: &Path) -> String {
    format!("{NAMES}{} ", &section_id(root)[4..])
}

fn name(root: &Path) -> String {
    let own: String = root.file_name().unwrap_or_default().to_string_lossy().chars().filter(|c| c.is_alphanumeric() || "-_ ".contains(*c)).take(40).collect();
    let name = format!("{}{}", prefix(root), own.trim());
    // (never with the number at the end, which is how the daily job is known)
    if own.trim().is_empty() || is_for(root, &name, "") { format!("{} folder", name.trim()) } else { name }
}

fn command(workspace: &str, lang: &str) -> String {
    format!("seogo --workspace \"{workspace}\" summary --days 7 --needs-look --lang {lang}")
}

fn text(workspace: &str, t: &embedded::Texts) -> Result<String, String> {
    plain_value("folder", workspace, 400)?;
    Ok(fill(t.weekly, &[("command", &command(workspace, t.lang))]).trim().to_string())
}

/// The weekly jobs of all folders.
fn weekly_jobs(host: &Host, a: &Adapter) -> Result<Vec<Job>, String> {
    let n = &a.nightly;
    let needs = [(n.id.as_str(), Need::Name), (n.name.as_str(), Need::Name), (n.text.as_str(), Need::Text)];
    let all = list(host, &n.command, &n.at, &needs, "")?;
    let jobs = all.iter().map(|j| {
        let [id, name, text] = [&n.id, &n.name, &n.text].map(|k| util::value_str(&j[k]));
        Job { id, name, text, target: at(j, &n.target).and_then(Value::as_str).map(str::to_string) }
    });
    Ok(jobs.filter(|j| j.name.starts_with(NAMES)).collect())
}

fn is_of(root: &Path, j: &Job) -> bool {
    j.name.starts_with(&prefix(root))
}

fn there(host: &Host, a: &Adapter, root: &Path) -> Result<Vec<Job>, String> {
    Ok(weekly_jobs(host, a)?.into_iter().filter(|j| is_of(root, j)).collect())
}

/// Whether the options fit together, before anything is looked at.
pub(super) fn asked(ask: &Ask) -> Result<(), String> {
    match (ask.weekly.as_deref(), ask.weekly_at.as_deref()) {
        (Some("on"), at) => when(at.unwrap_or(AT)).map(drop),
        (Some("off"), None) | (None, None) => Ok(()),
        (Some("off") | None, Some(_)) => Err("--weekly-at needs --weekly on".into()),
        (Some(w), _) => Err(format!("--weekly {w:?}: there are on and off")),
    }
}

/// What is to become of the job.
pub(super) enum Wish<'a> {
    /// `--weekly on`, with the time when one was chosen.
    On(Option<&'a str>),
    Off,
    /// The folder is disconnected: nothing is said when there is no job.
    Away,
}

/// The steps for the weekly job of a connection.
pub(super) fn plan(out: &mut Plan, ws: &Workspace, cfg: &Config, host: &Host, a: &Adapter, c: &Connection, wish: Wish) -> Result<(), String> {
    let step = format!("{} {} weekly", c.client, c.target);
    let looked = weekly_jobs(host, a).and_then(|all| {
        let there = if all.is_empty() { Vec::new() } else { all_targets(a, host)? };
        // the job of a target that is gone is nobody's
        let others = there.iter().filter(|t| t[&a.targets.name] != c.target.as_str()).map(|t| util::value_str(&t[&a.targets.id]));
        Ok((all, others.collect::<Vec<_>>()))
    });
    let (all, theirs) = match looked {
        Ok(x) => x,
        Err(e) => {
            out.say(step, "failed", format!("the jobs cannot be looked at, so nothing about them is changed: {}", shown_text(cfg, &e)));
            return Ok(());
        }
    };
    let (all, away): (Vec<Job>, Vec<Job>) = all.into_iter().partition(|j| is_of(&ws.root, j));
    let (mine, others): (Vec<&Job>, Vec<&Job>) = all.iter().partition(|j| j.target.as_ref().is_none_or(|t| !theirs.contains(t)));
    if !matches!(wish, Wish::Away) {
        let gone = |j: &&Job| j.target.as_ref().is_none_or(|t| !theirs.contains(t)) && folder_of_job(&j.text).is_some_and(|f| folder_is_gone(Path::new(f)));
        elsewhere(out, a, c, "weekly", &away.iter().filter(gone).collect::<Vec<_>>(), false);
    }
    let names = |all: &[&Job]| all.iter().map(|j| format!("{:?} (id {})", j.name, j.id)).collect::<Vec<_>>().join(", ");
    if matches!(wish, Wish::On(_)) && !others.is_empty() {
        let detail = format!(
            "another {} looks at this folder every week already: {}. Remove that job in {} first; no second one is made",
            a.target,
            names(&others),
            a.title
        );
        out.say(step, "manual", detail);
        return Ok(());
    }
    if mine.len() > 1 {
        let detail = format!(
            "several jobs look at this folder every week: {}. None was changed; remove what is not needed in {}, then run this again",
            names(&mine),
            a.title
        );
        out.say(step, "manual", detail);
        return Ok(());
    }
    let folder = folder(&ws.root);
    // it does what seogo makes, in some language, for the folder as it was written then
    let ours = |j: &Job| {
        let of = folder_of_job(&j.text).filter(|f| section_id(Path::new(f)) == section_id(&ws.root)).unwrap_or(&folder);
        a.texts.iter().any(|t| text(of, t).is_ok_and(|x| text_sha(&x) == text_sha(&j.text)))
    };
    let j = mine.first().copied();
    if let Some(j) = j.filter(|j| !ours(j)) {
        out.say(step, "manual", format!("the job {:?} was edited and stays as it is; change or remove it in {}", j.name, a.title));
        out.steps.last_mut().expect("just added").edited = true;
        return Ok(());
    }
    let act = |cmd: Vec<String>, want: Option<String>| Act::Weekly(Weekly { c: c.clone(), cmd, id: j.map(|j| j.id.clone()), want });
    let Wish::On(at) = wish else {
        if let Some(j) = j {
            let cmd = job_command(&a.nightly.remove, &[("id", &j.id)]);
            let shown = json!({"commands": shown_job(&cmd, "")});
            out.would(step, format!("remove the job {:?}", j.name), shown, act(cmd, None));
        } else if matches!(wish, Wish::Off) {
            out.say(step, "ok", "there is no weekly job");
        }
        return Ok(());
    };
    let t = texts(a, c);
    let text = text(&folder, t)?;
    let name = name(&ws.root);
    if is_for(&ws.root, &name, &text) {
        let detail = "not made: the path of this folder has the word `commit` or `sync` in it, and seogo 0.6.1 would take the job for the daily one that commits. Let the scheduler of the system run `seogo summary --days 7 --needs-look` instead";
        out.say(step, "manual", detail);
        return Ok(());
    }
    let chosen = at.unwrap_or(AT);
    let (day_of_week, time) = when(chosen)?;
    let (day, check) = (day_of_week.to_string(), command(&folder, t.lang));
    let values = [("name", name.as_str()), ("target", &c.target), ("day", &day), ("time", time), ("check", &check), ("text", &text)];
    let does = "looks for what a person should look at and says it in the main chat; in a week with nothing no agent is started";
    let (cmd, detail) = match j {
        None => (job_command(&a.weekly.create, &values), format!("make the job {name:?}: every week ({chosen}) it {does}")),
        Some(j) if at.is_none() && text_sha(&j.text) == text_sha(&text) => {
            out.say(step, "ok", format!("the job {:?} is there", j.name));
            return Ok(());
        }
        Some(j) => {
            let values = [&values[..], &[("id", j.id.as_str())]].concat();
            let mut cmd = job_command(&a.weekly.edit, &values);
            // the time stays the user's unless another one was chosen
            if at.is_some() {
                cmd.extend(job_command(&a.weekly.retime, &values));
            }
            let time = at.map(|at| format!(" ({at})")).unwrap_or_default();
            (cmd, format!("change the job {:?}: every week{time} it {does}", j.name))
        }
    };
    // (a job that is there keeps its time, which seogo does not know)
    let at = (j.is_none() || at.is_some()).then(|| format!("{} {time}", DAYS[day_of_week]));
    let shown = json!({"does": text, "commands": shown_job(&cmd, &text), "at": at});
    out.would(step, detail, shown, act(cmd, Some(text_sha(&text))));
    Ok(())
}

/// Run the command, and look whether the list shows what it should.
pub(super) fn carry_out(ws: &Workspace, host: &Host, w: &Weekly) -> Result<String, String> {
    let a = adapters().into_iter().find(|a| a.client == w.c.client).ok_or("no adapter")?;
    // (the list a moment ago is the plan; somebody may have made one since)
    if w.id.is_none() && !there(host, &a, &ws.root)?.is_empty() {
        return Err("there is a weekly job for this folder by now; run `seogo setup` again".into());
    }
    host.run(&w.cmd, TIMEOUT)?;
    let all = there(host, &a, &ws.root).map_err(|e| format!("cannot tell whether it is done: {e}"))?;
    match &w.want {
        None => match all.iter().find(|j| Some(&j.id) == w.id.as_ref()) {
            Some(j) => Err(format!("{} still lists the job {:?}", a.title, j.name)),
            None => Ok("done; the list shows it".into()),
        },
        Some(sha) if all.iter().any(|j| text_sha(&j.text) == *sha && w.id.as_ref().is_none_or(|i| *i == j.id)) => Ok("done; the list shows it".into()),
        Some(_) => Err(format!("{} does not list the job as it should be now", a.title)),
    }
}
