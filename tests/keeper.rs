//! Who keeps the workspace: `[persona] keeper`, the line in the card, and what `doctor` says.
mod common;
use common::Fx;
use seogo::{bundle, keeper, perms, setup, speaker::Ask, store::Workspace, tools, write};

/// The team fixture; the case of the bundle "session" has `keeper = true` when `shown`.
fn fx(keeper: Option<&str>, shown: bool) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    let mut c = fx.read("seogo.toml").replace("\r\n", "\n").replace("people = \"full\"\n", "");
    c = c.replacen("footer = \"room ready\"\n", "footer = \"room ready\"\nlead_where = { field = \"lead\", eq = true }\n", 1);
    c.push_str(&include_str!("fixtures/bundles.toml").replace("\r\n", "\n"));
    if shown {
        let rules = "rules = [\"talk\", \"Photos\"]";
        assert!(c.contains(rules));
        c = c.replacen(rules, &format!("{rules}\nkeeper = true"), 1);
    }
    if let Some(id) = keeper {
        assert!(!c.contains("[persona]"));
        c.push_str(&format!("\n[persona]\nkeeper = \"{id}\"\n"));
    }
    fx.write("seogo.toml", &c);
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

/// The line about the keeper in the card of room 01.
fn line(fx: &Fx) -> Option<String> {
    let req = bundle::Request { name: "session", target: "01", ..Default::default() };
    let text = tools::bundle_chosen(&fx.ws, &req, &Ask { message: Some("How is the weather?"), pick: None }).unwrap().text;
    text.lines().find(|l| l.contains("Questions about this workspace")).map(String::from)
}

fn doctor(fx: &Fx) -> Option<(String, String)> {
    let d = setup::doctor(&fx.ws);
    let i = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "keeper")?.clone();
    Some((i["status"].as_str().unwrap().into(), i["detail"].as_str().unwrap().into()))
}

#[test]
fn the_card_names_the_keeper() {
    let member = fx(Some("0002"), true);
    let l = line(&member).unwrap();
    assert!(l.contains("(0002)") && !l.contains("node_get"), "{l}");
    assert_eq!(doctor(&member), None);
    // somebody of another room: how to get their texts
    let other = line(&fx(Some("0003"), true)).unwrap();
    assert!(other.contains("Cy Young (0003)") && other.contains("node_get(id=\"0003\", type=\"person\", docs=["), "{other}");
    // only where the case asks for it
    let hidden = fx(Some("0002"), false);
    assert_eq!(line(&hidden), None);
    let (status, text) = doctor(&hidden).unwrap();
    assert!(status == "info" && text.contains("no room says"), "{status}: {text}");
}

/// Missing, resting or gone: `doctor` says it, and the one who leads the room does it.
#[test]
fn without_a_keeper_the_lead_does_it() {
    let lead = |fx: &Fx| assert!(line(fx).unwrap().contains("Ada Lovelace (0001)"), "{:?}", line(fx));
    let none = fx(None, true);
    lead(&none);
    let (status, text) = doctor(&none).unwrap();
    assert!(status == "info" && text.contains("nobody is chosen"), "{status}: {text}");
    // somebody of another room: the file of room 01 lists its people
    let resting = fx(Some("0003"), true);
    let log = resting.read("people.jsonl");
    resting.write("people.jsonl", &format!("{}\n{{\"date\": \"2026-01-04\", \"op\": \"pause\", \"id\": \"0003\"}}\n", log.trim_end()));
    for (fx, why) in [(resting, "is resting"), (fx(Some("0004"), true), "has left"), (fx(Some("9999"), true), "nobody has the id")] {
        lead(&fx);
        let (status, text) = doctor(&fx).unwrap();
        assert!(status == "warn" && text.contains(why), "{status}: {text}");
    }
}

fn opts<'a>(c: &'a perms::Caller, tool: &'a str) -> write::Opts<'a> {
    write::Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

/// Handing over changes one value: the comments, the order and the person's
/// files stay, the card follows at once, and the audit log has it.
#[test]
fn the_job_is_handed_over() {
    let fx = fx(Some("0001"), true);
    let before = fx.read("seogo.toml").replace("keeper = \"0001\"", "# who keeps it\nkeeper = \"0001\"   # Ada");
    fx.write("seogo.toml", &before);
    let c = common::hr();
    let dry = keeper::set(&fx.ws, "Cy Young", &write::Opts { dry_run: true, ..opts(&c, keeper::TOOL) }).unwrap();
    assert_eq!((&dry["keeper"]["before"]["id"], &dry["keeper"]["after"]["id"]), (&"0001".into(), &"0003".into()), "{dry}");
    assert_eq!(fx.read("seogo.toml"), before);
    let people = fx.read("people.jsonl");
    let r = keeper::set(&fx.ws, "Cy Young", &opts(&c, keeper::TOOL)).unwrap();
    assert_eq!(r["changed"], serde_json::json!(["seogo.toml"]), "{r}");
    assert_eq!(fx.read("seogo.toml"), before.replace("keeper = \"0001\"", "keeper = \"0003\""));
    assert_eq!(fx.read("people.jsonl"), people);
    assert!(line(&fx).unwrap().contains("(0003)"));
    let log = fx.read(".seogo/local/audit.jsonl");
    assert!(log.lines().last().unwrap().contains("\"workspace_keeper\"") && log.contains("person:0003"), "{log}");
    // the same again changes nothing, and it can go back
    assert_eq!(keeper::set(&fx.ws, "0003", &opts(&c, keeper::TOOL)).unwrap()["changed"], serde_json::json!([]));
    keeper::set(&fx.ws, "0001", &opts(&c, keeper::TOOL)).unwrap();
    assert_eq!(fx.read("seogo.toml"), before);
    // only a person who works now
    for (id, why) in [("0004", "does not work now"), ("01", "no person has the id")] {
        let e = keeper::set(&fx.ws, id, &opts(&c, keeper::TOOL)).unwrap_err();
        assert!(e.contains(why), "{id}: {e}");
    }
    assert_eq!(fx.read("seogo.toml"), before);
}

/// `confirm` holds for this tool too, and `[write] protected` is the owner's word.
#[test]
fn the_owner_can_ask_for_a_confirmation_or_forbid_it() {
    let c = common::hr();
    let gated = fx(Some("0001"), true);
    let text = gated.read("seogo.toml").replace("\"node_end\"]", "\"node_end\", \"workspace_keeper\"]\napproval = \"code\"");
    gated.write("seogo.toml", &text);
    let r = keeper::set(&gated.ws, "0002", &opts(&c, keeper::TOOL)).unwrap();
    assert!(r["confirmation_required"].is_string() && gated.read("seogo.toml") == text, "{r}");
    let r = keeper::set(&gated.ws, "0002", &write::Opts { confirm: r["confirm"].as_str(), ..opts(&c, keeper::TOOL) }).unwrap();
    assert_eq!(r["ok"], true, "{r}");

    let closed = fx(Some("0001"), true);
    let text = closed.read("seogo.toml").replace("[write]\n", "[write]\nprotected = [\"seogo.toml\"]\n");
    assert!(text.contains("protected = "));
    closed.write("seogo.toml", &text);
    let e = keeper::set(&closed.ws, "0002", &opts(&c, keeper::TOOL)).unwrap_err();
    assert!(e.contains("[write] protected") && e.contains("keeper = \"0002\""), "{e}");
    assert_eq!(closed.read("seogo.toml"), text);
}

#[test]
fn the_keeper_leaves_only_after_somebody_took_over() {
    let fx = fx(Some("0002"), true);
    let c = common::hr();
    let end = || write::node_delete(&fx.ws, "0002", Some("person"), "moved on", false, &write::Opts { dry_run: true, ..opts(&c, "node_end") });
    let e = end().unwrap_err();
    assert!(e.contains("workspace_keeper"), "{e}");
    let r = write::node_suspend(&fx.ws, "0002", Some("person"), "a break", false, &opts(&c, "node_suspend")).unwrap();
    assert!(r["notice"].as_str().unwrap().contains("workspace_keeper"), "{r}");
    assert!(end().is_err(), "resting, but still the keeper");
    keeper::set(&fx.ws, "0001", &opts(&c, keeper::TOOL)).unwrap();
    assert_eq!(end().unwrap()["dry_run"], true);
}

/// Who can hand the job over can take it: the group `workspace` alone gives the
/// right, and with rooms only by the token of one of them.
#[test]
fn the_right_to_hand_over_is_its_own() {
    let fx = common::fixture();
    let config = fx.read("seogo.toml");
    let with = |default_role: &str, room: &str| {
        let c = config.replace("default_role = \"member\"", &format!("default_role = \"{default_role}\""));
        c.replace("role = \"hr\"\n", &format!("role = \"hr\"\n{room}\n")).replacen(
            "[[permissions.rooms]]",
            "[[permissions.roles]]\nname = \"boss\"\ngroups = [\"read\", \"workspace\"]\n\n[[permissions.rooms]]\nroom = \"Home\"\nrole = \"boss\"\n\n[[permissions.rooms]]",
            1,
        )
    };
    let load = |text: String| {
        fx.write("seogo.toml", &text);
        Workspace::open(fx.root(), None).and_then(|w| w.config())
    };
    let e = load(with("member", "token_optional = [\"workspace\"]")).unwrap_err();
    assert!(e.contains("always needs the room token"), "{e}");
    let cfg = load(with("boss", "")).unwrap();
    let (home, hr) = (perms::issue_room_token(&cfg, "Home").unwrap(), perms::issue_room_token(&cfg, "HR").unwrap());
    let ask = |room: &str, token: Option<&str>| {
        perms::authorize(&cfg, &perms::Request { group: "workspace", node_type: None, room: Some(room), room_token: token, actor: Some("me"), write: true })
    };
    assert_eq!(ask("Home", Some(&home)).unwrap().role, "boss");
    // the default role may do it, but not without a token
    for (room, token) in [("Home", None), ("elsewhere", None), ("elsewhere", Some(home.as_str())), ("Home", Some(hr.as_str())), ("HR", Some(hr.as_str()))] {
        assert!(ask(room, token).is_err(), "{room} {}", token.is_some());
    }
}

/// A room can keep somebody who rests as a member: they are not named again as the one who leads it.
#[test]
fn a_resting_keeper_who_leads_the_room_is_not_named() {
    let fx = fx(Some("0001"), true);
    let c = fx.read("seogo.toml");
    let (all, both) = ("from_where = { field = \"status\", matches = \"\" }", "lead_where = { field = \"id\", matches = \"^000[12]$\" }");
    let c = c.replacen("from_where = { field = \"status\", eq = \"active\" }", all, 1).replacen("lead_where = { field = \"lead\", eq = true }", both, 1);
    assert!(c.contains(all) && c.contains(both), "{c}");
    fx.write("seogo.toml", &c);
    assert!(line(&fx).unwrap().contains("(0001)"));
    // the team needs a lead who works
    let rest =
        "{\"date\": \"2026-01-04\", \"op\": \"pause\", \"id\": \"0001\"}\n{\"date\": \"2026-01-04\", \"op\": \"change\", \"id\": \"0002\", \"lead\": true}\n";
    fx.write("people.jsonl", &format!("{}\n{rest}", fx.read("people.jsonl").trim_end()));
    let l = line(&fx).unwrap();
    assert!(l.contains("(0002)") && !l.contains("0001"), "{l}");
}

/// `doctor` looks at the case a room really gets.
#[test]
fn a_case_no_room_gets_does_not_count() {
    let fx = fx(Some("0002"), true);
    let c = fx.read("seogo.toml").replacen("keeper = true", "keeper = true\nwhen = { field = \"id\", eq = \"99\" }", 1);
    fx.write("seogo.toml", &(c + "\n"));
    let (status, text) = doctor(&fx).unwrap();
    assert!(status == "info" && text.contains("no room says"), "{status}: {text}");
}
