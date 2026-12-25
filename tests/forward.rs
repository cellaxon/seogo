//! The command line hands calls to the running server, and a numbered write
//! (`request_id`) happens once whatever goes wrong on the way.
mod common;
#[path = "common/running.rs"]
mod running;
use running::*;
use serde_json::{Value, json};
use std::io::{Read as _, Write as _};
use std::net::TcpStream;

#[test]
fn calls_go_through_the_server_with_the_same_answers() {
    let fx = common::fixture();
    let direct = call(&fx, "node_get", &json!({"id": "0001"}), &[]);
    let refused = call(&fx, "wiki_page_create", &json!({"title": "No", "text": "x", "room": "HR", "actor": "t"}), &[]);
    let bad_token = call(&fx, "memory_add", &json!({"id": "0001", "text": "x", "room": "HR", "room_token": "wrong-token-0123456", "actor": "t"}), &[]);
    let gated = hr(&fx, json!({"id": "0003", "reason": "moved"}));
    let approval = call(&fx, "node_end", &gated, &[]);
    assert_eq!((direct.0, refused.0, bad_token.0, approval.0), (0, 1, 1, 0));
    assert!(approval.1["confirmation_required"].is_string(), "{}", approval.1);
    let direct_log = log(&fx, "node_get", 1);
    assert_eq!((direct_log[0]["transport"].as_str(), direct_log[0]["client"].as_str()), (Some("call"), Some("cli")));

    let (_s, _) = serve(&fx);
    assert_eq!(call(&fx, "node_get", &json!({"id": "0001"}), &[]), direct);
    assert_eq!(call(&fx, "wiki_page_create", &json!({"title": "No", "text": "x", "room": "HR", "actor": "t"}), &[]).1, refused.1);
    assert_eq!(
        call(&fx, "memory_add", &json!({"id": "0001", "text": "x", "room": "HR", "room_token": "wrong-token-0123456", "actor": "t"}), &[]).1,
        bad_token.1
    );
    // a gated change needs the same approval, and a code nobody approved is not enough
    let again = call(&fx, "node_end", &gated, &[]);
    assert_eq!(again.1["confirm"], approval.1["confirm"]);
    let mut confirmed = gated.clone();
    confirmed["confirm"] = again.1["confirm"].clone();
    let (code, v, _) = call(&fx, "node_end", &confirmed, &[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("approval_required")), "{v}");

    let (code, v, err) = call(&fx, "wiki_page_create", &page(&fx, "Through"), &[]);
    assert_eq!(code, 0, "{v} {err}");
    assert!(v["request_id"].as_str().is_some_and(|i| i.len() >= 8), "{v}");
    let l = log(&fx, "wiki_page_create", 3);
    let l = l.last().unwrap();
    assert_eq!((l["transport"].as_str(), l["client"].as_str(), l["wrote"].as_bool()), (Some("http"), Some("cli"), Some(true)), "{l}");
    assert_eq!(l["seogo"], env!("CARGO_PKG_VERSION"));
    // --direct leaves the server alone
    let (code, _, _) = call(&fx, "wiki_page_create", &page(&fx, "Around"), &["--direct"]);
    assert_eq!(code, 0);
    assert_eq!(log(&fx, "wiki_page_create", 4).last().unwrap()["transport"], "call");

    // memory add: the same answer shape and source as without a server
    let (code, v, err) = run(&fx, &[ADD, &["Likes tea."]].concat(), "");
    assert_eq!(code, 0, "{v} {err}");
    assert_eq!(v["item"]["source"], "cli:R1:t", "{v}");
    assert_eq!(log(&fx, "memory_add", 3).last().unwrap()["client"], "cli");
    let (code, v, _) = run(&fx, &[ADD, &["Likes tea.", "--dry-run"]].concat(), "");
    assert_eq!((code, v["duplicate"].as_bool()), (0, Some(true)), "{v}");
    let (code, _, err) = run(&fx, &[ADD, &["passcode: 1234"]].concat(), "");
    assert!(code == 1 && err.contains("refused"), "{err}");
    assert_eq!(pending(&fx), 0);
}

#[test]
fn without_a_server_the_command_does_it_itself() {
    let fx = common::fixture();
    // the state file of a server that was killed
    std::fs::create_dir_all(fx.dir.path().join("state")).unwrap();
    std::fs::write(state_file(&fx, "json"), json!({"port": 1}).to_string()).unwrap();
    std::fs::write(state_file(&fx, "lock"), "").unwrap();
    let args = page(&fx, "Alone");
    let (code, v, err) = call(&fx, "wiki_page_create", &args, &["--request-id", "alone-0001"]);
    assert_eq!((code, v["request_id"].as_str()), (0, Some("alone-0001")), "{v} {err}");
    let (code, again, _) = call(&fx, "wiki_page_create", &args, &["--request-id", "alone-0001"]);
    assert_eq!((code, again["repeated"].as_bool(), &again["changed"]), (0, Some(true), &v["changed"]));
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
    // reads take no number, and two different ones are a mistake
    assert_eq!(call(&fx, "node_get", &json!({"id": "0001"}), &["--request-id", "alone-0002"]).0, 1);
    assert_eq!(call(&fx, "wiki_ingest", &json!({"request_id": "alone-0003"}), &["--request-id", "alone-0002"]).0, 1);
    let (_, v, _) = call(&fx, "wiki_page_create", &args, &["--request-id", "short"]);
    assert_eq!(v["error"]["code"], "invalid_argument", "{v}");
}

/// The server writes, but its answer never arrives.
#[test]
fn a_lost_answer_is_reported_and_the_same_number_gets_it() {
    let fx = common::fixture();
    let (s, port) = serve(&fx);
    // in front of it, something that passes the request on and drops the answer
    let token = token(&fx);
    other_program(&fx, move |hello, mut c| {
        let nonce = hello.split_whitespace().nth(1).unwrap().strip_prefix("/hello?nonce=").unwrap().to_string();
        let own = c.local_addr().unwrap().port();
        respond(c.try_clone().unwrap(), 200, &json!({"proof": seogo::client::proof(&token, &nonce, own)}));
        let request = read_http(&mut c);
        let mut up = TcpStream::connect(("127.0.0.1", port)).unwrap();
        up.write_all(request.replace("Host: 127.0.0.1:", &format!("Host: 127.0.0.1:{port}\r\nX-Was: ")).as_bytes()).unwrap();
        let _ = up.read_to_end(&mut Vec::new());
    });
    let args = page(&fx, "Lost");
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("no_answer")), "{v}");
    let id = v["request_id"].as_str().unwrap().to_string();
    assert!(v["error"]["hint"].as_str().unwrap().contains(&format!("--request-id {id}")), "{v}");
    assert_eq!(audited(&fx, "wiki_page_create"), 1, "the server wrote it, the command did not");
    // memory: queued under its number, and not added again from the queue
    let (code, v, err) = run(&fx, &[ADD, &["Lost answer."]].concat(), "");
    assert!(code == 0 || code == 2, "{v} {err}");
    // the server is gone: the same number finds the answer without it
    drop(s);
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &["--request-id", &id]);
    assert_eq!((code, v["repeated"].as_bool()), (0, Some(true)), "{v}");
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
    run(&fx, &["memory", "pending", "--apply"], "");
    assert_eq!((memories(&fx, "Lost answer."), pending(&fx)), (1, 0));
}

#[test]
fn a_stuck_server_is_never_written_around() {
    let fx = common::fixture();
    let held = std::sync::Mutex::new(Vec::new());
    let lock = fake(&fx, move |_, s| held.lock().unwrap().push(s));
    let args = page(&fx, "Stuck");
    std::thread::scope(|t| {
        t.spawn(|| {
            let (code, v, _) = call(&fx, "wiki_page_create", &args, &["--wait", "1", "--request-id", "stuck-0001"]);
            assert_eq!((code, v["error"]["code"].as_str(), v["request_id"].as_str()), (1, Some("no_answer"), Some("stuck-0001")), "{v}");
        });
        // a read may come from the files
        t.spawn(|| {
            let (code, v, err) = call(&fx, "node_get", &json!({"id": "0001"}), &["--wait", "1"]);
            assert_eq!((code, v["id"].as_str()), (0, Some("0001")));
            assert!(err.contains("no answer from the server"), "{err}");
        });
        t.spawn(|| {
            let (code, v, err) = run(&fx, &[ADD, &["Stuck fact.", "--lock-wait", "0"]].concat(), "");
            assert_eq!((code, v["queued"].as_bool()), (2, Some(true)), "{v} {err}");
            assert!(v["request_id"].is_string(), "{v}");
        });
        t.spawn(|| {
            let (code, _, err) = run(&fx, &[ADD, &["Not queued.", "--lock-wait", "0", "--no-queue"]].concat(), "");
            assert!(code == 1 && err.contains("not known"), "{err}");
        });
    });
    assert_eq!(audited(&fx, "wiki_page_create"), 0);
    assert_eq!((pending(&fx), memories(&fx, "Stuck fact.")), (1, 0));
    drop(lock);
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &["--request-id", "stuck-0001"]);
    assert_eq!((code, v.get("repeated")), (0, None), "{v}");
    run(&fx, &["memory", "pending", "--apply"], "");
    assert_eq!((pending(&fx), memories(&fx, "Stuck fact.")), (0, 1));
}

#[test]
fn a_server_of_another_version_is_named() {
    let fx = common::fixture();
    let error = json!({"error": {"code": "invalid_argument", "message": "invalid arguments: unknown field `request_id`", "hint": "x"}});
    let answer = error.to_string();
    let lock = fake(&fx, move |_, s| respond(s, 200, &json!({"seogo": "9.9.9", "is_error": true, "text": answer})));
    let (code, v, err) = call(&fx, "wiki_page_create", &page(&fx, "Newer"), &[]);
    assert_eq!((code, v), (1, error));
    assert!(err.contains("9.9.9") && err.contains(env!("CARGO_PKG_VERSION")) && err.contains("--direct"), "{err}");
    let (code, v, err) = run(&fx, &[ADD, &["Newer."]].concat(), "");
    let error = v["error"].as_str().unwrap_or_default();
    assert!(code == 2 && error.contains("unknown field") && error.contains("9.9.9"), "{v} {err}");
    drop(lock);
}

/// A server from before `/hello`, or one with another token.
#[test]
fn a_server_that_cannot_prove_itself_gets_nothing_and_is_not_written_around() {
    let fx = common::fixture();
    token(&fx);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let all = seen.clone();
    other_program(&fx, move |r, s| {
        all.lock().unwrap().push_str(&r);
        respond(s, 404, &json!(null));
    });
    let _lock = instance_lock(&fx);
    let (code, v, _) = call(&fx, "wiki_page_create", &page(&fx, "Older"), &[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("server_refused")), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("Restart the server"), "{v}");
    let (code, v, err) = run(&fx, &[ADD, &["Older."]].concat(), "");
    assert!(code == 2 && v["error"].as_str().unwrap_or_default().contains("Restart the server"), "{v} {err}");
    let (code, _, err) = run(&fx, &[ADD, &["Older.", "--no-queue"]].concat(), "");
    assert!(code == 1 && err.contains("nothing was written"), "{err}");
    // the checks come first: what may not be written does not wait either
    assert_eq!(run(&fx, &[ADD, &["passcode: 1234"]].concat(), "").0, 1);
    assert_eq!((audited(&fx, "wiki_page_create"), pending(&fx), memories(&fx, "Older.")), (0, 1, 0));
    let seen = seen.lock().unwrap().clone();
    assert!(seen.contains("GET /hello") && !seen.contains(&token(&fx)) && !seen.contains("Older"), "{seen}");
    // reads still work, and --direct writes
    assert_eq!(call(&fx, "node_get", &json!({"id": "0001"}), &[]).0, 0);
    assert_eq!(call(&fx, "wiki_page_create", &page(&fx, "Older"), &["--direct"]).0, 0);
}

#[test]
fn a_number_is_remembered_across_restarts_and_for_one_content_only() {
    let fx = common::fixture();
    let args = page(&fx, "Once");
    let id = ["--request-id", "once-0001"];
    let (s, _) = serve(&fx);
    let (code, first, _) = call(&fx, "wiki_page_create", &args, &id);
    assert_eq!(code, 0, "{first}");
    // a server that is killed right after its answer may not have logged it yet
    log(&fx, "wiki_page_create", 1);
    drop(s);
    let (_s, _) = serve(&fx);
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &id);
    assert_eq!((code, v["repeated"].as_bool(), &v["changed"]), (0, Some(true), &first["changed"]));
    assert_eq!(log(&fx, "wiki_page_create", 2).last().unwrap()["wrote"], false);
    let mut other = args.clone();
    other["text"] = json!("Other words.\n");
    let (code, v, _) = call(&fx, "wiki_page_create", &other, &id);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("request_id_reused")), "{v}");
    // an answer is not given to a caller who may not write
    let mut stranger = args.clone();
    stranger["room_token"] = json!("wrong-token-0123456");
    let (code, v, _) = call(&fx, "wiki_page_create", &stranger, &id);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("permission_denied")), "{v}");
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
    // a write that failed wrote nothing: its number is free again
    let failed = hr(&fx, json!({"id": "no-such-page", "text": "x"}));
    assert_eq!(call(&fx, "wiki_page_update", &failed, &["--request-id", "once-0002"]).0, 1);
    let (code, v, err) = call(&fx, "wiki_page_create", &page(&fx, "Free"), &["--request-id", "once-0002"]);
    assert_eq!(code, 0, "{v} {err}");
}

#[test]
fn the_same_number_at_once_writes_once() {
    let fx = common::fixture();
    let (_s, _) = serve(&fx);
    let args = page(&fx, "Together");
    std::thread::scope(|t| {
        let runs: Vec<_> = (0..6)
            .map(|n| {
                let (fx, args) = (&fx, &args);
                // through the server and next to it
                let extra: &[&str] = if n % 3 == 0 { &["--request-id", "together-1", "--direct"] } else { &["--request-id", "together-1"] };
                t.spawn(move || call(fx, "wiki_page_create", args, extra))
            })
            .collect();
        let answers: Vec<_> = runs.into_iter().map(|r| r.join().unwrap()).collect();
        assert!(answers.iter().all(|a| a.0 == 0 && a.1["changed"] == answers[0].1["changed"]), "{answers:?}");
        assert_eq!(answers.iter().filter(|a| a.1.get("repeated").is_none()).count(), 1, "{answers:?}");
    });
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
}

#[test]
fn a_large_korean_page_arrives_whole() {
    let fx = common::fixture();
    let (_s, _) = serve(&fx);
    // "hangeul" in Hangul, about 200 KB
    let text = "\u{d55c}\u{ae00} \u{bb38}\u{c7a5}\u{c785}\u{b2c8}\u{b2e4}. 1234\n".repeat(7000);
    assert!(text.len() > 150_000);
    let title = "\u{d55c}\u{ae00} \u{cabd}";
    let (code, v, err) = call(&fx, "wiki_page_create", &hr(&fx, json!({"title": title, "slug": "large", "text": text})), &[]);
    assert_eq!(code, 0, "{v} {err}");
    assert_eq!(log(&fx, "wiki_page_create", 1).last().unwrap()["transport"], "http");
    assert!(fx.read("wiki/pages/large.md").contains(&text));
    let (code, v, _) = call(&fx, "wiki_page_get", &json!({"id": title, "max_bytes": 0}), &[]);
    assert_eq!(code, 0);
    assert!(v["text"].as_str().unwrap().contains(&text));
}

/// The process stopped after the write and before it recorded the answer.
#[test]
fn a_number_without_an_answer_is_looked_up_in_the_audit_log() {
    let fx = common::fixture();
    let args = page(&fx, "Open");
    let id = ["--request-id", "open-0001"];
    let forget_answers = || {
        let d = fx.dir.path().join("state/requests").join(seogo::server::instance_key(fx.root()));
        for f in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
            let t = std::fs::read_to_string(&f).unwrap();
            std::fs::write(&f, t.lines().next().map(|l| format!("{l}\n")).unwrap_or_default()).unwrap();
        }
    };
    let (_, first, _) = call(&fx, "wiki_page_create", &args, &id);
    forget_answers();
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &id);
    assert_eq!((code, v["repeated"].as_bool(), &v["changed"]), (0, Some(true), &first["changed"]), "{v}");
    assert_eq!(audited(&fx, "wiki_page_create"), 1);
    // the audit log says it was rolled back: it is written now
    let audit = fx.root().join(".seogo/local/audit.jsonl");
    let entry: Value = serde_json::from_str(std::fs::read_to_string(&audit).unwrap().lines().last().unwrap()).unwrap();
    seogo::txn::append_audit(fx.root(), ".seogo/local/audit.jsonl", &json!({"txn": entry["txn"], "rolled_back": true, "complete": true})).unwrap();
    for f in entry["files"].as_array().unwrap().iter().filter(|f| f["before"].is_null()) {
        std::fs::remove_file(fx.root().join(f["path"].as_str().unwrap())).unwrap();
    }
    forget_answers();
    let (code, v, err) = call(&fx, "wiki_page_create", &args, &id);
    assert_eq!((code, v.get("repeated")), (0, None), "{v} {err}");
    // a memory entry that is in no audit log keeps the day of its first try
    let add = [ADD, &["Open fact.", "--request-id", "open-0002"]].concat();
    assert_eq!(run(&fx, &add, "").0, 0);
    forget_answers();
    std::fs::remove_file(&audit).unwrap();
    let (code, v, err) = run(&fx, &add, "");
    assert_eq!((code, v["duplicate"].as_bool()), (0, Some(true)), "{v} {err}");
    assert_eq!(memories(&fx, "Open fact."), 1);
}

/// Commands that run at once are not a server to each other, and whatever
/// answers on the port of a server that is gone never gets the token.
#[test]
fn another_program_on_an_old_port_gets_nothing() {
    let fx = common::fixture();
    let token = token(&fx);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let all = seen.clone();
    other_program(&fx, move |r, s| {
        all.lock().unwrap().push(r);
        respond(s, 404, &json!(null));
    });
    drop(instance_lock(&fx));
    std::thread::scope(|t| {
        for n in 0..8 {
            let fx = &fx;
            t.spawn(move || {
                for i in 0..6 {
                    let (code, v, err) = run(fx, &[ADD, &[&format!("Fact {n} {i}.")]].concat(), "");
                    assert_eq!(code, 0, "{v} {err}");
                }
            });
        }
    });
    assert!(seen.lock().unwrap().is_empty(), "{seen:?}");
    // a server that is just starting holds the lock, and the port is still the old one
    let lock = instance_lock(&fx);
    let args = page(&fx, "Private");
    let (code, v, _) = call(&fx, "wiki_page_create", &args, &[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("server_refused")), "{v}");
    assert_eq!(call(&fx, "node_get", &json!({"id": "0001"}), &[]).0, 0);
    let got = seen.lock().unwrap().concat();
    assert!(got.starts_with("GET /hello") && !got.contains(&token), "{got}");
    assert!(!got.contains(args["room_token"].as_str().unwrap()) && !got.contains("Private"), "{got}");
    // no port at all: nobody is asked on the port of the config
    std::fs::remove_file(state_file(&fx, "json")).unwrap();
    let (_, v, _) = call(&fx, "wiki_page_create", &args, &[]);
    assert!(v["error"]["message"].as_str().unwrap().contains("state file"), "{v}");
    drop(lock);
    assert_eq!(call(&fx, "wiki_page_create", &args, &[]).0, 0);
}

#[test]
fn a_command_with_another_config_does_not_write_by_the_servers() {
    let fx = common::fixture();
    let (_s, _) = serve(&fx);
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains("[write]\nenabled = true"));
    let other = fx.dir.path().join("other.toml");
    std::fs::write(&other, cfg.replacen("[write]\nenabled = true", "[write]\nenabled = false", 1)).unwrap();
    let with = ["--config", other.to_str().unwrap()];
    let args = page(&fx, "Configured").to_string();
    let create = |extra: &[&str]| run(&fx, &[&with[..], &["call", "wiki_page_create", "--json", "-"], extra].concat(), &args);
    let (code, v, _) = create(&[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("server_refused")), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("config"), "{v}");
    let (code, v, _) = create(&["--direct"]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("unavailable")), "{v}");
    // the queue belongs to the server's config too
    let (code, _, err) = run(&fx, &[&with[..], ADD, &["Configured."]].concat(), "");
    assert!(code == 1 && err.contains("--direct"), "{err}");
    assert_eq!((audited(&fx, "wiki_page_create"), pending(&fx), memories(&fx, "Configured.")), (0, 0, 0));
    // an entry that waits is not written by another config later
    let blocked = fx.dir.path().join("blocked");
    std::fs::write(&blocked, "").unwrap();
    let o = command(&fx).env("SEOGO_STATE_DIR", &blocked).args(with).args(ADD).arg("Waiting.").output().unwrap();
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    let (code, v, _) = run(&fx, &["memory", "pending", "--apply"], "");
    assert!(code == 1 && v["failed"][0]["error"].as_str().unwrap().contains("another config"), "{v}");
    assert_eq!((pending(&fx), memories(&fx, "Waiting.")), (1, 0));
    assert_eq!(run(&fx, &[&with[..], &["memory", "pending", "--apply"]].concat(), "").0, 0);
    assert_eq!((pending(&fx), memories(&fx, "Waiting.")), (0, 1));
    // a read follows this command's config, from the files
    assert_eq!(run(&fx, &[&with[..], &["call", "node_get", "--json", "{\"id\": \"0001\"}"]].concat(), "").0, 0);
    // the same file by another way is the same config
    let same = fx.root().join("wiki/../seogo.toml");
    assert_eq!(run(&fx, &["--config", same.to_str().unwrap(), "call", "wiki_page_create", "--json", "-"], &args).0, 0);
    assert_eq!(log(&fx, "wiki_page_create", 2).last().unwrap()["transport"], "http");
}

#[test]
fn a_damaged_record_is_looked_up_in_the_audit_log() {
    let fx = common::fixture();
    assert_eq!(call(&fx, "wiki_page_create", &page(&fx, "Torn"), &[]).0, 0);
    let text = |t: &str| hr(&fx, json!({"id": "torn", "text": format!("# Torn\n\n{t}\n")}));
    let id = ["--request-id", "torn-0001"];
    assert_eq!(call(&fx, "wiki_page_update", &text("first"), &id).0, 0);
    assert_eq!(call(&fx, "wiki_page_update", &text("second"), &["--request-id", "torn-0002"]).0, 0);
    let d = fx.dir.path().join("state/requests").join(seogo::server::instance_key(fx.root()));
    let file = d.join(format!("{}.jsonl", &seogo::txn::sha256(b"torn-0001")[..32]));
    for damage in [&b"{\"at\": 17"[..], b"\0\0\0\0", b"\xff\xfe", b"null\n"] {
        std::fs::write(&file, damage).unwrap();
        let (code, v, _) = call(&fx, "wiki_page_update", &text("first"), &id);
        assert_eq!((code, v["repeated"].as_bool()), (0, Some(true)), "{v}");
        let (code, v, _) = call(&fx, "wiki_page_update", &text("other"), &id);
        assert_eq!((code, v["error"]["code"].as_str()), (1, Some("request_id_reused")), "{v}");
    }
    assert!(fx.read("wiki/pages/torn.md").contains("second"));
    assert_eq!(audited(&fx, "wiki_page_update"), 2);
    // nothing in the audit log: it was never written, so it is now
    std::fs::write(d.join(format!("{}.jsonl", &seogo::txn::sha256(b"torn-0003")[..32])), b"{").unwrap();
    let (code, v, _) = call(&fx, "wiki_page_update", &text("third"), &["--request-id", "torn-0003"]);
    assert_eq!((code, v.get("repeated")), (0, None), "{v}");
}

/// A number whose record was forgotten is used for another request, and that
/// one stops before it writes: its next try is written, not answered with the
/// old write.
#[test]
fn a_number_used_again_is_not_answered_with_the_old_write() {
    let fx = common::fixture();
    assert_eq!(call(&fx, "wiki_page_create", &page(&fx, "Reused"), &[]).0, 0);
    let write =
        |t: &str, id: &str| call(&fx, "wiki_page_update", &hr(&fx, json!({"id": "reused", "text": format!("# Reused\n\n{t}\n")})), &["--request-id", id]);
    for (t, id) in [("first", "again-0001"), ("second", "again-0002"), ("third", "again-0003")] {
        assert_eq!(write(t, id).0, 0);
    }
    let d = fx.dir.path().join("state/requests").join(seogo::server::instance_key(fx.root()));
    let file = |id: &str| d.join(format!("{}.jsonl", &seogo::txn::sha256(id.as_bytes())[..32]));
    let started = std::fs::read_to_string(file("again-0002")).unwrap().lines().next().unwrap().to_string();
    std::fs::write(file("again-0001"), started + "\n").unwrap();
    let (code, v, _) = write("second", "again-0001");
    assert_eq!((code, v.get("repeated")), (0, None), "{v}");
    assert!(fx.read("wiki/pages/reused.md").contains("second"));
    assert_eq!(write("second", "again-0001").1["repeated"], true);
}

/// `status`, `bundle` and `doctor` send the server token only to the server.
#[test]
fn the_token_goes_only_to_a_server_that_proves_itself() {
    let fx = common::fixture();
    let token = token(&fx);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let all = seen.clone();
    let port = other_program(&fx, move |r, s| {
        all.lock().unwrap().push(r);
        respond(s, 404, &json!(null));
    });
    // bundle and doctor ask on the port of the config
    let cfg = fx.read("seogo.toml");
    let set = |port: u16| fx.write("seogo.toml", &cfg.replace("\nport = 47821\n", &format!("\nport = {port}\n")));
    assert!(cfg.contains("\nport = 47821\n"));
    set(port);
    let bundle = ["bundle", "room", "01", "--time"];
    let (code, v, _) = run(&fx, &["status"], "");
    assert_eq!((code, v["running"].as_bool()), (1, Some(false)), "{v}");
    let (code, _, err) = run(&fx, &bundle, "");
    assert!(code == 0 && err.contains("files:"), "{err}");
    run(&fx, &["doctor"], "");
    let got = seen.lock().unwrap().clone();
    assert!(got.len() >= 3 && got.iter().all(|r| r.starts_with("GET /hello") && !r.contains(&token)), "{got:?}");
    // the server itself answers as before
    let (_s, port) = serve(&fx);
    set(port);
    let (code, v, _) = run(&fx, &["status"], "");
    assert_eq!(code, 0, "{v}");
    let (code, _, err) = run(&fx, &bundle, "");
    assert!(code == 0 && err.contains("server:"), "{err}");
}

#[test]
fn memory_waits_in_the_queue_when_the_state_folder_cannot_be_written() {
    let fx = common::fixture();
    let blocked = fx.dir.path().join("blocked");
    std::fs::write(&blocked, "a file where the folder should be").unwrap();
    let add = |text: &str| {
        let o = command(&fx).env("SEOGO_STATE_DIR", &blocked).args(ADD).arg(text).output().unwrap();
        (o.status.code().unwrap(), serde_json::from_slice::<Value>(&o.stdout).unwrap_or_default(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    let (code, v, err) = add("Kept fact.");
    assert_eq!((code, v["queued"].as_bool()), (2, Some(true)), "{v} {err}");
    assert!(v["error"].as_str().unwrap().contains("could not be recorded"), "{v}");
    assert_eq!(add("passcode: 1234").0, 1);
    assert_eq!((pending(&fx), memories(&fx, "Kept fact.")), (1, 0));
    run(&fx, &["memory", "pending", "--apply"], "");
    assert_eq!((pending(&fx), memories(&fx, "Kept fact.")), (0, 1));
}

#[test]
fn very_long_waits_and_very_large_requests_end_with_an_answer() {
    let fx = common::fixture();
    let (_s, _) = serve(&fx);
    let max = u64::MAX.to_string();
    assert_eq!(call(&fx, "wiki_page_create", &page(&fx, "Patient"), &["--wait", &max]).0, 0);
    assert_eq!(run(&fx, &[ADD, &["Patient.", "--lock-wait", &max]].concat(), "").0, 0);
    assert_eq!(run(&fx, &[ADD, &["Patient too.", "--direct", "--lock-wait", &max]].concat(), "").0, 0);
    let large = hr(&fx, json!({"title": "Huge", "text": "a line of text\n".repeat(300_000)}));
    let (code, v, _) = call(&fx, "wiki_page_create", &large, &[]);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("server_refused")), "{v}");
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("--direct") && !hint.contains("Restart"), "{hint}");
}

/// A dry run has no request number. Without an answer it says that nothing was
/// written, whether the server hangs or ends in the middle.
#[test]
fn a_dry_run_without_an_answer_says_that_nothing_was_written() {
    let fx = common::fixture();
    let mut args = page(&fx, "Only a try");
    args["dry_run"] = json!(true);
    let held = std::sync::Mutex::new(Vec::new());
    let check = |(code, v, err): (i32, Value, String)| {
        assert_eq!(code, 1, "{v} {err}");
        let message = v["error"]["message"].as_str().unwrap_or_default();
        assert!(v["error"]["code"] == "no_answer" && message.contains("nothing was written") && !message.contains("not known"), "{v}");
    };
    let lock = fake(&fx, move |_, s| held.lock().unwrap().push(s));
    check(call(&fx, "wiki_page_create", &args, &["--wait", "1"]));
    drop(lock);
    let _lock = fake(&fx, |_, s| drop(s));
    check(call(&fx, "wiki_page_create", &args, &["--wait", "1"]));
    assert_eq!(audited(&fx, "wiki_page_create"), 0);
}
