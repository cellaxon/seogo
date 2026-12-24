//! What a room says itself: who leads it (`lead_from`), its rules
//! (`rules_from`), and that it is closed.
mod common;
use common::Fx;
use seogo::{bundle, speaker::Ask, store::Workspace, tools};

/// The team fixture with the bundles of `bundles.toml`; room 01 has `record` besides its file.
fn fx(record: &str, edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    let put = |c: String, from: &str, to: &str| {
        assert!(c.contains(from), "{from}");
        c.replacen(from, to, 1)
    };
    let c = fx.read("seogo.toml").replace("\r\n", "\n").replace("people = \"full\"\n", "");
    let c = put(c, "footer = \"room ready\"\n", "footer = \"room ready\"\nlead_from = \"first\"\nlead_where = { field = \"lead\", eq = true }\n");
    let c = put(c, "records = [{ id = \"home\"", &format!("records = [{{ id = \"01\", {record} }}, {{ id = \"home\""));
    let c = c + &include_str!("fixtures/bundles.toml").replace("\r\n", "\n");
    let c = put(c, "rules = [\"talk\", \"Photos\"]", "rules = [\"talk\"]\nrules_from = \"rules\"");
    fx.write("seogo.toml", &edit(c));
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

fn ask(fx: &Fx) -> tools::Chosen {
    let req = bundle::Request { name: "session", target: "01", ..Default::default() };
    tools::bundle_chosen(&fx.ws, &req, &Ask { message: Some("How is the weather?"), pick: None }).unwrap()
}

fn warnings(fx: &Fx) -> Vec<String> {
    let v = tools::check(&fx.ws).unwrap();
    assert_eq!(v["errors"], serde_json::json!([]), "{v}");
    v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

#[test]
fn the_room_names_who_answers_first() {
    let ids = |record: &str| ask(&fx(record, |c| c)).ids.unwrap();
    // 0001 is the lead of the team
    assert_eq!(ids("first = []"), ["0001"]);
    assert_eq!(ids("first = [\"0002\"]"), ["0002"]);
    assert_eq!(ids("first = \"0002\""), ["0002"]);
    // in the order of the room, by name too, nobody twice
    assert_eq!(ids("first = [\"0002\", \"Ada Lovelace\", \"0001\"]"), ["0002", "0001"]);
    // somebody of another room does not answer here: the team's lead does, and check says it
    let fx = fx("first = [\"0003\"]", |c| c);
    assert_eq!(ask(&fx).ids.unwrap(), ["0001"]);
    let w = warnings(&fx);
    assert!(w.iter().any(|w| w.starts_with("room 01: `first` names \"0003\"")), "{w:?}");
}

#[test]
fn the_room_names_its_rules() {
    let plain = ask(&fx("rules = []", |c| c)).text;
    assert!(plain.contains("## Talking") && !plain.contains("## Photos"), "{plain}");
    let one = fx("rules = [\"Photos\", \"talk\"]", |c| c);
    let text = ask(&one).text;
    // after the rules of every room, and one that is in both only once
    assert!(text.find("## Talking") < text.find("## Photos") && text.matches("## Talking").count() == 1, "{text}");
    assert!(!text.contains("are not there"), "{text}");
    assert!(warnings(&one).iter().all(|w| !w.contains("names the rule")), "{:?}", warnings(&one));
    // a wrong name does not keep the room from being prepared
    let wrong = fx("rules = [\"Photos\", \"nothing\"]", |c| c);
    let text = ask(&wrong).text;
    assert!(text.contains("## Photos") && text.contains("are not there: nothing."), "{text}");
    let w = warnings(&wrong);
    assert!(w.iter().any(|w| w.starts_with("room 01: `rules` names the rule \"nothing\"")), "{w:?}");
    // nor does a part of a name bring in another rule
    let part = fx("rules = [\"Photo\"]", |c| c);
    let text = ask(&part).text;
    assert!(!text.contains("## Photos") && text.contains("are not there: Photo."), "{text}");
    assert!(warnings(&part).iter().any(|w| w.contains("names the rule \"Photo\"")), "{:?}", warnings(&part));
    // in full where a room asks for it, a line elsewhere
    let demand = |c: String| c.replace("rules_from = \"rules\"", "rules_from = \"rules\"\nrules_on_demand = [\"Photos\"]");
    assert!(ask(&fx("rules = []", demand)).text.contains("- Photos: "));
    let text = ask(&fx("rules = [\"Photos\"]", demand)).text;
    assert!(text.contains("## Photos") && !text.contains("- Photos: "), "{text}");
}

/// A rule that only some rooms take stays in `not_in_bundles`, whether a room has it at the moment or not.
#[test]
fn a_rule_to_choose_is_no_warning() {
    let choose = |c: String| {
        c.replace("rules = [\"talk\"]\n", "rules = [\"Photos\"]\n").replace("path = \"RULES.md\"", "path = \"RULES.md\"\nnot_in_bundles = [\"talk\"]")
    };
    for record in ["rules = []", "rules = [\"talk\"]"] {
        let w = warnings(&fx(record, choose));
        assert!(w.iter().all(|w| !w.contains("talk")), "{record}: {w:?}");
    }
    let w = warnings(&fx("rules = [\"Photos\"]", |c| c.replace("rules = [\"talk\"]\n", "rules = [\"Photos\"]\n")));
    assert!(w.iter().any(|w| w.contains("\"talk\" (line 5)")), "{w:?}");
}

#[test]
fn a_closed_room_is_not_listed() {
    let log = "[[types.sources]]\nkind = \"events\"\npath = \"rooms.jsonl\"\nkey = \"id\"\norder = \"date\"\ncreate = [\"open\"]\nupdate = [\"change\"]\nend = [\"close\"]\nended_value = \"closed\"\n\n[[relations]]";
    let fx = fx("first = []", |c| c.replacen("[[relations]]", log, 1));
    let open = |id: &str| format!("{{\"date\": \"2026-01-01\", \"op\": \"open\", \"id\": \"{id}\"}}\n");
    let rooms = || {
        let v = tools::list_types(&fx.ws).unwrap();
        v["rooms"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    fx.write("rooms.jsonl", &(open("01") + &open("02")));
    assert!(rooms().contains(&"01".to_string()) && rooms().contains(&"02".to_string()), "{:?}", rooms());
    fx.write("rooms.jsonl", &(open("01") + &open("02") + "{\"date\": \"2026-01-02\", \"op\": \"close\", \"id\": \"01\"}\n"));
    assert!(!rooms().contains(&"01".to_string()) && rooms().contains(&"02".to_string()), "{:?}", rooms());
    // who names it still gets it, and reads that it is closed
    let text = ask(&fx).text;
    assert!(text.contains("# Dev room") && text.contains("This room is closed."), "{text}");
    // another room has its name now: the name means the open one
    fx.write("rooms/02-ops.md", &fx.read("rooms/02-ops.md").replace("- Room name: Ops", "- Room name: Dev"));
    let dev = || {
        let req = bundle::Request { name: "session", target: "Dev", ..Default::default() };
        tools::bundle_chosen(&fx.ws, &req, &Ask { message: Some("How is the weather?"), pick: None }).map(|c| c.text)
    };
    let text = dev().unwrap();
    assert!(text.contains("# Ops room") && !text.contains("This room is closed."), "{text}");
    fx.write("rooms.jsonl", &(open("01") + &open("02")));
    assert!(dev().unwrap_err().contains("Dev"));
}
