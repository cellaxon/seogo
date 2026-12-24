//! Who keeps the workspace: `[persona] keeper`, the line in the card, and what `doctor` says.
mod common;
use common::Fx;
use seogo::{bundle, setup, speaker::Ask, store::Workspace, tools};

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
