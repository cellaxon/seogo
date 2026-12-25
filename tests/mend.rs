//! `seogo doctor` in plain words and `seogo doctor --fix`; the check in `seogo summary`.
mod common;
#[path = "common/repository.rs"]
mod repository;
#[path = "common/running.rs"]
mod running;

use repository::{git, repository};
use seogo::{mend, pending, setup, tools};
use serde_json::{Value, json};

const LOG: &str = ".seogo/local/audit.jsonl";

/// A repository with a setup.toml that is committed; this PC has no tokens yet.
fn workspace(more: &str) -> common::Fx {
    let fx = repository();
    fx.write(".seogo/setup.toml", &format!("schema_version = 1\nrooms = [\"HR\"]\n{more}"));
    git(fx.root(), &["add", "-A"]);
    git(fx.root(), &["commit", "-q", "-m", "setup"]);
    fx
}

fn remember(fx: &common::Fx, text: &str) {
    let caller = common::hr();
    let memory = tools::NewMemory { owner: "0001", text, caller: Some(&caller), ..Default::default() };
    tools::memory_add(&fx.ws, memory).unwrap();
}

/// What seogo wrote so far was written days ago.
fn long_ago(fx: &common::Fx) {
    let today = &seogo::util::now_rfc3339()[..10];
    let before = &seogo::util::rfc3339_days_ago(4)[..10];
    fx.write(LOG, &fx.read(LOG).replace(&format!("\"time\":\"{today}"), &format!("\"time\":\"{before}")));
}

fn wait(fx: &common::Fx, text: &str) {
    let e =
        pending::MemoryEntry { owner: "0002".into(), text: text.into(), date: "2026-05-02".into(), room: "HR".into(), actor: "t".into(), ..Default::default() };
    pending::enqueue(fx.root(), &e, "the lock was held").unwrap();
}

fn codes(v: &Value) -> Vec<String> {
    v["fixes"].as_array().unwrap().iter().map(|f| f["code"].as_str().unwrap().to_string()).collect()
}

fn status(fx: &common::Fx, code: &str) -> String {
    let d = setup::doctor(&fx.ws);
    d["items"].as_array().unwrap().iter().find(|i| i["code"] == code).unwrap_or_else(|| panic!("{code}: {d}"))["status"].as_str().unwrap().to_string()
}

#[test]
fn what_is_shown_is_fixed_and_doing_it_again_changes_nothing() {
    let fx = workspace("");
    remember(&fx, "Likes tea.");
    long_ago(&fx);
    wait(&fx, "Reads at night.");
    let all = ["uncommitted", "git_files", "server_token", "room_token", "pending_memory"];
    for c in all {
        assert_eq!(status(&fx, c), "warn", "{c}");
    }
    let (log, head) = (fx.read(LOG), git(fx.root(), &["rev-parse", "HEAD"]));
    let plan = mend::plan(&fx.ws).unwrap();
    assert_eq!(codes(&plan), all, "{plan}");
    assert!(fx.read(LOG) == log && !fx.token_dir().join("token").exists() && pending::files(fx.root()).len() == 1, "the plan changes nothing");
    // a wrong code does nothing, and shows what there is
    let v = mend::apply(&fx.ws, "0123").unwrap();
    assert!(v["ok"] == false && v["applied"] == false && v["plan"] == plan["plan"], "{v}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);

    let code = plan["plan"].as_str().unwrap();
    let v = mend::apply(&fx.ws, code).unwrap();
    assert!(v["ok"] == true && v["fixes"].as_array().unwrap().iter().all(|f| f["status"] == "done"), "{v}");
    for c in ["git_files", "server_token", "room_token", "pending_memory"] {
        assert_eq!(status(&fx, c), "ok", "{c}");
    }
    // the commit holds what was shown, not what another fix wrote after it
    let log = git(fx.root(), &["log", "-p", "--format=%s", &format!("{head}..HEAD")]);
    assert!(log.contains("Likes tea.") && !log.contains("Reads at night.") && log.contains(".gitignore"), "{log}");
    let token = std::fs::read_to_string(fx.token_dir().join("token")).unwrap();
    for text in [v.to_string(), mend::fix_text(&v, Some("ko")), plan.to_string()] {
        assert!(!text.contains(token.trim()), "a token is never shown");
    }
    // again: nothing is left to do
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let v = mend::apply(&fx.ws, code).unwrap();
    assert!(v["ok"] == true && codes(&v).is_empty() && v["plan"].is_null(), "{v}");
    assert_eq!((git(fx.root(), &["rev-parse", "HEAD"]), std::fs::read_to_string(fx.token_dir().join("token")).unwrap()), (head, token));
}

/// A yes is about the text that was shown.
#[test]
fn a_file_that_changes_after_it_was_shown_is_shown_again() {
    let fx = workspace("");
    remember(&fx, "Likes tea.");
    long_ago(&fx);
    let plan = mend::plan(&fx.ws).unwrap();
    remember(&fx, "Likes coffee.");
    let head = git(fx.root(), &["rev-parse", "HEAD"]);
    let v = mend::apply(&fx.ws, plan["plan"].as_str().unwrap()).unwrap();
    assert!(v["ok"] == false && v["applied"] == false && v["plan"].is_string() && v["plan"] != plan["plan"], "{v}");
    assert_eq!(git(fx.root(), &["rev-parse", "HEAD"]), head);
    assert!(!fx.token_dir().join("token").exists(), "the other fixes wait too");
    // that is no commit that failed
    assert_eq!(status(&fx, "commit_failed"), "ok");
    assert!(mend::fix_text(&v, None).contains("nothing was done"));
}

/// The commit of the next night takes what was written today.
#[test]
fn what_was_written_today_is_no_problem() {
    let fx = workspace("");
    remember(&fx, "Likes tea.");
    assert!(!codes(&mend::plan(&fx.ws).unwrap()).contains(&"uncommitted".to_string()));
}

/// What somebody is changing is for that person.
#[test]
fn a_file_that_somebody_edits_is_left_alone() {
    let fx = workspace("");
    let mine = fx.read(".gitignore") + "*.tmp\n";
    fx.write(".gitignore", &mine);
    let plan = mend::plan(&fx.ws).unwrap();
    let files = &plan["fixes"].as_array().unwrap().iter().find(|f| f["code"] == "git_files").map(|f| f["names"].clone()).unwrap_or(json!([]));
    assert!(!files.to_string().contains("gitignore"), "{plan}");
    mend::apply(&fx.ws, plan["plan"].as_str().unwrap()).unwrap();
    assert_eq!(fx.read(".gitignore"), mine);
    let v = setup::doctor(&fx.ws);
    let text = mend::text(&v, &mend::plan(&fx.ws).unwrap(), None);
    assert!(text.contains("somebody is changing the file"), "{text}");
}

#[test]
fn the_text_has_three_parts_in_each_language() {
    let fx = workspace("");
    wait(&fx, "Reads at night.");
    fx.write("people.jsonl", &(fx.read("people.jsonl") + "{\"half\": \n"));
    let (d, plan) = (setup::doctor(&fx.ws), mend::plan(&fx.ws).unwrap());
    for lang in seogo::summary::text::languages() {
        let t = mend::text(&d, &plan, Some(lang));
        let parts: Vec<&str> = t.lines().filter(|l| l.starts_with("**")).collect();
        assert!(parts.len() == 2 && t.contains("doctor --fix`"), "{lang}: {t}");
        // no name of a sentence, and nothing that --fix does is said to a person
        for no in ["doctor.", "fix.", "check.", "{n}", "{names}"] {
            assert!(!t.contains(no), "{lang}: {no}: {t}");
        }
        assert_eq!(t.lines().filter(|l| l.starts_with("- ")).count(), plan["fixes"].as_array().unwrap().len() + 1, "{lang}: {t}");
        assert!(mend::fix_text(&plan, Some(lang)).contains(plan["plan"].as_str().unwrap()));
    }
    // several items with one sentence say which one each is about, and what to do
    let room = |r: &str| json!({"check": format!("room {r}"), "code": "room_unknown", "status": "error", "detail": "not in [[permissions.rooms]]"});
    let v = json!({"items": [room("HR"), room("Design")]});
    for (lang, next, ask) in
        [("en", "Ask your agent to give this room", "show this text to your agent"), ("ko", "`seogo.toml`", "\u{c5d0}\u{c774}\u{c804}\u{d2b8}")]
    {
        let t = mend::text(&v, &json!({}), Some(lang));
        assert!(t.contains("(`HR`)\n  ") && t.contains("(`Design`)\n  ") && t.matches(next).count() == 2, "{t}");
        // one that has no next step is for the agent
        let one = json!({"items": [{"check": "persona", "code": "persona", "status": "warn", "detail": "x"}]});
        assert!(!t.contains("Where no next step") && mend::text(&one, &json!({}), Some(lang)).contains(ask), "{lang}");
    }
    // a code that has no sentence yet: the English text of the item
    let v = json!({"items": [{"check": "a new one", "code": "a_new_one", "status": "warn", "detail": "Look at it."}]});
    assert!(mend::text(&v, &json!({}), Some("ko")).contains("- `a new one`: `Look at it.`"));
    // rooms without a chat are for information, and never one of the fixes
    let v = json!({"items": [{"check": "x", "code": "rooms_without_chat", "status": "info", "count": 3, "detail": "d"}]});
    let t = mend::text(&v, &json!({}), None);
    assert!(t.contains("Nothing to fix") && t.contains("Rooms without a chat: 3. `seogo setup --open-chats`"), "{t}");
}

/// The start at login is shown with what runs. (Never carried out here: it would be registered on this PC.)
#[test]
fn the_start_at_login_shows_its_commands() {
    let fx = workspace("[server]\nautostart = true\n");
    // (a server of this PC may have the port of the fixture)
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("port = 47821", &format!("port = {free}")));
    let plan = mend::plan(&fx.ws).unwrap();
    let f = plan["fixes"].as_array().unwrap().iter().find(|f| f["code"] == "autostart").cloned();
    if cfg!(windows) {
        let f = f.unwrap_or_else(|| panic!("{plan}"));
        assert!(f["steps"][0]["commands"].to_string().contains("schtasks"), "{f}");
        let t = mend::fix_text(&plan, None);
        assert!(t.contains("schtasks") && t.contains("at every login"), "{t}");
        let t = mend::text(&json!({"items": []}), &plan, None);
        assert!(!t.contains("schtasks") && t.contains("at every login"), "{t}");
    }
}

/// Without a terminal nobody can say yes: the plan is shown, and nothing is done.
#[test]
fn the_command_asks_first() {
    let fx = workspace("");
    let (code, out, err) = running::run(&fx, &["doctor", "--fix", "--lang", "en"], "y\n");
    let text = out.as_str().unwrap_or_default();
    assert!(code == 0 && text.contains("Can be fixed") && !fx.token_dir().join("token").exists(), "{code} {out} {err}");
    let (_, v, _) = running::run(&fx, &["doctor", "--fix", "--format", "json"], "");
    let (code, v, err) = running::run(&fx, &["doctor", "--fix", "--plan", v["plan"].as_str().unwrap(), "--format", "json"], "");
    assert!(code == 0 && v["applied"] == true && fx.token_dir().join("token").exists(), "{v} {err}");
    let (code, _, _) = running::run(&fx, &["doctor", "--fix", "--plan", "0123"], "");
    assert_eq!(code, 0, "nothing is left to do");
    assert_ne!(running::run(&fx, &["doctor", "--plan", "0123"], "").0, 0, "--plan needs --fix");
    let (_, v, _) = running::run(&fx, &["doctor"], "");
    assert!(v["items"].as_array().unwrap().iter().all(|i| i["code"].as_str().is_some_and(|c| !c.is_empty() && !c.contains(' '))), "{v}");
    assert!(running::run(&fx, &["doctor", "--format", "text", "--lang", "en"], "").1.as_str().unwrap().contains("Good: "));
}

/// The report of the night has the check of the server, and says when there is none.
#[test]
fn the_summary_asks_the_server_for_the_check() {
    let fx = workspace("");
    wait(&fx, "Reads at night.");
    let summary = || running::run(&fx, &["summary", "--format", "json"], "").1;
    let v = summary();
    assert_eq!(v["check"], json!({"state": "none", "why": "no_server"}), "{v}");
    let has = |v: &Value, code: &str| v["attention"].as_array().unwrap().iter().any(|a| a["code"] == code);
    // as many as `seogo doctor --fix` shows
    let same = |v: &Value| assert_eq!(v["fixable"], codes(&mend::plan(&fx.ws).unwrap()).len(), "{v}");
    assert!(has(&v, "pending_memory") && has(&v, "server_token") && v["fixable"] == 4, "{v}");
    same(&v);
    remember(&fx, "Likes tea.");
    long_ago(&fx);
    let v = summary();
    assert!(has(&v, "not_committed") && v["fixable"] == 5, "{v}");
    same(&v);
    let (server, _) = running::serve(&fx);
    let v = summary();
    same(&v);
    assert!(v["check"]["state"] == "now" && v["check"]["errors"] == 0 && fx.root().join(".seogo/local/check-last.json").is_file(), "{v}");
    fx.write("people.jsonl", &(fx.read("people.jsonl") + "{\"half\": \n"));
    let v = summary();
    assert!(v["check"]["state"] == "now" && has(&v, "check_errors"), "{v}");
    let (_, text, _) = running::run(&fx, &["summary", "--lang", "en"], "");
    assert!(text.as_str().unwrap().contains("The check of the folder found errors: 1."), "{text}");
    drop(server);
    // this seogo is too old for the folder: --fix does nothing, and nothing is promised
    fx.write(".seogo/setup.toml", "schema_version = 1\nmin_seogo = \"99.0.0\"\nrooms = [\"HR\"]\n[server]\nautostart = true\n");
    assert_eq!(summary()["fixable"], 0);
    assert!(codes(&mend::plan(&fx.ws).unwrap()).is_empty());
}
