//! Who speaks: names in a message, the order of the choice, and what a
//! conversation that has the room already does not get again.
mod common;
use common::Fx;
use seogo::speaker::{self, Ask, Why};
use seogo::store::Workspace;
use seogo::{bundle, setup, tools};
use serde_json::Value;

#[test]
fn a_name_is_a_call_only_when_that_is_certain() {
    common::isolate_state();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("seogo.toml"), include_str!("fixtures/speaker/seogo.toml")).unwrap();
    let ws = Workspace::open(dir.path(), None).unwrap();
    let s = ws.snapshot().unwrap();
    let all: Vec<usize> = s.graph.of_type("person").chain(s.graph.of_type("mate")).map(|(i, _)| i).collect();
    assert_eq!(all.len(), 20);
    let ids = |list: &[usize]| {
        let mut v: Vec<&str> = list.iter().map(|i| s.graph.nodes[*i].id.as_str()).collect();
        v.sort();
        v.join(" ")
    };
    let mut wrong = Vec::new();
    for line in include_str!("fixtures/speaker/cases.txt").lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.splitn(3, '|').map(str::trim).collect();
        let c = speaker::called(&s.cfg, &s.graph, &all, &f[2].replace("\\n", "\n"));
        if (ids(&c.sure).as_str(), ids(&c.maybe).as_str()) != (f[0], f[1]) {
            wrong.push(format!("{line}\n    got: {} | {}", ids(&c.sure), ids(&c.maybe)));
        }
    }
    for line in include_str!("fixtures/speaker/absent.txt").lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.splitn(3, '|').map(str::trim).collect();
        let c = speaker::called(&s.cfg, &s.graph, &all, f[2]);
        if (ids(&c.sure).as_str(), ids(&c.absent).as_str()) != (f[0], f[1]) {
            wrong.push(format!("{line}\n    got: {} | {}", ids(&c.sure), ids(&c.absent)));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The team fixture without `people = "full"`, with `lines` in the first case of
/// the bundle "room", and the rule sections and bundles of `bundles.toml`.
fn fx(lines: &str) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    let team = fx.read("seogo.toml").replace("people = \"full\"\n", "");
    let team = team.replacen("footer = \"room ready\"\n", &format!("footer = \"room ready\"\n{lines}\n"), 1);
    fx.write("seogo.toml", &(team + include_str!("fixtures/bundles.toml")));
    reopen(fx)
}

fn reopen(fx: Fx) -> Fx {
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

const LEAD: &str = "lead_where = { field = \"lead\", eq = true }";

fn own(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn ask(fx: &Fx, ids: &[&str], have: &[&str], message: Option<&str>, pick: Option<usize>) -> Result<tools::Chosen, String> {
    let (people, have) = (own(ids), own(have));
    let req = bundle::Request { name: "session", target: "01", people: &people, have: &have, ..Default::default() };
    tools::bundle_chosen(&fx.ws, &req, &Ask { message, pick })
}

/// The card: everything before the next heading.
fn card(t: &str) -> &str {
    let end = t[1..].find("\n# ").expect("a heading after the card");
    &t[..end + 1]
}

/// What a card calls the room: `room:<code>`.
fn code(t: &str) -> String {
    let at = t.find("have=[\"room:").unwrap_or_else(|| panic!("{t}")) + "have=[\"".len();
    t[at..at + "room:".len() + 8].to_string()
}

/// Whose texts are in it.
fn texts(t: &str) -> (bool, bool) {
    (t.contains("(0001-ada)\n\n## PROFILE.md"), t.contains("(0002-bora)\n\n## PROFILE.md"))
}

#[test]
fn the_message_names_the_speaker_and_the_room_comes_with_their_texts() {
    let fx = fx("");
    let c = ask(&fx, &[], &[], Some("Ada Lovelace, how are you?"), None).unwrap();
    assert!(card(&c.text).contains("Ada Lovelace (0001), called in the message"), "{}", c.text);
    assert_eq!(texts(&c.text), (true, false), "{}", c.text);
    assert!(c.text.contains("# Dev room") && c.text.contains("# Rules") && c.text.contains("# People"));
    assert_eq!(c.ids.as_deref(), Some(&own(&["0001"])[..]));
    // a call with the ids gives the same text behind the card
    let named = ask(&fx, &["0001"], &[], None, None).unwrap();
    assert_eq!(named.text, c.steady);
    assert_eq!(c.text[c.card..], c.steady[c.steady_offset(c.card)..]);
    assert!(c.steady[c.steady_offset(c.card)..].starts_with("# Dev room"), "{}", c.steady);
    // named people win over the message
    let c = ask(&fx, &["0002"], &[], Some("Ada Lovelace, how are you?"), None).unwrap();
    assert_eq!((texts(&c.text), c.ids), ((false, true), None));
    // a list with somebody of another room. One who has left is no name here
    let c = ask(&fx, &[], &[], Some("Ada and Cy, look at this."), None).unwrap();
    assert_eq!(c.ids.as_deref(), Some(&own(&["0001"])[..]));
    let absent = card(&c.text).lines().find(|l| l.starts_with("- Also called, but not in this room: ")).unwrap_or_else(|| panic!("{}", c.text));
    assert!(absent.contains("(0003). Say so"), "{absent}");
    assert_eq!(ask(&fx, &[], &[], Some("Ada and Dee, look at this."), None).unwrap().ids, Some(vec![]));
    // perhaps
    let c = ask(&fx, &[], &[], Some("I saw Ada there."), None).unwrap();
    assert!(card(&c.text).contains("Perhaps the message means: ") && card(&c.text).contains("(0001)"), "{}", c.text);
    assert_eq!(texts(&c.text), (false, false));
}

#[test]
fn without_a_name_it_is_random_then_the_leads_then_nobody() {
    let message = Some("How is the weather?");
    let c = ask(&fx(""), &[], &[], message, None).unwrap();
    assert!(card(&c.text).contains("not chosen yet") && card(&c.text).contains("the message calls nobody for certain"), "{}", c.text);
    assert_eq!((texts(&c.text), c.ids), ((false, false), Some(vec![])));
    let c = ask(&fx(LEAD), &[], &[], message, None).unwrap();
    assert!(card(&c.text).contains("who lead this room") && c.ids == Some(own(&["0001"])), "{}", c.text);
    let both = fx(&format!("{LEAD}\npick_random = 1"));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..60 {
        let c = ask(&both, &[], &[], message, None).unwrap();
        assert!(card(&c.text).contains("picked at random"), "{}", c.text);
        seen.extend(c.ids.unwrap());
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), own(&["0001", "0002"]));
    // the settings count only for a message: a room that is prepared stays the same
    assert_eq!(ask(&both, &[], &[], None, None).unwrap().text, ask(&fx(LEAD), &[], &[], None, None).unwrap().text);
    // everybody's texts come anyway
    let c = ask(&fx(&format!("{LEAD}\npeople = \"full\"")), &[], &[], message, None).unwrap();
    assert!(texts(&c.text) == (true, true) && card(&c.text).contains("everyone in this room"), "{}", c.text);
}

/// No card says who is missing, so nobody may be.
#[test]
fn without_a_card_a_name_takes_nobody_away() {
    let plain = fx("pick_random = 1");
    let cfg = plain.read("seogo.toml").replacen("name = \"room\"\ntarget = \"room\"\n", "name = \"room\"\ntarget = \"room\"\nlayout = \"plain\"\n", 1);
    let products = "\n[[types]]\nname = \"product\"\nlabel = \"{name}\"\naliases = [\"name\"]\n[[types.sources]]\nkind = \"inline\"\nrecords = [{ id = \"p1\", name = \"Website Redesign\" }, { id = \"p2\", name = \"Paper Shop\" }]\n[[bundles]]\nname = \"products\"\ntarget = \"room\"\n[[bundles.cases]]\nmembers_all = \"product\"\nitem_heading = \"# {name}\"\n";
    plain.write("seogo.toml", &(cfg + products));
    let plain = reopen(plain);
    for (name, message) in [("room", "Ada Lovelace, how are you?"), ("products", "Website Redesign is late, what else is open?")] {
        let req = bundle::Request { name, target: "01", ..Default::default() };
        let all = tools::bundle_with(&plain.ws, &req).unwrap();
        let c = tools::bundle_chosen(&plain.ws, &req, &Ask { message: Some(message), pick: None }).unwrap();
        assert!(c.text == all && c.ids.is_none() && !all.contains("Room card"), "{}", c.text);
        // asked for, it is done
        let c = tools::bundle_chosen(&plain.ws, &req, &Ask { message: Some(message), pick: Some(1) }).unwrap();
        assert!(c.ids.is_some_and(|i| i.len() == 1) && c.text.len() < all.len());
    }
    assert!(tools::bundle_with(&plain.ws, &bundle::Request { name: "products", target: "01", ..Default::default() }).unwrap().contains("# Paper Shop"));
}

#[test]
fn pick_adds_people_at_random() {
    let fx = fx("");
    let c = ask(&fx, &["0002"], &[], None, Some(1)).unwrap();
    assert_eq!(c.ids, Some(own(&["0002", "0001"])));
    assert!(card(&c.text).contains("asked for with ids first"), "{}", c.text);
    // more than there are: all of them
    assert_eq!(ask(&fx, &[], &[], None, Some(20)).unwrap().ids.unwrap().len(), 2);
    // a name in the message is enough
    assert_eq!(ask(&fx, &[], &[], Some("Ada, look."), Some(1)).unwrap().ids, Some(own(&["0001"])));
    for n in [0, 21] {
        assert!(ask(&fx, &[], &[], None, Some(n)).err().unwrap().contains("1 to 20"));
    }
}

#[test]
fn what_the_conversation_has_is_not_sent_again() {
    let fx = fx("");
    let room = code(&ask(&fx, &[], &[], None, None).unwrap().text);
    let t = ask(&fx, &["0002"], &[&room], None, None).unwrap().text;
    assert!(t.starts_with("# Speaker card: Dev\n") && !t.contains("Room card") && texts(&t) == (false, true), "{t}");
    for gone in ["# Dev room", "# Rules", "# People", "room ready"] {
        assert!(!t.contains(gone), "{gone}: {t}");
    }
    assert!(card(&t).contains("Not sent again, because of have: this room's document"), "{t}");
    let t = ask(&fx, &["0001", "0002"], &[&room, "Ada Lovelace"], None, None).unwrap().text;
    assert!(texts(&t) == (false, true) && card(&t).contains("; the texts of ") && card(&t).contains("(0001)"), "{t}");
    // only what is left out is said
    let t = ask(&fx, &["0002"], &["0001"], None, None).unwrap().text;
    assert!(!t.contains("Not sent again") && t.contains("# Dev room"), "{t}");
    assert!(ask(&fx, &[], &["nobody"], None, None).is_err());
    // the code is the same for every call, and the next one is written with it
    assert_eq!(code(&t), room);
    assert_eq!(code(&ask(&fx, &["0001"], &[&room], None, None).unwrap().text), room);
    // another text, or none said: the room comes again, and the card says why
    for old in ["room", "room:00000000"] {
        let t = ask(&fx, &["0002"], &[old], None, None).unwrap().text;
        assert!(t.starts_with("# Room card: Dev\n") && t.contains("# Dev room") && t.contains("# Rules") && card(&t).contains("only these count"), "{t}");
    }
    // a rule, a person or the room's document changes it, the texts of a person do not
    for (file, from, to, same) in [
        ("RULES.md", "Never change a face.", "Never change a hand.", false),
        ("rooms/01-dev.md", "- Members: 2", "- Members: 2\n- New: yes", false),
        ("people/0001-ada/NOTES.md", "", "More.\n", true),
    ] {
        let was = fx.read(file);
        assert!(was.contains(from));
        fx.write(file, &was.replacen(from, to, 1));
        let now = Fx { ws: Workspace::open(fx.root(), None).unwrap(), ..common::fixture() };
        assert_eq!(code(&ask(&now, &[], &[], None, None).unwrap().text) == room, same, "{file}");
        fx.write(file, &was);
    }
    // without a card nothing would say it
    let plain = common::fixture();
    plain.write(
        "seogo.toml",
        &plain.read("seogo.toml").replacen("name = \"room\"\ntarget = \"room\"\n", "name = \"room\"\ntarget = \"room\"\nlayout = \"plain\"\n", 1),
    );
    let plain = reopen(plain);
    let have = own(&["room"]);
    let req = bundle::Request { name: "room", target: "01", have: &have, ..Default::default() };
    assert!(tools::bundle_with(&plain.ws, &req).unwrap_err().contains("Room card"));
}

#[test]
fn a_large_room_suggests_people_who_know_the_subject() {
    let large = fx("max_basics = 1");
    large.write("people/0001-ada/NOTES.md", "# Notes\n\nCollects stamps.\n");
    let large = reopen(large);
    let c = ask(&large, &[], &[], Some("Who collects stamps here?"), None).unwrap();
    let k = card(&c.text);
    assert!(k.contains("these people know:\n  - ") && k.contains("(0001)") && !k.contains("(0002)"), "{k}");
    // a small room has a line about everybody already
    assert!(!ask(&fx(""), &[], &[], Some("Who likes stamps?"), None).unwrap().text.contains("these people know"));
}

#[test]
fn the_card_says_where_more_is() {
    let t = ask(&fx(""), &["0001"], &[], None, None).unwrap().text;
    let line = card(&t).lines().find(|l| l.starts_with("- More about a speaker")).unwrap_or_else(|| panic!("{t}"));
    assert!(line.contains("node_get(id=\"<id>\", type=\"person\", docs=[...]) with \"MEMORY.md\"") && line.contains("memory_search("), "{line}");
    assert!(!ask(&fx(""), &[], &[], None, None).unwrap().text.contains("More about a speaker"));
}

#[test]
fn memories_that_matter_stay_and_the_rest_is_counted() {
    let with = |lines: &str| {
        let fx = fx(lines);
        for (d, text, tag) in [
            ("2026-01-05", "Old decision.", "decisions"),
            ("2026-01-06", "Old history.", "history"),
            ("2026-01-07", "Old fact.", ""),
            ("2026-01-08", "New fact.", ""),
        ] {
            let tags = if tag.is_empty() { vec![] } else { own(&[tag]) };
            let m = tools::NewMemory { owner: "0002", text, tags: &tags, date: Some(d), source: "t", ..Default::default() };
            tools::memory_add(&fx.ws, m).unwrap();
        }
        reopen(fx)
    };
    let fx1 = with("recent_memories = 1\nmemories_always = [\"decisions\"]\nmemories_on_demand = [\"history\"]");
    let t = ask(&fx1, &["0002"], &[], None, None).unwrap().text;
    assert!(t.contains("Old decision.") && t.contains("New fact.") && !t.contains("Old history.") && !t.contains("Old fact."), "{t}");
    assert!(t.contains("## memories (2 of 4; left out: 1 older, 1 tagged history; memory_search or memory_list with id=\"0002\" finds them)"), "{t}");
    // a tag in both lists is shown
    let fx2 = with("memories_always = [\"history\"]\nmemories_on_demand = [\"history\"]");
    assert!(ask(&fx2, &["0002"], &[], None, None).unwrap().text.contains("Old history."));
    // the argument wins over the setting, and the decisions stay
    let people = own(&["0002"]);
    let req = bundle::Request { name: "room", target: "01", people: &people, recent_memories: Some(0), ..Default::default() };
    let t = tools::bundle_with(&fx1.ws, &req).unwrap();
    assert!(t.contains("Old decision.") && !t.contains("New fact."), "{t}");
}

#[test]
fn a_person_with_long_texts_is_named() {
    let fx1 = fx("");
    fx1.write("people/0001-ada/NOTES.md", &format!("# Notes\n\n{}\n", "A long story. ".repeat(300)));
    let cfg = fx1.read("seogo.toml").replacen("name = \"room\"\ntarget = \"room\"\n", "name = \"room\"\ntarget = \"room\"\nwarn_member_bytes = 4000\n", 1);
    fx1.write("seogo.toml", &cfg);
    let fx1 = reopen(fx1);
    let v = tools::check(&fx1.ws).unwrap();
    let w = v["large_members"][0].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(w.starts_with("bundle room: the texts of 1 of 3 members") && w.contains("(0001) 4") && !w.contains("(0002)"), "{w}");
    assert!(v["ok"] == true && v["warnings"].as_array().unwrap().iter().any(|x| x == w), "{v}");
    let d = setup::doctor(&fx1.ws);
    assert!(d["items"].as_array().unwrap().iter().any(|i| i["check"] == "member size" && i["status"] == "warn"), "{d}");
    // nothing is cut, and without the setting nothing is said
    assert_eq!(ask(&fx1, &["0001"], &[], None, None).unwrap().text.matches("A long story.").count(), 300);
    assert!(tools::check(&fx("").ws).unwrap().get("large_members").is_none());
}

#[test]
fn a_choice_says_why() {
    let fx = fx("");
    let s = fx.ws.snapshot().unwrap();
    let req = bundle::Request { name: "session", target: "Dev", ..Default::default() };
    let why = |message, pick| speaker::choose(&s.cfg, &s.graph, &req, &Ask { message, pick }).unwrap().map(|c| c.why);
    assert_eq!(why(None, None), None);
    assert_eq!(why(Some("@ada"), None), Some(Why::Called));
    assert_eq!(why(Some("Hm."), Some(1)), Some(Why::Random));
    assert_eq!(why(Some("Hm."), None), Some(Why::Nobody));
}

#[test]
fn wrong_settings_are_refused() {
    for (line, want) in [
        ("recent_memories = 5", "recent_memories needs memories_always"),
        ("memories_always = [\"gossip\"]", "\"gossip\" is not in memory.allowed_tags"),
        ("pick_random = 0", "pick_random is 1 to 20"),
        ("warn_member_bytes = 0", "warn_member_bytes must be more than 0"),
    ] {
        let fx = common::fixture();
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen("footer = \"room ready\"\n", &format!("footer = \"room ready\"\n{line}\n"), 1));
        let e = Workspace::open(fx.root(), None).and_then(|w| w.config().map(|_| ())).unwrap_err();
        assert!(e.contains(want), "{line}: {e}");
    }
    let _: Value = tools::check(&fx(LEAD).ws).unwrap();
}
