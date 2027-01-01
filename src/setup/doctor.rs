//! `seogo doctor`: what is not as it should be on this PC and in this folder.

use super::mirror::{last_mirror, mirror_dir};
use super::steps::{CmdStep, ServerIs, Vars, all_cmd_steps, autostart, load_state, os_schedule, port_problem, server_is, unit_action};
use super::tracking::{classify, ensure_blocks};
use super::{SETUP_FILE, ScheduleSetup, Setup, load, older_than};
use crate::config::Config;
use crate::connect;
use crate::store::Workspace;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) fn item(name: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"check": name, "status": status, "detail": detail.into()})
}

/// `seogo doctor`: look, never change, never run a command from setup.toml. What
/// it runs only looks: git for the storage check, and the OS whether the start at
/// login is there.
/// Status per item: ok, warn, error, info.
pub fn doctor(ws: &Workspace) -> Value {
    doctor_as(ws, None)
}

/// [`doctor`] that also looks at the connections of this PC ([`connect`]).
pub fn doctor_connected(ws: &Workspace, host: &connect::Host) -> Value {
    doctor_as(ws, Some(host))
}

fn doctor_as(ws: &Workspace, host: Option<&connect::Host>) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let cfg = match ws.config() {
        Ok(c) => c,
        Err(e) => return finish_doctor(vec![item("config", "error", e)]),
    };
    let setup = match load(&ws.root) {
        Ok(s) => s,
        Err(e) => return finish_doctor(vec![item("setup", "error", e)]),
    };
    match crate::tools::check(ws) {
        Ok(c) => {
            if c["ok"] == true {
                items.push(item("workspace", "ok", format!("{} nodes, check passes", c["nodes"])));
            } else {
                items.push(item("workspace", "error", format!("check: {}", c["errors"])));
            }
            // two sections with one id: the later one was kept apart under another id
            let dups: Vec<&str> = c["duplicate_ids"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if !dups.is_empty() {
                // (two files with one id say themselves what to do)
                let what = if dups.iter().any(|d| d.contains(" repeats the ")) { "; give each section its own anchor" } else { "" };
                items.push(item("duplicate ids", "warn", format!("{}{what}", dups.join("; "))));
            }
            for w in c["large_bundles"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("bundle size", "warn", w));
            }
            for w in c["large_members"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("member size", "warn", w));
            }
            for w in c["missing_docs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("missing documents", "warn", w));
            }
            for w in c["unlisted_rules"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                items.push(item("unlisted rules", "warn", w));
            }
            if let Some(w) = c["lost_memories"].as_str() {
                items.push(item("memory owners", "warn", w));
            }
            if let Some(w) = c["long_instructions"].as_str() {
                items.push(item("instructions", "warn", w));
            }
        }
        Err(e) => items.push(item("workspace", "error", e)),
    }
    if let Some(w) = crate::private::no_copy(ws, &cfg) {
        items.push(item("private memory", "warn", w));
    } else if let Some(w) = crate::private::not_here(ws, &cfg) {
        items.push(item("private memory", "info", w));
    }
    if let Some(w) = crate::hidden::warning(ws, &cfg) {
        items.push(item("private memory", "warn", w));
    }
    if let Some(w) = crate::persona::undecided(&cfg) {
        items.push(item("persona", "warn", w));
    }
    if let Ok(s) = ws.snapshot()
        && let Some(w) = crate::persona::no_basics(&s.cfg, &s.graph)
    {
        items.push(item("persona basics", "info", w));
    }
    if let Ok(s) = ws.snapshot()
        && let Some((status, w)) = crate::persona::keeper_problem(&s.cfg, &s.graph)
    {
        items.push(item("keeper", status, w));
    }
    if let Some(w) = crate::persona::guessed(&cfg) {
        items.push(item("persona", "info", w));
    }
    items.push(call_log_item(crate::calllog::default_dir().as_deref()));
    items.extend(server_items(&cfg));
    // (beside a server that runs, a second one that ended is no news)
    if matches!(crate::server::running(ws), crate::server::Running::No)
        && let Some((status, detail)) = crate::service::doctor_item(&ws.root)
    {
        items.push(item("server start", status, detail));
    }
    // a journal left by an interrupted write or a failed rollback: only one
    // seogo will not act on needs a person
    let protected = ws.config().map(|c| crate::write::protected_paths(ws, &c)).unwrap_or_default();
    for (d, status) in crate::txn::leftover_status(&ws.root, &protected) {
        use crate::txn::Leftover;
        items.push(match status {
            Leftover::CleanupPending => item("writes", "info", format!("{d}: a finished write left its journal folder; the next write removes it")),
            Leftover::Recoverable => item(
                "writes",
                "warn",
                format!("{d}: an interrupted write; the next write or server start rolls it back by itself, once no other program has its files open"),
            ),
            Leftover::NeedsPerson(why) => item(
                "writes",
                "error",
                format!(
                    "{d}: {why}; {}. Compare the backups (0, 1, ... in journal order) with the current files, restore what you need, then delete the folder",
                    crate::txn::BLOCKED
                ),
            ),
        });
    }
    outage_items(ws, &cfg, &mut items);
    if let Some((status, detail)) = crate::pcs::doctor_item(&ws.root, setup.as_ref().and_then(|s| s.min_seogo.as_deref())) {
        items.push(item("other PCs", status, detail));
    }
    items.extend(crate::receive::doctor(ws).into_iter().map(|(name, status, detail)| item(name, status, detail)));
    // agent instructions: the [agents] file, else an AGENTS.md that is there
    let (agents_file, managed) = match setup.as_ref().and_then(|s| s.agents.as_ref()) {
        Some(a) => (a.file.clone(), true),
        None => (crate::agents::DEFAULT_FILE.to_string(), false),
    };
    items.extend(crate::agents::doctor_items(&ws.root, &agents_file, managed, &crate::server::Seogo::tool_names()));
    // sqlite memory held in a server's memory: what is not in the file yet
    if let Some(m) = &cfg.memory
        && m.backend == "sqlite"
        && let Ok(path) = crate::txn::safe_path(&ws.root, m.path.trim_end_matches('/'))
    {
        for (status, msg) in crate::memory::sqlite_mem::doctor_items(&path) {
            items.push(item("memory sync", status, msg));
        }
        export_items(ws, &cfg, m, &mut items);
    }
    if let Some(host) = host {
        items.extend(connect::doctor_items(ws, &cfg, host));
        items.extend(crate::panel::install::doctor(ws, host));
    }
    let Some(setup) = setup else {
        items.push(item("setup", "info", format!("no {SETUP_FILE}; only the workspace was checked")));
        return finish_doctor(items);
    };
    let have = crate::util::version();
    if let Some(min) = &setup.min_seogo {
        items.push(match older_than(min) {
            Some(why) => item("version", "error", why),
            None => item("version", "ok", format!("seogo {have}, workspace needs {min} or newer")),
        });
    }
    if let Some(p) = setup.server.port
        && p != cfg.server.port
    {
        items.push(item("port", "error", format!("setup port {p} differs from [server] port {}", cfg.server.port)));
    }
    // per-PC secrets: present or not, never their values
    let tok = crate::perms::expand(&cfg.server.token_file);
    items.push(if Path::new(&tok).is_file() {
        item("server token", "ok", "present on this computer")
    } else {
        item("server token", "warn", "missing; `seogo setup --apply` creates it")
    });
    let have_rooms = crate::perms::room_tokens(&cfg).unwrap_or_default();
    for r in &setup.rooms {
        if !cfg.permissions.rooms.iter().any(|g| &g.room == r) {
            items.push(coded(item(&format!("room {r}"), "error", "not in [[permissions.rooms]]"), "room_unknown"));
        } else if have_rooms.values().any(|x| x == r) {
            items.push(coded(item(&format!("room {r}"), "ok", "token present on this computer"), "room_token"));
        } else {
            items.push(coded(item(&format!("room {r}"), "warn", "no token on this computer; `seogo setup --apply` creates it"), "room_token"));
        }
    }
    let v = Vars::of(ws, &cfg, &setup);
    if setup.server.autostart && autostart(&v).is_none() {
        let mut now = Vec::new();
        items.push(match crate::service::registered(&v.task) {
            Some(f) => {
                unit_action(ws, &v, false, &mut now);
                let f = crate::util::display_path(&f);
                if now.first().is_some_and(|a| a["status"] == "would") {
                    item(
                        "autostart",
                        "warn",
                        format!("{f} is there, but it is not started at login; `seogo doctor --fix` or `seogo setup --apply` turns it on"),
                    )
                } else {
                    item("autostart", "ok", format!("registered: {f}"))
                }
            }
            None => item("autostart", "info", "not registered on this computer; `seogo setup` shows what it would do, `seogo setup --apply` does it"),
        });
    }
    let state = load_state(&ws.root);
    match all_cmd_steps(&setup, &v) {
        Ok(steps) => {
            for s in steps {
                let i = match s.recorded(&state) {
                    Some((st, at)) if s.step == "autostart" && matches!(st.as_str(), "ok" | "done") && !is_there(ws, &s) => item(
                        "autostart",
                        "warn",
                        format!(
                            "set up on this computer {at}, but the task is not there any more; `seogo doctor --fix` or `seogo setup --apply` makes it again"
                        ),
                    ),
                    Some((st, at)) if st == "ok" || st == "done" => item(&s.step, "ok", format!("set up (recorded on this computer {at}; not re-run)")),
                    Some((st, at)) if st == "skipped" => item(&s.step, "info", format!("skipped on {at}: not installed on this computer")),
                    _ if s.optional => {
                        item(&s.step, "info", "not confirmed on this computer; `seogo setup` shows the commands, `seogo setup --apply` runs them")
                    }
                    _ => item(&s.step, "warn", "not confirmed on this computer; `seogo setup` shows the commands, `seogo setup --apply` runs them"),
                };
                items.push(if s.step.starts_with("client ") { coded(i, "client") } else { i });
            }
        }
        Err(e) => items.push(item("commands", "error", e)),
    }
    // the rest is said by the item before
    let at_login = items.iter().any(|i| i["check"] == "autostart" && i["status"] == "ok");
    if at_login && server_is(ws) == Ok(ServerIs::Off) {
        let why = port_problem(ws, &cfg).unwrap_or_else(|| "it is registered to start at login; `seogo doctor --fix` starts it now".into());
        items.push(item("server off", "warn", format!("no server of this folder runs: {why}")));
    }
    if let Some(sc) = &setup.schedule {
        match sc.runner.as_str() {
            "server" => items.push(server_schedule(&cfg, sc)),
            "os" if os_schedule(&v).is_none() => items.push(item("schedule", "info", "use the templates in adapters/os-scheduler for this OS")),
            "command" => {
                if let (Some(host), Ok(argv)) = (host, v.fill(&sc.register, false)) {
                    items.extend(connect::job_of_settings(&argv, host));
                }
            }
            _ => {}
        }
    }
    // managed blocks and storage
    match ensure_blocks(ws, true) {
        Ok(ch) if ch.is_empty() => items.push(item("git files", "ok", ".gitignore and .gitattributes blocks are current")),
        Ok(ch) => items.push(item("git files", "warn", format!("{} out of date; `seogo setup --apply` or `seogo sync` updates them", ch.join(", ")))),
        Err(e) => items.push(item("git files", "error", e)),
    }
    storage_items(ws, &setup, &mut items);
    finish_doctor(items)
}

/// Days after which a change that is not committed or pushed is a warning: a
/// daily run would have taken it twice.
const BACKUP_DAYS: i64 = 2;

/// What is only on this PC: changes of seogo that are not committed, and
/// commits that are not pushed, each with the age of the oldest. The remote is
/// not asked. Without git or an upstream branch there is nothing to say.
fn backup_items(ws: &Workspace, items: &mut Vec<Value>) {
    let git = |args: &[&str]| crate::git::git(&ws.root, args);
    if git(&["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        return;
    }
    match crate::commit::uncommitted(ws) {
        Ok(u) if u.files.is_empty() => {
            let mut i = waits("uncommitted", 0, None, u.note.as_deref().unwrap_or("every change of seogo is committed"));
            if u.note.is_some() {
                i["status"] = json!("info");
            }
            items.push(i);
        }
        Ok(crate::commit::Uncommitted { files, note, .. }) => {
            let oldest = files.values().flatten().filter_map(|t| crate::util::rfc3339_secs(t)).min();
            let names = files.keys().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if files.len() > 5 { ", ..." } else { "" };
            let n = files.len();
            let note = note.map_or(String::new(), |n| format!("; {n}"));
            items.push(waits(
                "uncommitted",
                n,
                oldest,
                &format!("{n} file(s) changed by seogo are not committed: {names}{more}; `seogo commit` commits them{note}"),
            ));
        }
        Err(e) => items.push(item("uncommitted", "warn", format!("could not be found out: {e}"))),
    }
    items.push(match crate::commit::last_failure(&ws.root) {
        None => item("commit failed", "ok", "the last commit of seogo did not fail"),
        Some(f) => {
            let text = |k: &str| crate::util::value_str(&f[k]);
            let times = if f["count"].as_u64().unwrap_or(1) > 1 { format!(", {} times since {}", text("count"), text("first")) } else { String::new() };
            item("commit failed", "warn", format!("the last commit of seogo failed ({}{times}): {}", text("last"), text("error")))
        }
    });
    items.push(match crate::commit::left_locks(&ws.root) {
        Ok(l) if !l.of_git.is_empty() => {
            let names = l.of_git.iter().map(|p| crate::util::display_path(p)).collect::<Vec<_>>().join(", ");
            item(
                "git locks",
                "warn",
                format!("left by a git that was ended? Nobody can commit while they are there: {names}. seogo does not touch them. When no git is running, look at `git status`. If it shows changes that nobody made: stop the seogo servers of this workspace, delete the locks, put those files back, start the servers again. If not: delete them"),
            )
        }
        Ok(l) if l.own > 0 => item(
            "git locks",
            "info",
            format!("{} file(s) commit-index* of a commit that was ended are in .seogo/local; they stop nothing, and a commit removes them after a day", l.own),
        ),
        Ok(_) => item("git locks", "ok", "no lock of git was left"),
        Err(e) => item("git locks", "warn", format!("could not be found out: {e}")),
    });
    let Ok(up) = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]) else { return };
    let seen = format!("as {up} was at the last fetch or push; the remote was not asked");
    // the author's date: a rebase makes every commit new
    match git(&["log", "--format=%at", "@{u}..HEAD"]) {
        Ok(t) => {
            let at: Vec<i64> = t.lines().filter_map(|l| l.trim().parse().ok()).collect();
            let what = match at.len() {
                0 => format!("every commit is pushed ({seen})"),
                n => format!("{n} commit(s) are not pushed ({seen}); `seogo sync --push` pushes them"),
            };
            items.push(waits("unpushed", at.len(), at.iter().min().copied(), &what));
        }
        Err(e) => items.push(item("unpushed", "warn", format!("could not be found out: {e}"))),
    }
    match crate::held::between(&ws.root, "@{u}", "HEAD") {
        Ok(v) => items.extend(v.iter().map(|(c, what)| item("held commit", "warn", crate::held::advice(c, what)))),
        Err(e) => items.push(item("held commit", "warn", format!("could not be found out: {e}"))),
    }
}

/// An item about `n` things that wait, the oldest since `oldest` (seconds since 1970).
pub(super) fn waits(name: &str, n: usize, oldest: Option<i64>, detail: &str) -> Value {
    let age = oldest.map(|t| (crate::util::now_secs() - t).max(0));
    let status = match age {
        _ if n == 0 => "ok",
        Some(a) if a >= BACKUP_DAYS * 86_400 => "warn",
        _ => "info",
    };
    let old = age.map_or(String::new(), |a| match a {
        172_800.. => format!("; the oldest is {} days old", a / 86_400),
        7200.. => format!("; the oldest is {} hours old", a / 3600),
        _ => format!("; the oldest is {} minutes old", a / 60),
    });
    let mut v = item(name, status, format!("{detail}{old}"));
    v["count"] = json!(n);
    if let Some(a) = age {
        v["oldest_seconds"] = json!(a);
    }
    v
}

/// What a slow or stuck server left behind: memory entries waiting in the
/// pending queue, files `seogo commit` keeps leaving out, and calls clients
/// reported as timed out or failed (last 7 days).
fn outage_items(ws: &Workspace, cfg: &Config, items: &mut Vec<Value>) {
    items.extend(crate::saver::doctor_items(&ws.root).into_iter().map(|(status, detail)| item("answered writes", status, detail)));
    if cfg.memory.is_some() {
        let p = crate::pending::list(&ws.root);
        let n = p["pending"].as_u64().unwrap_or(0);
        let tried = p["items"].as_array().map_or(0, |a| a.iter().filter(|i| i["attempts"].as_u64().unwrap_or(0) > 0).count());
        items.push(match (n, tried) {
            (0, _) => item("pending memory", "ok", "no memory entries waiting"),
            (n, 0) => item(
                "pending memory",
                "warn",
                format!("{n} entr(ies) waiting in .seogo/local/pending/; `seogo memory pending --apply` or the next server start writes them"),
            ),
            (n, t) => item(
                "pending memory",
                "warn",
                format!("{n} entr(ies) waiting in .seogo/local/pending/, {t} failed again when applied; `seogo memory pending` shows the errors"),
            ),
        });
    }
    let mut skipped = crate::commit::commit_skipped(&ws.root);
    let all = skipped.len();
    skipped.retain(|_, v| v["why"] != crate::commit::KEPT_OUT);
    // left out on purpose: nobody has to commit or revert anything
    if skipped.len() < all
        && let Ok(s) = ws.snapshot()
    {
        let texts = crate::ingit::problems(&s, ws);
        if !texts.is_empty() {
            items.push(item(
                "kept out of git",
                "warn",
                format!("{}. If they belong in git, set `local_only = false` for their kind in seogo.toml", texts.join(". ")),
            ));
        }
    }
    if skipped.is_empty() {
        items.push(item("commit skipped", "ok", "the last commit left no file out"));
    } else {
        let last = skipped.values().filter_map(|v| v["last"].as_str()).max().unwrap_or("").chars().take(10).collect::<String>();
        let list: Vec<String> = skipped.iter().take(10).map(|(p, v)| format!("{p} ({})", v["why"].as_str().unwrap_or(""))).collect();
        items.push(item(
            "commit skipped",
            "warn",
            format!(
                "{} file(s) left out of commits, last on {last}: {}{}; commit or revert the other change, then `seogo commit`",
                skipped.len(),
                list.join(", "),
                if skipped.len() > 10 { ", ..." } else { "" }
            ),
        ));
    }
    backup_items(ws, items);
    if let Some((all, open, bytes)) = crate::newface::kept(ws) {
        let size = crate::util::size_text(bytes);
        let text = format!(
            "{all} begun with `seogo newface`, {open} of them not finished, {size} on this PC; `seogo newface show` lists them, and `seogo newface remove <number>` deletes one after it is asked"
        );
        items.push(item("new people", "info", text));
    }
    let Some(dir) = crate::calllog::default_dir() else {
        items.push(item("incidents", "info", "the call log is off (SEOGO_LOG=off), so are incidents"));
        return;
    };
    let since = crate::incident::days_ago(7);
    let inc = crate::incident::recent(&dir, &ws.root, &since);
    if inc.is_empty() {
        items.push(item("incidents", "ok", "no client-reported timeouts or errors in the last 7 days"));
    } else {
        let timeouts = inc.iter().filter(|v| v["kind"] == "timeout").count();
        let last = inc.iter().filter_map(|v| v["ts"].as_str()).max().unwrap_or("");
        items.push(item(
            "incidents",
            "info",
            format!(
                "{} client-reported in the last 7 days ({timeouts} timeout(s), {} error(s)), last {last}; see {}",
                inc.len(),
                inc.len() - timeouts,
                crate::util::display_path(&dir)
            ),
        ));
    }
}

/// The committed copy of a sqlite memory store: what the next commit adds,
/// conflicts, and anything that keeps it out of git.
fn export_items(ws: &Workspace, cfg: &Config, m: &crate::config::MemoryConfig, items: &mut Vec<Value>) {
    const NAME: &str = "memory export";
    let Some(dir) = m.export_dir() else { return };
    let git = |args: &[&str]| crate::git::git(&ws.root, args);
    let in_git = git(&["rev-parse", "--git-dir"]).is_ok();
    let before = items.len();
    let mut entries = 0;
    match ws.memory().and_then(|s| s.map_or(Ok(None), |s| s.backend.export(true).map(|r| r.zip(s.backend.export_status())))) {
        Ok(Some((r, st))) => {
            entries = r.current.len();
            for c in &st.conflicts {
                items.push(item(
                    NAME,
                    "warn",
                    format!("{} ({}); if that is wrong, update {} with the right text", c.describe(), &c.at[..10.min(c.at.len())], c.id),
                ));
            }
            for p in &r.problems {
                items.push(item(NAME, "warn", format!("{dir}: {p}")));
            }
            for n in &r.notes {
                items.push(item(NAME, "warn", n.clone()));
            }
            if in_git && !r.written.is_empty() {
                items.push(item(
                    NAME,
                    "info",
                    format!("{} entr(ies) are not in {dir}/ yet; `seogo commit` or `seogo sync` writes and commits them", r.written.len()),
                ));
            }
        }
        Ok(None) => {}
        Err(e) => items.push(item(NAME, "error", e)),
    }
    if !in_git {
        return;
    }
    if crate::commit::export_ignored(&ws.root, &dir) {
        items.push(item(
            NAME,
            "warn",
            format!("git ignores {dir}/, so memory is not committed; change the ignore rule (`git check-ignore -v {dir}/x/x.md` shows it)"),
        ));
    }
    if git(&["ls-files", "--", &m.path]).is_ok_and(|o| !o.is_empty()) {
        items.push(item(
            NAME,
            "warn",
            format!("the database {} is tracked by git, which cannot merge it; run `seogo commit`, then `git rm --cached {}` and commit that", m.path, m.path),
        ));
    }
    if items.len() == before {
        items.push(item(NAME, "ok", format!("all {entries} entries are in {dir}/")));
    }
    if let Some(note) = crate::commit::export_auto_included(&ws.root, cfg, &dir) {
        items.push(item(NAME, "info", note));
    }
}

pub(super) fn server_schedule(cfg: &Config, sc: &ScheduleSetup) -> Value {
    match &cfg.commit.schedule {
        Some(s) if s.enabled && s.at == sc.commit_at => item("schedule", "ok", format!("the HTTP server commits daily at {}, while it runs", sc.commit_at)),
        _ => item("schedule", "warn", format!("set [commit.schedule] enabled = true, at = \"{}\" in the workspace config", sc.commit_at)),
    }
}

fn storage_items(ws: &Workspace, setup: &Setup, items: &mut Vec<Value>) {
    let in_git = crate::git::git(&ws.root, &["rev-parse", "--git-dir"]).is_ok();
    let classified = classify(ws, setup);
    if in_git {
        let tracked: std::collections::HashSet<String> =
            crate::git::git_names(&ws.root, &["ls-files", "-z"]).map(|v| v.into_iter().collect()).unwrap_or_default();
        let wrong: Vec<&str> = classified.iter().filter(|(f, st, _)| st == "exclude" && tracked.contains(f)).map(|(f, _, _)| f.as_str()).collect();
        if !wrong.is_empty() {
            items.push(item(
                "storage",
                "error",
                format!(
                    "{} file(s) are excluded by the rules but committed (git rm --cached keeps them on disk): {}",
                    wrong.len(),
                    wrong.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        if setup.resources.tracking.iter().any(|r| r.store == "lfs") {
            items.push(if lfs_hooked(&ws.root) {
                item("git lfs", "ok", "git lfs hooks are installed in this clone")
            } else {
                item("git lfs", "warn", "rules use lfs; `seogo setup --apply` runs `git lfs install --local` (git-lfs must be installed)")
            });
        }
    }
    let count = |s: &str| classified.iter().filter(|(_, st, _)| st == s).count();
    items.push(item("storage", "info", format!("files: {} in git, {} in lfs, {} excluded (this computer only)", count("git"), count("lfs"), count("exclude"))));
    // registered resources that are not on this PC
    if let (Ok(cfg), Ok(s)) = (ws.config(), ws.snapshot())
        && let Some(rc) = &cfg.resources
    {
        let missing: Vec<String> = s
            .graph
            .of_type(&rc.node_type)
            .filter(|(_, n)| n.get_str("status") == "active" && !ws.root.join(n.get_str("path")).is_file())
            .map(|(_, n)| format!("{} {}", n.id, n.get_str("path")))
            .collect();
        if !missing.is_empty() {
            items.push(item(
                "resources",
                "info",
                format!("{} registered file(s) missing on this computer: {}", missing.len(), missing.iter().take(10).cloned().collect::<Vec<_>>().join(", ")),
            ));
        }
    }
    if setup.resources.mirror.as_ref().is_some_and(|m| m.enabled) {
        items.push(match mirror_dir(&ws.root) {
            Ok(Some(d)) if d.is_dir() => {
                let last = last_mirror(&ws.root).unwrap_or_default();
                let mut wrong: Vec<String> = last["error"].as_str().map(|e| format!("it is not complete: {e}")).into_iter().collect();
                if let Some(n) = last["differ"].as_u64().filter(|n| *n > 0) {
                    wrong.push(format!("{n} file(s) differ on the two sides, and none is overwritten: delete the wrong one"));
                }
                let dir = crate::util::display_path(&d);
                if wrong.is_empty() {
                    item("mirror", "ok", dir)
                } else {
                    let time = last["time"].as_str().unwrap_or("?");
                    item("mirror", "warn", format!("{dir}, last run {time}: {}. `seogo mirror` runs it again and names the files", wrong.join("; ")))
                }
            }
            Ok(Some(d)) => item("mirror", "warn", format!("{} is not reachable", crate::util::display_path(&d))),
            Ok(None) => item("mirror", "info", format!("no [mirror] path in {}", crate::util::display_path(&crate::local::path(&ws.root)))),
            Err(e) => item("mirror", "error", e),
        });
    }
}

/// git lfs hooks in this clone (works in worktrees and subfolder workspaces).
pub(super) fn lfs_hooked(root: &Path) -> bool {
    crate::git::git(root, &["rev-parse", "--git-path", "hooks/pre-push"])
        .map(|p| {
            let p = PathBuf::from(p);
            let p = if p.is_absolute() { p } else { root.join(p) };
            std::fs::read_to_string(p).is_ok_and(|t| t.contains("git lfs") || t.contains("git-lfs"))
        })
        .unwrap_or(false)
}

/// Where this PC logs tool calls and what the last 24 hours show: a warning
/// for server-side failures and for slow or unfinished calls.
pub fn call_log_item(dir: Option<&Path>) -> Value {
    let Some(dir) = dir else { return item("call log", "info", "off (SEOGO_LOG=off)") };
    let r = crate::calllog::recent(dir, 24);
    let mut detail = format!(
        "{}; last 24 h: {} calls, {} failed ({} not caused by the request), {} slow (10 s or more, or unfinished)",
        crate::util::display_path(dir),
        r.calls,
        r.failed,
        r.server_failed,
        r.slow
    );
    if let Some(l) = &r.last {
        detail.push_str(&format!("; newest: {l}"));
    }
    // no call waited on a slow watcher reload, so it is not a slow call; but
    // during a long one reads answered from old files, which is a warning
    if r.slow_applies > 0 {
        detail.push_str(&format!("; {} slow file reloads by the watcher (not calls)", r.slow_applies));
        if let Some(l) = &r.last_apply {
            detail.push_str(&format!(", newest: {l}"));
        }
    }
    if r.long_reloads > 0 {
        detail.push_str(&format!(
            "; {} reload(s) took {} s or more: reads missed outside changes meanwhile (see the `watch` item and the steps in the log)",
            r.long_reloads,
            crate::calllog::LONG_RELOAD_MS / 1000
        ));
    }
    item("call log", if r.server_failed > 0 || r.slow > 0 || r.long_reloads > 0 { "warn" } else { "ok" }, detail)
}

/// What the running HTTP server says of itself (from its /health). Its file
/// watcher: watching or checking every call, changes waiting, the last apply,
/// overflows and errors; a warning when it falls behind or runs at low
/// priority. And whether it cannot answer writes first yet. A stdio
/// server is not asked (its watcher is in the call log).
pub fn server_items(cfg: &crate::config::Config) -> Vec<Value> {
    let port = cfg.server.port;
    let Some(token) = crate::client::read_token(&cfg.server.token_file) else {
        return vec![item("watch", "info", "no server token on this computer; the watcher runs inside `seogo serve`")];
    };
    let health =
        crate::client::get_with_token(port, &token, &format!("/health/{token}"), std::time::Duration::from_millis(300), std::time::Duration::from_secs(10));
    let Ok((200, body)) = health else {
        return vec![item("watch", "info", format!("no server answers on port {port}; a stdio server records its applies in the call log"))];
    };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    std::iter::once(watch_report(&v)).chain(writes_report(&v)).collect()
}

/// The `answered writes` item for a server's /health answer, when it cannot save them, or not accept any yet.
pub fn writes_report(v: &Value) -> Option<Value> {
    let why = v["writes"]["last_error"].as_str().unwrap_or_default();
    let (status, what) = match v["writes"]["state"].as_str() {
        Some("starting") => ("warn", "the server answers writes only when they are in the files, until it has their log; it goes on trying"),
        Some("failing") => ("warn", "the server cannot put answered writes into the files. They are safe in its log, and it goes on trying"),
        Some("stuck") => ("error", "the server cannot put answered writes into the files, for long or for many. They are safe in its log"),
        _ => return None,
    };
    Some(item("answered writes", status, format!("{what}: {why}")))
}

/// The `watch` item for a server's /health answer.
pub fn watch_report(v: &Value) -> Value {
    let w = &v["watch"];
    if !w.is_object() {
        return item("watch", "info", "the running server has no file watcher (older seogo)");
    }
    let watching = w["mode"] == "watching";
    let mut detail = format!(
        "{}{}; {} changes waiting; last apply {} ({} ms); {} overflows, {} errors",
        w["mode"].as_str().unwrap_or("?"),
        w["fallback_reason"].as_str().map(|r| format!(" ({r})")).unwrap_or_default(),
        w["pending_changes"].as_u64().unwrap_or(0),
        w["last_apply"].as_str().unwrap_or("never"),
        w["last_apply_ms"].as_f64().unwrap_or(0.0),
        w["overflows"].as_u64().unwrap_or(0),
        w["errors"].as_u64().unwrap_or(0),
    );
    if let Some(e) = w["last_error"].as_str() {
        detail.push_str(&format!("; last error: {e}"));
    }
    let long = crate::calllog::LONG_RELOAD_MS;
    let mut behind = false;
    if let Some(ms) = w["oldest_waiting_ms"].as_u64().filter(|ms| *ms >= 2 * long) {
        detail.push_str(&format!("; a change has waited {} s", ms / 1000));
        behind = true;
    }
    if w["last_apply_ms"].as_f64().is_some_and(|ms| ms >= long as f64) {
        detail.push_str(&format!("; the last apply took {} s or more, and reads miss outside changes until it ends", long / 1000));
        behind = true;
    }
    if v["priority"].as_object().is_some_and(|p| p.values().any(|x| x == "low")) {
        detail.push_str("; the server runs at low priority (SEOGO_PRIORITY=inherit?), so it hardly runs while other programs are busy");
        behind = true;
    }
    let off = w["fallback_reason"].as_str().is_some_and(|r| r.starts_with("turned off"));
    item("watch", if (watching || off) && !behind { "ok" } else { "warn" }, detail)
}

/// The same item with a code of its own, where its name is not the same for every
/// folder and PC. The code stays what it is: programs and the sentences go by it.
fn coded(mut item: Value, code: &str) -> Value {
    item["code"] = json!(code);
    item
}

fn finish_doctor(mut items: Vec<Value>) -> Value {
    for i in items.iter_mut().filter(|i| i["code"].is_null()) {
        i["code"] = json!(crate::mend::code_of(&crate::util::value_str(&i["check"])));
    }
    // whoever reads this knows these four: another word is something to look at, never nothing
    for i in items.iter_mut().filter(|i| !matches!(i["status"].as_str(), Some("ok" | "info" | "warn" | "error"))) {
        i["status"] = json!("warn");
    }
    let ok = !items.iter().any(|i| i["status"] == "error");
    let warnings = items.iter().filter(|i| i["status"] == "warn").count();
    json!({"ok": ok, "warnings": warnings, "items": items})
}

/// Whether what this PC noted as set up is there: somebody may have deleted the
/// task since. The check of the step only looks. One that cannot be asked, or
/// not soon, says nothing against the note.
pub(super) fn is_there(ws: &Workspace, s: &CmdStep) -> bool {
    let Some((prog, args)) = s.check.split_first() else { return true };
    let mut cmd = std::process::Command::new(prog);
    // with it a task that is not there has another code than a refusal
    cmd.args(args).arg("/HRESULT").current_dir(&ws.root);
    !crate::util::run_command(cmd, LOOK_TIMEOUT).is_ok_and(|out| out.code == Some(NO_SUCH_TASK))
}

/// Longest a look at the tasks of Windows may take: the daily summary waits for it.
const LOOK_TIMEOUT: Duration = Duration::from_secs(10);

/// 0x80070002, the file was not found.
const NO_SUCH_TASK: i32 = -2_147_024_894;
